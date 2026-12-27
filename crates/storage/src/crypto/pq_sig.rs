use std::fmt;

use fips204::ml_dsa_65;
use fips204::traits::{KeyGen as DsaKeyGen, SerDes as DsaSerDes, Signer, Verifier};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop};

use super::GetRandomRng;
use crate::error::StorageError;

/// Domain-separation context string passed to NIST FIPS 204 ML-DSA-65 sign/verify.
const PQ_SIG_CONTEXT: &[u8] = b"streuen-ml-dsa-65-v1";

/// Public verifying key for NIST FIPS 204 **ML-DSA-65** post-quantum signatures.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PqSigningPublicKey {
    pub ml_dsa_public: Vec<u8>,
}

impl PqSigningPublicKey {
    /// Verify an ML-DSA-65 signature over `message`.
    pub fn verify(&self, message: &[u8], signature: &[u8]) -> Result<(), StorageError> {
        let pk_arr: [u8; ml_dsa_65::PK_LEN] =
            self.ml_dsa_public.as_slice().try_into().map_err(|_| {
                StorageError::InvalidPublicKey("invalid ML-DSA-65 public key length".into())
            })?;
        let pk = ml_dsa_65::PublicKey::try_from_bytes(pk_arr).map_err(|e| {
            StorageError::InvalidPublicKey(format!("invalid ML-DSA-65 public key: {e}"))
        })?;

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
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct PqSigningKeypair {
    ml_dsa_secret: Vec<u8>,
    #[zeroize(skip)]
    pub public: PqSigningPublicKey,
}

impl fmt::Debug for PqSigningKeypair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PqSigningKeypair")
            .field("public_len", &self.public.ml_dsa_public.len())
            .field("secret", &"<redacted>")
            .finish()
    }
}

impl PqSigningKeypair {
    /// Generate a fresh ML-DSA-65 keypair.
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

    /// Sign `message` with ML-DSA-65 using the Streuen domain-separation context.
    pub fn sign(&self, message: &[u8]) -> Result<Vec<u8>, StorageError> {
        let sk_arr: [u8; ml_dsa_65::SK_LEN] =
            self.ml_dsa_secret.as_slice().try_into().map_err(|_| {
                StorageError::SigningFailed("invalid ML-DSA-65 secret key length".into())
            })?;
        let sk = ml_dsa_65::PrivateKey::try_from_bytes(sk_arr).map_err(|e| {
            StorageError::SigningFailed(format!("invalid ML-DSA-65 secret key: {e}"))
        })?;
        let mut rng = GetRandomRng;
        let sig = sk
            .try_sign_with_rng(&mut rng, message, PQ_SIG_CONTEXT)
            .map_err(|e| StorageError::SigningFailed(format!("ML-DSA-65 sign failed: {e}")))?;
        Ok(sig.to_vec())
    }
}
