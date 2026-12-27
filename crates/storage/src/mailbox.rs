use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::crypto::{aead_decrypt, aead_encrypt};
use crate::error::StorageError;
use crate::hash::ContentHash;
use crate::identity::UserId;

/// An end-to-end encrypted message envelope held temporarily by an untrusted Blind Mailbox node
/// when all of a recipient's devices are offline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailboxEnvelope {
    pub id: ContentHash,
    pub recipient_user_id: UserId,
    pub nonce: [u8; 12],
    pub ciphertext: Vec<u8>,
    pub created_at_ms: u64,
}

impl MailboxEnvelope {
    /// Encrypt `plaintext` into a Blind Mailbox envelope addressed to `recipient_user_id`.
    pub fn encrypt(
        recipient_user_id: UserId,
        shared_key: &[u8; 32],
        plaintext: &[u8],
        created_at_ms: u64,
    ) -> Result<Self, StorageError> {
        let (nonce, ciphertext) = aead_encrypt(shared_key, plaintext, &[])?;

        let uid_bytes = recipient_user_id.as_str().as_bytes();
        let mut hash_input =
            Vec::with_capacity(uid_bytes.len() + nonce.len() + ciphertext.len());
        hash_input.extend_from_slice(uid_bytes);
        hash_input.extend_from_slice(&nonce);
        hash_input.extend_from_slice(&ciphertext);
        let id = ContentHash::digest(&hash_input);

        Ok(Self {
            id,
            recipient_user_id,
            nonce,
            ciphertext,
            created_at_ms,
        })
    }

    /// Decrypt the envelope payload using `shared_key`.
    pub fn decrypt(&self, shared_key: &[u8; 32]) -> Result<Vec<u8>, StorageError> {
        aead_decrypt(shared_key, &self.nonce, &self.ciphertext, &[])
    }
}

/// Simple in-memory store for nodes acting as an untrusted Blind Mailbox relay.
#[derive(Clone, Debug, Default)]
pub struct MailboxStore {
    queues: BTreeMap<UserId, Vec<MailboxEnvelope>>,
}

impl MailboxStore {
    /// Create an empty mailbox store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Store an envelope, deduplicating by content hash `id`.
    pub fn store(&mut self, envelope: MailboxEnvelope) {
        let queue = self
            .queues
            .entry(envelope.recipient_user_id.clone())
            .or_default();
        if !queue.iter().any(|e| e.id == envelope.id) {
            queue.push(envelope);
        }
    }

    /// Remove and return all queued envelopes for `recipient`.
    pub fn drain_for(&mut self, recipient: &UserId) -> Vec<MailboxEnvelope> {
        self.queues.remove(recipient).unwrap_or_default()
    }

    /// Return the number of envelopes currently queued for `recipient`.
    pub fn count_for(&self, recipient: &UserId) -> usize {
        self.queues.get(recipient).map_or(0, Vec::len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::SigningKeypair;

    #[test]
    fn blind_mailbox_encrypt_store_and_drain() {
        let bob = UserId::from_root_keypair(&SigningKeypair::generate_ed25519());
        let shared_key = [42u8; 32];
        let env =
            MailboxEnvelope::encrypt(bob.clone(), &shared_key, b"offline message", 5000).unwrap();
        assert_ne!(env.ciphertext, b"offline message");

        let mut store = MailboxStore::new();
        store.store(env.clone());
        store.store(env); // deduplicates
        assert_eq!(store.count_for(&bob), 1);

        let drained = store.drain_for(&bob);
        assert_eq!(drained.len(), 1);
        assert_eq!(drained[0].decrypt(&shared_key).unwrap(), b"offline message");
    }
}
