//! Shared synchronization helpers used across commands, inbound requests, and inbound responses.

use std::collections::{HashMap, HashSet};

use streuen_storage::{
    ContentHash, ConversationId, HybridKemPublicKey, IdentityChain, LocalStore, MessageBlock,
    PeerId, UserId, WrappedConversationKey,
};

use super::EngineState;
use crate::app::ToApp;
use crate::call::{CallParticipant, CallParticipantWire, CallRegistry, CallSignalAction};
use crate::protocol::SyncRequest;

pub(super) struct IngestedBlocksOutcome {
    pub accepted_count: usize,
    pub missing: Vec<ContentHash>,
}

pub(super) fn lookup_peer_kem(
    store: &LocalStore,
    peer_kem_cache: &HashMap<PeerId, HybridKemPublicKey>,
    peer_id: &PeerId,
) -> Option<HybridKemPublicKey> {
    store
        .device_kem_public_key(peer_id)
        .or_else(|| peer_kem_cache.get(peer_id).cloned())
}

pub(super) fn chains_for_blocks(store: &LocalStore, blocks: &[MessageBlock]) -> Vec<IdentityChain> {
    let mut seen = HashSet::new();
    let mut chains = Vec::new();
    for b in blocks {
        if seen.insert(b.author_user_id.clone())
            && let Some(chain) = store.known_identity(&b.author_user_id)
        {
            chains.push(chain.clone());
        }
    }
    chains
}

