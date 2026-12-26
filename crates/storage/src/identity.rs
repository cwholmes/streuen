use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::crypto::{HybridKemPublicKey, PqSigningKeypair, PqSigningPublicKey};
use crate::error::StorageError;
use crate::hash::ContentHash;

/// Maximum multihash byte length supported by [`PeerId`].
pub const MAX_PEER_ID_BYTES: usize = 72;

/// Protobuf `KeyType::Ed25519` discriminant matching libp2p's key protobuf schema for
/// seamless persistence and wire compatibility.
const KEY_TYPE_ED25519: u64 = 1;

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
        let _ = getrandom::fill(&mut raw[2..]);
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
        let s = self.to_base58();
        if s.len() > 12 {
            format!("{}...{}", &s[..6], &s[s.len() - 4..])
        } else {
            s
        }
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
                let mut buf = Vec::with_capacity(seq.size_hint().unwrap_or(38).min(MAX_PEER_ID_BYTES));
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

fn decode_varint(input: &[u8]) -> Option<(u64, usize)> {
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

/// Stable user-level identity derived from a Root Ed25519 public key (base58 PeerId representation).
///
/// Unlike a device [`PeerId`]—which identifies a single device/node on the network—a `UserId`
/// represents the human account across all authorized devices (desktop, phone, web, etc.).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct UserId(String);

impl UserId {
    pub fn from_root_public_key(public_key: &SigningPublicKey) -> Self {
        Self(public_key.to_peer_id().to_base58())
    }

    pub fn from_root_keypair(keypair: &SigningKeypair) -> Self {
        Self::from_root_public_key(&keypair.public())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn short(&self) -> String {
        let s = &self.0;
        if s.len() > 12 {
            format!("{}...{}", &s[..6], &s[s.len() - 4..])
        } else {
            s.clone()
        }
    }

    /// Derive a 32-byte symmetric key for encrypting account-private data from a root keypair.
    pub fn derive_account_key(root_keypair: &SigningKeypair) -> Result<[u8; 32], StorageError> {
        let proto = root_keypair.to_protobuf_encoding()?;
        let mut hasher = Sha256::new();
        hasher.update(b"streuen-account-state-key-v1");
        hasher.update(&proto);
        let out = hasher.finalize();
        let mut key = [0u8; 32];
        key.copy_from_slice(&out);
        Ok(key)
    }
}

impl fmt::Display for UserId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for UserId {
    type Err = StorageError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.trim().is_empty() {
            return Err(StorageError::InvalidIdentityChain(
                "user id cannot be empty".into(),
            ));
        }
        Ok(Self(s.trim().to_string()))
    }
}

/// An active device authorized in a user's `IdentityChain`, including its classical Ed25519 key,
/// NIST FIPS 204 ML-DSA-65 post-quantum signing key, and Hybrid X25519 + ML-KEM-1024 KEM key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorizedDevice {
    pub peer_id: PeerId,
    pub public_key_protobuf: Vec<u8>,
    #[serde(default)]
    pub pq_signing_public_key: Option<PqSigningPublicKey>,
    #[serde(default)]
    pub hybrid_kem_public_key: Option<HybridKemPublicKey>,
    pub device_name: String,
    pub authorized_at_ms: u64,
}

impl AuthorizedDevice {
    pub fn public_key(&self) -> Result<SigningPublicKey, StorageError> {
        SigningPublicKey::try_decode_protobuf(&self.public_key_protobuf)
    }
}

/// Signed operation stored in a user's personal Identity Chain (Sigchain).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum IdentityAction {
    Genesis {
        root_public_key: Vec<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        root_pq_signing_public_key: Option<PqSigningPublicKey>,
        initial_device_peer_id: PeerId,
        initial_device_public_key: Vec<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        initial_device_pq_signing_key: Option<PqSigningPublicKey>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        initial_device_kem_key: Option<HybridKemPublicKey>,
        device_name: String,
    },
    AuthorizeDevice {
        device_peer_id: PeerId,
        device_public_key: Vec<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device_pq_signing_key: Option<PqSigningPublicKey>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device_kem_key: Option<HybridKemPublicKey>,
        device_name: String,
    },
    RevokeDevice {
        device_peer_id: PeerId,
        reason: Option<String>,
    },
}

