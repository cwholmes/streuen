//! Hybrid post-quantum cryptography, AEAD helpers, conversation key rings, and at-rest encryption.

mod at_rest;
mod conversation;
mod kem;
mod pq_sig;

pub use at_rest::EncryptedAtRestEnvelope;
pub use conversation::{
    AeadCiphertext, ConversationKey, ConversationKeyRing, WrappedConversationKey,
};
pub use kem::{HybridKemCiphertext, HybridKemKeypair, HybridKemPublicKey};
pub use pq_sig::{PqSigningKeypair, PqSigningPublicKey};

use std::num::NonZeroU32;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};

use crate::error::StorageError;

/// Non-zero custom error code used by [`GetRandomRng`] for `fips203`/`fips204`.
const RNG_ERROR_CODE: NonZeroU32 = match NonZeroU32::new(fips203::RngError::CUSTOM_START) {
    Some(code) => code,
    None => unreachable!(),
};

/// Cross-platform cryptographically secure RNG backed by `getrandom` (works on native & `wasm32`).
pub(crate) struct GetRandomRng;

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
        getrandom::fill(dest).map_err(|_| fips203::RngError::from(RNG_ERROR_CODE))
    }
}

impl fips203::CryptoRng for GetRandomRng {}

/// Fill a fixed-size array with cryptographically secure random bytes.
pub(crate) fn random_bytes<const N: usize>() -> Result<[u8; N], StorageError> {
    let mut buf = [0u8; N];
    getrandom::fill(&mut buf).map_err(|e| StorageError::Crypto(format!("rng failed: {e}")))?;
    Ok(buf)
}

/// Encrypt `plaintext` with AES-256-GCM using `key`, a freshly generated 96-bit nonce, and `aad`.
pub(crate) fn aead_encrypt(
    key: &[u8; 32],
    plaintext: &[u8],
    aad: &[u8],
) -> Result<([u8; 12], Vec<u8>), StorageError> {
    let nonce = random_bytes::<12>()?;
    let cipher =
        Aes256Gcm::new_from_slice(key).map_err(|e| StorageError::Crypto(e.to_string()))?;
    let ciphertext = cipher
        .encrypt(
            &Nonce::from(nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|e| StorageError::Crypto(e.to_string()))?;
    Ok((nonce, ciphertext))
}

/// Decrypt `ciphertext` with AES-256-GCM using `key`, `nonce`, and `aad`.
pub(crate) fn aead_decrypt(
    key: &[u8; 32],
    nonce: &[u8; 12],
    ciphertext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, StorageError> {
    let cipher =
        Aes256Gcm::new_from_slice(key).map_err(|e| StorageError::Crypto(e.to_string()))?;
    cipher
        .decrypt(
            &Nonce::from(*nonce),
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|e| StorageError::Crypto(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hybrid_kem_x25519_mlkem1024_and_mldsa65_roundtrip() {
        let recipient_kem = HybridKemKeypair::generate().unwrap();
        let (ss_sender, ct) = recipient_kem.public.encapsulate().unwrap();
        let ss_recipient = recipient_kem.decapsulate(&ct).unwrap();
        assert_eq!(ss_sender, ss_recipient);

        let other_kem = HybridKemKeypair::generate().unwrap();
        let ss_other = other_kem.decapsulate(&ct).unwrap();
        assert_ne!(ss_sender, ss_other);

        let pq_signer = PqSigningKeypair::generate().unwrap();
        let msg = b"post-quantum authenticated block";
        let sig = pq_signer.sign(msg).unwrap();
        pq_signer.public.verify(msg, &sig).unwrap();
        assert!(pq_signer.public.verify(b"tampered", &sig).is_err());
    }
}
