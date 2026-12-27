use std::fmt;

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use zeroize::{Zeroize, ZeroizeOnDrop};

use super::peer_id::{PeerId, decode_varint};
use crate::error::StorageError;

/// Protobuf `KeyType::Ed25519` discriminant matching libp2p's key protobuf schema for
/// seamless persistence and wire compatibility.
const KEY_TYPE_ED25519: u64 = 1;

/// Backend-agnostic classical Ed25519 public verifying key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SigningPublicKey {
    inner: VerifyingKey,
}

impl SigningPublicKey {
    /// Construct from raw 32-byte Ed25519 public key bytes.
    pub fn from_bytes(bytes: &[u8; 32]) -> Result<Self, StorageError> {
        let inner = VerifyingKey::from_bytes(bytes)
            .map_err(|e| StorageError::InvalidPublicKey(e.to_string()))?;
        Ok(Self { inner })
    }

    /// Return the raw 32-byte Ed25519 public key bytes.
    pub fn to_bytes(&self) -> [u8; 32] {
        self.inner.to_bytes()
    }

    /// Encode this public key in the standard Ed25519 protobuf format
    /// (`field 1: KeyType=Ed25519(1), field 2: 32-byte public key`).
    pub fn encode_protobuf(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(36);
        out.push(0x08); // field 1, wire type 0 (varint)
        out.push(KEY_TYPE_ED25519 as u8);
        out.push(0x12); // field 2, wire type 2 (length-delimited)
        out.push(32);
        out.extend_from_slice(self.inner.as_bytes());
        out
    }

    /// Decode an Ed25519 public key from protobuf encoding.
    pub fn try_decode_protobuf(bytes: &[u8]) -> Result<Self, StorageError> {
        let (key_type, data) = decode_key_protobuf(bytes)
            .map_err(|e| StorageError::InvalidPublicKey(e.to_string()))?;
        if key_type != KEY_TYPE_ED25519 {
            return Err(StorageError::InvalidPublicKey(format!(
                "unsupported key type {key_type}; expected Ed25519 ({KEY_TYPE_ED25519})"
            )));
        }
        let arr: [u8; 32] = data.try_into().map_err(|_| {
            StorageError::InvalidPublicKey(format!(
                "invalid Ed25519 public key length: expected 32, got {}",
                data.len()
            ))
        })?;
        Self::from_bytes(&arr)
    }

    /// Verify an Ed25519 signature over `msg`.
    pub fn verify(&self, msg: &[u8], signature: &[u8]) -> bool {
        let Ok(sig) = Signature::from_slice(signature) else {
            return false;
        };
        self.inner.verify(msg, &sig).is_ok()
    }

    /// Derive the canonical [`PeerId`] for this public key.
    pub fn to_peer_id(&self) -> PeerId {
        PeerId::from_public_key(self)
    }
}

/// Backend-agnostic classical Ed25519 signing keypair (zeroized on drop).
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct SigningKeypair {
    secret: [u8; 32],
}

impl fmt::Debug for SigningKeypair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SigningKeypair")
            .field("peer_id", &self.public().to_peer_id())
            .finish()
    }
}

impl SigningKeypair {
    /// Generate a fresh Ed25519 signing keypair using the platform CSPRNG.
    pub fn generate_ed25519() -> Self {
        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret).expect("CSPRNG failure generating Ed25519 keypair");
        Self { secret }
    }

    /// Construct from a 32-byte Ed25519 secret seed.
    pub fn from_secret_bytes(secret: [u8; 32]) -> Self {
        Self { secret }
    }

    /// Return the 32-byte Ed25519 secret seed.
    pub fn secret_bytes(&self) -> [u8; 32] {
        self.secret
    }

    fn signing_key(&self) -> SigningKey {
        SigningKey::from_bytes(&self.secret)
    }

    /// Return the corresponding [`SigningPublicKey`].
    pub fn public(&self) -> SigningPublicKey {
        SigningPublicKey {
            inner: self.signing_key().verifying_key(),
        }
    }

    /// Produce a 64-byte Ed25519 signature over `msg`.
    pub fn sign(&self, msg: &[u8]) -> Result<Vec<u8>, StorageError> {
        let sig = self.signing_key().sign(msg);
        Ok(sig.to_bytes().to_vec())
    }

    /// Encode this keypair in the standard Ed25519 protobuf format
    /// (`field 1: KeyType=Ed25519(1), field 2: 64-byte secret||public`).
    pub fn to_protobuf_encoding(&self) -> Result<Vec<u8>, StorageError> {
        let pub_bytes = self.public().to_bytes();
        let mut out = Vec::with_capacity(68);
        out.push(0x08); // field 1, varint
        out.push(KEY_TYPE_ED25519 as u8);
        out.push(0x12); // field 2, length-delimited
        out.push(64);
        out.extend_from_slice(&self.secret);
        out.extend_from_slice(&pub_bytes);
        Ok(out)
    }

    /// Decode an Ed25519 keypair from standard protobuf encoding (supporting both 64-byte
    /// `secret||public` and 32-byte `secret`-only payloads).
    pub fn from_protobuf_encoding(bytes: &[u8]) -> Result<Self, StorageError> {
        let (key_type, data) =
            decode_key_protobuf(bytes).map_err(|e| StorageError::InvalidKeypair(e.to_string()))?;
        if key_type != KEY_TYPE_ED25519 {
            return Err(StorageError::InvalidKeypair(format!(
                "unsupported key type {key_type}; expected Ed25519 ({KEY_TYPE_ED25519})"
            )));
        }
        match data.len() {
            64 => {
                let mut secret = [0u8; 32];
                secret.copy_from_slice(&data[..32]);
                let kp = Self { secret };
                let expected_pub = kp.public().to_bytes();
                if expected_pub.as_slice() != &data[32..64] {
                    return Err(StorageError::InvalidKeypair(
                        "Ed25519 protobuf public half does not match secret seed".into(),
                    ));
                }
                Ok(kp)
            }
            32 => {
                let mut secret = [0u8; 32];
                secret.copy_from_slice(data);
                Ok(Self { secret })
            }
            other => Err(StorageError::InvalidKeypair(format!(
                "invalid Ed25519 private key length: {other}"
            ))),
        }
    }
}

fn decode_key_protobuf(bytes: &[u8]) -> Result<(u64, &[u8]), &'static str> {
    let mut pos = 0usize;
    let mut key_type: Option<u64> = None;
    let mut key_data: Option<&[u8]> = None;

    while pos < bytes.len() {
        let (tag, tag_len) = decode_varint(&bytes[pos..]).ok_or("truncated protobuf tag")?;
        pos += tag_len;
        let field_num = tag >> 3;
        let wire_type = tag & 0x07;
        match (field_num, wire_type) {
            (1, 0) => {
                let (v, vlen) = decode_varint(&bytes[pos..]).ok_or("truncated KeyType varint")?;
                pos += vlen;
                key_type = Some(v);
            }
            (2, 2) => {
                let (len, llen) =
                    decode_varint(&bytes[pos..]).ok_or("truncated Data length varint")?;
                pos += llen;
                let end = pos
                    .checked_add(len as usize)
                    .ok_or("Data length overflow")?;
                if end > bytes.len() {
                    return Err("truncated Data field");
                }
                key_data = Some(&bytes[pos..end]);
                pos = end;
            }
            _ => return Err("unexpected protobuf field in key encoding"),
        }
    }

    match (key_type, key_data) {
        (Some(kt), Some(data)) => Ok((kt, data)),
        _ => Err("missing required KeyType or Data field in protobuf"),
    }
}
