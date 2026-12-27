use argon2::{Algorithm, Argon2, Params, Version};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::{aead_decrypt, aead_encrypt, random_bytes};
use crate::error::StorageError;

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
) -> Result<Zeroizing<[u8; 32]>, StorageError> {
    let params = Params::new(m_cost_kib, t_cost, p_cost, Some(32))
        .map_err(|e| StorageError::Crypto(format!("invalid Argon2 params: {e}")))?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut key = Zeroizing::new([0u8; 32]);
    argon2
        .hash_password_into(passphrase, salt, &mut *key)
        .map_err(|e| StorageError::Crypto(format!("Argon2id failed: {e}")))?;
    Ok(key)
}

impl EncryptedAtRestEnvelope {
    /// Encrypt `plaintext` using Argon2id key derivation + AES-256-GCM.
    pub fn encrypt(plaintext: &[u8], passphrase: &str) -> Result<Self, StorageError> {
        let kdf_salt = random_bytes::<16>()?;
        let key = derive_passphrase_key(
            passphrase.as_bytes(),
            &kdf_salt,
            AT_REST_M_COST_KIB,
            AT_REST_T_COST,
            AT_REST_P_COST,
        )?;
        let (nonce, ciphertext) = aead_encrypt(&key, plaintext, AT_REST_FORMAT.as_bytes())?;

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

    /// Decrypt the envelope using `passphrase`.
    pub fn decrypt(&self, passphrase: &str) -> Result<Vec<u8>, StorageError> {
        if self.format != AT_REST_FORMAT {
            return Err(StorageError::Crypto(format!(
                "unsupported encrypted store format: {}",
                self.format
            )));
        }
        let key = derive_passphrase_key(
            passphrase.as_bytes(),
            &self.kdf_salt,
            self.m_cost_kib,
            self.t_cost,
            self.p_cost,
        )?;
        aead_decrypt(&key, &self.nonce, &self.ciphertext, self.format.as_bytes()).map_err(|_| {
            StorageError::Crypto("decryption failed (wrong passphrase or corrupted state)".into())
        })
    }
}
