use std::fmt;

use fips203::ml_kem_1024;
use fips203::traits::{Decaps, Encaps, KeyGen as KemKeyGen, SerDes as KemSerDes};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha512;
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret as X25519StaticSecret};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use super::{GetRandomRng, random_bytes};
use crate::error::StorageError;
use crate::hash::ContentHash;

/// Public half of a **Hybrid Post-Quantum Key Encapsulation** keypair:
/// classical **X25519** + NIST FIPS 203 **ML-KEM-1024**.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HybridKemPublicKey {
    pub x25519_public: [u8; 32],
    pub ml_kem_public: Vec<u8>,
}

/// Ciphertext produced by encapsulating a shared secret to a [`HybridKemPublicKey`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HybridKemCiphertext {
    pub ephemeral_x25519_public: [u8; 32],
    pub ml_kem_ciphertext: Vec<u8>,
}

/// Secret + Public keypair for Hybrid X25519 + ML-KEM-1024 key encapsulation.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct HybridKemKeypair {
    x25519_secret: [u8; 32],
    ml_kem_secret: Vec<u8>,
    #[zeroize(skip)]
    pub public: HybridKemPublicKey,
}

impl fmt::Debug for HybridKemKeypair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HybridKemKeypair")
            .field("public", &self.public)
            .field("secret", &"<redacted>")
            .finish()
    }
}

fn combine_hybrid_secrets(
    ss_x25519: &[u8; 32],
    ss_mlkem: &[u8; 32],
    eph_x25519_pk: &[u8; 32],
    recipient_x25519_pk: &[u8; 32],
    mlkem_ct: &[u8],
) -> Result<[u8; 32], StorageError> {
    let mut ikm = Zeroizing::new([0u8; 64]);
    ikm[..32].copy_from_slice(ss_x25519);
    ikm[32..].copy_from_slice(ss_mlkem);

    let ct_hash = ContentHash::digest(mlkem_ct);
    let mut info = Vec::with_capacity(128);
    info.extend_from_slice(b"streuen-hybrid-kem-v1");
    info.extend_from_slice(eph_x25519_pk);
    info.extend_from_slice(recipient_x25519_pk);
    info.extend_from_slice(ct_hash.as_bytes());

    let hk = Hkdf::<Sha512>::new(Some(b"streuen-x25519-mlkem1024-salt-v1"), &*ikm);
    let mut okm = [0u8; 32];
    hk.expand(&info, &mut okm)
        .map_err(|e| StorageError::Crypto(format!("HKDF expand failed: {e}")))?;
    Ok(okm)
}

impl HybridKemKeypair {
    /// Generate a fresh X25519 + ML-KEM-1024 keypair.
    pub fn generate() -> Result<Self, StorageError> {
        let x_secret_bytes = Zeroizing::new(random_bytes::<32>()?);
        let x_secret = X25519StaticSecret::from(*x_secret_bytes);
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

    /// Decapsulate a [`HybridKemCiphertext`] to recover the 256-bit shared secret.
    pub fn decapsulate(&self, ct: &HybridKemCiphertext) -> Result<[u8; 32], StorageError> {
        let x_secret = X25519StaticSecret::from(self.x25519_secret);
        let eph_pub = X25519PublicKey::from(ct.ephemeral_x25519_public);
        let ss_x25519 = Zeroizing::new(x_secret.diffie_hellman(&eph_pub).to_bytes());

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

        let ss_mlkem = Zeroizing::new(
            dk.try_decaps(&kem_ct)
                .map_err(|e| StorageError::Crypto(format!("ML-KEM-1024 decaps failed: {e}")))?
                .into_bytes(),
        );

        combine_hybrid_secrets(
            &ss_x25519,
            &ss_mlkem,
            &ct.ephemeral_x25519_public,
            &self.public.x25519_public,
            &ct.ml_kem_ciphertext,
        )
    }
}

impl HybridKemPublicKey {
    /// Encapsulate a fresh 256-bit shared secret to this hybrid public key.
    pub fn encapsulate(&self) -> Result<([u8; 32], HybridKemCiphertext), StorageError> {
        let eph_bytes = Zeroizing::new(random_bytes::<32>()?);
        let eph_secret = X25519StaticSecret::from(*eph_bytes);
        let eph_public = X25519PublicKey::from(&eph_secret).to_bytes();
        let recipient_pub = X25519PublicKey::from(self.x25519_public);
        let ss_x25519 = Zeroizing::new(eph_secret.diffie_hellman(&recipient_pub).to_bytes());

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
        let ss_mlkem = Zeroizing::new(ssk.into_bytes());
        let ml_kem_ciphertext = kem_ct.into_bytes().to_vec();

        let combined = combine_hybrid_secrets(
            &ss_x25519,
            &ss_mlkem,
            &eph_public,
            &self.x25519_public,
            &ml_kem_ciphertext,
        )?;

        Ok((
            combined,
            HybridKemCiphertext {
                ephemeral_x25519_public: eph_public,
                ml_kem_ciphertext,
            },
        ))
    }
}
