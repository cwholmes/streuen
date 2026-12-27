//! Inbound [`SyncResponse`] handling for [`EngineState`].

use streuen_storage::PeerId;

use super::EngineState;
use super::sync::{chains_for_blocks, merge_roster_participants, wrap_conv_keys_for_peer};
use crate::app::ToApp;
use crate::protocol::{SyncRequest, SyncResponse};

impl EngineState {
    pub(super) fn handle_sync_response(&mut self, peer: PeerId, response: SyncResponse) {
        match response {
            SyncResponse::IdentityAck {
                chain,
                display_name,
                sender_kem_public,
            } => {
                let _ = self.apply_peer_identity(peer, chain, display_name, sender_kem_public);
            }
            SyncResponse::HeadsDiff {
                conversation_id,
                local_heads,
                missing_from_local,
            } => {
                let (we_are_missing, blocks_to_push, author_chains, wrapped_keys) = {
                    let store = self.shared.store.lock().unwrap();
                    match store.conversation(&conversation_id) {
                        Some(log) => {
                            let missing = log.missing_hashes(&local_heads);
                            let push = log.blocks_for_hashes(&missing_from_local);
                            let chains = chains_for_blocks(&store, &push);
                            let wk = wrap_conv_keys_for_peer(
                                &store,
                                &self.peer_kem_cache,
                                &conversation_id,
                                &peer,
                            );
                            (missing, push, chains, wk)
                        }
                        None => (local_heads, Vec::new(), Vec::new(), Vec::new()),
                    }
                };

                if !we_are_missing.is_empty() {
                    self.send_request(
                        peer,
                        SyncRequest::RequestBlocks {
                            conversation_id: conversation_id.clone(),
                            hashes: we_are_missing,
                        },
                    );
                }
                if !blocks_to_push.is_empty() {
                    self.send_request(
                        peer,
                        SyncRequest::PushBlocks {
                            conversation_id: conversation_id.clone(),
                            blocks: blocks_to_push,
                            author_chains,
                            wrapped_keys,
                        },
                    );
                }
                self.request_missing_keys_for_conv(&conversation_id, Some(peer));
            }
            SyncResponse::Blocks {
                conversation_id,
                blocks,
                author_chains,
                wrapped_keys,
            } => {
                let _ = self.ingest_remote_blocks(
                    peer,
                    &conversation_id,
                    blocks,
                    author_chains,
                    wrapped_keys,
                    true,
                );
            }
            SyncResponse::ConversationKeys {
                conversation_id,
                wrapped_keys,
            } => {
                let mut accepted = 0usize;
                {
                    let mut store = self.shared.store.lock().unwrap();
                    for wk in wrapped_keys {
                        if store.unwrap_and_store_conversation_key(&wk).is_ok() {
                            accepted += 1;
                        }
                    }
                    if accepted > 0 {
                        self.shared.media_keys.sync_from_store(&store);
                    }
                }
                if accepted > 0 {
                    self.emit(ToApp::HistorySynced {
                        conversation_id,
                        added_blocks: 0,
                    });
                }
            }
            SyncResponse::AccountHeadsDiff {
                local_heads,
                missing_from_local,
            } => {
                let (we_are_missing, entries_to_push) = {
                    let store = self.shared.store.lock().unwrap();
                    let log = store.account_state();
                    (
                        log.missing_hashes(&local_heads),
                        log.entries_for_hashes(&missing_from_local),
                    )
                };
                if !we_are_missing.is_empty() {
                    self.send_request(
                        peer,
                        SyncRequest::RequestAccountEntries {
                            hashes: we_are_missing,
                        },
                    );
                }
                if !entries_to_push.is_empty() {
                    self.send_request(
                        peer,
                        SyncRequest::PushAccountEntries {
                            entries: entries_to_push,
                        },
                    );
                }
            }
            SyncResponse::AccountEntries { entries } => {
                let mut added = 0usize;
                let still_missing = {
                    let mut store = self.shared.store.lock().unwrap();
                    for entry in entries {
                        if let Ok(true) = store.insert_remote_account_entry(entry) {
                            added += 1;
                        }
                    }
                    store.account_state().missing_hashes(&[])
                };
                if added > 0 {
                    self.emit(ToApp::AccountStateSynced);
                }
                if !still_missing.is_empty() {
                    self.send_request(
                        peer,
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
                    let mut store = self.shared.store.lock().unwrap();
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
                            self.shared.media_keys.sync_from_store(&store);
                            dev_peer
                        })
                };
                match res {
                    Ok(dev_peer) => {
                        self.emit(ToApp::DevicePaired {
                            user_id: uid,
                            device_peer_id: dev_peer,
                        });
                        self.emit(ToApp::AccountStateSynced);
                    }
                    Err(err) => self.emit(ToApp::Error(format!("Pairing failed: {err}"))),
                }
            }
            SyncResponse::PairRejected { reason } => {
                self.emit(ToApp::Error(format!("Pairing rejected: {reason}")));
            }
            SyncResponse::MailboxEnvelopes { envelopes } => {
                if !envelopes.is_empty() {
                    self.emit(ToApp::MailboxEnvelopesReceived(envelopes));
                }
            }
            SyncResponse::CallAck {
                conversation_id,
                active_participants,
            } => {
                let local_peer = self.shared.store.lock().unwrap().device_peer_id();
                let changed = {
                    let mut calls = self.shared.calls.lock().unwrap();
                    merge_roster_participants(
                        &mut calls,
                        &conversation_id,
                        local_peer,
                        active_participants,
                    )
                };
                if changed {
                    self.emit(ToApp::CallParticipantsUpdated { conversation_id });
                }
            }
            SyncResponse::Error { message } => {
                self.emit(ToApp::Error(message));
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
}
