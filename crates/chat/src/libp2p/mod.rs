pub(crate) mod behaviour;
pub mod media_plane;
pub mod media_stream;
pub mod protocol;

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_channel::mpsc::{self, UnboundedSender};
#[cfg(not(target_arch = "wasm32"))]
use libp2p::mdns;
use libp2p::{
    Multiaddr, PeerId, StreamProtocol, Swarm, SwarmBuilder, kad, multiaddr, noise, rendezvous,
    request_response,
    swarm::{
        DialError, SwarmEvent,
        dial_opts::{DialOpts, PeerCondition},
    },
    yamux,
};
use streuen_storage::{
    ContentHash, ConversationId, HybridKemPublicKey, LocalStore, MailboxStore, MessageBlock,
    MessagePayload, WrappedConversationKey, now_ms,
};

use crate::app::{self, ToApp};
use crate::call::{CallParticipant, CallParticipantWire, CallRegistry, CallSignalAction, MediaFrameWire};
use crate::discovery::{
    PairingTicket, derive_kad_provider_key, derive_rendezvous_namespace, epoch_day,
};
use crate::libp2p::behaviour::{ChatBehaviourEvent, ChatToSwarm};
use crate::libp2p::media_plane::{
    MediaKeyCache, MediaPlaneDeps, MediaPlaneHandle, spawn_media_plane,
};
use crate::libp2p::media_stream::{MediaStreamLifecycle, MediaStreamOpener};
use crate::libp2p::protocol::{SyncRequest, SyncResponse};
use crate::media::AudioMixer;

pub const SYNC_PROTOCOL: StreamProtocol = StreamProtocol::new("/streuen/sync/0.1.0");

/// Idle timeout after which connections with no active substreams (e.g. transient DHT peers)
/// are automatically closed to keep connection counts bounded.
pub const IDLE_CONNECTION_TIMEOUT: Duration = Duration::from_secs(30);

/// Active one-time pairing secret held on the host device while waiting for a new device to scan/connect.
#[derive(Clone, Debug)]
pub(crate) struct ActivePairing {
    pub secret: [u8; 32],
    pub expires_at_ms: u64,
}

/// Shared state accessible from both `ChatApp` and the background libp2p swarm loop.
pub(crate) struct SharedSwarmState {
    pub store: Arc<Mutex<LocalStore>>,
    pub media_keys: MediaKeyCache,
    pub listen_addrs: Arc<Mutex<Vec<Multiaddr>>>,
    pub connected_peers: Arc<Mutex<HashSet<PeerId>>>,
    pub active_pairing: Arc<Mutex<Option<ActivePairing>>>,
    pub mailbox: Arc<Mutex<MailboxStore>>,
    pub calls: Arc<Mutex<CallRegistry>>,
    pub audio_mixer: Arc<Mutex<AudioMixer>>,
    pub app_tx: UnboundedSender<ToApp>,
}

pub(crate) fn run_swarm(
    keypair: libp2p::identity::Keypair,
    shared: SharedSwarmState,
) -> Result<(behaviour::InnerChatBehavior, MediaPlaneHandle), app::error::ChatAppError> {
    let local_peer_id = keypair.public().to_peer_id();
    let media_opener = MediaStreamOpener::new();
    let (audio_lifecycle_tx, audio_lifecycle_rx) = mpsc::unbounded();
    let (video_lifecycle_tx, video_lifecycle_rx) = mpsc::unbounded();

    let swarm = build_swarm(
        keypair,
        media_opener.clone(),
        audio_lifecycle_tx,
        video_lifecycle_tx,
    )?;
    let inner_behavior = swarm.behaviour().inner.clone();

    let media_plane = spawn_media_plane(
        MediaPlaneDeps {
            local_peer_id,
            store: shared.store.clone(),
            media_keys: shared.media_keys.clone(),
            connected_peers: shared.connected_peers.clone(),
            calls: shared.calls.clone(),
            audio_mixer: shared.audio_mixer.clone(),
            app_tx: shared.app_tx.clone(),
            swarm_control: inner_behavior.clone(),
        },
        media_opener,
        audio_lifecycle_rx,
        video_lifecycle_rx,
    );

    spawn_swarm_loop(run_swarm_loop(swarm, shared, media_plane.clone()));
    Ok((inner_behavior, media_plane))
}

fn emit(shared: &SharedSwarmState, event: ToApp) {
    let _ = shared.app_tx.unbounded_send(event);
}

/// Strip only a trailing `/p2p/<peer_id>` component while preserving intermediate relay `/p2p/<relay>/p2p-circuit` segments.
fn strip_p2p(addr: &Multiaddr) -> Multiaddr {
    let mut out = addr.clone();
    if matches!(out.iter().last(), Some(multiaddr::Protocol::P2p(_))) {
        let _ = out.pop();
    }
    out
}

#[cfg(test)]
pub(crate) fn strip_p2p_for_test(addr: &Multiaddr) -> Multiaddr {
    strip_p2p(addr)
}

/// Extract the target `PeerId` from the trailing `/p2p/<peer_id>` component of a multiaddr, if present.
fn trailing_peer_id(addr: &Multiaddr) -> Option<PeerId> {
    match addr.iter().last() {
        Some(multiaddr::Protocol::P2p(peer_id)) => Some(peer_id),
        _ => None,
    }
}

/// Dial `peer_id` (optionally seeding `addrs`) only if we are neither connected to nor already
/// dialing `peer_id`. Benign `DialError::DialPeerConditionFalse` results are treated as `Ok(())`.
fn dial_peer_dedup(
    swarm: &mut Swarm<behaviour::ChatBehaviour>,
    peer_id: PeerId,
    addrs: Vec<Multiaddr>,
) -> Result<(), DialError> {
    let mut clean_addrs = Vec::with_capacity(addrs.len());
    for addr in addrs {
        let clean = strip_p2p(&addr);
        if clean.is_empty() {
            continue;
        }
        swarm.add_peer_address(peer_id, clean.clone());
        if let Some(k) = swarm.behaviour_mut().kad.as_mut() {
            k.add_address(&peer_id, clean.clone());
        }
        if !clean_addrs.contains(&clean) {
            clean_addrs.push(clean);
        }
    }

    let opts = if clean_addrs.is_empty() {
        DialOpts::peer_id(peer_id)
            .condition(PeerCondition::DisconnectedAndNotDialing)
            .build()
    } else {
        DialOpts::peer_id(peer_id)
            .addresses(clean_addrs)
            .condition(PeerCondition::DisconnectedAndNotDialing)
            .build()
    };

    match swarm.dial(opts) {
        Ok(()) => Ok(()),
        Err(DialError::DialPeerConditionFalse(_)) => Ok(()),
        Err(err) => Err(err),
    }
}

fn lookup_peer_kem(
    store: &LocalStore,
    peer_kem_cache: &HashMap<PeerId, HybridKemPublicKey>,
    peer_id: &PeerId,
) -> Option<HybridKemPublicKey> {
    store
        .device_kem_public_key(peer_id)
        .or_else(|| peer_kem_cache.get(peer_id).cloned())
}

fn push_account_state_to_siblings(
    swarm: &mut Swarm<behaviour::ChatBehaviour>,
    shared: &SharedSwarmState,
    connected_peers: &HashSet<PeerId>,
) {
    let (siblings, entries) = {
        let store = shared.store.lock().unwrap();
        let siblings: Vec<PeerId> = store
            .sibling_device_peer_ids()
            .into_iter()
            .filter(|p| connected_peers.contains(p))
            .collect();
        let entries: Vec<_> = store.account_state().entries.values().cloned().collect();
        (siblings, entries)
    };
    for sibling in siblings {
        swarm.behaviour_mut().request_response.send_request(
            &sibling,
            SyncRequest::PushAccountEntries {
                entries: entries.clone(),
            },
        );
    }
}

fn request_missing_keys_for_conv(
    swarm: &mut Swarm<behaviour::ChatBehaviour>,
    shared: &SharedSwarmState,
    connected_peers: &HashSet<PeerId>,
    conversation_id: &ConversationId,
    preferred_peer: Option<PeerId>,
) {
    let (missing_ids, my_kem, sibling_peers) = {
        let store = shared.store.lock().unwrap();
        let missing = store.missing_key_ids(conversation_id);
        if missing.is_empty() {
            return;
        }
        let my_kem = store.device_hybrid_kem_public_key().clone();
        let siblings: Vec<PeerId> = store
            .sibling_device_peer_ids()
            .into_iter()
            .filter(|p| connected_peers.contains(p))
            .collect();
        (missing, my_kem, siblings)
    };

    let mut targets = HashSet::new();
    if let Some(p) = preferred_peer {
        if connected_peers.contains(&p) {
            targets.insert(p);
        }
    }
    for s in sibling_peers {
        targets.insert(s);
    }

    for peer in targets {
        for key_id in &missing_ids {
            swarm.behaviour_mut().request_response.send_request(
                &peer,
                SyncRequest::RequestConversationKey {
                    conversation_id: conversation_id.clone(),
                    key_id: *key_id,
                    requester_kem_public: Some(my_kem.clone()),
                },
            );
        }
    }
}

