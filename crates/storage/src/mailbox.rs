use std::collections::BTreeMap;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use serde::{Deserialize, Serialize};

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
    pub fn encrypt(
        recipient_user_id: UserId,
        shared_key: &[u8; 32],
        plaintext: &[u8],
        created_at_ms: u64,
    ) -> Result<Self, StorageError> {
        let mut nonce = [0u8; 12];
        getrandom::fill(&mut nonce)
            .map_err(|e| StorageError::Crypto(format!("rng failed: {e}")))?;
        let cipher = Aes256Gcm::new_from_slice(shared_key)
            .map_err(|e| StorageError::Crypto(e.to_string()))?;
        let ciphertext = cipher
            .encrypt(Nonce::from_slice(&nonce), plaintext)
            .map_err(|e| StorageError::Crypto(e.to_string()))?;

        let mut hash_input = Vec::with_capacity(nonce.len() + ciphertext.len() + 8);
        hash_input.extend_from_slice(recipient_user_id.as_str().as_bytes());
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

    pub fn decrypt(&self, shared_key: &[u8; 32]) -> Result<Vec<u8>, StorageError> {
        let cipher = Aes256Gcm::new_from_slice(shared_key)
            .map_err(|e| StorageError::Crypto(e.to_string()))?;
        cipher
            .decrypt(Nonce::from_slice(&self.nonce), self.ciphertext.as_ref())
            .map_err(|e| StorageError::Crypto(e.to_string()))
    }
}

/// Simple in-memory store for nodes acting as an untrusted Blind Mailbox relay.
#[derive(Clone, Debug, Default)]
pub struct MailboxStore {
    queues: BTreeMap<UserId, Vec<MailboxEnvelope>>,
}

impl MailboxStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn store(&mut self, envelope: MailboxEnvelope) {
        let queue = self
            .queues
            .entry(envelope.recipient_user_id.clone())
            .or_default();
        if !queue.iter().any(|e| e.id == envelope.id) {
            queue.push(envelope);
        }
    }

    pub fn drain_for(&mut self, recipient: &UserId) -> Vec<MailboxEnvelope> {
        self.queues.remove(recipient).unwrap_or_default()
    }

    pub fn count_for(&self, recipient: &UserId) -> usize {
        self.queues.get(recipient).map(|q| q.len()).unwrap_or(0)
    }
}
