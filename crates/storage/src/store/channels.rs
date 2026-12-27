use crate::account_state::{AccountStateEntry, AccountStateOp};
use crate::crypto::WrappedConversationKey;
use crate::dag::{ConversationId, ConversationLog, MessageBlock, MessagePayload};
use crate::error::StorageError;
use crate::identity::{IdentityChain, UserId};
use crate::media::{ChannelInfo, ChannelKind};
use crate::now_ms;

use super::LocalStore;

impl LocalStore {
    pub fn all_conversations(&self) -> Vec<ConversationLog> {
        self.state.conversations.values().cloned().collect()
    }

    pub fn conversation(&self, id: &ConversationId) -> Option<&ConversationLog> {
        self.state.conversations.get(id)
    }

    pub fn conversation_mut(&mut self, id: &ConversationId) -> &mut ConversationLog {
        self.state
            .conversations
            .entry(id.clone())
            .or_insert_with(|| ConversationLog::new(id.clone()))
    }

    /// Append a structural (unencrypted) hybrid-signed block (used for Genesis / InviteMember).
    pub fn append_message(
        &mut self,
        conversation_id: ConversationId,
        payload: MessagePayload,
    ) -> Result<MessageBlock, StorageError> {
        let user_id = self.state.identity_chain.user_id.clone();
        let log = self
            .state
            .conversations
            .entry(conversation_id.clone())
            .or_insert_with(|| ConversationLog::new(conversation_id));
        let block = log.append_local_hybrid(
            user_id,
            &self.device_keypair,
            Some(&self.device_pq_signing_keypair),
            now_ms(),
            payload,
        )?;
        self.save()?;
        Ok(block)
    }

    /// Append an **end-to-end encrypted (AES-256-GCM + AAD)** and **hybrid-signed
    /// (Ed25519 + ML-DSA-65)** message block using the conversation's active 256-bit key.
    pub fn append_encrypted_message(
        &mut self,
        conversation_id: ConversationId,
        inner_payload: MessagePayload,
    ) -> Result<MessageBlock, StorageError> {
        let conv_key = self.ensure_conversation_key(&conversation_id)?;
        let user_id = self.state.identity_chain.user_id.clone();
        let log = self
            .state
            .conversations
            .entry(conversation_id.clone())
            .or_insert_with(|| ConversationLog::new(conversation_id));
        let block = log.append_local_encrypted(
            user_id,
            &self.device_keypair,
            Some(&self.device_pq_signing_keypair),
            &conv_key,
            now_ms(),
            &inner_payload,
        )?;
        self.save()?;
        Ok(block)
    }

    /// Return a block with its payload decrypted in memory (if encrypted and key is available).
    pub fn decrypt_block(&self, block: &MessageBlock) -> MessageBlock {
        if !block.is_encrypted() {
            return block.clone();
        }
        let ring = self.state.conversation_keys.get(&block.conversation_id);
        match block.decrypt_payload(ring) {
            Ok(inner_payload) => {
                let mut view = block.clone();
                view.payload = inner_payload;
                view
            }
            Err(_) => block.clone(),
        }
    }

