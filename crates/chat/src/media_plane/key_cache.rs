use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use streuen_storage::{
    ContentHash, ConversationId, ConversationKeyRing, EncryptedMediaFrame, LocalStore, PeerId,
    UserId,
};

#[derive(Default)]
struct MediaKeyCacheInner {
    key_rings: HashMap<ConversationId, ConversationKeyRing>,
    device_users: HashMap<PeerId, UserId>,
}

/// Read-optimized cache of conversation symmetric key rings and authorized device mappings.
///
/// Allows the independent Audio and Video event loops to encrypt, decrypt, and authorize
/// real-time frames under a fast `RwLock` read lock without ever blocking on `Mutex<LocalStore>`
/// or synchronous `FileStorage::save()` disk writes.
#[derive(Clone, Default)]
pub struct MediaKeyCache {
    inner: Arc<RwLock<MediaKeyCacheInner>>,
}

impl MediaKeyCache {
    pub fn from_store(store: &LocalStore) -> Self {
        let cache = Self::default();
        cache.sync_from_store(store);
        cache
    }

    /// Refresh cached conversation key rings and authorized `PeerId -> UserId` mappings
    /// from `LocalStore` (called only on control-plane key/identity mutations).
    pub fn sync_from_store(&self, store: &LocalStore) {
        let key_rings: HashMap<ConversationId, ConversationKeyRing> =
            store.all_conversation_keys().into_iter().collect();
        let device_users: HashMap<PeerId, UserId> =
            store.all_authorized_device_users().into_iter().collect();

        let mut guard = self.inner.write().unwrap();
        guard.key_rings = key_rings;
        guard.device_users = device_users;
    }

    pub fn user_id_for_device(&self, peer_id: &PeerId) -> Option<UserId> {
        self.inner.read().unwrap().device_users.get(peer_id).cloned()
    }

    pub fn encrypt_frame(
        &self,
        conversation_id: &ConversationId,
        plaintext: &[u8],
        aad: &[u8],
    ) -> Option<Result<EncryptedMediaFrame, String>> {
        let key = {
            let guard = self.inner.read().unwrap();
            guard
                .key_rings
                .get(conversation_id)
                .and_then(|ring| ring.active())
                .cloned()?
        };
        Some(
            key.encrypt_with_aad(plaintext, aad)
                .map(|(nonce, salt, ct)| (key.epoch, key.key_id, nonce, salt, ct))
                .map_err(|e| e.to_string()),
        )
    }

    pub fn decrypt_frame(
        &self,
        conversation_id: &ConversationId,
        key_id: &ContentHash,
        nonce: &[u8; 12],
        salt: &[u8; 16],
        ciphertext: &[u8],
        aad: &[u8],
    ) -> Result<Vec<u8>, String> {
        let key = {
            let guard = self.inner.read().unwrap();
            let ring = guard
                .key_rings
                .get(conversation_id)
                .ok_or_else(|| format!("missing conversation key ring for {conversation_id}"))?;
            ring.get(key_id)
                .cloned()
                .ok_or_else(|| format!("missing conversation key {}", key_id.short()))?
        };
        key.decrypt_with_aad(nonce, salt, ciphertext, aad)
            .map_err(|e| e.to_string())
    }
}