#[derive(Serialize)]
struct IdentityEntryBody<'a> {
    seq: u64,
    prev: &'a Option<ContentHash>,
    timestamp_ms: u64,
    action: &'a IdentityAction,
    signer_public_key: &'a [u8],
}

/// A single hash-linked, hybrid-signed (Ed25519 + ML-DSA-65) entry in a user's `IdentityChain`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentityEntry {
    pub id: ContentHash,
    pub seq: u64,
    pub prev: Option<ContentHash>,
    pub timestamp_ms: u64,
    pub action: IdentityAction,
    pub signer_public_key: Vec<u8>,
    pub signature: Vec<u8>,
    /// Post-quantum NIST FIPS 204 ML-DSA-65 signature over the canonical entry body.
    #[serde(default)]
    pub pq_signature: Option<Vec<u8>>,
}

impl IdentityEntry {
    fn canonical_bytes(&self) -> Result<Vec<u8>, StorageError> {
        let body = IdentityEntryBody {
            seq: self.seq,
            prev: &self.prev,
            timestamp_ms: self.timestamp_ms,
            action: &self.action,
            signer_public_key: &self.signer_public_key,
        };
        Ok(serde_json::to_vec(&body)?)
    }

    fn new_signed(
        seq: u64,
        prev: Option<ContentHash>,
        timestamp_ms: u64,
        action: IdentityAction,
        signer: &SigningKeypair,
        pq_signer: Option<&PqSigningKeypair>,
    ) -> Result<Self, StorageError> {
        let signer_public_key = signer.public().encode_protobuf();
        let body = IdentityEntryBody {
            seq,
            prev: &prev,
            timestamp_ms,
            action: &action,
            signer_public_key: &signer_public_key,
        };
        let canonical = serde_json::to_vec(&body)?;
        let id = ContentHash::digest(&canonical);
        let signature = signer.sign(&canonical)?;
        let pq_signature = match pq_signer {
            Some(pq) => Some(pq.sign(&canonical)?),
            None => None,
        };

        Ok(Self {
            id,
            seq,
            prev,
            timestamp_ms,
            action,
            signer_public_key,
            signature,
            pq_signature,
        })
    }

    fn verify_hash_and_signatures(
        &self,
        expected_pq_key: Option<&PqSigningPublicKey>,
    ) -> Result<SigningPublicKey, StorageError> {
        let canonical = self.canonical_bytes()?;
        let computed = ContentHash::digest(&canonical);
        if computed != self.id {
            return Err(StorageError::InvalidHash {
                expected: self.id,
                computed,
            });
        }
        let signer_pub = SigningPublicKey::try_decode_protobuf(&self.signer_public_key)?;
        if !signer_pub.verify(&canonical, &self.signature) {
            return Err(StorageError::InvalidSignature);
        }

        if let Some(pq_pub) = expected_pq_key {
            let pq_sig = self
                .pq_signature
                .as_deref()
                .ok_or(StorageError::InvalidSignature)?;
            pq_pub.verify(&canonical, pq_sig)?;
        }

        Ok(signer_pub)
    }
}

/// Append-only, cryptographically verified hash chain binding classical & post-quantum device keys
/// to a `UserId`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentityChain {
    pub user_id: UserId,
    pub root_public_key: Vec<u8>,
    #[serde(default)]
    pub root_pq_signing_public_key: Option<PqSigningPublicKey>,
    pub entries: Vec<IdentityEntry>,
}

impl IdentityChain {
    /// Create a brand-new Identity Chain with classical Ed25519 keys (legacy helper).
    pub fn create(
        root_keypair: &SigningKeypair,
        initial_device_keypair: &SigningKeypair,
        device_name: impl Into<String>,
        timestamp_ms: u64,
    ) -> Result<Self, StorageError> {
        Self::create_hybrid(
            root_keypair,
            None,
            initial_device_keypair,
            None,
            None,
            device_name,
            timestamp_ms,
        )
    }

