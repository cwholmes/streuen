use std::collections::{BTreeMap, BTreeSet};

use crate::crypto::{
    ConversationKey, ConversationKeyRing, HybridKemPublicKey, WrappedConversationKey,
};
use crate::dag::{ConversationId, MessagePayload};
use crate::error::StorageError;
use crate::hash::ContentHash;

use super::LocalStore;

/// Tuple `(epoch, key_id, nonce, salt, ciphertext)` produced by [`LocalStore::encrypt_media_frame`].
pub type EncryptedMediaFrame = (u64, ContentHash, [u8; 12], [u8; 16], Vec<u8>);

impl LocalStore {
    /// Encrypt a real-time audio or video frame under the conversation's active post-quantum
    /// `ConversationKey` using AES-256-GCM + HKDF-SHA512 with bound `aad`.
    pub fn encrypt_media_frame(
        &mut self,
        conversation_id: &ConversationId,
        plaintext: &[u8],
        aad: &[u8],
    ) -> Result<EncryptedMediaFrame, StorageError> {
        let key = self.ensure_conversation_key(conversation_id)?;
        let (nonce, salt, ciphertext) = key.encrypt_with_aad(plaintext, aad)?;
        Ok((key.epoch, key.key_id, nonce, salt, ciphertext))
    }

    /// Decrypt an inbound real-time audio or video frame using the conversation's `ConversationKeyRing`.
    pub fn decrypt_media_frame(
        &self,
        conversation_id: &ConversationId,
        key_id: &ContentHash,
        nonce: &[u8; 12],
        salt: &[u8; 16],
        ciphertext: &[u8],
        aad: &[u8],
    ) -> Result<Vec<u8>, StorageError> {
        let ring = self.state.conversation_keys.get(conversation_id).ok_or_else(|| {
            StorageError::Crypto(format!("missing conversation key ring for {conversation_id}"))
        })?;
        let key = ring.get(key_id).ok_or_else(|| {
            StorageError::Crypto(format!("missing conversation key {}", key_id.short()))
        })?;
        key.decrypt_with_aad(nonce, salt, ciphertext, aad)
    }

    /// Ensure a `ConversationKeyRing` exists for `conversation_id`, generating a fresh 256-bit key if new.
    pub fn ensure_conversation_key(
        &mut self,
        conversation_id: &ConversationId,
    ) -> Result<ConversationKey, StorageError> {
        if let Some(key) = self
            .state
            .conversation_keys
            .get(conversation_id)
            .and_then(|r| r.active())
            .cloned()
        {
            return Ok(key);
        }
        let active = ConversationKey::generate(0)?;
        self.state.conversation_keys.insert(
            conversation_id.clone(),
            ConversationKeyRing::from_key(active.clone()),
        );
        self.save()?;
        Ok(active)
    }

    pub fn conversation_key_ring(
        &self,
        conversation_id: &ConversationId,
    ) -> Option<&ConversationKeyRing> {
        self.state.conversation_keys.get(conversation_id)
    }

    /// Snapshot all local conversation key rings (used to populate the `RwLock` media key cache).
    pub fn all_conversation_keys(&self) -> BTreeMap<ConversationId, ConversationKeyRing> {
        self.state.conversation_keys.clone()
    }

    /// Return any encryption `key_id`s referenced by encrypted blocks in `conversation_id`
    /// that are not yet present in our local `ConversationKeyRing`.
    pub fn missing_key_ids(&self, conversation_id: &ConversationId) -> Vec<ContentHash> {
        let Some(log) = self.state.conversations.get(conversation_id) else {
            return Vec::new();
        };
        let ring = self.state.conversation_keys.get(conversation_id);
        let mut missing = BTreeSet::new();
        for block in log.blocks.values() {
            if let MessagePayload::Encrypted { key_id, .. } = &block.payload
                && ring.and_then(|r| r.get(key_id)).is_none()
            {
                missing.insert(*key_id);
            }
        }
        missing.into_iter().collect()
    }

