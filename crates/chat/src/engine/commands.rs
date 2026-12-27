//! Outbound [`ToChat`] command handling for [`EngineState`].

use std::collections::HashSet;

use streuen_storage::{MessageBlock, PeerId, WrappedConversationKey, now_ms};

use super::sync::{chains_for_blocks, resolve_conversation_targets, wrap_conv_keys_for_peer};
use super::{EngineState, ToChat};
use crate::call::CallSignalAction;
use crate::discovery::{derive_kad_provider_key, derive_rendezvous_namespace, epoch_day};
use crate::network::TransportCommand;
use crate::protocol::SyncRequest;

impl EngineState {
    /// Handle a high-level [`ToChat`] command. Returns `true` when the engine loop should shut down.
    pub(super) fn handle_command(&mut self, cmd: ToChat) -> bool {
        match cmd {
            ToChat::ListenOn(addr) => {
                self.transport.send(TransportCommand::ListenOn(addr));
            }
            ToChat::AddBootstrapPeers(addrs) => {
                self.transport.send(TransportCommand::AddBootstrapPeers(addrs));
            }
            ToChat::Connect(peer_id) => {
                self.transport.send(TransportCommand::ConnectPeer(peer_id));
            }
            ToChat::DialAddr(addr) => {
                self.transport.send(TransportCommand::DialAddr(addr));
            }
            ToChat::DialPeerAddrs { peer_id, addrs } => {
                self.transport
                    .send(TransportCommand::DialPeerAddrs { peer_id, addrs });
            }
            ToChat::ConnectContactTicket(ticket) => {
                self.transport.send(TransportCommand::DialPeerAddrs {
                    peer_id: ticket.device_peer_id,
                    addrs: ticket.addrs,
                });
            }
            ToChat::RedeemPairingTicket(ticket) => {
                let host_peer_id = ticket.host_peer_id;
                if self.connected_peers.contains(&host_peer_id) {
                    let req = self.build_pair_device_request(ticket.pairing_secret);
                    self.send_request(host_peer_id, req);
                } else {
                    let addrs = ticket.addrs.clone();
                    self.pending_pairings.insert(host_peer_id, ticket);
                    self.transport.send(TransportCommand::DialPeerAddrs {
                        peer_id: host_peer_id,
                        addrs,
                    });
                }
            }
            ToChat::BroadcastBlock {
                conversation_id,
                block,
                recipient_user,
            } => {
                self.fan_out_block(&conversation_id, &block, recipient_user.as_ref(), None);
            }
            ToChat::BroadcastAccountState => {
                self.push_account_state_to_siblings();
            }
            ToChat::BroadcastProfile { display_name } => {
                let ts = now_ms();
                let peers: Vec<PeerId> = self.connected_peers.iter().copied().collect();
                for peer in peers {
                    self.send_request(
                        peer,
                        SyncRequest::AnnounceProfile {
                            display_name: display_name.clone(),
                            updated_at_ms: ts,
                        },
                    );
                }
            }
            ToChat::SendChannelInvite {
                conversation_id,
                channel_name,
                channel_kind,
                invitee_user_id,
            } => {
                let (invitee_deliveries, inviter_chain, blocks, author_chains, other_deliveries) = {
                    let store = self.shared.store.lock().unwrap();
                    let invitee_peers: Vec<(PeerId, Vec<WrappedConversationKey>)> = store
                        .device_peer_ids_for_user(&invitee_user_id)
                        .into_iter()
                        .filter(|p| self.connected_peers.contains(p))
                        .map(|p| {
                            let wk = wrap_conv_keys_for_peer(
                                &store,
                                &self.peer_kem_cache,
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
                        if self.connected_peers.contains(&s) {
                            others.insert(s);
                        }
                    }
                    for uid in store.channel_participants(&conversation_id) {
                        if uid != invitee_user_id {
                            for d in store.device_peer_ids_for_user(&uid) {
                                if self.connected_peers.contains(&d) {
                                    others.insert(d);
                                }
                            }
                        }
                    }
                    let other_deliveries: Vec<(PeerId, Vec<WrappedConversationKey>)> = others
                        .into_iter()
                        .map(|p| {
                            let wk = wrap_conv_keys_for_peer(
                                &store,
                                &self.peer_kem_cache,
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
                    self.send_request(
                        peer,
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
                        self.send_request(
                            peer,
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
            ToChat::SendCallSignal {
                conversation_id,
                mut action,
            } => {
                // Keep lock scopes separate: store first, then calls.
                let (local_peer, mut target_set) = {
                    let store = self.shared.store.lock().unwrap();
                    let local_peer = store.device_peer_id();
                    let set = resolve_conversation_targets(
                        &store,
                        &self.connected_peers,
                        &conversation_id,
                        None,
                    );
                    (local_peer, set)
                };

                let local_direct: Vec<PeerId> = self.connected_peers.iter().copied().collect();
                {
                    let mut calls = self.shared.calls.lock().unwrap();
                    for p in calls.participants_for(&conversation_id) {
                        if p.device_peer_id != local_peer
                            && self.connected_peers.contains(&p.device_peer_id)
                        {
                            target_set.insert(p.device_peer_id);
                        }
                    }
                    match &mut action {
                        CallSignalAction::Join { direct_peers, .. }
                        | CallSignalAction::StateUpdate { direct_peers, .. } => {
                            *direct_peers = local_direct.clone();
                            if let Some(p) = calls
                                .rosters
                                .get_mut(&conversation_id)
                                .and_then(|m| m.get_mut(&local_peer))
                            {
                                p.direct_peers = local_direct;
                            }
                        }
                        CallSignalAction::Leave => {
                            self.media_plane.clear_conversation(&conversation_id);
                        }
                        _ => {}
                    }
                }
                target_set.remove(&local_peer);

                for peer in target_set {
                    self.send_request(
                        peer,
                        SyncRequest::CallSignal {
                            conversation_id: conversation_id.clone(),
                            action: action.clone(),
                        },
                    );
                }
            }
            ToChat::RequestMissingMediaKey {
                peer,
                conversation_id,
                key_id,
            } => {
                let my_kem = self
                    .shared
                    .store
                    .lock()
                    .unwrap()
                    .device_hybrid_kem_public_key()
                    .clone();
                self.send_request(
                    peer,
                    SyncRequest::RequestConversationKey {
                        conversation_id,
                        key_id,
                        requester_kem_public: Some(my_kem),
                    },
                );
            }
            ToChat::SyncAllPeers => {
                let peers: Vec<PeerId> = self.connected_peers.iter().copied().collect();
                for peer in peers {
                    self.trigger_sync_with_peer(peer);
                }
            }
            ToChat::PublishPrivateDiscovery {
                rendezvous_peer,
                shared_secret,
            } => {
                let day = epoch_day(now_ms());
                let namespace = derive_rendezvous_namespace(&shared_secret, day);
                let provider_key = derive_kad_provider_key(&shared_secret, day);
                self.transport
                    .send(TransportCommand::PublishPrivateDiscovery {
                        rendezvous_peer,
                        namespace,
                        provider_key,
                    });
            }
            ToChat::StoreMailboxEnvelope {
                mailbox_peer,
                envelope,
            } => {
                self.send_request(mailbox_peer, SyncRequest::StoreMailboxEnvelope { envelope });
            }
            ToChat::FetchMailboxEnvelopes { mailbox_peer } => {
                let uid = self.shared.store.lock().unwrap().user_id().clone();
                self.send_request(
                    mailbox_peer,
                    SyncRequest::FetchMailboxEnvelopes {
                        recipient_user_id: uid,
                    },
                );
            }
            ToChat::Shutdown => {
                tracing::info!("Shutting down Streuen node protocol engine");
                return true;
            }
        }
        false
    }
}