    /// Create a brand-new Identity Chain with **Hybrid Classical + Post-Quantum keys**
    /// (Ed25519 + ML-DSA-65 signing keys, plus X25519 + ML-KEM-1024 device KEM key).
    pub fn create_hybrid(
        root_keypair: &SigningKeypair,
        root_pq_signer: Option<&PqSigningKeypair>,
        initial_device_keypair: &SigningKeypair,
        initial_device_pq_pub: Option<PqSigningPublicKey>,
        initial_device_kem_pub: Option<HybridKemPublicKey>,
        device_name: impl Into<String>,
        timestamp_ms: u64,
    ) -> Result<Self, StorageError> {
        let root_public_key = root_keypair.public().encode_protobuf();
        let root_pq_pub = root_pq_signer.map(|k| k.public.clone());
        let user_id = UserId::from_root_keypair(root_keypair);
        let initial_device_public_key = initial_device_keypair.public().encode_protobuf();
        let initial_device_peer_id = initial_device_keypair.public().to_peer_id();

        let genesis = IdentityEntry::new_signed(
            0,
            None,
            timestamp_ms,
            IdentityAction::Genesis {
                root_public_key: root_public_key.clone(),
                root_pq_signing_public_key: root_pq_pub.clone(),
                initial_device_peer_id,
                initial_device_public_key,
                initial_device_pq_signing_key: initial_device_pq_pub,
                initial_device_kem_key: initial_device_kem_pub,
                device_name: device_name.into(),
            },
            root_keypair,
            root_pq_signer,
        )?;

        let chain = Self {
            user_id,
            root_public_key,
            root_pq_signing_public_key: root_pq_pub,
            entries: vec![genesis],
        };
        chain.verify()?;
        Ok(chain)
    }

    /// Authorize an additional device using classical keys.
    pub fn authorize_device(
        &mut self,
        signer_keypair: &SigningKeypair,
        device_public_key: &SigningPublicKey,
        device_name: impl Into<String>,
        timestamp_ms: u64,
    ) -> Result<IdentityEntry, StorageError> {
        self.authorize_device_hybrid(
            signer_keypair,
            None,
            device_public_key,
            None,
            None,
            device_name,
            timestamp_ms,
        )
    }

    /// Authorize an additional device with Hybrid Post-Quantum signing & KEM public keys.
    #[allow(clippy::too_many_arguments)]
    pub fn authorize_device_hybrid(
        &mut self,
        signer_keypair: &SigningKeypair,
        signer_pq_keypair: Option<&PqSigningKeypair>,
        device_public_key: &SigningPublicKey,
        device_pq_signing_key: Option<PqSigningPublicKey>,
        device_kem_key: Option<HybridKemPublicKey>,
        device_name: impl Into<String>,
        timestamp_ms: u64,
    ) -> Result<IdentityEntry, StorageError> {
        let prev = self.head_hash();
        let seq = self.entries.len() as u64;
        let entry = IdentityEntry::new_signed(
            seq,
            prev,
            timestamp_ms,
            IdentityAction::AuthorizeDevice {
                device_peer_id: device_public_key.to_peer_id(),
                device_public_key: device_public_key.encode_protobuf(),
                device_pq_signing_key,
                device_kem_key,
                device_name: device_name.into(),
            },
            signer_keypair,
            signer_pq_keypair,
        )?;

        self.entries.push(entry.clone());
        if let Err(err) = self.verify() {
            self.entries.pop();
            return Err(err);
        }
        Ok(entry)
    }

    /// Revoke a previously authorized device.
    pub fn revoke_device(
        &mut self,
        signer_keypair: &SigningKeypair,
        device_peer_id: PeerId,
        reason: Option<String>,
        timestamp_ms: u64,
    ) -> Result<IdentityEntry, StorageError> {
        self.revoke_device_hybrid(signer_keypair, None, device_peer_id, reason, timestamp_ms)
    }

