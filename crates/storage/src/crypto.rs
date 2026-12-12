use std::collections::BTreeMap;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use fips203::ml_kem_1024;
use fips203::traits::{Decaps, Encaps, KeyGen as KemKeyGen, SerDes as KemSerDes};
use fips204::ml_dsa_65;
use fips204::traits::{KeyGen as DsaKeyGen, SerDes as DsaSerDes, Signer, Verifier};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha512;
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret as X25519StaticSecret};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::dag::ConversationId;
use crate::error::StorageError;
use crate::hash::ContentHash;
use crate::identity::UserId;

/// Domain-separation context string passed to NIST FIPS 204 ML-DSA-65 sign/verify.
const PQ_SIG_CONTEXT: &[u8] = b"streuen-ml-dsa-65-v1";

/// Cross-platform cryptographically secure RNG backed by `getrandom` (works on native & `wasm32`).
pub struct GetRandomRng;

impl fips203::RngCore for GetRandomRng {
    fn next_u32(&mut self) -> u32 {
        let mut buf = [0u8; 4];
        self.fill_bytes(&mut buf);
        u32::from_le_bytes(buf)
    }

    fn next_u64(&mut self) -> u64 {
        let mut buf = [0u8; 8];
        self.fill_bytes(&mut buf);
        u64::from_le_bytes(buf)
    }

    fn fill_bytes(&mut self, dest: &mut [u8]) {
        getrandom::fill(dest).expect("CSPRNG failure");
    }

    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), fips203::RngError> {
        getrandom::fill(dest).map_err(|_| {
            fips203::RngError::from(std::num::NonZeroU32::new(fips203::RngError::CUSTOM_START).unwrap())
        })
    }
}

impl fips203::CryptoRng for GetRandomRng {}

/// Public half of a **Hybrid Post-Quantum Key Encapsulation** keypair:
/// classical **X25519** + NIST FIPS 203 **ML-KEM-1024**.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HybridKemPublicKey {
    pub x25519_public: [u8; 32],
    pub ml_kem_public: Vec<u8>,
}

/// Ciphertext produced by encapsulating a shared secret to a `HybridKemPublicKey`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HybridKemCiphertext {
    pub ephemeral_x25519_public: [u8; 32],
    pub ml_kem_ciphertext: Vec<u8>,
}

/// Secret + Public keypair for Hybrid X25519 + ML-KEM-1024 key encapsulation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct HybridKemKeypair {
    x25519_secret: [u8; 32],
    ml_kem_secret: Vec<u8>,
    #[zeroize(skip)]
    pub public: HybridKemPublicKey,
}

fn combine_hybrid_secrets(
    ss_x25519: &[u8; 32],
    ss_mlkem: &[u8; 32],
    eph_x25519_pk: &[u8; 32],
    recipient_x25519_pk: &[u8; 32],
    mlkem_ct: &[u8],
) -> Result<[u8; 32], StorageError> {
    let mut ikm = [0u8; 64];
    ikm[..32].copy_from_slice(ss_x25519);
    ikm[32..].copy_from_slice(ss_mlkem);

    let ct_hash = ContentHash::digest(mlkem_ct);
    let mut info = Vec::with_capacity(32 + 32 + 32 + 32);
    info.extend_from_slice(b"streuen-hybrid-kem-v1");
    info.extend_from_slice(eph_x25519_pk);
    info.extend_from_slice(recipient_x25519_pk);
    info.extend_from_slice(ct_hash.as_bytes());

    let hk = Hkdf::<Sha512>::new(Some(b"streuen-x25519-mlkem1024-salt-v1"), &ikm);
    let mut okm = [0u8; 32];
    hk.expand(&info, &mut okm)
        .map_err(|e| StorageError::Crypto(format!("HKDF expand failed: {e}")))?;
    ikm.zeroize();
    Ok(okm)
}

impl HybridKemKeypair {
    pub fn generate() -> Result<Self, StorageError> {
        let mut x_secret_bytes = [0u8; 32];
        getrandom::fill(&mut x_secret_bytes)
            .map_err(|e| StorageError::Crypto(format!("rng failed: {e}")))?;
        let x_secret = X25519StaticSecret::from(x_secret_bytes);
        let x_public = X25519PublicKey::from(&x_secret);

        let mut rng = GetRandomRng;
        let (ek, dk) = ml_kem_1024::KG::try_keygen_with_rng(&mut rng)
            .map_err(|e| StorageError::Crypto(format!("ML-KEM-1024 keygen failed: {e}")))?;

        Ok(Self {
            x25519_secret: x_secret.to_bytes(),
            ml_kem_secret: dk.into_bytes().to_vec(),
            public: HybridKemPublicKey {
                x25519_public: x_public.to_bytes(),
                ml_kem_public: ek.into_bytes().to_vec(),
            },
        })
    }

