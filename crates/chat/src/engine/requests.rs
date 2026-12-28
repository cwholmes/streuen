//! Inbound [`SyncRequest`] handling for [`EngineState`].

use std::collections::HashSet;

use streuen_storage::{
    ConversationId, IdentityChain, MessageBlock, PeerId, WrappedConversationKey, now_ms,
};

use super::EngineState;
use super::sync::{
    chains_for_blocks, lookup_peer_kem, merge_roster_participants, wrap_conv_keys_for_peer,
};
use crate::app::ToApp;
use crate::call::{CallParticipant, CallParticipantWire, CallSignalAction, MediaFrameWire};
use crate::network::RequestId;
use crate::protocol::{SyncRequest, SyncResponse};

struct SiblingChannelDelivery {
    sibling: PeerId,
    blocks: Vec<MessageBlock>,
    author_chains: Vec<IdentityChain>,
    wrapped_keys: Vec<WrappedConversationKey>,
}

impl EngineState {
    pub(super) fn handle_sync_request(
        &mut self,
        peer: PeerId,
        request_id: RequestId,
        request: SyncRequest,
    ) {
        let response = match request {
            SyncRequest::ExchangeIdentity {
                chain,
                display_name,
                sender_kem_public,
            } => match self.apply_peer_identity(peer, chain, display_name, sender_kem_public) {
                Ok((local_chain, local_name, local_kem)) => SyncResponse::IdentityAck {
                    chain: local_chain,
                    display_name: Some(local_name),
                    sender_kem_public: Some(local_kem),
                },
                Err(err) => SyncResponse::Error {
                    message: err.to_string(),
                },
            },
            SyncRequest::AnnounceProfile { display_name, .. } => {
                let updated = {
                    let mut store = self.shared.store.lock().unwrap();
                    store
                        .user_id_for_device(&peer)
                        .and_then(|uid| store.update_peer_display_name(uid, display_name).ok())
                        .unwrap_or(false)
                };
                if updated {
                    self.emit(ToApp::AccountStateSynced);
                    self.push_account_state_to_siblings();
                }
                SyncResponse::ProfileAck
            }
            SyncRequest::PushBlocks {
                conversation_id,
                blocks,
                author_chains,
                wrapped_keys,
            } => {
                let outcome = self.ingest_remote_blocks(
                    peer,
                    &conversation_id,
                    blocks,
                    author_chains,
                    wrapped_keys,
                    false,
                );
                SyncResponse::BlocksAck {
                    conversation_id,
                    accepted: outcome.accepted_count,
                    missing: outcome.missing,
                }
            }
            SyncRequest::SyncHeads {
                conversation_id,
                heads,
            } => {
                let (local_heads, missing_from_local) = {
                    let store = self.shared.store.lock().unwrap();
                    match store.conversation(&conversation_id) {
                        Some(log) => (log.heads(), log.missing_hashes(&heads)),
                        None => (Vec::new(), heads),
                    }
                };
                if !missing_from_local.is_empty() {
                    self.send_request(
                        peer,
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
                    let store = self.shared.store.lock().unwrap();
                    let blocks = store
                        .conversation(&conversation_id)
                        .map(|c| c.blocks_for_hashes(&hashes))
                        .unwrap_or_default();
                    let chains = chains_for_blocks(&store, &blocks);
                    let wrapped = wrap_conv_keys_for_peer(
                        &store,
                        &self.peer_kem_cache,
                        &conversation_id,
                        &peer,
                    );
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
                    let mut store = self.shared.store.lock().unwrap();
                    for wk in wrapped_keys {
                        let cid = wk.conversation_id.clone();
                        if store.unwrap_and_store_conversation_key(&wk).is_ok() {
                            accepted += 1;
                            touched_convs.insert(cid);
                        }
                    }
                    if accepted > 0 {
                        self.shared.media_keys.sync_from_store(&store);
                    }
                }
                for cid in touched_convs {
                    self.emit(ToApp::HistorySynced {
                        conversation_id: cid,
                        added_blocks: 0,
                    });
                }
                SyncResponse::KeysAck { accepted }
            }
            SyncRequest::RequestConversationKey {
                conversation_id,
                key_id,
                requester_kem_public,
            } => {
                if let Some(ref kem) = requester_kem_public {
                    self.peer_kem_cache.insert(peer, kem.clone());
                }
                let wrapped_keys = {
                    let store = self.shared.store.lock().unwrap();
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
                        let kem_opt = lookup_peer_kem(&store, &self.peer_kem_cache, &peer)
                            .or(requester_kem_public);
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
                let is_sibling = self
                    .shared
                    .store
                    .lock()
                    .unwrap()
                    .identity_chain()
                    .is_device_authorized(&peer);
                if !is_sibling {
                    SyncResponse::Error {
                        message: "account state sync is restricted to authorized sibling devices"
                            .into(),
                    }
                } else {
                    let (local_heads, missing_from_local) = {
                        let store = self.shared.store.lock().unwrap();
                        let log = store.account_state();
                        (log.heads(), log.missing_hashes(&heads))
                    };
                    if !missing_from_local.is_empty() {
                        self.send_request(
                            peer,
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
                let store = self.shared.store.lock().unwrap();
                if !store.identity_chain().is_device_authorized(&peer) {
                    SyncResponse::Error {
                        message: "unauthorized device".into(),
                    }
                } else {
                    SyncResponse::AccountEntries {
                        entries: store.account_state().entries_for_hashes(&hashes),
                    }
                }
            }
            SyncRequest::PushAccountEntries { entries } => {
                let mut accepted = 0usize;
                {
                    let mut store = self.shared.store.lock().unwrap();
                    if store.identity_chain().is_device_authorized(&peer) {
                        for entry in entries {
                            if let Ok(true) = store.insert_remote_account_entry(entry) {
                                accepted += 1;
                            }
                        }
                    }
                }
                if accepted > 0 {
                    self.emit(ToApp::AccountStateSynced);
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
            } => self.handle_pair_device_request(
                peer,
                pairing_secret,
                new_device_peer_id,
                new_device_public_key,
                new_device_pq_signing_key,
                new_device_kem_key,
                device_name,
            ),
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
                    let mut store = self.shared.store.lock().unwrap();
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
                        self.shared.media_keys.sync_from_store(&store);
                    }
                    r
                };
                match res {
                    Ok(_added) => {
                        let resolved_kind = self
                            .shared
                            .store
                            .lock()
                            .unwrap()
                            .channel_kind(&conversation_id);
                        self.emit(ToApp::ChannelInvited {
                            conversation_id: conversation_id.clone(),
                            channel_name,
                            channel_kind: resolved_kind,
                            inviter_user_id,
                        });
                        self.emit(ToApp::AccountStateSynced);

                        let sibling_deliveries: Vec<SiblingChannelDelivery> = {
                            let store = self.shared.store.lock().unwrap();
                            let blocks: Vec<MessageBlock> = store
                                .conversation(&conversation_id)
                                .map(|c| c.ordered_blocks().into_iter().cloned().collect())
                                .unwrap_or_default();
                            let chains = chains_for_blocks(&store, &blocks);
                            store
                                .sibling_device_peer_ids()
                                .into_iter()
                                .filter(|s| self.connected_peers.contains(s) && *s != peer)
                                .map(|sibling| {
                                    let wrapped_keys = wrap_conv_keys_for_peer(
                                        &store,
                                        &self.peer_kem_cache,
                                        &conversation_id,
                                        &sibling,
                                    );
                                    SiblingChannelDelivery {
                                        sibling,
                                        blocks: blocks.clone(),
                                        author_chains: chains.clone(),
                                        wrapped_keys,
                                    }
                                })
                                .collect()
                        };
                        for delivery in sibling_deliveries {
                            if !delivery.wrapped_keys.is_empty() {
                                self.send_request(
                                    delivery.sibling,
                                    SyncRequest::DeliverConversationKeys {
                                        wrapped_keys: delivery.wrapped_keys.clone(),
                                    },
                                );
                            }
                            if !delivery.blocks.is_empty() {
                                self.send_request(
                                    delivery.sibling,
                                    SyncRequest::PushBlocks {
                                        conversation_id: conversation_id.clone(),
                                        blocks: delivery.blocks,
                                        author_chains: delivery.author_chains,
                                        wrapped_keys: delivery.wrapped_keys,
                                    },
                                );
                            }
                        }
                        self.push_account_state_to_siblings();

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
            } => self.handle_call_signal_request(peer, conversation_id, action),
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
                self.media_plane.inject_legacy_frame(peer, frame);
                SyncResponse::MediaAck
            }
            SyncRequest::StoreMailboxEnvelope { envelope } => {
                self.shared.mailbox.lock().unwrap().store(envelope);
                SyncResponse::MailboxStored
            }
            SyncRequest::FetchMailboxEnvelopes { recipient_user_id } => {
                let envelopes = self
                    .shared
                    .mailbox
                    .lock()
                    .unwrap()
                    .drain_for(&recipient_user_id);
                SyncResponse::MailboxEnvelopes { envelopes }
            }
        };

        self.send_response(request_id, response);
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_pair_device_request(
        &mut self,
        peer: PeerId,
        pairing_secret: [u8; 32],
        new_device_peer_id: PeerId,
        new_device_public_key: Vec<u8>,
        new_device_pq_signing_key: Option<streuen_storage::PqSigningPublicKey>,
        new_device_kem_key: Option<streuen_storage::HybridKemPublicKey>,
        device_name: String,
    ) -> SyncResponse {
        let valid = {
            let mut active = self.shared.active_pairing.lock().unwrap();
            match active.as_ref() {
                Some(p) if p.secret == pairing_secret && now_ms() <= p.expires_at_ms => {
                    *active = None;
                    true
                }
                _ => false,
            }
        };

        if !valid {
            return SyncResponse::PairRejected {
                reason: "invalid or expired pairing secret".into(),
            };
        }

        let result = {
            let mut store = self.shared.store.lock().unwrap();
            let kem_for_wrap = new_device_kem_key.clone();
            store
                .authorize_new_device(
                    &new_device_public_key,
                    new_device_pq_signing_key,
                    new_device_kem_key,
                    device_name,
                )
                .and_then(|chain| {
                    self.shared.media_keys.sync_from_store(&store);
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
                if let Some(kem) = identity_chain.device_kem_public_key(&new_device_peer_id) {
                    self.peer_kem_cache.insert(new_device_peer_id, kem);
                }
                self.emit(ToApp::DevicePaired {
                    user_id: identity_chain.user_id.clone(),
                    device_peer_id: new_device_peer_id,
                });
                let (display_name, my_kem) = {
                    let store = self.shared.store.lock().unwrap();
                    (
                        store.display_name(),
                        store.device_hybrid_kem_public_key().clone(),
                    )
                };
                for &other_peer in &self.connected_peers {
                    if other_peer != peer {
                        self.send_request(
                            other_peer,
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

    fn handle_call_signal_request(
        &mut self,
        peer: PeerId,
        conversation_id: ConversationId,
        action: CallSignalAction,
    ) -> SyncResponse {
        let (local_peer, sender_uid, sender_name) = {
            let store = self.shared.store.lock().unwrap();
            let local = store.device_peer_id();
            let uid = store.user_id_for_device(&peer);
            let name = uid
                .as_ref()
                .and_then(|u| store.known_display_names().get(u).cloned())
                .or_else(|| uid.as_ref().map(streuen_storage::UserId::short))
                .unwrap_or_else(|| peer.to_base58().chars().take(10).collect());
            (local, uid, name)
        };

        let mut changed = false;
        let mut relay_roster_sync = false;
        let mut peer_left = false;
        let active_participants: Vec<CallParticipantWire> = {
            let mut calls = self.shared.calls.lock().unwrap();
            let ts = now_ms();
            match action {
                CallSignalAction::Join {
                    muted,
                    deafened,
                    video_enabled,
                    direct_peers,
                    screen_sharing,
                    screen_share_audio,
                    screen_share_label,
                    watching_screen_shares,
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
                                screen_sharing,
                                screen_share_audio,
                                screen_share_label,
                                watching_screen_shares,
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
                    peer_left = true;
                }
                CallSignalAction::StateUpdate {
                    muted,
                    deafened,
                    video_enabled,
                    speaking,
                    audio_level,
                    direct_peers,
                    screen_sharing,
                    screen_share_audio,
                    screen_share_label,
                    watching_screen_shares,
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
                                screen_sharing,
                                screen_share_audio,
                                screen_share_label,
                                watching_screen_shares,
                            },
                        );
                        changed = true;
                        relay_roster_sync = true;
                    }
                }
                CallSignalAction::RosterSync { participants } => {
                    changed = merge_roster_participants(
                        &mut calls,
                        &conversation_id,
                        local_peer,
                        participants,
                    );
                }
                CallSignalAction::QueryState => {}
            }
            calls
                .participants_for(&conversation_id)
                .into_iter()
                .map(CallParticipantWire::from)
                .collect()
        };

        if peer_left {
            self.shared.audio_mixer.lock().unwrap().remove_peer(&peer);
            self.media_plane.peer_disconnected(peer);
        }

        if relay_roster_sync && active_participants.len() > 1 {
            let notify_peers: Vec<PeerId> = active_participants
                .iter()
                .map(|p| p.device_peer_id)
                .filter(|pid| *pid != local_peer && *pid != peer && self.connected_peers.contains(pid))
                .collect();
            for target in notify_peers {
                self.send_request(
                    target,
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
            self.emit(ToApp::CallParticipantsUpdated {
                conversation_id: conversation_id.clone(),
            });
        }

        SyncResponse::CallAck {
            conversation_id,
            active_participants,
        }
    }
}
