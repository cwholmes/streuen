use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use super::abbreviate_id;
use super::keys::SigningPublicKey;
use crate::error::StorageError;

/// Maximum multihash byte length supported by [`PeerId`].
pub const MAX_PEER_ID_BYTES: usize = 72;

/// Multihash identity code (`0x00`) used for inline Ed25519 public key peer identifiers.
const MULTIHASH_CODE_IDENTITY: u8 = 0x00;
/// Multihash SHA-256 code (`0x12`).
const MULTIHASH_CODE_SHA2_256: u8 = 0x12;

/// Backend-agnostic cryptographic identifier for a device/node on a P2P network.
///
/// Internally stores a validated multihash byte sequence (up to [`MAX_PEER_ID_BYTES`]), making it
/// stack-allocated, `Copy`, and byte-for-byte compatible with libp2p `PeerId`s in JSON (base58
/// string) and CBOR (raw bytes) without coupling storage or frontends to `libp2p`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PeerId {
    len: u8,
    bytes: [u8; MAX_PEER_ID_BYTES],
}

impl PeerId {
    /// Validate and construct a `PeerId` from its canonical multihash bytes.
    pub fn from_bytes(data: &[u8]) -> Result<Self, StorageError> {
        if data.is_empty() || data.len() > MAX_PEER_ID_BYTES {
            return Err(StorageError::InvalidPeerId(format!(
                "invalid peer id length: {}",
                data.len()
            )));
        }

        // Validate unsigned varint multihash framing: <code:varint> <size:varint> <digest:size bytes>
        let (_code, pos) = decode_varint(data)
            .ok_or_else(|| StorageError::InvalidPeerId("invalid multihash code varint".into()))?;
        let (digest_len, header_len) = decode_varint(&data[pos..])
            .ok_or_else(|| StorageError::InvalidPeerId("invalid multihash length varint".into()))?;
        let total_header = pos + header_len;
        let remaining = data.len().saturating_sub(total_header);
        if digest_len == 0 || digest_len as usize != remaining {
            return Err(StorageError::InvalidPeerId(format!(
                "multihash digest length mismatch: declared {digest_len}, actual {remaining}"
            )));
        }

        let mut bytes = [0u8; MAX_PEER_ID_BYTES];
        bytes[..data.len()].copy_from_slice(data);
        Ok(Self {
            len: data.len() as u8,
            bytes,
        })
    }

    /// Derive the canonical `PeerId` for a classical Ed25519 [`SigningPublicKey`].
    pub fn from_public_key(public_key: &SigningPublicKey) -> Self {
        let encoded_pub = public_key.encode_protobuf();
        debug_assert_eq!(encoded_pub.len(), 36);
        let mut raw = [0u8; 38];
        raw[0] = MULTIHASH_CODE_IDENTITY;
        raw[1] = encoded_pub.len() as u8;
        raw[2..].copy_from_slice(&encoded_pub);
        Self::from_bytes(&raw).expect("ed25519 identity multihash is always valid")
    }

    /// Generate a random valid `PeerId` (useful for tests and local loopback routing).
    pub fn random() -> Self {
        let mut raw = [0u8; 34];
        raw[0] = MULTIHASH_CODE_SHA2_256;
        raw[1] = 32;
        getrandom::fill(&mut raw[2..]).expect("CSPRNG failure generating random PeerId");
        Self::from_bytes(&raw).expect("random sha2-256 multihash is always valid")
    }

    /// Return the raw multihash bytes of this `PeerId`.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len as usize]
    }

    /// Return an owned `Vec<u8>` of the canonical multihash bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.as_bytes().to_vec()
    }

    /// Encode this `PeerId` as canonical Base58btc (e.g. `12D3KooW...`).
    pub fn to_base58(&self) -> String {
        bs58::encode(self.as_bytes()).into_string()
    }

    /// Abbreviated display form (`12D3Ko...abcd`).
    pub fn short(&self) -> String {
        abbreviate_id(&self.to_base58())
    }
}

impl fmt::Display for PeerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_base58())
    }
}

impl fmt::Debug for PeerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PeerId({})", self.to_base58())
    }
}

impl FromStr for PeerId {
    type Err = StorageError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return Err(StorageError::InvalidPeerId("peer id cannot be empty".into()));
        }
        let decoded = bs58::decode(trimmed)
            .into_vec()
            .map_err(|e| StorageError::InvalidPeerId(format!("invalid base58: {e}")))?;
        Self::from_bytes(&decoded)
    }
}

impl Serialize for PeerId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if serializer.is_human_readable() {
            serializer.serialize_str(&self.to_base58())
        } else {
            serializer.serialize_bytes(self.as_bytes())
        }
    }
}

impl<'de> Deserialize<'de> for PeerId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct PeerIdVisitor;

        impl<'de> de::Visitor<'de> for PeerIdVisitor {
            type Value = PeerId;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a base58 peer id string or multihash byte sequence")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                PeerId::from_str(v).map_err(de::Error::custom)
            }

            fn visit_bytes<E: de::Error>(self, v: &[u8]) -> Result<Self::Value, E> {
                PeerId::from_bytes(v).map_err(de::Error::custom)
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut buf =
                    Vec::with_capacity(seq.size_hint().unwrap_or(38).min(MAX_PEER_ID_BYTES));
                while let Some(b) = seq.next_element::<u8>()? {
                    if buf.len() >= MAX_PEER_ID_BYTES {
                        return Err(de::Error::custom("peer id byte sequence too long"));
                    }
                    buf.push(b);
                }
                PeerId::from_bytes(&buf).map_err(de::Error::custom)
            }
        }

        if deserializer.is_human_readable() {
            deserializer.deserialize_str(PeerIdVisitor)
        } else {
            deserializer.deserialize_bytes(PeerIdVisitor)
        }
    }
}

pub(super) fn decode_varint(input: &[u8]) -> Option<(u64, usize)> {
    let mut val = 0u64;
    let mut shift = 0u32;
    for (idx, &byte) in input.iter().enumerate() {
        if shift >= 64 {
            return None;
        }
        val |= ((byte & 0x7F) as u64) << shift;
        if (byte & 0x80) == 0 {
            return Some((val, idx + 1));
        }
        shift += 7;
    }
    None
}