    pub fn decapsulate(&self, ct: &HybridKemCiphertext) -> Result<[u8; 32], StorageError> {
        let x_secret = X25519StaticSecret::from(self.x25519_secret);
        let eph_pub = X25519PublicKey::from(ct.ephemeral_x25519_public);
        let mut ss_x25519 = x_secret.diffie_hellman(&eph_pub).to_bytes();

        let dk_arr: [u8; ml_kem_1024::DK_LEN] = self
            .ml_kem_secret
            .as_slice()
            .try_into()
            .map_err(|_| StorageError::Crypto("invalid ML-KEM-1024 secret key length".into()))?;
        let dk = ml_kem_1024::DecapsKey::try_from_bytes(dk_arr)
            .map_err(|e| StorageError::Crypto(format!("invalid ML-KEM-1024 decaps key: {e}")))?;

        let ct_arr: [u8; ml_kem_1024::CT_LEN] = ct
            .ml_kem_ciphertext
            .as_slice()
            .try_into()
            .map_err(|_| StorageError::Crypto("invalid ML-KEM-1024 ciphertext length".into()))?;
        let kem_ct = ml_kem_1024::CipherText::try_from_bytes(ct_arr)
            .map_err(|e| StorageError::Crypto(format!("invalid ML-KEM-1024 ciphertext: {e}")))?;

        let mut ss_mlkem = dk
            .try_decaps(&kem_ct)
            .map_err(|e| StorageError::Crypto(format!("ML-KEM-1024 decaps failed: {e}")))?
            .into_bytes();

        let combined = combine_hybrid_secrets(
            &ss_x25519,
            &ss_mlkem,
            &ct.ephemeral_x25519_public,
            &self.public.x25519_public,
            &ct.ml_kem_ciphertext,
        );
        ss_x25519.zeroize();
        ss_mlkem.zeroize();
        combined
    }
}

impl HybridKemPublicKey {
    pub fn encapsulate(&self) -> Result<([u8; 32], HybridKemCiphertext), StorageError> {
        let mut eph_bytes = [0u8; 32];
        getrandom::fill(&mut eph_bytes)
            .map_err(|e| StorageError::Crypto(format!("rng failed: {e}")))?;
        let eph_secret = X25519StaticSecret::from(eph_bytes);
        let eph_public = X25519PublicKey::from(&eph_secret).to_bytes();
        let recipient_pub = X25519PublicKey::from(self.x25519_public);
        let mut ss_x25519 = eph_secret.diffie_hellman(&recipient_pub).to_bytes();
        eph_bytes.zeroize();

        let ek_arr: [u8; ml_kem_1024::EK_LEN] = self
            .ml_kem_public
            .as_slice()
            .try_into()
            .map_err(|_| StorageError::Crypto("invalid ML-KEM-1024 public key length".into()))?;
        let ek = ml_kem_1024::EncapsKey::try_from_bytes(ek_arr)
            .map_err(|e| StorageError::Crypto(format!("invalid ML-KEM-1024 public key: {e}")))?;

        let mut rng = GetRandomRng;
        let (ssk, kem_ct) = ek
            .try_encaps_with_rng(&mut rng)
            .map_err(|e| StorageError::Crypto(format!("ML-KEM-1024 encaps failed: {e}")))?;
        let mut ss_mlkem = ssk.into_bytes();
        let ml_kem_ciphertext = kem_ct.into_bytes().to_vec();

        let combined = combine_hybrid_secrets(
            &ss_x25519,
            &ss_mlkem,
            &eph_public,
            &self.x25519_public,
            &ml_kem_ciphertext,
        )?;
        ss_x25519.zeroize();
        ss_mlkem.zeroize();

        Ok((
            combined,
            HybridKemCiphertext {
                ephemeral_x25519_public: eph_public,
                ml_kem_ciphertext,
            },
        ))
    }
}

/// Public verifying key for NIST FIPS 204 **ML-DSA-65** post-quantum signatures.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PqSigningPublicKey {
    pub ml_dsa_public: Vec<u8>,
}