/// Wrap all retained epoch keys for `conversation_id` to `peer_id`'s Hybrid X25519 + ML-KEM-1024 key.
pub(super) fn wrap_conv_keys_for_peer(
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

/// Resolve all connected peer devices participating in `conversation_id` (plus own siblings).
pub(super) fn resolve_conversation_targets(
    store: &LocalStore,
    connected_peers: &HashSet<PeerId>,
    conversation_id: &ConversationId,
    recipient_user: Option<&UserId>,
) -> HashSet<PeerId> {
    let mut targets = HashSet::new();
    for sibling in store.sibling_device_peer_ids() {
        if connected_peers.contains(&sibling) {
            targets.insert(sibling);
        }
    }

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

    targets
}

/// Merge remote call roster snapshots into `calls`, returning `true` if any participant changed.
pub(super) fn merge_roster_participants(
    calls: &mut CallRegistry,
    conversation_id: &ConversationId,
    local_peer: PeerId,
    participants: Vec<CallParticipantWire>,
) -> bool {
    let mut changed = false;
    for wire in participants {
        if wire.device_peer_id == local_peer {
            continue;
        }
        let participant: CallParticipant = wire.into();
        let prev = calls
            .rosters
            .get(conversation_id)
            .and_then(|m| m.get(&participant.device_peer_id));
        if prev.map(|p| {
            (
                &p.muted,
                &p.deafened,
                &p.video_enabled,
                &p.direct_peers,
                &p.screen_sharing,
                &p.screen_share_audio,
                &p.screen_share_label,
                &p.watching_screen_shares,
            )
        }) != Some((
            &participant.muted,
            &participant.deafened,
            &participant.video_enabled,
            &participant.direct_peers,
            &participant.screen_sharing,
            &participant.screen_share_audio,
            &participant.screen_share_label,
            &participant.watching_screen_shares,
        )) {
            changed = true;
        }
        calls.upsert_participant(conversation_id, participant);
    }
    changed
}

impl EngineState {
    pub(super) fn build_pair_device_request(&self, pairing_secret: [u8; 32]) -> SyncRequest {
        let store = self.shared.store.lock().unwrap();
        SyncRequest::PairDevice {
            pairing_secret,
            new_device_peer_id: store.device_peer_id(),
            new_device_public_key: store.device_keypair().public().encode_protobuf(),
            new_device_pq_signing_key: Some(store.device_pq_signing_public_key().clone()),
            new_device_kem_key: Some(store.device_hybrid_kem_public_key().clone()),
            device_name: store.device_name().to_string(),
        }
    }

    pub(super) fn push_account_state_to_siblings(&self) {
        let (siblings, entries) = {
            let store = self.shared.store.lock().unwrap();
            let siblings: Vec<PeerId> = store
                .sibling_device_peer_ids()
                .into_iter()
                .filter(|p| self.connected_peers.contains(p))
                .collect();
            let entries: Vec<_> = store.account_state().entries.values().cloned().collect();
            (siblings, entries)
        };
        for sibling in siblings {
            self.send_request(
                sibling,
                SyncRequest::PushAccountEntries {
                    entries: entries.clone(),
                },
            );
        }
    }

    pub(super) fn request_missing_keys_for_conv(
        &self,
        conversation_id: &ConversationId,
        preferred_peer: Option<PeerId>,
    ) {
        let (missing_ids, my_kem, sibling_peers) = {
            let store = self.shared.store.lock().unwrap();
            let missing = store.missing_key_ids(conversation_id);
            if missing.is_empty() {
                return;
            }
            let my_kem = store.device_hybrid_kem_public_key().clone();
            let siblings: Vec<PeerId> = store
                .sibling_device_peer_ids()
                .into_iter()
                .filter(|p| self.connected_peers.contains(p))
                .collect();
            (missing, my_kem, siblings)
        };

        let mut targets = HashSet::new();
        if let Some(p) = preferred_peer
            && self.connected_peers.contains(&p)
        {
            targets.insert(p);
        }
        for s in sibling_peers {
            targets.insert(s);
        }

        for peer in targets {
            for key_id in &missing_ids {
                self.send_request(
                    peer,
                    SyncRequest::RequestConversationKey {
                        conversation_id: conversation_id.clone(),
                        key_id: *key_id,
                        requester_kem_public: Some(my_kem.clone()),
                    },
                );
            }
        }
    }

    pub(super) fn trigger_sync_with_peer(&self, peer_id: PeerId) {
        let (
            local_uid,
            peer_uid,
            conv_heads,
            account_heads,
            sibling_wrapped_keys,
            missing_keys,
            my_kem,
        ) = {
            let store = self.shared.store.lock().unwrap();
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
            let account_heads = is_sibling.then(|| store.account_state().heads());
            let wrapped_keys =
                if let Some(kem_pub) = lookup_peer_kem(&store, &self.peer_kem_cache, &peer_id) {
                    if is_sibling {
                        store
                            .export_wrapped_keys_for_device(&kem_pub)
                            .unwrap_or_default()
                    } else {
                        let mut wk = Vec::new();
                        for (cid, _) in &conv_heads {
                            if let Ok(mut keys) =
                                store.wrap_conversation_keys_for_kem(cid, None, &kem_pub)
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
            self.send_request(
                peer_id,
                SyncRequest::DeliverConversationKeys {
                    wrapped_keys: sibling_wrapped_keys,
                },
            );
        }

        for (conversation_id, key_id) in missing_keys {
            self.send_request(
                peer_id,
                SyncRequest::RequestConversationKey {
                    conversation_id,
                    key_id,
                    requester_kem_public: Some(my_kem.clone()),
                },
            );
        }

        if let Some(heads) = account_heads {
            self.send_request(peer_id, SyncRequest::SyncAccountHeads { heads });
        }

        let active_call_info = {
            let calls = self.shared.calls.lock().unwrap();
            calls.active_session.as_ref().map(|s| {
                let watching_peers = calls.watched_screen_peer_ids(&s.conversation_id);
                (
                    s.conversation_id.clone(),
                    s.muted,
                    s.deafened,
                    s.video_enabled,
                    s.screen_sharing,
                    s.screen_share_audio,
                    s.screen_share_label.clone(),
                    watching_peers,
                )
            })
        };

        for (conversation_id, heads) in conv_heads {
            let is_call_chan = conversation_id
                .channel_kind()
                .is_some_and(|k| k.is_call_channel());
            self.send_request(
                peer_id,
                SyncRequest::SyncHeads {
                    conversation_id: conversation_id.clone(),
                    heads,
                },
            );
            if is_call_chan {
                let direct_peers: Vec<PeerId> = self.connected_peers.iter().copied().collect();
                let action = match &active_call_info {
                    Some((
                        active_cid,
                        muted,
                        deafened,
                        video_enabled,
                        screen_sharing,
                        screen_share_audio,
                        screen_share_label,
                        watching_screen_shares,
                    )) if active_cid == &conversation_id => CallSignalAction::Join {
                        muted: *muted,
                        deafened: *deafened,
                        video_enabled: *video_enabled,
                        direct_peers,
                        screen_sharing: *screen_sharing,
                        screen_share_audio: *screen_share_audio,
                        screen_share_label: screen_share_label.clone(),
                        watching_screen_shares: watching_screen_shares.clone(),
                    },
                    _ => CallSignalAction::QueryState,
                };
                self.send_request(
                    peer_id,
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
            peer_uid.as_ref().map(UserId::short)
        );
    }

    pub(super) fn fan_out_block(
        &self,
        conversation_id: &ConversationId,
        block: &MessageBlock,
        recipient_user: Option<&UserId>,
        exclude_peer: Option<PeerId>,
    ) {
        let deliveries: Vec<(PeerId, Vec<IdentityChain>, Vec<WrappedConversationKey>)> = {
            let store = self.shared.store.lock().unwrap();
            let mut targets = resolve_conversation_targets(
                &store,
                &self.connected_peers,
                conversation_id,
                recipient_user,
            );
            if let Some(ex) = exclude_peer {
                targets.remove(&ex);
            }
            let chains = chains_for_blocks(&store, std::slice::from_ref(block));
            targets
                .into_iter()
                .map(|peer| {
                    let wrapped = wrap_conv_keys_for_peer(
                        &store,
                        &self.peer_kem_cache,
                        conversation_id,
                        &peer,
                    );
                    (peer, chains.clone(), wrapped)
                })
                .collect()
        };

        for (peer, author_chains, wrapped_keys) in deliveries {
            self.send_request(
                peer,
                SyncRequest::PushBlocks {
                    conversation_id: conversation_id.clone(),
                    blocks: vec![block.clone()],
                    author_chains,
                    wrapped_keys,
                },
            );
        }
    }

    /// Upsert an incoming peer identity chain, cache its KEM key, update peer display name,
    /// emit UI events, and trigger sync with `peer`.
    pub(super) fn apply_peer_identity(
        &mut self,
        peer: PeerId,
        chain: IdentityChain,
        display_name: Option<String>,
        sender_kem_public: Option<HybridKemPublicKey>,
    ) -> Result<(IdentityChain, String, HybridKemPublicKey), streuen_storage::StorageError> {
        if let Some(kem) = sender_kem_public {
            self.peer_kem_cache.insert(peer, kem);
        }
        if let Some(kem) = chain.device_kem_public_key(&peer) {
            self.peer_kem_cache.insert(peer, kem);
        }
        let uid = chain.user_id.clone();
        let dev_count = chain.active_devices().len();
        let (local_chain, local_name, local_kem, name_updated) = {
            let mut store = self.shared.store.lock().unwrap();
            let local_chain = store.identity_chain().clone();
            let local_name = store.display_name();
            let local_kem = store.device_hybrid_kem_public_key().clone();
            store.upsert_identity_chain(chain)?;
            self.shared.media_keys.sync_from_store(&store);
            let name_updated = match display_name {
                Some(name) => store
                    .update_peer_display_name(uid.clone(), name)
                    .unwrap_or(false),
                None => false,
            };
            (local_chain, local_name, local_kem, name_updated)
        };

        self.emit(ToApp::IdentitySynced {
            user_id: uid,
            device_count: dev_count,
        });
        if name_updated {
            self.emit(ToApp::AccountStateSynced);
            self.push_account_state_to_siblings();
        }
        self.trigger_sync_with_peer(peer);
        Ok((local_chain, local_name, local_kem))
    }

    /// Verify and ingest blocks received via `SyncRequest::PushBlocks` or `SyncResponse::Blocks`,
    /// fan them out to other connected participants, and request missing keys or ancestors.
    pub(super) fn ingest_remote_blocks(
        &self,
        peer: PeerId,
        conversation_id: &ConversationId,
        blocks: Vec<MessageBlock>,
        author_chains: Vec<IdentityChain>,
        wrapped_keys: Vec<WrappedConversationKey>,
        emit_history_synced: bool,
    ) -> IngestedBlocksOutcome {
        let mut accepted_raw = Vec::new();
        let mut accepted_dec = Vec::new();
        let missing = {
            let mut store = self.shared.store.lock().unwrap();
            for chain in author_chains {
                let _ = store.upsert_identity_chain(chain);
            }
            for wk in wrapped_keys {
                let _ = store.unwrap_and_store_conversation_key(&wk);
            }
            self.shared.media_keys.sync_from_store(&store);
            for block in blocks {
                match store.insert_remote_block(block.clone()) {
                    Ok(true) => {
                        let dec = store.decrypt_block(&block);
                        accepted_raw.push(block);
                        accepted_dec.push(dec);
                    }
                    Ok(false) => {}
                    Err(err) => {
                        tracing::warn!("Rejected block from {peer}: {err}");
                    }
                }
            }
            store
                .conversation(conversation_id)
                .map(|c| c.missing_hashes(&[]))
                .unwrap_or_default()
        };

        for (raw_block, dec_block) in accepted_raw.iter().zip(accepted_dec) {
            self.emit(ToApp::MessageReceived {
                conversation_id: conversation_id.clone(),
                block: Box::new(dec_block),
            });
            self.fan_out_block(conversation_id, raw_block, None, Some(peer));
        }

        if emit_history_synced && !accepted_raw.is_empty() {
            self.emit(ToApp::HistorySynced {
                conversation_id: conversation_id.clone(),
                added_blocks: accepted_raw.len(),
            });
        }

        self.request_missing_keys_for_conv(conversation_id, Some(peer));

        if !missing.is_empty() {
            self.send_request(
                peer,
                SyncRequest::RequestBlocks {
                    conversation_id: conversation_id.clone(),
                    hashes: missing.clone(),
                },
            );
        }

        IngestedBlocksOutcome {
            accepted_count: accepted_raw.len(),
            missing,
        }
    }
}