    /// Return ordered blocks for `conversation_id` with encrypted payloads decrypted for display.
    pub fn decrypted_messages_for(&self, conversation_id: &ConversationId) -> Vec<MessageBlock> {
        self.state
            .conversations
            .get(conversation_id)
            .map(|log| {
                log.ordered_blocks()
                    .into_iter()
                    .map(|b| self.decrypt_block(b))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Verify and insert a remote block into memory without immediately saving to disk.
    pub(super) fn insert_remote_block_unsaved(
        &mut self,
        block: MessageBlock,
    ) -> Result<bool, StorageError> {
        let author_chain = self
            .known_identity(&block.author_user_id)
            .cloned()
            .ok_or_else(|| StorageError::UnauthorizedDevice(block.author_device.to_base58()))?;
        let log = self
            .state
            .conversations
            .entry(block.conversation_id.clone())
            .or_insert_with(|| ConversationLog::new(block.conversation_id.clone()));
        log.insert_verified(block, &author_chain)
    }

    pub fn insert_remote_block(&mut self, block: MessageBlock) -> Result<bool, StorageError> {
        let inserted = self.insert_remote_block_unsaved(block)?;
        if inserted {
            self.save()?;
        }
        Ok(inserted)
    }

    /// Create (or join) a text channel, generating its initial 256-bit E2EE conversation key,
    /// appending a hybrid-signed Genesis block, and recording `JoinChannel` in `AccountStateLog`.
    pub fn create_channel(
        &mut self,
        raw_name: String,
    ) -> Result<(ConversationId, MessageBlock), StorageError> {
        self.create_channel_with_kind(raw_name, ChannelKind::Text)
    }

    /// Create (or join) a Text, Voice, or Video channel.
    pub fn create_channel_with_kind(
        &mut self,
        raw_name: String,
        kind: ChannelKind,
    ) -> Result<(ConversationId, MessageBlock), StorageError> {
        let clean = raw_name.trim().trim_start_matches('#').trim().to_string();
        let name = if clean.is_empty() {
            match kind {
                ChannelKind::Text => "general".to_string(),
                ChannelKind::Voice => "voice-lounge".to_string(),
                ChannelKind::Video => "video-room".to_string(),
            }
        } else {
            clean
        };
        let conv_id = ConversationId::channel_with_kind(&name.to_lowercase(), kind);
        let local_uid = self.state.identity_chain.user_id.clone();

        let _ = self.ensure_conversation_key(&conv_id)?;

        let existing_first = self
            .state
            .conversations
            .get(&conv_id)
            .and_then(|c| c.ordered_blocks().first().cloned().cloned());

        let persisted_kind = kind.to_persisted_opt();

        let block = if let Some(b) = existing_first {
            b
        } else {
            self.append_message(
                conv_id.clone(),
                MessagePayload::Genesis {
                    title: Some(name.clone()),
                    participants: vec![local_uid],
                    channel_kind: persisted_kind,
                },
            )?
        };

        self.append_account_op(AccountStateOp::JoinChannel {
            conversation_id: conv_id.clone(),
            name,
            kind: persisted_kind,
            joined_at_ms: now_ms(),
        })?;

        Ok((conv_id, block))
    }

    pub fn channel_kind(&self, conversation_id: &ConversationId) -> ChannelKind {
        if let Some(kind) = self.account_state_view().channel_kinds.get(conversation_id) {
            return *kind;
        }
        if let Some(log) = self.state.conversations.get(conversation_id) {
            return log.channel_kind();
        }
        conversation_id.channel_kind().unwrap_or(ChannelKind::Text)
    }

    pub fn channels_with_kind(&self) -> Vec<ChannelInfo> {
        self.account_state_view().channel_infos()
    }

    pub fn leave_channel(
        &mut self,
        conversation_id: ConversationId,
    ) -> Result<AccountStateEntry, StorageError> {
        self.append_account_op(AccountStateOp::LeaveChannel {
            conversation_id,
            left_at_ms: now_ms(),
        })
    }

    pub fn invite_to_channel(
        &mut self,
        conversation_id: &ConversationId,
        channel_name: String,
        invitee: UserId,
    ) -> Result<MessageBlock, StorageError> {
        let _ = self.ensure_conversation_key(conversation_id)?;
        let persisted_kind = self.channel_kind(conversation_id).to_persisted_opt();
        self.append_message(
            conversation_id.clone(),
            MessagePayload::InviteMember {
                user_id: invitee,
                channel_name,
                channel_kind: persisted_kind,
            },
        )
    }

    /// Verify and accept an inbound channel invitation, unwrapping its Hybrid PQ wrapped key(s),
    /// importing verified blocks, and joining the channel in `AccountStateLog`.
    #[allow(clippy::too_many_arguments)]
    pub fn accept_channel_invite(
        &mut self,
        conversation_id: ConversationId,
        channel_name: String,
        inviter_chain: IdentityChain,
        wrapped_keys: Vec<WrappedConversationKey>,
        blocks: Vec<MessageBlock>,
        author_chains: Vec<IdentityChain>,
    ) -> Result<usize, StorageError> {
        self.accept_channel_invite_with_kind(
            conversation_id,
            channel_name,
            None,
            inviter_chain,
            wrapped_keys,
            blocks,
            author_chains,
        )
    }

    /// Verify and accept an inbound channel invitation with an explicit optional `ChannelKind`,
    /// batching all state mutations into a single atomic persistence write.
    #[allow(clippy::too_many_arguments)]
    pub fn accept_channel_invite_with_kind(
        &mut self,
        conversation_id: ConversationId,
        channel_name: String,
        channel_kind: Option<ChannelKind>,
        inviter_chain: IdentityChain,
        wrapped_keys: Vec<WrappedConversationKey>,
        blocks: Vec<MessageBlock>,
        author_chains: Vec<IdentityChain>,
    ) -> Result<usize, StorageError> {
        self.upsert_identity_chain_unsaved(inviter_chain)?;
        for chain in author_chains {
            let _ = self.upsert_identity_chain_unsaved(chain);
        }
        for wrapped in wrapped_keys {
            let _ = self.unwrap_and_store_conversation_key_unsaved(&wrapped);
        }

        let mut added = 0usize;
        for block in blocks {
            if let Ok(true) = self.insert_remote_block_unsaved(block) {
                added += 1;
            }
        }

        let resolved_kind = channel_kind
            .or_else(|| {
                self.state
                    .conversations
                    .get(&conversation_id)
                    .map(|l| l.channel_kind())
            })
            .or_else(|| conversation_id.channel_kind())
            .unwrap_or(ChannelKind::Text);

        self.append_account_op(AccountStateOp::JoinChannel {
            conversation_id,
            name: channel_name,
            kind: resolved_kind.to_persisted_opt(),
            joined_at_ms: now_ms(),
        })?;

        Ok(added)
    }

    pub fn channel_participants(&self, conversation_id: &ConversationId) -> Vec<UserId> {
        self.state
            .conversations
            .get(conversation_id)
            .map(|c| c.participants())
            .unwrap_or_default()
    }
}