impl PqSigningPublicKey {
    pub fn verify(&self, message: &[u8], signature: &[u8]) -> Result<(), StorageError> {
        let pk_arr: [u8; ml_dsa_65::PK_LEN] = self
            .ml_dsa_public
            .as_slice()
            .try_into()
            .map_err(|_| StorageError::InvalidPublicKey("invalid ML-DSA-65 public key length".into()))?;
        let pk = ml_dsa_65::PublicKey::try_from_bytes(pk_arr)
            .map_err(|e| StorageError::InvalidPublicKey(format!("invalid ML-DSA-65 public key: {e}")))?;

        let sig_arr: [u8; ml_dsa_65::SIG_LEN] = signature
            .try_into()
            .map_err(|_| StorageError::InvalidSignature)?;

        if !pk.verify(message, &sig_arr, PQ_SIG_CONTEXT) {
            return Err(StorageError::InvalidSignature);
        }
        Ok(())
    }
}

/// Secret + Public keypair for NIST FIPS 204 **ML-DSA-65** post-quantum signatures.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct PqSigningKeypair {
    ml_dsa_secret: Vec<u8>,
    #[zeroize(skip)]
    pub public: PqSigningPublicKey,
}

impl PqSigningKeypair {
    pub fn generate() -> Result<Self, StorageError> {
        let mut rng = GetRandomRng;
        let (pk, sk) = ml_dsa_65::KG::try_keygen_with_rng(&mut rng)
            .map_err(|e| StorageError::Crypto(format!("ML-DSA-65 keygen failed: {e}")))?;
        Ok(Self {
            ml_dsa_secret: sk.into_bytes().to_vec(),
            public: PqSigningPublicKey {
                ml_dsa_public: pk.into_bytes().to_vec(),
            },
        })
    }

    pub fn sign(&self, message: &[u8]) -> Result<Vec<u8>, StorageError> {
        let sk_arr: [u8; ml_dsa_65::SK_LEN] = self
            .ml_dsa_secret
            .as_slice()
            .try_into()
            .map_err(|_| StorageError::SigningFailed("invalid ML-DSA-65 secret key length".into()))?;
        let sk = ml_dsa_65::PrivateKey::try_from_bytes(sk_arr)
            .map_err(|e| StorageError::SigningFailed(format!("invalid ML-DSA-65 secret key: {e}")))?;
        let mut rng = GetRandomRng;
        let sig = sk
            .try_sign_with_rng(&mut rng, message, PQ_SIG_CONTEXT)
            .map_err(|e| StorageError::SigningFailed(format!("ML-DSA-65 sign failed: {e}")))?;
        Ok(sig.to_vec())
    }
}

/// Symmetric 256-bit epoch key for end-to-end encrypting a conversation's Merkle DAG payloads.
///
/// Each message derives a unique one-time AES-256-GCM key via HKDF-SHA512 from `secret` + a random
/// per-message 16-byte salt + the block's Additional Authenticated Data (AAD).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct ConversationKey {
    #[zeroize(skip)]
    pub epoch: u64,
    #[zeroize(skip)]
    pub key_id: ContentHash,
    secret: [u8; 32],
}

