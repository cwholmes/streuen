use thiserror::Error;

use crate::hash::ContentHash;

/// Errors returned by cryptographic verification, serialization, and persistence operations.
#[derive(Debug, Error)]
pub enum StorageError {
    /// Content hash did not match the recomputed SHA-256 digest of the canonical payload.
    #[error("content hash mismatch: expected {expected}, computed {computed}")]
    InvalidHash {
        expected: ContentHash,
        computed: ContentHash,
    },

    /// Classical Ed25519 or post-quantum ML-DSA-65 signature verification failed.
    #[error("invalid cryptographic signature")]
    InvalidSignature,

    /// Public key protobuf or raw byte encoding was malformed.
    #[error("invalid public key encoding: {0}")]
    InvalidPublicKey(String),

    /// Multihash or Base58 peer identifier was malformed.
    #[error("invalid peer id: {0}")]
    InvalidPeerId(String),

    /// Private keypair protobuf or raw byte encoding was malformed.
    #[error("invalid keypair encoding: {0}")]
    InvalidKeypair(String),

    /// Signing operation failed.
    #[error("signing failed: {0}")]
    SigningFailed(String),

    /// Device is not currently authorized in the claimed user's identity chain.
    #[error("device {0} is not authorized in identity chain")]
    UnauthorizedDevice(String),

    /// Identity chain structure, linking, or ownership validation failed.
    #[error("invalid identity chain: {0}")]
    InvalidIdentityChain(String),

    /// Symmetric/asymmetric encryption, decryption, KDF, or RNG operation failed.
    #[error("encryption/decryption failed: {0}")]
    Crypto(String),

    /// JSON serialization or deserialization failed.
    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    /// Filesystem I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// Hex-encoded content hash string was malformed or had an invalid byte length.
    #[error("invalid hash hex encoding: {0}")]
    InvalidHashHex(String),
}