    /// Revoke a previously authorized device with hybrid Ed25519 + ML-DSA-65 signature.
    pub fn revoke_device_hybrid(
        &mut self,
        signer_keypair: &SigningKeypair,
        signer_pq_keypair: Option<&PqSigningKeypair>,
        device_peer_id: PeerId,
        reason: Option<String>,
        timestamp_ms: u64,
    ) -> Result<IdentityEntry, StorageError> {
        let prev = self.head_hash();
        let seq = self.entries.len() as u64;
        let entry = IdentityEntry::new_signed(
            seq,
            prev,
            timestamp_ms,
            IdentityAction::RevokeDevice {
                device_peer_id,
                reason,
            },
            signer_keypair,
            signer_pq_keypair,
        )?;

        self.entries.push(entry.clone());
        if let Err(err) = self.verify() {
            self.entries.pop();
            return Err(err);
        }
        Ok(entry)
    }

    pub fn head_hash(&self) -> Option<ContentHash> {
        self.entries.last().map(|e| e.id)
    }

    /// Cryptographically verify the entire chain from Genesis (checking both classical Ed25519
    /// and post-quantum ML-DSA-65 signatures) and return the map of active authorized devices.
    pub fn verify_and_collect_devices(
        &self,
    ) -> Result<BTreeMap<PeerId, AuthorizedDevice>, StorageError> {
        if self.entries.is_empty() {
            return Err(StorageError::InvalidIdentityChain(
                "identity chain cannot be empty".into(),
            ));
        }

        let root_pub = SigningPublicKey::try_decode_protobuf(&self.root_public_key)?;
        let expected_user_id = UserId::from_root_public_key(&root_pub);
        if expected_user_id != self.user_id {
            return Err(StorageError::InvalidIdentityChain(
                "user_id does not match root_public_key".into(),
            ));
        }

        let mut active_devices: BTreeMap<PeerId, AuthorizedDevice> = BTreeMap::new();
        let mut prev_hash: Option<ContentHash> = None;

        for (idx, entry) in self.entries.iter().enumerate() {
            if entry.seq != idx as u64 {
                return Err(StorageError::InvalidIdentityChain(format!(
                    "expected seq {idx}, got {}",
                    entry.seq
                )));
            }
            if entry.prev != prev_hash {
                return Err(StorageError::InvalidIdentityChain(format!(
                    "broken prev link at seq {idx}"
                )));
            }

            let signed_by_root = entry.signer_public_key == self.root_public_key;
            let signer_pub_preview = SigningPublicKey::try_decode_protobuf(&entry.signer_public_key)?;
            let signer_peer_id = signer_pub_preview.to_peer_id();

            let expected_pq_key = if signed_by_root {
                self.root_pq_signing_public_key.as_ref()
            } else {
                active_devices
                    .get(&signer_peer_id)
                    .and_then(|d| d.pq_signing_public_key.as_ref())
            };

            let _ = entry.verify_hash_and_signatures(expected_pq_key)?;

            match &entry.action {
                IdentityAction::Genesis {
                    root_public_key,
                    root_pq_signing_public_key,
                    initial_device_peer_id,
                    initial_device_public_key,
                    initial_device_pq_signing_key,
                    initial_device_kem_key,
                    device_name,
                } => {
                    if idx != 0 {
                        return Err(StorageError::InvalidIdentityChain(
                            "genesis must be entry 0".into(),
                        ));
                    }
                    if !signed_by_root
                        || root_public_key != &self.root_public_key
                        || root_pq_signing_public_key != &self.root_pq_signing_public_key
                    {
                        return Err(StorageError::InvalidIdentityChain(
                            "genesis must be signed by root key".into(),
                        ));
                    }
                    let dev_pub =
                        SigningPublicKey::try_decode_protobuf(initial_device_public_key)?;
                    if dev_pub.to_peer_id() != *initial_device_peer_id {
                        return Err(StorageError::InvalidIdentityChain(
                            "initial device peer_id does not match public key".into(),
                        ));
                    }
                    active_devices.insert(
                        *initial_device_peer_id,
                        AuthorizedDevice {
                            peer_id: *initial_device_peer_id,
                            public_key_protobuf: initial_device_public_key.clone(),
                            pq_signing_public_key: initial_device_pq_signing_key.clone(),
                            hybrid_kem_public_key: initial_device_kem_key.clone(),
                            device_name: device_name.clone(),
                            authorized_at_ms: entry.timestamp_ms,
                        },
                    );
                }
                IdentityAction::AuthorizeDevice {
                    device_peer_id,
                    device_public_key,
                    device_pq_signing_key,
                    device_kem_key,
                    device_name,
                } => {
                    if idx == 0 {
                        return Err(StorageError::InvalidIdentityChain(
                            "entry 0 must be genesis".into(),
                        ));
                    }
                    if !signed_by_root && !active_devices.contains_key(&signer_peer_id) {
                        return Err(StorageError::UnauthorizedDevice(signer_peer_id.to_base58()));
                    }
                    let dev_pub = SigningPublicKey::try_decode_protobuf(device_public_key)?;
                    if dev_pub.to_peer_id() != *device_peer_id {
                        return Err(StorageError::InvalidIdentityChain(
                            "authorized device peer_id does not match public key".into(),
                        ));
                    }
                    active_devices.insert(
                        *device_peer_id,
                        AuthorizedDevice {
                            peer_id: *device_peer_id,
                            public_key_protobuf: device_public_key.clone(),
                            pq_signing_public_key: device_pq_signing_key.clone(),
                            hybrid_kem_public_key: device_kem_key.clone(),
                            device_name: device_name.clone(),
                            authorized_at_ms: entry.timestamp_ms,
                        },
                    );
                }
                IdentityAction::RevokeDevice { device_peer_id, .. } => {
                    if idx == 0 {
                        return Err(StorageError::InvalidIdentityChain(
                            "entry 0 must be genesis".into(),
                        ));
                    }
                    if !signed_by_root && !active_devices.contains_key(&signer_peer_id) {
                        return Err(StorageError::UnauthorizedDevice(signer_peer_id.to_base58()));
                    }
                    active_devices.remove(device_peer_id);
                }
            }

            prev_hash = Some(entry.id);
        }

        Ok(active_devices)
    }