    /// Return `(conversation_id, key_id)` pairs for every encrypted block across all local
    /// conversations whose decryption key is still missing.
    pub fn all_missing_keys(&self) -> Vec<(ConversationId, ContentHash)> {
        let mut out = Vec::new();
        for conv_id in self.state.conversations.keys() {
            for key_id in self.missing_key_ids(conv_id) {
                out.push((conv_id.clone(), key_id));
            }
        }
        out
    }

    /// Wrap a specific `key_id` (or all retained keys for `conversation_id` if `key_id` is None)
    /// to a recipient device's Hybrid X25519 + ML-KEM-1024 public key.
    pub fn wrap_conversation_keys_for_kem(
        &self,
        conversation_id: &ConversationId,
        key_id: Option<&ContentHash>,
        recipient_kem_public: &HybridKemPublicKey,
    ) -> Result<Vec<WrappedConversationKey>, StorageError> {
        let Some(ring) = self.state.conversation_keys.get(conversation_id) else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        if let Some(kid) = key_id {
            if let Some(key) = ring.get(kid) {
                out.push(key.wrap_for_recipient(
                    conversation_id.clone(),
                    self.user_id().clone(),
                    recipient_kem_public,
                )?);
            }
        } else {
            for key in ring.keys.values() {
                out.push(key.wrap_for_recipient(
                    conversation_id.clone(),
                    self.user_id().clone(),
                    recipient_kem_public,
                )?);
            }
        }
        Ok(out)
    }

    /// Wrap the active key of `conversation_id` to a specific recipient device's Hybrid KEM public key.
    pub fn wrap_conversation_key_for_kem(
        &self,
        conversation_id: &ConversationId,
        recipient_kem_public: &HybridKemPublicKey,
    ) -> Result<Option<WrappedConversationKey>, StorageError> {
        let Some(active) = self
            .state
            .conversation_keys
            .get(conversation_id)
            .and_then(|r| r.active())
        else {
            return Ok(None);
        };
        let wrapped = active.wrap_for_recipient(
            conversation_id.clone(),
            self.user_id().clone(),
            recipient_kem_public,
        )?;
        Ok(Some(wrapped))
    }

    /// Wrap ALL retained epoch keys across all conversations for a newly paired sibling device
    /// using **Hybrid X25519 + ML-KEM-1024**.
    pub fn export_wrapped_keys_for_device(
        &self,
        recipient_kem_public: &HybridKemPublicKey,
    ) -> Result<Vec<WrappedConversationKey>, StorageError> {
        let mut out = Vec::new();
        for (conv_id, ring) in &self.state.conversation_keys {
            for key in ring.keys.values() {
                out.push(key.wrap_for_recipient(
                    conv_id.clone(),
                    self.user_id().clone(),
                    recipient_kem_public,
                )?);
            }
        }
        Ok(out)
    }

    /// Decapsulate a `WrappedConversationKey` and store it in memory without saving to disk.
    pub(super) fn unwrap_and_store_conversation_key_unsaved(
        &mut self,
        wrapped: &WrappedConversationKey,
    ) -> Result<ConversationKey, StorageError> {
        let key = wrapped.unwrap(&self.device_hybrid_kem_keypair)?;
        self.state
            .conversation_keys
            .entry(wrapped.conversation_id.clone())
            .and_modify(|ring| ring.insert(key.clone()))
            .or_insert_with(|| ConversationKeyRing::from_key(key.clone()));
        Ok(key)
    }

    /// Decapsulate a `WrappedConversationKey` using our local `HybridKemKeypair` and store it.
    pub fn unwrap_and_store_conversation_key(
        &mut self,
        wrapped: &WrappedConversationKey,
    ) -> Result<ConversationKey, StorageError> {
        let key = self.unwrap_and_store_conversation_key_unsaved(wrapped)?;
        self.save()?;
        Ok(key)
    }
}
