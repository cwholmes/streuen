use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::abbreviate_id;
use super::keys::{SigningKeypair, SigningPublicKey};
use super::peer_id::PeerId;
use crate::crypto::{HybridKemPublicKey, PqSigningKeypair, PqSigningPublicKey};
use crate::error::StorageError;
use crate::hash::ContentHash;

/// Stable user-level identity derived from a Root Ed25519 public key (base58 PeerId representation).
///
/// Unlike a device [`PeerId`]—which identifies a single device/node on the network—a `UserId`
/// represents the human account across all authorized devices (desktop, phone, web, etc.).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct UserId(String);

impl UserId {
    /// Derive a `UserId` from a root [`SigningPublicKey`].
    pub fn from_root_public_key(public_key: &SigningPublicKey) -> Self {
        Self(public_key.to_peer_id().to_base58())
    }

    /// Derive a `UserId` from a root [`SigningKeypair`].
    pub fn from_root_keypair(keypair: &SigningKeypair) -> Self {
        Self::from_root_public_key(&keypair.public())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Abbreviated display form (`12D3Ko...abcd`).
    pub fn short(&self) -> String {
        abbreviate_id(&self.0)
    }

    /// Derive a 32-byte symmetric key for encrypting account-private data from a root keypair.
    pub fn derive_account_key(root_keypair: &SigningKeypair) -> Result<[u8; 32], StorageError> {
        let proto = Zeroizing::new(root_keypair.to_protobuf_encoding()?);
        let mut hasher = Sha256::new();
        hasher.update(b"streuen-account-state-key-v1");
        hasher.update(&*proto);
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
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return Err(StorageError::InvalidIdentityChain(
                "user id cannot be empty".into(),
            ));
        }
        Ok(Self(trimmed.to_string()))
    }
}

/// An active device authorized in a user's [`IdentityChain`], including its classical Ed25519 key,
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
    /// Decode the device's classical Ed25519 verifying key.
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

/// A single hash-linked, hybrid-signed (Ed25519 + ML-DSA-65) entry in a user's [`IdentityChain`].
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
        let pq_signature = pq_signer.map(|pq| pq.sign(&canonical)).transpose()?;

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
        signer_pub: &SigningPublicKey,
        expected_pq_key: Option<&PqSigningPublicKey>,
    ) -> Result<(), StorageError> {
        let canonical = self.canonical_bytes()?;
        let computed = ContentHash::digest(&canonical);
        if computed != self.id {
            return Err(StorageError::InvalidHash {
                expected: self.id,
                computed,
            });
        }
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

        Ok(())
    }
}