    pub fn verify(&self) -> Result<(), StorageError> {
        let _ = self.verify_and_collect_devices()?;
        Ok(())
    }

    pub fn active_devices(&self) -> Vec<AuthorizedDevice> {
        self.verify_and_collect_devices()
            .map(|m| m.into_values().collect())
            .unwrap_or_default()
    }

    pub fn is_device_authorized(&self, peer_id: &PeerId) -> bool {
        self.verify_and_collect_devices()
            .map(|m| m.contains_key(peer_id))
            .unwrap_or(false)
    }

    pub fn device_public_key(&self, peer_id: &PeerId) -> Option<SigningPublicKey> {
        let devices = self.verify_and_collect_devices().ok()?;
        devices.get(peer_id)?.public_key().ok()
    }

    pub fn device_pq_signing_key(&self, peer_id: &PeerId) -> Option<PqSigningPublicKey> {
        let devices = self.verify_and_collect_devices().ok()?;
        devices.get(peer_id)?.pq_signing_public_key.clone()
    }

    pub fn device_kem_public_key(&self, peer_id: &PeerId) -> Option<HybridKemPublicKey> {
        let devices = self.verify_and_collect_devices().ok()?;
        devices.get(peer_id)?.hybrid_kem_public_key.clone()
    }

    /// Merge another verified IdentityChain for the same user if it extends our current chain.
    pub fn merge(&mut self, other: &IdentityChain) -> Result<bool, StorageError> {
        if other.user_id != self.user_id || other.root_public_key != self.root_public_key {
            return Err(StorageError::InvalidIdentityChain(
                "cannot merge identity chains from different users".into(),
            ));
        }
        other.verify()?;
        if other.entries.len() > self.entries.len()
            && self
                .entries
                .iter()
                .zip(other.entries.iter())
                .all(|(a, b)| a.id == b.id)
        {
            self.entries = other.entries.clone();
            return Ok(true);
        }
        Ok(false)
    }
}
