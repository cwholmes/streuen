use std::collections::BTreeMap;
use std::fmt;

use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha512;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use super::{
    HybridKemCiphertext, HybridKemKeypair, HybridKemPublicKey, aead_decrypt, aead_encrypt,
    random_bytes,
};
use crate::dag::ConversationId;
use crate::error::StorageError;
use crate::hash::ContentHash;
use crate::identity::UserId;

/// Tuple `(nonce, salt, ciphertext)` produced by [`ConversationKey::encrypt_with_aad`].
pub type AeadCiphertext = ([u8; 12], [u8; 16], Vec<u8>);

/// Symmetric 256-bit epoch key for end-to-end encrypting a conversation's Merkle DAG payloads.
///
/// Each message derives a unique one-time AES-256-GCM key via HKDF-SHA512 from `secret` + a random
/// per-message 16-byte salt + the block's Additional Authenticated Data (AAD).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct ConversationKey {
    #[zeroize(skip)]
    pub epoch: u64,
    #[zeroize(skip)]
    pub key_id: ContentHash,
    secret: [u8; 32],
}

impl fmt::Debug for ConversationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConversationKey")
            .field("epoch", &self.epoch)
            .field("key_id", &self.key_id)
            .field("secret", &"<redacted>")
            .finish()
    }
}

impl ConversationKey {
    /// Generate a fresh random 256-bit conversation key for `epoch`.
    pub fn generate(epoch: u64) -> Result<Self, StorageError> {
        let secret = random_bytes::<32>()?;
        Ok(Self::from_secret(epoch, secret))
    }

    /// Construct a `ConversationKey` from a 32-byte secret and derive its deterministic `key_id`.
    pub fn from_secret(epoch: u64, secret: [u8; 32]) -> Self {
        let mut id_input = Zeroizing::new(Vec::with_capacity(64));
        id_input.extend_from_slice(b"streuen-conv-key-id-v1");
        id_input.extend_from_slice(&epoch.to_be_bytes());
        id_input.extend_from_slice(&secret);
        let key_id = ContentHash::digest(&id_input);
        Self {
            epoch,
            key_id,
            secret,
        }
    }

    fn derive_message_key(&self, salt: &[u8; 16]) -> Result<Zeroizing<[u8; 32]>, StorageError> {
        let hk = Hkdf::<Sha512>::new(Some(salt), &self.secret);
        let mut info = Vec::with_capacity(32);
        info.extend_from_slice(b"streuen-msg-aead-key-v1");
        info.extend_from_slice(&self.epoch.to_be_bytes());
        let mut msg_key = Zeroizing::new([0u8; 32]);
        hk.expand(&info, &mut *msg_key)
            .map_err(|e| StorageError::Crypto(format!("HKDF message key failed: {e}")))?;
        Ok(msg_key)
    }

    /// Encrypt `plaintext` with AES-256-GCM using a unique per-message derived key and bound `aad`.
    pub fn encrypt_with_aad(
        &self,
        plaintext: &[u8],
        aad: &[u8],
    ) -> Result<AeadCiphertext, StorageError> {
        let salt = random_bytes::<16>()?;
        let msg_key = self.derive_message_key(&salt)?;
        let (nonce, ciphertext) = aead_encrypt(&msg_key, plaintext, aad)?;
        Ok((nonce, salt, ciphertext))
    }

    /// Decrypt `ciphertext` using the per-message `salt`, `nonce`, and bound `aad`.
    pub fn decrypt_with_aad(
        &self,
        nonce: &[u8; 12],
        salt: &[u8; 16],
        ciphertext: &[u8],
        aad: &[u8],
    ) -> Result<Vec<u8>, StorageError> {
        let msg_key = self.derive_message_key(salt)?;
        aead_decrypt(&msg_key, nonce, ciphertext, aad)
    }

    /// Wrap this `ConversationKey` for a specific recipient device using **Hybrid X25519 + ML-KEM-1024**
    /// key encapsulation + **AES-256-GCM**.
    pub fn wrap_for_recipient(
        &self,
        conversation_id: ConversationId,
        sender_user_id: UserId,
        recipient_kem_public: &HybridKemPublicKey,
    ) -> Result<WrappedConversationKey, StorageError> {
        let (raw_wrap_key, kem_ciphertext) = recipient_kem_public.encapsulate()?;
        let wrap_key = Zeroizing::new(raw_wrap_key);
        let aad = wrap_key_aad(&conversation_id, self.epoch, &self.key_id, &sender_user_id);
        let (nonce, encrypted_secret) = aead_encrypt(&wrap_key, &self.secret, &aad)?;

        Ok(WrappedConversationKey {
            conversation_id,
            epoch: self.epoch,
            key_id: self.key_id,
            sender_user_id,
            kem_ciphertext,
            nonce,
            encrypted_secret,
        })
    }
}