/// Append-only, cryptographically verified hash chain binding classical & post-quantum device keys
/// to a [`UserId`].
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
        self.append_and_verify(
            IdentityAction::AuthorizeDevice {
                device_peer_id: device_public_key.to_peer_id(),
                device_public_key: device_public_key.encode_protobuf(),
                device_pq_signing_key,
                device_kem_key,
                device_name: device_name.into(),
            },
            signer_keypair,
            signer_pq_keypair,
            timestamp_ms,
        )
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
        self.append_and_verify(
            IdentityAction::RevokeDevice {
                device_peer_id,
                reason,
            },
            signer_keypair,
            signer_pq_keypair,
            timestamp_ms,
        )
    }

    fn append_and_verify(
        &mut self,
        action: IdentityAction,
        signer_keypair: &SigningKeypair,
        signer_pq_keypair: Option<&PqSigningKeypair>,
        timestamp_ms: u64,
    ) -> Result<IdentityEntry, StorageError> {
        let prev = self.head_hash();
        let seq = self.entries.len() as u64;
        let entry = IdentityEntry::new_signed(
            seq,
            prev,
            timestamp_ms,
            action,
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

    /// Return the content hash of the latest chain entry.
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
        if UserId::from_root_public_key(&root_pub) != self.user_id {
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
            let signer_pub = SigningPublicKey::try_decode_protobuf(&entry.signer_public_key)?;
            let signer_peer_id = signer_pub.to_peer_id();

            let expected_pq_key = if signed_by_root {
                self.root_pq_signing_public_key.as_ref()
            } else {
                active_devices
                    .get(&signer_peer_id)
                    .and_then(|d| d.pq_signing_public_key.as_ref())
            };

            entry.verify_hash_and_signatures(&signer_pub, expected_pq_key)?;
            self.apply_verified_action(idx, entry, signed_by_root, signer_peer_id, &mut active_devices)?;
            prev_hash = Some(entry.id);
        }

        Ok(active_devices)
    }

    fn apply_verified_action(
        &self,
        idx: usize,
        entry: &IdentityEntry,
        signed_by_root: bool,
        signer_peer_id: PeerId,
        active_devices: &mut BTreeMap<PeerId, AuthorizedDevice>,
    ) -> Result<(), StorageError> {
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
                verify_device_key_matches_peer_id(
                    initial_device_public_key,
                    *initial_device_peer_id,
                    "initial device peer_id does not match public key",
                )?;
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
                ensure_non_genesis_authorized(idx, signed_by_root, signer_peer_id, active_devices)?;
                verify_device_key_matches_peer_id(
                    device_public_key,
                    *device_peer_id,
                    "authorized device peer_id does not match public key",
                )?;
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
                ensure_non_genesis_authorized(idx, signed_by_root, signer_peer_id, active_devices)?;
                active_devices.remove(device_peer_id);
            }
        }
        Ok(())
    }

    /// Cryptographically verify the entire chain.
    pub fn verify(&self) -> Result<(), StorageError> {
        let _ = self.verify_and_collect_devices()?;
        Ok(())
    }

    /// Return all currently active authorized devices.
    pub fn active_devices(&self) -> Vec<AuthorizedDevice> {
        self.verify_and_collect_devices()
            .map(|m| m.into_values().collect())
            .unwrap_or_default()
    }

    /// Look up a single verified active [`AuthorizedDevice`] in one chain verification pass.
    pub fn authorized_device(&self, peer_id: &PeerId) -> Option<AuthorizedDevice> {
        self.verify_and_collect_devices().ok()?.remove(peer_id)
    }

    pub fn is_device_authorized(&self, peer_id: &PeerId) -> bool {
        self.verify_and_collect_devices()
            .is_ok_and(|m| m.contains_key(peer_id))
    }

    pub fn device_public_key(&self, peer_id: &PeerId) -> Option<SigningPublicKey> {
        self.authorized_device(peer_id)?.public_key().ok()
    }

    pub fn device_pq_signing_key(&self, peer_id: &PeerId) -> Option<PqSigningPublicKey> {
        self.authorized_device(peer_id)?.pq_signing_public_key
    }

    pub fn device_kem_public_key(&self, peer_id: &PeerId) -> Option<HybridKemPublicKey> {
        self.authorized_device(peer_id)?.hybrid_kem_public_key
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

fn verify_device_key_matches_peer_id(
    public_key_protobuf: &[u8],
    expected_peer_id: PeerId,
    mismatch_msg: &str,
) -> Result<(), StorageError> {
    let dev_pub = SigningPublicKey::try_decode_protobuf(public_key_protobuf)?;
    if dev_pub.to_peer_id() != expected_peer_id {
        return Err(StorageError::InvalidIdentityChain(mismatch_msg.into()));
    }
    Ok(())
}

fn ensure_non_genesis_authorized(
    idx: usize,
    signed_by_root: bool,
    signer_peer_id: PeerId,
    active_devices: &BTreeMap<PeerId, AuthorizedDevice>,
) -> Result<(), StorageError> {
    if idx == 0 {
        return Err(StorageError::InvalidIdentityChain(
            "entry 0 must be genesis".into(),
        ));
    }
    if !signed_by_root && !active_devices.contains_key(&signer_peer_id) {
        return Err(StorageError::UnauthorizedDevice(signer_peer_id.to_base58()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::HybridKemKeypair;

    #[test]
    fn hybrid_identity_chain_requires_both_ed25519_and_mldsa65() {
        let root = SigningKeypair::generate_ed25519();
        let root_pq = PqSigningKeypair::generate().unwrap();
        let desktop = SigningKeypair::generate_ed25519();
        let desktop_pq = PqSigningKeypair::generate().unwrap();
        let desktop_kem = HybridKemKeypair::generate().unwrap();
        let phone = SigningKeypair::generate_ed25519();
        let phone_pq = PqSigningKeypair::generate().unwrap();
        let phone_kem = HybridKemKeypair::generate().unwrap();

        let mut chain = IdentityChain::create_hybrid(
            &root,
            Some(&root_pq),
            &desktop,
            Some(desktop_pq.public.clone()),
            Some(desktop_kem.public.clone()),
            "Desktop",
            1000,
        )
        .unwrap();
        assert_eq!(chain.active_devices().len(), 1);

        // Authorizing Phone without Desktop's ML-DSA-65 signature MUST fail.
        let missing_pq = chain.authorize_device_hybrid(
            &desktop,
            None,
            &phone.public(),
            Some(phone_pq.public.clone()),
            Some(phone_kem.public.clone()),
            "Phone",
            2000,
        );
        assert!(matches!(missing_pq, Err(StorageError::InvalidSignature)));

        // Authorizing Phone with BOTH Ed25519 + ML-DSA-65 succeeds.
        chain
            .authorize_device_hybrid(
                &desktop,
                Some(&desktop_pq),
                &phone.public(),
                Some(phone_pq.public.clone()),
                Some(phone_kem.public.clone()),
                "Phone",
                2000,
            )
            .unwrap();
        assert_eq!(chain.active_devices().len(), 2);
        assert_eq!(
            chain.device_kem_public_key(&phone.public().to_peer_id()),
            Some(phone_kem.public.clone())
        );

        // Revoke Phone with hybrid signature.
        chain
            .revoke_device_hybrid(
                &root,
                Some(&root_pq),
                phone.public().to_peer_id(),
                Some("lost".into()),
                3000,
            )
            .unwrap();
        assert_eq!(chain.active_devices().len(), 1);
    }

    #[test]
    fn peer_id_and_signing_keypair_roundtrip() {
        let kp = SigningKeypair::generate_ed25519();
        let encoded = kp.to_protobuf_encoding().unwrap();
        let decoded = SigningKeypair::from_protobuf_encoding(&encoded).unwrap();
        assert_eq!(kp.public().to_peer_id(), decoded.public().to_peer_id());

        let pid = kp.public().to_peer_id();
        let parsed: PeerId = pid.to_base58().parse().unwrap();
        assert_eq!(parsed, pid);
        assert!(PeerId::from_bytes(&[]).is_err());
    }
}