impl ConversationKey {
    pub fn generate(epoch: u64) -> Result<Self, StorageError> {
        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret)
            .map_err(|e| StorageError::Crypto(format!("rng failed: {e}")))?;
        Ok(Self::from_secret(epoch, secret))
    }

    pub fn from_secret(epoch: u64, secret: [u8; 32]) -> Self {
        let mut id_input = Vec::with_capacity(64);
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

    fn derive_message_key(&self, salt: &[u8; 16]) -> Result<[u8; 32], StorageError> {
        let hk = Hkdf::<Sha512>::new(Some(salt), &self.secret);
        let mut info = Vec::with_capacity(32);
        info.extend_from_slice(b"streuen-msg-aead-key-v1");
        info.extend_from_slice(&self.epoch.to_be_bytes());
        let mut msg_key = [0u8; 32];
        hk.expand(&info, &mut msg_key)
            .map_err(|e| StorageError::Crypto(format!("HKDF message key failed: {e}")))?;
        Ok(msg_key)
    }

    /// Encrypt `plaintext` with AES-256-GCM using a unique per-message derived key and bound `aad`.
    pub fn encrypt_with_aad(
        &self,
        plaintext: &[u8],
        aad: &[u8],
    ) -> Result<([u8; 12], [u8; 16], Vec<u8>), StorageError> {
        let mut nonce = [0u8; 12];
        let mut salt = [0u8; 16];
        getrandom::fill(&mut nonce)
            .map_err(|e| StorageError::Crypto(format!("rng failed: {e}")))?;
        getrandom::fill(&mut salt)
            .map_err(|e| StorageError::Crypto(format!("rng failed: {e}")))?;

        let mut msg_key = self.derive_message_key(&salt)?;
        let cipher = Aes256Gcm::new_from_slice(&msg_key)
            .map_err(|e| StorageError::Crypto(e.to_string()))?;
        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: plaintext,
                    aad,
                },
            )
            .map_err(|e| StorageError::Crypto(e.to_string()))?;
        msg_key.zeroize();
        Ok((nonce, salt, ciphertext))
    }

    pub fn decrypt_with_aad(
        &self,
        nonce: &[u8; 12],
        salt: &[u8; 16],
        ciphertext: &[u8],
        aad: &[u8],
    ) -> Result<Vec<u8>, StorageError> {
        let mut msg_key = self.derive_message_key(salt)?;
        let cipher = Aes256Gcm::new_from_slice(&msg_key)
            .map_err(|e| StorageError::Crypto(e.to_string()))?;
        let plaintext = cipher
            .decrypt(
                Nonce::from_slice(nonce),
                Payload {
                    msg: ciphertext,
                    aad,
                },
            )
            .map_err(|e| StorageError::Crypto(e.to_string()))?;
        msg_key.zeroize();
        Ok(plaintext)
    }

    /// Wrap this `ConversationKey` for a specific recipient device using **Hybrid X25519 + ML-KEM-1024**
    /// key encapsulation + **AES-256-GCM**.
    pub fn wrap_for_recipient(
        &self,
        conversation_id: ConversationId,
        sender_user_id: UserId,
        recipient_kem_public: &HybridKemPublicKey,
    ) -> Result<WrappedConversationKey, StorageError> {
        let (mut wrap_key, kem_ciphertext) = recipient_kem_public.encapsulate()?;
        let mut nonce = [0u8; 12];
        getrandom::fill(&mut nonce)
            .map_err(|e| StorageError::Crypto(format!("rng failed: {e}")))?;

        let aad = wrap_key_aad(&conversation_id, self.epoch, &self.key_id, &sender_user_id);
        let cipher = Aes256Gcm::new_from_slice(&wrap_key)
            .map_err(|e| StorageError::Crypto(e.to_string()))?;
        let encrypted_secret = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &self.secret,
                    aad: &aad,
                },
            )
            .map_err(|e| StorageError::Crypto(e.to_string()))?;
        wrap_key.zeroize();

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

/// Hybrid Post-Quantum wrapped conversation key transmitted over libp2p.
///
/// Only the target device possessing the matching `HybridKemKeypair` (X25519 + ML-KEM-1024)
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
    pub fn unwrap(&self, recipient_kem: &HybridKemKeypair) -> Result<ConversationKey, StorageError> {
        let mut wrap_key = recipient_kem.decapsulate(&self.kem_ciphertext)?;
        let aad = wrap_key_aad(
            &self.conversation_id,
            self.epoch,
            &self.key_id,
            &self.sender_user_id,
        );
        let cipher = Aes256Gcm::new_from_slice(&wrap_key)
            .map_err(|e| StorageError::Crypto(e.to_string()))?;
        let mut plaintext = cipher
            .decrypt(
                Nonce::from_slice(&self.nonce),
                Payload {
                    msg: self.encrypted_secret.as_ref(),
                    aad: &aad,
                },
            )
            .map_err(|e| StorageError::Crypto(e.to_string()))?;
        wrap_key.zeroize();

        if plaintext.len() != 32 {
            plaintext.zeroize();
            return Err(StorageError::Crypto(
                "unwrapped conversation key must be 32 bytes".into(),
            ));
        }
        let mut secret = [0u8; 32];
        secret.copy_from_slice(&plaintext);
        plaintext.zeroize();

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
    pub fn generate_initial() -> Result<Self, StorageError> {
        let key = ConversationKey::generate(0)?;
        let active_key_id = key.key_id;
        let mut keys = BTreeMap::new();
        keys.insert(active_key_id, key);
        Ok(Self {
            active_key_id,
            keys,
        })
    }

    pub fn from_key(key: ConversationKey) -> Self {
        let active_key_id = key.key_id;
        let mut keys = BTreeMap::new();
        keys.insert(active_key_id, key);
        Self {
            active_key_id,
            keys,
        }
    }

    pub fn active(&self) -> Option<&ConversationKey> {
        self.keys.get(&self.active_key_id)
    }

    pub fn get(&self, key_id: &ContentHash) -> Option<&ConversationKey> {
        self.keys.get(key_id)
    }

    pub fn insert(&mut self, key: ConversationKey) {
        let should_promote = self
            .active()
            .map(|curr| (key.epoch, key.key_id) > (curr.epoch, curr.key_id))
            .unwrap_or(true);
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
            .map(|e| e + 1)
            .unwrap_or(0);
        let new_key = ConversationKey::generate(next_epoch)?;
        let id = new_key.key_id;
        self.keys.insert(id, new_key.clone());
        self.active_key_id = id;
        Ok(new_key)
    }
}