fn wrap_key_aad(
    conversation_id: &ConversationId,
    epoch: u64,
    key_id: &ContentHash,
    sender_user_id: &UserId,
) -> Vec<u8> {
    let mut aad = Vec::with_capacity(96);
    aad.extend_from_slice(b"streuen-wrap-conv-key-v1:");
    aad.extend_from_slice(conversation_id.as_str().as_bytes());
    aad.push(b':');
    aad.extend_from_slice(&epoch.to_be_bytes());
    aad.push(b':');
    aad.extend_from_slice(key_id.as_bytes());
    aad.push(b':');
    aad.extend_from_slice(sender_user_id.as_str().as_bytes());
    aad
}

/// Hybrid Post-Quantum wrapped conversation key transmitted over the network.
///
/// Only the target device possessing the matching [`HybridKemKeypair`] (X25519 + ML-KEM-1024)
/// can unwrap the 256-bit conversation key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WrappedConversationKey {
    pub conversation_id: ConversationId,
    pub epoch: u64,
    pub key_id: ContentHash,
    pub sender_user_id: UserId,
    pub kem_ciphertext: HybridKemCiphertext,
    pub nonce: [u8; 12],
    pub encrypted_secret: Vec<u8>,
}

impl WrappedConversationKey {
    /// Decapsulate and decrypt the wrapped [`ConversationKey`].
    pub fn unwrap(&self, recipient_kem: &HybridKemKeypair) -> Result<ConversationKey, StorageError> {
        let wrap_key = Zeroizing::new(recipient_kem.decapsulate(&self.kem_ciphertext)?);
        let aad = wrap_key_aad(
            &self.conversation_id,
            self.epoch,
            &self.key_id,
            &self.sender_user_id,
        );
        let plaintext = Zeroizing::new(aead_decrypt(
            &wrap_key,
            &self.nonce,
            &self.encrypted_secret,
            &aad,
        )?);

        if plaintext.len() != 32 {
            return Err(StorageError::Crypto(
                "unwrapped conversation key must be 32 bytes".into(),
            ));
        }
        let mut secret = [0u8; 32];
        secret.copy_from_slice(&plaintext);

        let key = ConversationKey::from_secret(self.epoch, secret);
        if key.key_id != self.key_id {
            return Err(StorageError::Crypto(
                "unwrapped conversation key_id mismatch".into(),
            ));
        }
        Ok(key)
    }
}

/// All epoch keys retained for a single conversation so historical blocks remain readable
/// after epoch rotations (e.g., on device revocation).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationKeyRing {
    pub active_key_id: ContentHash,
    pub keys: BTreeMap<ContentHash, ConversationKey>,
}

impl ConversationKeyRing {
    /// Create a new key ring containing a freshly generated epoch-0 key.
    pub fn generate_initial() -> Result<Self, StorageError> {
        Ok(Self::from_key(ConversationKey::generate(0)?))
    }

    /// Create a key ring initialized with a single `key`.
    pub fn from_key(key: ConversationKey) -> Self {
        let active_key_id = key.key_id;
        let mut keys = BTreeMap::new();
        keys.insert(active_key_id, key);
        Self {
            active_key_id,
            keys,
        }
    }

    /// Return the currently active conversation key used for outgoing encryption.
    pub fn active(&self) -> Option<&ConversationKey> {
        self.keys.get(&self.active_key_id)
    }

    /// Look up a retained epoch key by its [`ContentHash`] identifier.
    pub fn get(&self, key_id: &ContentHash) -> Option<&ConversationKey> {
        self.keys.get(key_id)
    }

    /// Insert a key into the ring, promoting it to active if its `(epoch, key_id)` is newer.
    pub fn insert(&mut self, key: ConversationKey) {
        let should_promote = self
            .active()
            .is_none_or(|curr| (key.epoch, key.key_id) > (curr.epoch, curr.key_id));
        let id = key.key_id;
        self.keys.insert(id, key);
        if should_promote {
            self.active_key_id = id;
        }
    }

    /// Rotate to a fresh epoch key (`max_epoch + 1`) for Post-Compromise Security.
    pub fn rotate(&mut self) -> Result<ConversationKey, StorageError> {
        let next_epoch = self
            .keys
            .values()
            .map(|k| k.epoch)
            .max()
            .map_or(0, |e| e + 1);
        let new_key = ConversationKey::generate(next_epoch)?;
        let id = new_key.key_id;
        self.keys.insert(id, new_key.clone());
        self.active_key_id = id;
        Ok(new_key)
    }
}