fn trigger_sync_with_peer(
    swarm: &mut Swarm<behaviour::ChatBehaviour>,
    shared: &SharedSwarmState,
    peer_kem_cache: &HashMap<PeerId, HybridKemPublicKey>,
    peer_id: PeerId,
) {
    let (
        local_uid,
        peer_uid,
        conv_heads,
        account_heads,
        sibling_wrapped_keys,
        missing_keys,
        my_kem,
    ) = {
        let store = shared.store.lock().unwrap();
        let local_uid = store.user_id().clone();
        let peer_uid = store.user_id_for_device(&peer_id);
        let is_sibling = peer_uid.as_ref() == Some(&local_uid);
        let conv_heads: Vec<(ConversationId, Vec<_>)> = match &peer_uid {
            Some(uid) if uid == &local_uid => store
                .all_conversations()
                .into_iter()
                .map(|c| {
                    let heads = c.heads();
                    (c.conversation_id, heads)
                })
                .collect(),
            Some(uid) => {
                let dm_id = ConversationId::direct(&local_uid, uid);
                let dm_heads = store
                    .conversation(&dm_id)
                    .map(|c| c.heads())
                    .unwrap_or_default();
                let mut list = vec![(dm_id, dm_heads)];
                for conv in store.all_conversations() {
                    if conv.conversation_id.is_channel() && conv.participants().contains(uid) {
                        let heads = conv.heads();
                        list.push((conv.conversation_id, heads));
                    }
                }
                list
            }
            None => Vec::new(),
        };
        let account_heads = if is_sibling {
            Some(store.account_state().heads())
        } else {
            None
        };
        // Proactively wrap and deliver ALL conversation keys to authorized sibling devices
        // (and all shared-conversation keys to contacts) so no device is ever stuck awaiting a PQ key!
        let wrapped_keys = if let Some(kem_pub) = lookup_peer_kem(&store, peer_kem_cache, &peer_id)
        {
            if is_sibling {
                store
                    .export_wrapped_keys_for_device(&kem_pub)
                    .unwrap_or_default()
            } else {
                let mut wk = Vec::new();
                for (cid, _) in &conv_heads {
                    if let Ok(mut keys) = store.wrap_conversation_keys_for_kem(cid, None, &kem_pub)
                    {
                        wk.append(&mut keys);
                    }
                }
                wk
            }
        } else {
            Vec::new()
        };
        let missing_keys: Vec<(ConversationId, ContentHash)> = if is_sibling {
            store.all_missing_keys()
        } else {
            conv_heads
                .iter()
                .flat_map(|(cid, _)| {
                    store
                        .missing_key_ids(cid)
                        .into_iter()
                        .map(|kid| (cid.clone(), kid))
                })
                .collect()
        };
        let my_kem = store.device_hybrid_kem_public_key().clone();
        (
            local_uid,
            peer_uid,
            conv_heads,
            account_heads,
            wrapped_keys,
            missing_keys,
            my_kem,
        )
    };

    if !sibling_wrapped_keys.is_empty() {
        swarm.behaviour_mut().request_response.send_request(
            &peer_id,
            SyncRequest::DeliverConversationKeys {
                wrapped_keys: sibling_wrapped_keys,
            },
        );
    }

    for (conversation_id, key_id) in missing_keys {
        swarm.behaviour_mut().request_response.send_request(
            &peer_id,
            SyncRequest::RequestConversationKey {
                conversation_id,
                key_id,
                requester_kem_public: Some(my_kem.clone()),
            },
        );
    }

    if let Some(heads) = account_heads {
        swarm
            .behaviour_mut()
            .request_response
            .send_request(&peer_id, SyncRequest::SyncAccountHeads { heads });
    }

    let active_call_info = {
        let calls = shared.calls.lock().unwrap();
        calls.active_session.as_ref().map(|s| {
            (
                s.conversation_id.clone(),
                s.muted,
                s.deafened,
                s.video_enabled,
            )
        })
    };

    for (conversation_id, heads) in conv_heads {
        let is_call_chan = conversation_id
            .channel_kind()
            .map(|k| k.is_call_channel())
            .unwrap_or(false);
        swarm.behaviour_mut().request_response.send_request(
            &peer_id,
            SyncRequest::SyncHeads {
                conversation_id: conversation_id.clone(),
                heads,
            },
        );
        if is_call_chan {
            let direct_peers: Vec<PeerId> = shared
                .connected_peers
                .lock()
                .unwrap()
                .iter()
                .copied()
                .collect();
            let action = match &active_call_info {
                Some((active_cid, muted, deafened, video_enabled))
                    if active_cid == &conversation_id =>
                {
                    CallSignalAction::Join {
                        muted: *muted,
                        deafened: *deafened,
                        video_enabled: *video_enabled,
                        direct_peers,
                    }
                }
                _ => CallSignalAction::QueryState,
            };
            swarm.behaviour_mut().request_response.send_request(
                &peer_id,
                SyncRequest::CallSignal {
                    conversation_id,
                    action,
                },
            );
        }
    }

    tracing::debug!(
        "Triggered sync with peer {peer_id} (local_uid={}, peer_uid={:?})",
        local_uid.short(),
        peer_uid.as_ref().map(|u| u.short())
    );
}

fn chains_for_blocks(
    store: &LocalStore,
    blocks: &[MessageBlock],
) -> Vec<streuen_storage::IdentityChain> {
    let mut seen = HashSet::new();
    let mut chains = Vec::new();
    for b in blocks {
        if seen.insert(b.author_user_id.clone()) {
            if let Some(chain) = store.known_identity(&b.author_user_id) {
                chains.push(chain.clone());
            }
        }
    }
    chains
}

/// Wrap all retained epoch keys for `conversation_id` to `peer_id`'s Hybrid X25519 + ML-KEM-1024 key.
fn wrap_conv_keys_for_peer(
    store: &LocalStore,
    peer_kem_cache: &HashMap<PeerId, HybridKemPublicKey>,
    conversation_id: &ConversationId,
    peer_id: &PeerId,
) -> Vec<WrappedConversationKey> {
    let Some(kem_pub) = lookup_peer_kem(store, peer_kem_cache, peer_id) else {
        return Vec::new();
    };
    store
        .wrap_conversation_keys_for_kem(conversation_id, None, &kem_pub)
        .unwrap_or_default()
}

fn fan_out_block(
    swarm: &mut Swarm<behaviour::ChatBehaviour>,
    shared: &SharedSwarmState,
    connected_peers: &HashSet<PeerId>,
    peer_kem_cache: &HashMap<PeerId, HybridKemPublicKey>,
    conversation_id: &ConversationId,
    block: &MessageBlock,
    recipient_user: Option<&streuen_storage::UserId>,
    exclude_peer: Option<PeerId>,
) {
    let deliveries: Vec<(
        PeerId,
        Vec<streuen_storage::IdentityChain>,
        Vec<WrappedConversationKey>,
    )> = {
        let store = shared.store.lock().unwrap();
        let mut targets = HashSet::new();

        // Always sync to our own connected sibling devices (self-sync swarm).
        for sibling in store.sibling_device_peer_ids() {
            if connected_peers.contains(&sibling) {
                targets.insert(sibling);
            }
        }

        // Deliver to all connected devices of the target recipient user,
        // or to all participants of a channel.
        if let Some(uid) = recipient_user {
            for dev in store.device_peer_ids_for_user(uid) {
                if connected_peers.contains(&dev) {
                    targets.insert(dev);
                }
            }
        } else {
            let participants = store.channel_participants(conversation_id);
            if participants.is_empty() {
                for &peer in connected_peers {
                    if store.user_id_for_device(&peer).is_some() {
                        targets.insert(peer);
                    }
                }
            } else {
                for uid in &participants {
                    for dev in store.device_peer_ids_for_user(uid) {
                        if connected_peers.contains(&dev) {
                            targets.insert(dev);
                        }
                    }
                }
            }
        }

        if let Some(ex) = exclude_peer {
            targets.remove(&ex);
        }
        let chains = chains_for_blocks(&store, std::slice::from_ref(block));
        targets
            .into_iter()
            .map(|peer| {
                let wrapped =
                    wrap_conv_keys_for_peer(&store, peer_kem_cache, conversation_id, &peer);
                (peer, chains.clone(), wrapped)
            })
            .collect()
    };

    for (peer, author_chains, wrapped_keys) in deliveries {
        swarm.behaviour_mut().request_response.send_request(
            &peer,
            SyncRequest::PushBlocks {
                conversation_id: conversation_id.clone(),
                blocks: vec![block.clone()],
                author_chains,
                wrapped_keys,
            },
        );
    }
}