/// Encrypted-at-rest container for `streuen_state.json` using **Argon2id + AES-256-GCM**.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptedAtRestEnvelope {
    pub format: String,
    pub kdf_salt: [u8; 16],
    pub m_cost_kib: u32,
    pub t_cost: u32,
    pub p_cost: u32,
    pub nonce: [u8; 12],
    pub ciphertext: Vec<u8>,
}

const AT_REST_FORMAT: &str = "streuen-argon2id-aes256gcm-v1";
const AT_REST_M_COST_KIB: u32 = 32_768; // 32 MiB memory-hard KDF
const AT_REST_T_COST: u32 = 3;
const AT_REST_P_COST: u32 = 1;

fn derive_passphrase_key(
    passphrase: &[u8],
    salt: &[u8; 16],
    m_cost_kib: u32,
    t_cost: u32,
    p_cost: u32,
) -> Result<[u8; 32], StorageError> {
    let params = Params::new(m_cost_kib, t_cost, p_cost, Some(32))
        .map_err(|e| StorageError::Crypto(format!("invalid Argon2 params: {e}")))?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut key = [0u8; 32];
    argon2
        .hash_password_into(passphrase, salt, &mut key)
        .map_err(|e| StorageError::Crypto(format!("Argon2id failed: {e}")))?;
    Ok(key)
}

impl EncryptedAtRestEnvelope {
    pub fn encrypt(plaintext: &[u8], passphrase: &str) -> Result<Self, StorageError> {
        let mut kdf_salt = [0u8; 16];
        let mut nonce = [0u8; 12];
        getrandom::fill(&mut kdf_salt)
            .map_err(|e| StorageError::Crypto(format!("rng failed: {e}")))?;
        getrandom::fill(&mut nonce)
            .map_err(|e| StorageError::Crypto(format!("rng failed: {e}")))?;

        let mut key = derive_passphrase_key(
            passphrase.as_bytes(),
            &kdf_salt,
            AT_REST_M_COST_KIB,
            AT_REST_T_COST,
            AT_REST_P_COST,
        )?;

        let cipher = Aes256Gcm::new_from_slice(&key)
            .map_err(|e| StorageError::Crypto(e.to_string()))?;
        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: plaintext,
                    aad: AT_REST_FORMAT.as_bytes(),
                },
            )
            .map_err(|e| StorageError::Crypto(e.to_string()))?;
        key.zeroize();

        Ok(Self {
            format: AT_REST_FORMAT.to_string(),
            kdf_salt,
            m_cost_kib: AT_REST_M_COST_KIB,
            t_cost: AT_REST_T_COST,
            p_cost: AT_REST_P_COST,
            nonce,
            ciphertext,
        })
    }

    pub fn decrypt(&self, passphrase: &str) -> Result<Vec<u8>, StorageError> {
        if self.format != AT_REST_FORMAT {
            return Err(StorageError::Crypto(format!(
                "unsupported encrypted store format: {}",
                self.format
            )));
        }
        let mut key = derive_passphrase_key(
            passphrase.as_bytes(),
            &self.kdf_salt,
            self.m_cost_kib,
            self.t_cost,
            self.p_cost,
        )?;
        let cipher = Aes256Gcm::new_from_slice(&key)
            .map_err(|e| StorageError::Crypto(e.to_string()))?;
        let plaintext = cipher
            .decrypt(
                Nonce::from_slice(&self.nonce),
                Payload {
                    msg: self.ciphertext.as_ref(),
                    aad: self.format.as_bytes(),
                },
            )
            .map_err(|_| {
                StorageError::Crypto("decryption failed (wrong passphrase or corrupted state)".into())
            })?;
        key.zeroize();
        Ok(plaintext)
    }
}
