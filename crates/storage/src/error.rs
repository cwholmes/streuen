use thiserror::Error;

use crate::hash::ContentHash;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("content hash mismatch: expected {expected}, computed {computed}")]
    InvalidHash {
        expected: ContentHash,
        computed: ContentHash,
    },

    #[error("invalid cryptographic signature")]
    InvalidSignature,

    #[error("invalid public key encoding: {0}")]
    InvalidPublicKey(String),

    #[error("invalid peer id: {0}")]
    InvalidPeerId(String),

    #[error("invalid keypair encoding: {0}")]
    InvalidKeypair(String),

    #[error("signing failed: {0}")]
    SigningFailed(String),

    #[error("device {0} is not authorized in identity chain")]
    UnauthorizedDevice(String),

    #[error("invalid identity chain: {0}")]
    InvalidIdentityChain(String),

    #[error("encryption/decryption failed: {0}")]
    Crypto(String),

    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("invalid hash hex encoding: {0}")]
    InvalidHashHex(String),
}