async fn run_swarm_loop(
    mut swarm: Swarm<behaviour::ChatBehaviour>,
    shared: SharedSwarmState,
    media_plane: MediaPlaneHandle,
) {
    use libp2p::futures::StreamExt;

    let mut connected_peers: HashSet<PeerId> = HashSet::new();
    let mut pending_pairings: HashMap<PeerId, PairingTicket> = HashMap::new();
    let mut peer_kem_cache: HashMap<PeerId, HybridKemPublicKey> = HashMap::new();
    let mut kad_bootstrapped = false;

    loop {
        if let Some(event) = swarm.next().await {
            match event {
                SwarmEvent::NewListenAddr { address, .. } => {
                    tracing::info!("Listening on {address}");
                    {
                        let mut addrs = shared.listen_addrs.lock().unwrap();
                        if !addrs.contains(&address) {
                            addrs.push(address.clone());
                        }
                    }
                    emit(&shared, ToApp::ListeningOn(address));
                }
                SwarmEvent::ConnectionEstablished {
                    peer_id,
                    num_established,
                    ..
                } => {
                    tracing::debug!(
                        "Connected to peer: {peer_id} (established connections: {num_established})"
                    );
                    if num_established.get() > 1 {
                        // Additional concurrent connection to an already-connected peer (e.g. DCUtR
                        // upgrade overlap): skip duplicate PeerConnected events & identity handshakes.
                        continue;
                    }
                    connected_peers.insert(peer_id);
                    shared.connected_peers.lock().unwrap().insert(peer_id);
                    emit(&shared, ToApp::PeerConnected(peer_id));

                    // If we dialed this peer to redeem a device pairing ticket, initiate PairDevice immediately.
                    if let Some(ticket) = pending_pairings.remove(&peer_id) {
                        let (dev_peer_id, dev_pub, dev_pq_pub, dev_kem_pub, dev_name) = {
                            let store = shared.store.lock().unwrap();
                            (
                                store.device_peer_id(),
                                store.device_keypair().public().encode_protobuf(),
                                store.device_pq_signing_public_key().clone(),
                                store.device_hybrid_kem_public_key().clone(),
                                store.device_name().to_string(),
                            )
                        };
                        swarm.behaviour_mut().request_response.send_request(
                            &peer_id,
                            SyncRequest::PairDevice {
                                pairing_secret: ticket.pairing_secret,
                                new_device_peer_id: dev_peer_id,
                                new_device_public_key: dev_pub,
                                new_device_pq_signing_key: Some(dev_pq_pub),
                                new_device_kem_key: Some(dev_kem_pub),
                                device_name: dev_name,
                            },
                        );
                    } else {
                        // Exchange signed IdentityChains, display name, and KEM key immediately on connect.
                        let (local_chain, display_name, kem_pub) = {
                            let store = shared.store.lock().unwrap();
                            (
                                store.identity_chain().clone(),
                                store.display_name(),
                                store.device_hybrid_kem_public_key().clone(),
                            )
                        };
                        swarm.behaviour_mut().request_response.send_request(
                            &peer_id,
                            SyncRequest::ExchangeIdentity {
                                chain: local_chain,
                                display_name: Some(display_name),
                                sender_kem_public: Some(kem_pub),
                            },
                        );
                    }
                }
                SwarmEvent::ConnectionClosed {
                    peer_id,
                    num_established,
                    ..
                } => {
                    if num_established == 0 {
                        connected_peers.remove(&peer_id);
                        shared.connected_peers.lock().unwrap().remove(&peer_id);
                        shared.audio_mixer.lock().unwrap().remove_peer(&peer_id);
                        media_plane.peer_disconnected(peer_id);
                        let affected_calls = shared
                            .calls
                            .lock()
                            .unwrap()
                            .remove_peer_everywhere(&peer_id);
                        for cid in affected_calls {
                            emit(
                                &shared,
                                ToApp::CallParticipantsUpdated {
                                    conversation_id: cid,
                                },
                            );
                        }
                        emit(&shared, ToApp::PeerDisconnected(peer_id));
                    }
                }
                SwarmEvent::Behaviour(behavior_event) => match behavior_event {
                    ChatBehaviourEvent::Inner(cmd) => match cmd {
                        ChatToSwarm::ListenOn(addr) => {
                            if let Err(err) = swarm.listen_on(addr.clone()) {
                                tracing::error!("Error listening to address [{addr}]: {err:?}");
                                emit(
                                    &shared,
                                    ToApp::Error(format!("Failed to listen on {addr}: {err}")),
                                );
                            }
                        }
                        ChatToSwarm::AddBoostrapPeer(addr) => {
                            if let Some(peer_id) = trailing_peer_id(&addr) {
                                let dial_addr = strip_p2p(&addr);
                                if let Some(k) = swarm.behaviour_mut().kad.as_mut() {
                                    let _ = k.add_address(&peer_id, dial_addr);
                                    if !kad_bootstrapped && k.bootstrap().is_ok() {
                                        kad_bootstrapped = true;
                                    }
                                }
                            } else {
                                tracing::error!("Invalid bootstrap address: {addr}");
                            }
                        }
                        ChatToSwarm::AddBootstrapPeers(addrs) => {
                            let mut added_any = false;
                            for addr in addrs {
                                if let Some(peer_id) = trailing_peer_id(&addr) {
                                    let dial_addr = strip_p2p(&addr);
                                    if let Some(k) = swarm.behaviour_mut().kad.as_mut() {
                                        let _ = k.add_address(&peer_id, dial_addr);
                                        added_any = true;
                                    }
                                } else {
                                    tracing::error!("Invalid bootstrap address: {addr}");
                                }
                            }
                            if added_any
                                && !kad_bootstrapped
                                && let Some(k) = swarm.behaviour_mut().kad.as_mut()
                                && k.bootstrap().is_ok()
                            {
                                kad_bootstrapped = true;
                            }
                        }
                        ChatToSwarm::DialAddr(addr) => {
                            let dial_res = if let Some(peer_id) = trailing_peer_id(&addr) {
                                dial_peer_dedup(&mut swarm, peer_id, vec![addr.clone()])
                            } else {
                                swarm.dial(addr.clone())
                            };
                            if let Err(err) = dial_res {
                                tracing::error!("Error dialing [{addr}]: {err:?}");
                                emit(
                                    &shared,
                                    ToApp::Error(format!("Dial failed ({addr}): {err}")),
                                );
                            }
                        }
                        ChatToSwarm::DialPeerAddrs { peer_id, addrs } => {
                            if let Err(err) = dial_peer_dedup(&mut swarm, peer_id, addrs) {
                                tracing::error!("Error dialing peer {peer_id}: {err:?}");
                                emit(
                                    &shared,
                                    ToApp::Error(format!("Failed to dial peer {peer_id}: {err}")),
                                );
                            }
                        }
                        ChatToSwarm::ConnectContactTicket(ticket) => {
                            let peer_id = ticket.device_peer_id;
                            if let Err(err) =
                                dial_peer_dedup(&mut swarm, peer_id, ticket.addrs.clone())
                            {
                                tracing::error!("Error dialing contact peer {peer_id}: {err:?}");
                                emit(
                                    &shared,
                                    ToApp::Error(format!(
                                        "Failed to dial contact {peer_id}: {err}"
                                    )),
                                );
                            }
                        }
                        ChatToSwarm::RedeemPairingTicket(ticket) => {
                            let host_peer_id = ticket.host_peer_id;
                            if connected_peers.contains(&host_peer_id) {
                                let (dev_peer_id, dev_pub, dev_pq_pub, dev_kem_pub, dev_name) = {
                                    let store = shared.store.lock().unwrap();
                                    (
                                        store.device_peer_id(),
                                        store.device_keypair().public().encode_protobuf(),
                                        store.device_pq_signing_public_key().clone(),
                                        store.device_hybrid_kem_public_key().clone(),
                                        store.device_name().to_string(),
                                    )
                                };
                                swarm.behaviour_mut().request_response.send_request(
                                    &host_peer_id,
                                    SyncRequest::PairDevice {
                                        pairing_secret: ticket.pairing_secret,
                                        new_device_peer_id: dev_peer_id,
                                        new_device_public_key: dev_pub,
                                        new_device_pq_signing_key: Some(dev_pq_pub),
                                        new_device_kem_key: Some(dev_kem_pub),
                                        device_name: dev_name,
                                    },
                                );
                            } else {
                                let addrs = ticket.addrs.clone();
                                pending_pairings.insert(host_peer_id, ticket);
                                if let Err(err) = dial_peer_dedup(&mut swarm, host_peer_id, addrs) {
                                    tracing::error!(
                                        "Error dialing pairing host {host_peer_id}: {err:?}"
                                    );
                                    pending_pairings.remove(&host_peer_id);
                                    emit(
                                        &shared,
                                        ToApp::Error(format!(
                                            "Failed to dial pairing host {host_peer_id}: {err}"
                                        )),
                                    );
                                }
                            }
                        }
                        ChatToSwarm::BroadcastBlock {
                            conversation_id,
                            block,
                            recipient_user,
                        } => {
                            fan_out_block(
                                &mut swarm,
                                &shared,
                                &connected_peers,
                                &peer_kem_cache,
                                &conversation_id,
                                &block,
                                recipient_user.as_ref(),
                                None,
                            );
                        }
                        ChatToSwarm::BroadcastAccountState => {
                            push_account_state_to_siblings(&mut swarm, &shared, &connected_peers);
                        }
                        ChatToSwarm::BroadcastProfile { display_name } => {
                            let ts = now_ms();
                            let peers: Vec<PeerId> = connected_peers.iter().copied().collect();
                            for peer in peers {
                                swarm.behaviour_mut().request_response.send_request(
                                    &peer,
                                    SyncRequest::AnnounceProfile {
                                        display_name: display_name.clone(),
                                        updated_at_ms: ts,
                                    },
                                );
                            }
                        }
                        ChatToSwarm::SendChannelInvite {
                            conversation_id,
                            channel_name,
                            channel_kind,
                            invitee_user_id,
                        } => {
                            let (
                                invitee_deliveries,
                                inviter_chain,
                                blocks,
                                author_chains,
                                other_deliveries,
                            ) = {
                                let store = shared.store.lock().unwrap();
                                let invitee_peers: Vec<(PeerId, Vec<WrappedConversationKey>)> =
                                    store
                                        .device_peer_ids_for_user(&invitee_user_id)
                                        .into_iter()
                                        .filter(|p| connected_peers.contains(p))
                                        .map(|p| {
                                            let wk = wrap_conv_keys_for_peer(
                                                &store,
                                                &peer_kem_cache,
                                                &conversation_id,
                                                &p,
                                            );
                                            (p, wk)
                                        })
                                        .collect();
                                let inviter_chain = store.identity_chain().clone();
                                let blocks: Vec<MessageBlock> = store
                                    .conversation(&conversation_id)
                                    .map(|c| c.ordered_blocks().into_iter().cloned().collect())
                                    .unwrap_or_default();
                                let author_chains = chains_for_blocks(&store, &blocks);

                                let mut others = HashSet::new();
                                for s in store.sibling_device_peer_ids() {
                                    if connected_peers.contains(&s) {
                                        others.insert(s);
                                    }
                                }
                                for uid in store.channel_participants(&conversation_id) {
                                    if uid != invitee_user_id {
                                        for d in store.device_peer_ids_for_user(&uid) {
                                            if connected_peers.contains(&d) {
                                                others.insert(d);
                                            }
                                        }
                                    }
                                }
                                let other_deliveries: Vec<(PeerId, Vec<WrappedConversationKey>)> =
                                    others
                                        .into_iter()
                                        .map(|p| {
                                            let wk = wrap_conv_keys_for_peer(
                                                &store,
                                                &peer_kem_cache,
                                                &conversation_id,
                                                &p,
                                            );
                                            (p, wk)
                                        })
                                        .collect();
                                (
                                    invitee_peers,
                                    inviter_chain,
                                    blocks,
                                    author_chains,
                                    other_deliveries,
                                )
                            };

                            for (peer, wrapped_keys) in invitee_deliveries {
                                swarm.behaviour_mut().request_response.send_request(
                                    &peer,
                                    SyncRequest::ChannelInvite {
                                        conversation_id: conversation_id.clone(),
                                        channel_name: channel_name.clone(),
                                        channel_kind: Some(channel_kind),
                                        inviter_chain: inviter_chain.clone(),
                                        wrapped_keys,
                                        blocks: blocks.clone(),
                                        author_chains: author_chains.clone(),
                                    },
                                );
                            }
                            if !blocks.is_empty() {
                                for (peer, wrapped_keys) in other_deliveries {
                                    swarm.behaviour_mut().request_response.send_request(
                                        &peer,
                                        SyncRequest::PushBlocks {
                                            conversation_id: conversation_id.clone(),
                                            blocks: blocks.clone(),
                                            author_chains: author_chains.clone(),
                                            wrapped_keys,
                                        },
                                    );
                                }
                            }
                        }
                        ChatToSwarm::SendCallSignal {
                            conversation_id,
                            action,
                        } => {
                            let targets: Vec<PeerId> = {
                                let store = shared.store.lock().unwrap();
                                let local_peer = store.device_peer_id();
                                let mut set = HashSet::new();
                                for s in store.sibling_device_peer_ids() {
                                    if connected_peers.contains(&s) {
                                        set.insert(s);
                                    }
                                }
                                let participants = store.channel_participants(&conversation_id);
                                if participants.is_empty() {
                                    for &p in &connected_peers {
                                        if store.user_id_for_device(&p).is_some() {
                                            set.insert(p);
                                        }
                                    }
                                } else {
                                    for uid in &participants {
                                        for d in store.device_peer_ids_for_user(uid) {
                                            if connected_peers.contains(&d) {
                                                set.insert(d);
                                            }
                                        }
                                    }
                                }
                                for p in
                                    shared.calls.lock().unwrap().participants_for(&conversation_id)
                                {
                                    if p.device_peer_id != local_peer
                                        && connected_peers.contains(&p.device_peer_id)
                                    {
                                        set.insert(p.device_peer_id);
                                    }
                                }
                                set.remove(&local_peer);
                                set.into_iter().collect()
                            };
                            // Advertise our directly connected peers so call members can make
                            // topology-aware relay decisions (avoiding redundant forwarding).
                            let local_peer = shared.store.lock().unwrap().device_peer_id();
                            let mut action_with_peers = action;
                            let local_direct: Vec<PeerId> =
                                connected_peers.iter().copied().collect();
                            match &mut action_with_peers {
                                CallSignalAction::Join { direct_peers, .. }
                                | CallSignalAction::StateUpdate { direct_peers, .. } => {
                                    *direct_peers = local_direct.clone();
                                    let mut calls = shared.calls.lock().unwrap();
                                    if let Some(p) = calls
                                        .rosters
                                        .get_mut(&conversation_id)
                                        .and_then(|m| m.get_mut(&local_peer))
                                    {
                                        p.direct_peers = local_direct;
                                    }
                                }
                                CallSignalAction::Leave => {
                                    media_plane.clear_conversation(&conversation_id);
                                }
                                _ => {}
                            }
                            for peer in targets {
                                swarm.behaviour_mut().request_response.send_request(
                                    &peer,
                                    SyncRequest::CallSignal {
                                        conversation_id: conversation_id.clone(),
                                        action: action_with_peers.clone(),
                                    },
                                );
                            }
                        }
                        ChatToSwarm::SendMediaPacket {
                            conversation_id,
                            media_kind,
                            payload,
                        } => {
                            // Forward manual `ToChat::SendMediaPacket` calls straight into the
                            // independent Audio or Video media loop.
                            media_plane.send_packet(conversation_id, media_kind, payload);
                        }
                        ChatToSwarm::RequestMissingMediaKey {
                            peer,
                            conversation_id,
                            key_id,
                        } => {
                            let my_kem = shared
                                .store
                                .lock()
                                .unwrap()
                                .device_hybrid_kem_public_key()
                                .clone();
                            swarm.behaviour_mut().request_response.send_request(
                                &peer,
                                SyncRequest::RequestConversationKey {
                                    conversation_id,
                                    key_id,
                                    requester_kem_public: Some(my_kem),
                                },
                            );
                        }
                        ChatToSwarm::SyncAllPeers => {
                            let peers: Vec<PeerId> = connected_peers.iter().copied().collect();
                            for peer in peers {
                                trigger_sync_with_peer(&mut swarm, &shared, &peer_kem_cache, peer);
                            }
                        }
                        ChatToSwarm::PublishPrivateDiscovery {
                            rendezvous_peer,
                            shared_secret,
                        } => {
                            let day = epoch_day(now_ms());
                            let ns_str = derive_rendezvous_namespace(&shared_secret, day);
                            let kad_key =
                                kad::RecordKey::new(&derive_kad_provider_key(&shared_secret, day));
                            if let Some(k) = swarm.behaviour_mut().kad.as_mut() {
                                let _ = k.start_providing(kad_key.clone());
                                let _ = k.get_providers(kad_key);
                            }
                            if let Some(rdv_peer) = rendezvous_peer {
                                if let Ok(ns) = rendezvous::Namespace::new(ns_str) {
                                    let _ = swarm.behaviour_mut().rendezvous.register(
                                        ns.clone(),
                                        rdv_peer,
                                        None,
                                    );
                                    swarm.behaviour_mut().rendezvous.discover(
                                        Some(ns),
                                        None,
                                        None,
                                        rdv_peer,
                                    );
                                }
                            }
                        }
                        ChatToSwarm::StoreMailboxEnvelope {
                            mailbox_peer,
                            envelope,
                        } => {
                            swarm.behaviour_mut().request_response.send_request(
                                &mailbox_peer,
                                SyncRequest::StoreMailboxEnvelope { envelope },
                            );
                        }
                        ChatToSwarm::FetchMailboxEnvelopes { mailbox_peer } => {
                            let uid = shared.store.lock().unwrap().user_id().clone();
                            swarm.behaviour_mut().request_response.send_request(
                                &mailbox_peer,
                                SyncRequest::FetchMailboxEnvelopes {
                                    recipient_user_id: uid,
                                },
                            );
                        }
                        ChatToSwarm::Shutdown => {
                            tracing::info!("Shutting down libp2p swarm loop");
                            media_plane.shutdown();
                            break;
                        }
                        ChatToSwarm::SendMessage(peer_id, message) => {
                            let result = {
                                let mut store = shared.store.lock().unwrap();
                                let local_uid = store.user_id().clone();
                                let target_uid = store.user_id_for_device(&peer_id);
                                let conv_id = match &target_uid {
                                    Some(uid) => ConversationId::direct(&local_uid, uid),
                                    None => ConversationId::from(format!("peer:{peer_id}")),
                                };
                                store
                                    .append_encrypted_message(
                                        conv_id.clone(),
                                        MessagePayload::Text { body: message },
                                    )
                                    .map(|b| {
                                        let decrypted = store.decrypt_block(&b);
                                        (conv_id, b, decrypted, target_uid)
                                    })
                            };
                            match result {
                                Ok((conv_id, block, decrypted, target_uid)) => {
                                    emit(
                                        &shared,
                                        ToApp::MessageReceived {
                                            conversation_id: conv_id.clone(),
                                            block: decrypted,
                                        },
                                    );
                                    let (author_chains, wrapped_keys) = {
                                        let store = shared.store.lock().unwrap();
                                        (
                                            chains_for_blocks(&store, std::slice::from_ref(&block)),
                                            wrap_conv_keys_for_peer(
                                                &store,
                                                &peer_kem_cache,
                                                &conv_id,
                                                &peer_id,
                                            ),
                                        )
                                    };
                                    swarm.behaviour_mut().request_response.send_request(
                                        &peer_id,
                                        SyncRequest::PushBlocks {
                                            conversation_id: conv_id.clone(),
                                            blocks: vec![block.clone()],
                                            author_chains,
                                            wrapped_keys,
                                        },
                                    );
                                    fan_out_block(
                                        &mut swarm,
                                        &shared,
                                        &connected_peers,
                                        &peer_kem_cache,
                                        &conv_id,
                                        &block,
                                        target_uid.as_ref(),
                                        Some(peer_id),
                                    );
                                }
                                Err(err) => {
                                    emit(&shared, ToApp::Error(err.to_string()));
                                }
                            }
                        }
                    },
                    ChatBehaviourEvent::RequestResponse(request_response::Event::Message {
                        peer,
                        message,
                        ..
                    }) => match message {
                        request_response::Message::Request {
                            request, channel, ..
                        } => {
                            handle_sync_request(
                                &mut swarm,
                                &shared,
                                &connected_peers,
                                &mut peer_kem_cache,
                                &media_plane,
                                peer,
                                request,
                                channel,
                            );
                        }
                        request_response::Message::Response { response, .. } => {
                            handle_sync_response(
                                &mut swarm,
                                &shared,
                                &connected_peers,
                                &mut peer_kem_cache,
                                peer,
                                response,
                            );
                        }
                    },
                    ChatBehaviourEvent::Rendezvous(rendezvous::client::Event::Discovered {
                        registrations,
                        ..
                    }) => {
                        for reg in registrations {
                            let peer_id = reg.record.peer_id();
                            let addrs: Vec<Multiaddr> = reg.record.addresses().to_vec();
                            let _ = dial_peer_dedup(&mut swarm, peer_id, addrs);
                        }
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    ChatBehaviourEvent::Mdns(mdns::Event::Discovered(peers)) => {
                        let mut by_peer: HashMap<PeerId, Vec<Multiaddr>> = HashMap::new();
                        for (peer_id, addr) in peers {
                            by_peer.entry(peer_id).or_default().push(addr);
                        }
                        for (peer_id, addrs) in by_peer {
                            tracing::info!("Peer discovered from mDNS: {peer_id}");
                            let _ = dial_peer_dedup(&mut swarm, peer_id, addrs);
                        }
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    ChatBehaviourEvent::Mdns(mdns::Event::Expired(peers)) => {
                        for (peer_id, _addr) in peers {
                            tracing::debug!("mDNS peer expired: {peer_id}");
                        }
                    }
                    other => tracing::debug!("Behaviour event: {other:?}"),
                },
                other => tracing::debug!("Swarm Event: {other:?}"),
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_sync_request(
    swarm: &mut Swarm<behaviour::ChatBehaviour>,
    shared: &SharedSwarmState,
    connected_peers: &HashSet<PeerId>,
    peer_kem_cache: &mut HashMap<PeerId, HybridKemPublicKey>,
    media_plane: &MediaPlaneHandle,
    peer: PeerId,
    request: SyncRequest,
    channel: request_response::ResponseChannel<SyncResponse>,
) {
    let response = match request {
        SyncRequest::ExchangeIdentity {
            chain,
            display_name,
            sender_kem_public,
        } => {
            if let Some(kem) = sender_kem_public {
                peer_kem_cache.insert(peer, kem);
            }
            if let Some(kem) = chain.device_kem_public_key(&peer) {
                peer_kem_cache.insert(peer, kem);
            }
            let uid = chain.user_id.clone();
            let dev_count = chain.active_devices().len();
            let res = {
                let mut store = shared.store.lock().unwrap();
                let local_chain = store.identity_chain().clone();
                let local_name = store.display_name();
                let local_kem = store.device_hybrid_kem_public_key().clone();
                match store.upsert_identity_chain(chain) {
                    Ok(_) => {
                        shared.media_keys.sync_from_store(&store);
                        let name_updated = match display_name {
                            Some(name) => store
                                .update_peer_display_name(uid.clone(), name)
                                .unwrap_or(false),
                            None => false,
                        };
                        Ok((local_chain, local_name, local_kem, name_updated))
                    }
                    Err(e) => Err(e),
                }
            };
            match res {
                Ok((local_chain, local_name, local_kem, name_updated)) => {
                    emit(
                        shared,
                        ToApp::IdentitySynced {
                            user_id: uid,
                            device_count: dev_count,
                        },
                    );
                    if name_updated {
                        emit(shared, ToApp::AccountStateSynced);
                        push_account_state_to_siblings(swarm, shared, connected_peers);
                    }
                    trigger_sync_with_peer(swarm, shared, peer_kem_cache, peer);
                    SyncResponse::IdentityAck {
                        chain: local_chain,
                        display_name: Some(local_name),
                        sender_kem_public: Some(local_kem),
                    }
                }
                Err(err) => SyncResponse::Error {
                    message: err.to_string(),
                },
            }
        }
        SyncRequest::AnnounceProfile { display_name, .. } => {
            let updated = {
                let mut store = shared.store.lock().unwrap();
                if let Some(sender_uid) = store.user_id_for_device(&peer) {
                    store
                        .update_peer_display_name(sender_uid, display_name)
                        .unwrap_or(false)
                } else {
                    false
                }
            };
            if updated {
                emit(shared, ToApp::AccountStateSynced);
                push_account_state_to_siblings(swarm, shared, connected_peers);
            }
            SyncResponse::ProfileAck
        }
        SyncRequest::PushBlocks {
            conversation_id,
            blocks,
            author_chains,
            wrapped_keys,
        } => {
            let mut accepted_raw = Vec::new();
            let mut accepted_decrypted = Vec::new();
            let missing = {
                let mut store = shared.store.lock().unwrap();
                for chain in author_chains {
                    let _ = store.upsert_identity_chain(chain);
                }
                for wk in wrapped_keys {
                    let _ = store.unwrap_and_store_conversation_key(&wk);
                }
                shared.media_keys.sync_from_store(&store);
                for block in blocks {
                    match store.insert_remote_block(block.clone()) {
                        Ok(true) => {
                            let dec = store.decrypt_block(&block);
                            accepted_raw.push(block);
                            accepted_decrypted.push(dec);
                        }
                        Ok(false) => {}
                        Err(err) => {
                            tracing::warn!("Rejected block from {peer}: {err}");
                        }
                    }
                }
                store
                    .conversation(&conversation_id)
                    .map(|c| c.missing_hashes(&[]))
                    .unwrap_or_default()
            };

            for (raw_block, dec_block) in accepted_raw.iter().zip(accepted_decrypted.iter()) {
                emit(
                    shared,
                    ToApp::MessageReceived {
                        conversation_id: conversation_id.clone(),
                        block: dec_block.clone(),
                    },
                );
                // Relay newly received encrypted blocks to our own connected sibling devices!
                fan_out_block(
                    swarm,
                    shared,
                    connected_peers,
                    peer_kem_cache,
                    &conversation_id,
                    raw_block,
                    None,
                    Some(peer),
                );
            }

            // If any encrypted block still lacks its PQ key locally, immediately request it!
            request_missing_keys_for_conv(
                swarm,
                shared,
                connected_peers,
                &conversation_id,
                Some(peer),
            );

            if !missing.is_empty() {
                swarm.behaviour_mut().request_response.send_request(
                    &peer,
                    SyncRequest::RequestBlocks {
                        conversation_id: conversation_id.clone(),
                        hashes: missing.clone(),
                    },
                );
            }

            SyncResponse::BlocksAck {
                conversation_id,
                accepted: accepted_raw.len(),
                missing,
            }
        }
        SyncRequest::SyncHeads {
            conversation_id,
            heads,
        } => {
            let (local_heads, missing_from_local) = {
                let store = shared.store.lock().unwrap();
                match store.conversation(&conversation_id) {
                    Some(log) => (log.heads(), log.missing_hashes(&heads)),
                    None => (Vec::new(), heads),
                }
            };
            if !missing_from_local.is_empty() {
                swarm.behaviour_mut().request_response.send_request(
                    &peer,
                    SyncRequest::RequestBlocks {
                        conversation_id: conversation_id.clone(),
                        hashes: missing_from_local.clone(),
                    },
                );
            }
            SyncResponse::HeadsDiff {
                conversation_id,
                local_heads,
                missing_from_local,
            }
        }
        SyncRequest::RequestBlocks {
            conversation_id,
            hashes,
        } => {
            let (blocks, author_chains, wrapped_keys) = {
                let store = shared.store.lock().unwrap();
                let blocks = store
                    .conversation(&conversation_id)
                    .map(|c| c.blocks_for_hashes(&hashes))
                    .unwrap_or_default();
                let chains = chains_for_blocks(&store, &blocks);
                let wrapped =
                    wrap_conv_keys_for_peer(&store, peer_kem_cache, &conversation_id, &peer);
                (blocks, chains, wrapped)
            };
            SyncResponse::Blocks {
                conversation_id,
                blocks,
                author_chains,
                wrapped_keys,
            }
        }
        SyncRequest::DeliverConversationKeys { wrapped_keys } => {
            let mut touched_convs = HashSet::new();
            let mut accepted = 0usize;
            {
                let mut store = shared.store.lock().unwrap();
                for wk in wrapped_keys {
                    let cid = wk.conversation_id.clone();
                    if store.unwrap_and_store_conversation_key(&wk).is_ok() {
                        accepted += 1;
                        touched_convs.insert(cid);
                    }
                }
                if accepted > 0 {
                    shared.media_keys.sync_from_store(&store);
                }
            }
            for cid in touched_convs {
                emit(
                    shared,
                    ToApp::HistorySynced {
                        conversation_id: cid,
                        added_blocks: 0,
                    },
                );
            }
            SyncResponse::KeysAck { accepted }
        }
        SyncRequest::RequestConversationKey {
            conversation_id,
            key_id,
            requester_kem_public,
        } => {
            if let Some(ref kem) = requester_kem_public {
                peer_kem_cache.insert(peer, kem.clone());
            }
            let wrapped_keys = {
                let store = shared.store.lock().unwrap();
                let local_uid = store.user_id().clone();
                let peer_uid = store.user_id_for_device(&peer);
                let authorized = match &peer_uid {
                    Some(uid) if uid == &local_uid => true,
                    Some(uid) => {
                        ConversationId::direct(&local_uid, uid) == conversation_id
                            || store.channel_participants(&conversation_id).contains(uid)
                    }
                    None => false,
                };
                if authorized {
                    let kem_opt =
                        lookup_peer_kem(&store, peer_kem_cache, &peer).or(requester_kem_public);
                    match kem_opt {
                        Some(kem_pub) => {
                            let specific = store
                                .wrap_conversation_keys_for_kem(
                                    &conversation_id,
                                    Some(&key_id),
                                    &kem_pub,
                                )
                                .unwrap_or_default();
                            if specific.is_empty() {
                                store
                                    .wrap_conversation_keys_for_kem(
                                        &conversation_id,
                                        None,
                                        &kem_pub,
                                    )
                                    .unwrap_or_default()
                            } else {
                                specific
                            }
                        }
                        None => Vec::new(),
                    }
                } else {
                    Vec::new()
                }
            };
            SyncResponse::ConversationKeys {
                conversation_id,
                wrapped_keys,
            }
        }
        SyncRequest::SyncAccountHeads { heads } => {
            let is_sibling = {
                let store = shared.store.lock().unwrap();
                store.identity_chain().is_device_authorized(&peer)
            };
            if !is_sibling {
                SyncResponse::Error {
                    message: "account state sync is restricted to authorized sibling devices"
                        .into(),
                }
            } else {
                let (local_heads, missing_from_local) = {
                    let store = shared.store.lock().unwrap();
                    let log = store.account_state();
                    (log.heads(), log.missing_hashes(&heads))
                };
                if !missing_from_local.is_empty() {
                    swarm.behaviour_mut().request_response.send_request(
                        &peer,
                        SyncRequest::RequestAccountEntries {
                            hashes: missing_from_local.clone(),
                        },
                    );
                }
                SyncResponse::AccountHeadsDiff {
                    local_heads,
                    missing_from_local,
                }
            }
        }
        SyncRequest::RequestAccountEntries { hashes } => {
            let is_sibling = {
                let store = shared.store.lock().unwrap();
                store.identity_chain().is_device_authorized(&peer)
            };
            if !is_sibling {
                SyncResponse::Error {
                    message: "unauthorized device".into(),
                }
            } else {
                let entries = shared
                    .store
                    .lock()
                    .unwrap()
                    .account_state()
                    .entries_for_hashes(&hashes);
                SyncResponse::AccountEntries { entries }
            }
        }
        SyncRequest::PushAccountEntries { entries } => {
            let mut accepted = 0usize;
            {
                let mut store = shared.store.lock().unwrap();
                if store.identity_chain().is_device_authorized(&peer) {
                    for entry in entries {
                        if let Ok(true) = store.insert_remote_account_entry(entry) {
                            accepted += 1;
                        }
                    }
                }
            }
            if accepted > 0 {
                emit(shared, ToApp::AccountStateSynced);
            }
            SyncResponse::AccountAck { accepted }
        }
        SyncRequest::PairDevice {
            pairing_secret,
            new_device_peer_id,
            new_device_public_key,
            new_device_pq_signing_key,
            new_device_kem_key,
            device_name,
        } => {
            let valid = {
                let mut active = shared.active_pairing.lock().unwrap();
                match active.as_ref() {
                    Some(p) if p.secret == pairing_secret && now_ms() <= p.expires_at_ms => {
                        *active = None;
                        true
                    }
                    _ => false,
                }
            };

            if !valid {
                SyncResponse::PairRejected {
                    reason: "invalid or expired pairing secret".into(),
                }
            } else {
                let result = {
                    let mut store = shared.store.lock().unwrap();
                    let kem_for_wrap = new_device_kem_key.clone();
                    store
                        .authorize_new_device(
                            &new_device_public_key,
                            new_device_pq_signing_key,
                            new_device_kem_key,
                            device_name,
                        )
                        .and_then(|chain| {
                            shared.media_keys.sync_from_store(&store);
                            let wrapped_keys = match kem_for_wrap {
                                Some(ref kem_pk) => store.export_wrapped_keys_for_device(kem_pk)?,
                                None => Vec::new(),
                            };
                            Ok((
                                chain,
                                store.all_known_identities(),
                                wrapped_keys,
                                store.all_conversations(),
                                store.account_state().clone(),
                            ))
                        })
                };
                match result {
                    Ok((
                        identity_chain,
                        known_identities,
                        wrapped_keys,
                        conversations,
                        account_state,
                    )) => {
                        if let Some(kem) = identity_chain.device_kem_public_key(&new_device_peer_id)
                        {
                            peer_kem_cache.insert(new_device_peer_id, kem);
                        }
                        emit(
                            shared,
                            ToApp::DevicePaired {
                                user_id: identity_chain.user_id.clone(),
                                device_peer_id: new_device_peer_id,
                            },
                        );
                        // Broadcast our updated IdentityChain to all other connected peers so contacts
                        // immediately learn the newly paired device and its Hybrid KEM public key.
                        let (display_name, my_kem) = {
                            let store = shared.store.lock().unwrap();
                            (
                                store.display_name(),
                                store.device_hybrid_kem_public_key().clone(),
                            )
                        };
                        for &other_peer in connected_peers {
                            if other_peer != peer {
                                swarm.behaviour_mut().request_response.send_request(
                                    &other_peer,
                                    SyncRequest::ExchangeIdentity {
                                        chain: identity_chain.clone(),
                                        display_name: Some(display_name.clone()),
                                        sender_kem_public: Some(my_kem.clone()),
                                    },
                                );
                            }
                        }
                        SyncResponse::PairAccepted {
                            identity_chain,
                            known_identities,
                            wrapped_keys,
                            conversations,
                            account_state,
                        }
                    }
                    Err(err) => SyncResponse::PairRejected {
                        reason: err.to_string(),
                    },
                }
            }
        }
        SyncRequest::ChannelInvite {
            conversation_id,
            channel_name,
            channel_kind,
            inviter_chain,
            wrapped_keys,
            blocks,
            author_chains,
        } => {
            let inviter_user_id = inviter_chain.user_id.clone();
            let res = {
                let mut store = shared.store.lock().unwrap();
                let r = store.accept_channel_invite_with_kind(
                    conversation_id.clone(),
                    channel_name.clone(),
                    channel_kind,
                    inviter_chain,
                    wrapped_keys,
                    blocks,
                    author_chains,
                );
                if r.is_ok() {
                    shared.media_keys.sync_from_store(&store);
                }
                r
            };
            match res {
                Ok(_added) => {
                    let resolved_kind = shared.store.lock().unwrap().channel_kind(&conversation_id);
                    emit(
                        shared,
                        ToApp::ChannelInvited {
                            conversation_id: conversation_id.clone(),
                            channel_name: channel_name.clone(),
                            channel_kind: resolved_kind,
                            inviter_user_id,
                        },
                    );
                    emit(shared, ToApp::AccountStateSynced);

                    // Forward the accepted channel's blocks, PQ-wrapped keys, and updated AccountState
                    // to all connected sibling devices so every device can immediately read the channel!
                    let sibling_deliveries: Vec<(
                        PeerId,
                        Vec<MessageBlock>,
                        Vec<streuen_storage::IdentityChain>,
                        Vec<WrappedConversationKey>,
                    )> = {
                        let store = shared.store.lock().unwrap();
                        let blocks: Vec<MessageBlock> = store
                            .conversation(&conversation_id)
                            .map(|c| c.ordered_blocks().into_iter().cloned().collect())
                            .unwrap_or_default();
                        let chains = chains_for_blocks(&store, &blocks);
                        store
                            .sibling_device_peer_ids()
                            .into_iter()
                            .filter(|s| connected_peers.contains(s) && *s != peer)
                            .map(|s| {
                                let wk = wrap_conv_keys_for_peer(
                                    &store,
                                    peer_kem_cache,
                                    &conversation_id,
                                    &s,
                                );
                                (s, blocks.clone(), chains.clone(), wk)
                            })
                            .collect()
                    };
                    for (sibling, blocks, author_chains, wrapped_keys) in sibling_deliveries {
                        if !wrapped_keys.is_empty() {
                            swarm.behaviour_mut().request_response.send_request(
                                &sibling,
                                SyncRequest::DeliverConversationKeys {
                                    wrapped_keys: wrapped_keys.clone(),
                                },
                            );
                        }
                        if !blocks.is_empty() {
                            swarm.behaviour_mut().request_response.send_request(
                                &sibling,
                                SyncRequest::PushBlocks {
                                    conversation_id: conversation_id.clone(),
                                    blocks,
                                    author_chains,
                                    wrapped_keys,
                                },
                            );
                        }
                    }
                    push_account_state_to_siblings(swarm, shared, connected_peers);

                    SyncResponse::ChannelInviteAck {
                        conversation_id,
                        accepted: true,
                    }
                }
                Err(err) => SyncResponse::Error {
                    message: format!("Channel invite rejected: {err}"),
                },
            }
        }
        SyncRequest::CallSignal {
            conversation_id,
            action,
        } => {
            let (local_peer, sender_uid, sender_name) = {
                let store = shared.store.lock().unwrap();
                let local = store.device_peer_id();
                let uid = store.user_id_for_device(&peer);
                let name = uid
                    .as_ref()
                    .and_then(|u| store.known_display_names().get(u).cloned())
                    .or_else(|| uid.as_ref().map(|u| u.short()))
                    .unwrap_or_else(|| peer.to_base58().chars().take(10).collect());
                (local, uid, name)
            };

            let mut changed = false;
            let mut relay_roster_sync = false;
            let active_participants: Vec<CallParticipantWire> = {
                let mut calls = shared.calls.lock().unwrap();
                let ts = now_ms();
                match action {
                    CallSignalAction::Join {
                        muted,
                        deafened,
                        video_enabled,
                        direct_peers,
                    } => {
                        if let Some(uid) = sender_uid {
                            let existing_joined = calls
                                .rosters
                                .get(&conversation_id)
                                .and_then(|m| m.get(&peer))
                                .map(|p| p.joined_at_ms)
                                .unwrap_or(ts);
                            calls.upsert_participant(
                                &conversation_id,
                                CallParticipant {
                                    user_id: uid,
                                    device_peer_id: peer,
                                    display_name: sender_name,
                                    muted,
                                    deafened,
                                    video_enabled,
                                    speaking: false,
                                    audio_level: 0,
                                    joined_at_ms: existing_joined,
                                    last_seen_ms: ts,
                                    direct_peers,
                                },
                            );
                            changed = true;
                            relay_roster_sync = true;
                        }
                    }
                    CallSignalAction::Leave => {
                        if calls.remove_participant(&conversation_id, &peer) {
                            changed = true;
                            relay_roster_sync = true;
                        }
                        shared.audio_mixer.lock().unwrap().remove_peer(&peer);
                        media_plane.peer_disconnected(peer);
                    }
                    CallSignalAction::StateUpdate {
                        muted,
                        deafened,
                        video_enabled,
                        speaking,
                        audio_level,
                        direct_peers,
                    } => {
                        if let Some(uid) = sender_uid {
                            let existing_joined = calls
                                .rosters
                                .get(&conversation_id)
                                .and_then(|m| m.get(&peer))
                                .map(|p| p.joined_at_ms)
                                .unwrap_or(ts);
                            calls.upsert_participant(
                                &conversation_id,
                                CallParticipant {
                                    user_id: uid,
                                    device_peer_id: peer,
                                    display_name: sender_name,
                                    muted,
                                    deafened,
                                    video_enabled,
                                    speaking,
                                    audio_level,
                                    joined_at_ms: existing_joined,
                                    last_seen_ms: ts,
                                    direct_peers,
                                },
                            );
                            changed = true;
                            relay_roster_sync = true;
                        }
                    }
                    CallSignalAction::RosterSync { participants } => {
                        for wire in participants {
                            if wire.device_peer_id == local_peer {
                                continue;
                            }
                            let participant: CallParticipant = wire.into();
                            let prev = calls
                                .rosters
                                .get(&conversation_id)
                                .and_then(|m| m.get(&participant.device_peer_id))
                                .cloned();
                            if prev
                                .as_ref()
                                .map(|p| {
                                    (&p.muted, &p.deafened, &p.video_enabled, &p.direct_peers)
                                })
                                != Some((
                                    &participant.muted,
                                    &participant.deafened,
                                    &participant.video_enabled,
                                    &participant.direct_peers,
                                ))
                            {
                                changed = true;
                            }
                            calls.upsert_participant(&conversation_id, participant);
                        }
                    }
                    CallSignalAction::QueryState => {}
                }
                calls
                    .participants_for(&conversation_id)
                    .into_iter()
                    .map(CallParticipantWire::from)
                    .collect()
            };

            // Propagate call roster updates to other connected call members so NAT-blocked peers
            // discover each other and can exchange media through us as a relay.
            if relay_roster_sync && active_participants.len() > 1 {
                let notify_peers: Vec<PeerId> = active_participants
                    .iter()
                    .map(|p| p.device_peer_id)
                    .filter(|pid| *pid != local_peer && *pid != peer && connected_peers.contains(pid))
                    .collect();
                for target in notify_peers {
                    swarm.behaviour_mut().request_response.send_request(
                        &target,
                        SyncRequest::CallSignal {
                            conversation_id: conversation_id.clone(),
                            action: CallSignalAction::RosterSync {
                                participants: active_participants.clone(),
                            },
                        },
                    );
                }
            }

            if changed {
                emit(
                    shared,
                    ToApp::CallParticipantsUpdated {
                        conversation_id: conversation_id.clone(),
                    },
                );
            }

            SyncResponse::CallAck {
                conversation_id,
                active_participants,
            }
        }
        SyncRequest::EncryptedMediaPacket {
            conversation_id,
            media_kind,
            sequence,
            epoch,
            key_id,
            nonce,
            salt,
            ciphertext,
        } => {
            // Backward-compatible legacy fallback routed directly into the independent lane loop.
            let frame = MediaFrameWire {
                conversation_id,
                origin_peer_id: peer,
                hop_count: 0,
                max_hops: 0,
                media_kind,
                sequence,
                epoch,
                key_id,
                nonce,
                salt,
                ciphertext,
            };
            media_plane.inject_legacy_frame(peer, frame);
            SyncResponse::MediaAck
        }
        SyncRequest::StoreMailboxEnvelope { envelope } => {
            shared.mailbox.lock().unwrap().store(envelope);
            SyncResponse::MailboxStored
        }
        SyncRequest::FetchMailboxEnvelopes { recipient_user_id } => {
            let envelopes = shared.mailbox.lock().unwrap().drain_for(&recipient_user_id);
            SyncResponse::MailboxEnvelopes { envelopes }
        }
    };

    let _ = swarm
        .behaviour_mut()
        .request_response
        .send_response(channel, response);
}

fn handle_sync_response(
    swarm: &mut Swarm<behaviour::ChatBehaviour>,
    shared: &SharedSwarmState,
    connected_peers: &HashSet<PeerId>,
    peer_kem_cache: &mut HashMap<PeerId, HybridKemPublicKey>,
    peer: PeerId,
    response: SyncResponse,
) {
    match response {
        SyncResponse::IdentityAck {
            chain,
            display_name,
            sender_kem_public,
        } => {
            if let Some(kem) = sender_kem_public {
                peer_kem_cache.insert(peer, kem);
            }
            if let Some(kem) = chain.device_kem_public_key(&peer) {
                peer_kem_cache.insert(peer, kem);
            }
            let uid = chain.user_id.clone();
            let dev_count = chain.active_devices().len();
            let (upsert_ok, name_updated) = {
                let mut store = shared.store.lock().unwrap();
                let ok = store.upsert_identity_chain(chain).is_ok();
                if ok {
                    shared.media_keys.sync_from_store(&store);
                }
                let nu = if ok {
                    match display_name {
                        Some(name) => store
                            .update_peer_display_name(uid.clone(), name)
                            .unwrap_or(false),
                        None => false,
                    }
                } else {
                    false
                };
                (ok, nu)
            };
            if upsert_ok {
                emit(
                    shared,
                    ToApp::IdentitySynced {
                        user_id: uid,
                        device_count: dev_count,
                    },
                );
                if name_updated {
                    emit(shared, ToApp::AccountStateSynced);
                    push_account_state_to_siblings(swarm, shared, connected_peers);
                }
                trigger_sync_with_peer(swarm, shared, peer_kem_cache, peer);
            }
        }
        SyncResponse::HeadsDiff {
            conversation_id,
            local_heads,
            missing_from_local,
        } => {
            let (we_are_missing, blocks_to_push, author_chains, wrapped_keys) = {
                let store = shared.store.lock().unwrap();
                match store.conversation(&conversation_id) {
                    Some(log) => {
                        let missing = log.missing_hashes(&local_heads);
                        let push = log.blocks_for_hashes(&missing_from_local);
                        let chains = chains_for_blocks(&store, &push);
                        let wk = wrap_conv_keys_for_peer(
                            &store,
                            peer_kem_cache,
                            &conversation_id,
                            &peer,
                        );
                        (missing, push, chains, wk)
                    }
                    None => (local_heads, Vec::new(), Vec::new(), Vec::new()),
                }
            };

            if !we_are_missing.is_empty() {
                swarm.behaviour_mut().request_response.send_request(
                    &peer,
                    SyncRequest::RequestBlocks {
                        conversation_id: conversation_id.clone(),
                        hashes: we_are_missing,
                    },
                );
            }
            if !blocks_to_push.is_empty() {
                swarm.behaviour_mut().request_response.send_request(
                    &peer,
                    SyncRequest::PushBlocks {
                        conversation_id: conversation_id.clone(),
                        blocks: blocks_to_push,
                        author_chains,
                        wrapped_keys,
                    },
                );
            }
            request_missing_keys_for_conv(
                swarm,
                shared,
                connected_peers,
                &conversation_id,
                Some(peer),
            );
        }
        SyncResponse::Blocks {
            conversation_id,
            blocks,
            author_chains,
            wrapped_keys,
        } => {
            let mut added_raw = Vec::new();
            let mut added_dec = Vec::new();
            let still_missing = {
                let mut store = shared.store.lock().unwrap();
                for chain in author_chains {
                    let _ = store.upsert_identity_chain(chain);
                }
                for wk in wrapped_keys {
                    let _ = store.unwrap_and_store_conversation_key(&wk);
                }
                shared.media_keys.sync_from_store(&store);
                for block in blocks {
                    if let Ok(true) = store.insert_remote_block(block.clone()) {
                        let dec = store.decrypt_block(&block);
                        added_raw.push(block);
                        added_dec.push(dec);
                    }
                }
                store
                    .conversation(&conversation_id)
                    .map(|c| c.missing_hashes(&[]))
                    .unwrap_or_default()
            };

            for (raw_block, dec_block) in added_raw.iter().zip(added_dec.iter()) {
                emit(
                    shared,
                    ToApp::MessageReceived {
                        conversation_id: conversation_id.clone(),
                        block: dec_block.clone(),
                    },
                );
                fan_out_block(
                    swarm,
                    shared,
                    connected_peers,
                    peer_kem_cache,
                    &conversation_id,
                    raw_block,
                    None,
                    Some(peer),
                );
            }
            if !added_raw.is_empty() {
                emit(
                    shared,
                    ToApp::HistorySynced {
                        conversation_id: conversation_id.clone(),
                        added_blocks: added_raw.len(),
                    },
                );
            }
            request_missing_keys_for_conv(
                swarm,
                shared,
                connected_peers,
                &conversation_id,
                Some(peer),
            );
            if !still_missing.is_empty() {
                swarm.behaviour_mut().request_response.send_request(
                    &peer,
                    SyncRequest::RequestBlocks {
                        conversation_id,
                        hashes: still_missing,
                    },
                );
            }
        }
        SyncResponse::ConversationKeys {
            conversation_id,
            wrapped_keys,
        } => {
            let mut accepted = 0usize;
            {
                let mut store = shared.store.lock().unwrap();
                for wk in wrapped_keys {
                    if store.unwrap_and_store_conversation_key(&wk).is_ok() {
                        accepted += 1;
                    }
                }
                if accepted > 0 {
                    shared.media_keys.sync_from_store(&store);
                }
            }
            if accepted > 0 {
                emit(
                    shared,
                    ToApp::HistorySynced {
                        conversation_id,
                        added_blocks: 0,
                    },
                );
            }
        }
        SyncResponse::AccountHeadsDiff {
            local_heads,
            missing_from_local,
        } => {
            let (we_are_missing, entries_to_push) = {
                let store = shared.store.lock().unwrap();
                let log = store.account_state();
                (
                    log.missing_hashes(&local_heads),
                    log.entries_for_hashes(&missing_from_local),
                )
            };
            if !we_are_missing.is_empty() {
                swarm.behaviour_mut().request_response.send_request(
                    &peer,
                    SyncRequest::RequestAccountEntries {
                        hashes: we_are_missing,
                    },
                );
            }
            if !entries_to_push.is_empty() {
                swarm.behaviour_mut().request_response.send_request(
                    &peer,
                    SyncRequest::PushAccountEntries {
                        entries: entries_to_push,
                    },
                );
            }
        }
        SyncResponse::AccountEntries { entries } => {
            let mut added = 0usize;
            let still_missing = {
                let mut store = shared.store.lock().unwrap();
                for entry in entries {
                    if let Ok(true) = store.insert_remote_account_entry(entry) {
                        added += 1;
                    }
                }
                store.account_state().missing_hashes(&[])
            };
            if added > 0 {
                emit(shared, ToApp::AccountStateSynced);
            }
            if !still_missing.is_empty() {
                swarm.behaviour_mut().request_response.send_request(
                    &peer,
                    SyncRequest::RequestAccountEntries {
                        hashes: still_missing,
                    },
                );
            }
        }
        SyncResponse::PairAccepted {
            identity_chain,
            known_identities,
            wrapped_keys,
            conversations,
            account_state,
        } => {
            let uid = identity_chain.user_id.clone();
            let res = {
                let mut store = shared.store.lock().unwrap();
                let dev_peer = store.device_peer_id();
                store
                    .adopt_paired_account(
                        identity_chain,
                        known_identities,
                        wrapped_keys,
                        conversations,
                        account_state,
                    )
                    .map(|_| {
                        shared.media_keys.sync_from_store(&store);
                        dev_peer
                    })
            };
            match res {
                Ok(dev_peer) => {
                    emit(
                        shared,
                        ToApp::DevicePaired {
                            user_id: uid,
                            device_peer_id: dev_peer,
                        },
                    );
                    emit(shared, ToApp::AccountStateSynced);
                }
                Err(err) => emit(shared, ToApp::Error(format!("Pairing failed: {err}"))),
            }
        }
        SyncResponse::PairRejected { reason } => {
            emit(shared, ToApp::Error(format!("Pairing rejected: {reason}")));
        }
        SyncResponse::MailboxEnvelopes { envelopes } => {
            if !envelopes.is_empty() {
                emit(shared, ToApp::MailboxEnvelopesReceived(envelopes));
            }
        }
        SyncResponse::CallAck {
            conversation_id,
            active_participants,
        } => {
            let local_peer = shared.store.lock().unwrap().device_peer_id();
            let mut changed = false;
            {
                let mut calls = shared.calls.lock().unwrap();
                for wire in active_participants {
                    if wire.device_peer_id == local_peer {
                        continue;
                    }
                    let participant: CallParticipant = wire.into();
                    let prev = calls
                        .rosters
                        .get(&conversation_id)
                        .and_then(|m| m.get(&participant.device_peer_id))
                        .cloned();
                    if prev
                        .as_ref()
                        .map(|p| (&p.muted, &p.deafened, &p.video_enabled))
                        != Some((
                            &participant.muted,
                            &participant.deafened,
                            &participant.video_enabled,
                        ))
                    {
                        changed = true;
                    }
                    calls.upsert_participant(&conversation_id, participant);
                }
            }
            if changed {
                emit(shared, ToApp::CallParticipantsUpdated { conversation_id });
            }
        }
        SyncResponse::Error { message } => {
            emit(shared, ToApp::Error(message));
        }
        SyncResponse::BlocksAck { .. }
        | SyncResponse::KeysAck { .. }
        | SyncResponse::ProfileAck
        | SyncResponse::AccountAck { .. }
        | SyncResponse::ChannelInviteAck { .. }
        | SyncResponse::MediaAck
        | SyncResponse::MailboxStored => {}
    }
}

#[cfg(target_arch = "wasm32")]
fn build_swarm(
    keypair: libp2p::identity::Keypair,
    media_opener: MediaStreamOpener,
    audio_lifecycle_tx: UnboundedSender<MediaStreamLifecycle>,
    video_lifecycle_tx: UnboundedSender<MediaStreamLifecycle>,
) -> Result<Swarm<behaviour::ChatBehaviour>, app::error::ChatAppError> {
    use libp2p::Transport;
    use libp2p::webrtc_websys;
    use libp2p::websocket_websys;

    let builder = SwarmBuilder::with_existing_identity(keypair)
        .with_wasm_bindgen()
        .with_other_transport(|key| webrtc_websys::Transport::new(webrtc_websys::Config::new(&key)))
        .unwrap()
        .with_other_transport(|key| {
            websocket_websys::Transport::default()
                .upgrade(libp2p::core::upgrade::Version::V1)
                .authenticate(noise::Config::new(&key).unwrap())
                .multiplex(yamux::Config::default())
                .boxed()
        })
        .unwrap()
        .with_relay_client(noise::Config::new, yamux::Config::default)?
        .with_behaviour(move |keypair, relay| {
            behaviour::ChatBehaviour::new(
                keypair,
                Some(relay),
                media_opener,
                audio_lifecycle_tx,
                video_lifecycle_tx,
            )
        })
        .unwrap()
        .with_swarm_config(|cfg| cfg.with_idle_connection_timeout(IDLE_CONNECTION_TIMEOUT));

    Ok(builder.build())
}

#[cfg(target_arch = "wasm32")]
fn spawn_swarm_loop<F: Future<Output = ()> + 'static>(future: F) {
    wasm_bindgen_futures::spawn_local(future);
}

#[cfg(not(target_arch = "wasm32"))]
fn build_swarm(
    keypair: libp2p::identity::Keypair,
    media_opener: MediaStreamOpener,
    audio_lifecycle_tx: UnboundedSender<MediaStreamLifecycle>,
    video_lifecycle_tx: UnboundedSender<MediaStreamLifecycle>,
) -> Result<Swarm<behaviour::ChatBehaviour>, app::error::ChatAppError> {
    let builder = SwarmBuilder::with_existing_identity(keypair)
        .with_tokio()
        .with_tcp(
            libp2p::tcp::Config::new(),
            noise::Config::new,
            yamux::Config::default,
        )?
        .with_quic()
        .with_dns()?
        .with_relay_client(noise::Config::new, yamux::Config::default)?
        .with_behaviour(move |keypair, relay| {
            behaviour::ChatBehaviour::new(
                keypair,
                Some(relay),
                media_opener,
                audio_lifecycle_tx,
                video_lifecycle_tx,
            )
        })
        .unwrap()
        .with_swarm_config(|cfg| cfg.with_idle_connection_timeout(IDLE_CONNECTION_TIMEOUT));

    Ok(builder.build())
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_swarm_loop<F: Future<Output = ()> + Send + 'static>(future: F) {
    tokio::task::spawn(future);
}
