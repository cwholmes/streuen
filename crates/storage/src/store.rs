use std::collections::BTreeMap;
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use libp2p::PeerId;
use libp2p::identity::Keypair;
use serde::{Deserialize, Serialize};

use crate::account_state::{
    AccountStateEntry, AccountStateLog, AccountStateOp, AccountStateView, ContactRecord,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::crypto::EncryptedAtRestEnvelope;
use crate::crypto::{
    ConversationKey, ConversationKeyRing, HybridKemKeypair, HybridKemPublicKey, PqSigningKeypair,
    PqSigningPublicKey, WrappedConversationKey,
};
use crate::dag::{ConversationId, ConversationLog, MessageBlock, MessagePayload};
use crate::error::StorageError;
use crate::hash::ContentHash;
use crate::identity::{IdentityChain, UserId};
use crate::media::{ChannelInfo, ChannelKind, MediaSettings};
use crate::now_ms;

/// Full persisted snapshot of a Streuen node's local identity (classical + PQ keys),
/// known peer chains, E2EE conversation key rings, encrypted conversation DAGs, and account state.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LocalNodeState {
    pub display_name: String,
    pub device_name: String,
    pub root_keypair_protobuf: Option<Vec<u8>>,
    #[serde(default)]
    pub root_pq_signing_keypair: Option<PqSigningKeypair>,
    pub device_keypair_protobuf: Vec<u8>,
    #[serde(default)]
    pub device_pq_signing_keypair: Option<PqSigningKeypair>,
    #[serde(default)]
    pub device_hybrid_kem_keypair: Option<HybridKemKeypair>,
    pub identity_chain: IdentityChain,
    pub known_identities: BTreeMap<UserId, IdentityChain>,
    #[serde(default)]
    pub peer_display_names: BTreeMap<UserId, String>,
    #[serde(default)]
    pub conversation_keys: BTreeMap<ConversationId, ConversationKeyRing>,
    pub conversations: BTreeMap<ConversationId, ConversationLog>,
    pub account_state: AccountStateLog,
    #[serde(default)]
    pub media_settings: MediaSettings,
}

/// Pluggable persistence backend (`FileStorage` on native, `MemoryStorage` in tests/WASM).
pub trait StorageBackend: Send + Sync {
    fn load(&self) -> Result<Option<LocalNodeState>, StorageError>;
    fn save(&self, state: &LocalNodeState) -> Result<(), StorageError>;
}

/// In-memory persistence backend (suitable for tests and WASM sessions).
#[derive(Default)]
pub struct MemoryStorage {
    state: Mutex<Option<LocalNodeState>>,
}

impl MemoryStorage {
    pub fn new() -> Self {
        Self::default()
    }
}

impl StorageBackend for MemoryStorage {
    fn load(&self) -> Result<Option<LocalNodeState>, StorageError> {
        Ok(self.state.lock().unwrap().clone())
    }

    fn save(&self, state: &LocalNodeState) -> Result<(), StorageError> {
        *self.state.lock().unwrap() = Some(state.clone());
        Ok(())
    }
}

/// Atomic filesystem storage backend for native platforms with optional **Argon2id + AES-256-GCM**
/// encryption at rest (controlled via `STREUEN_PASSPHRASE` or `FileStorage::with_passphrase`)
/// and restrictive `0o600` file permissions on Unix.
#[cfg(not(target_arch = "wasm32"))]
pub struct FileStorage {
    path: PathBuf,
    passphrase: Option<String>,
}

#[cfg(not(target_arch = "wasm32"))]
impl FileStorage {
    pub fn new(data_dir: &Path) -> Self {
        let passphrase = std::env::var("STREUEN_PASSPHRASE")
            .ok()
            .filter(|p| !p.is_empty());
        Self {
            path: data_dir.join("streuen_state.json"),
            passphrase,
        }
    }

    pub fn with_passphrase(data_dir: &Path, passphrase: String) -> Self {
        Self {
            path: data_dir.join("streuen_state.json"),
            passphrase: Some(passphrase),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn is_encrypted_at_rest(&self) -> bool {
        self.passphrase.is_some()
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn restrict_permissions(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl StorageBackend for FileStorage {
    fn load(&self) -> Result<Option<LocalNodeState>, StorageError> {
        if !self.path.exists() {
            return Ok(None);
        }
        let raw = std::fs::read(&self.path)?;
        let json_bytes = if let Ok(env) = serde_json::from_slice::<EncryptedAtRestEnvelope>(&raw) {
            let pass = self.passphrase.as_deref().ok_or_else(|| {
                StorageError::Crypto(
                    "state file is encrypted; set STREUEN_PASSPHRASE to unlock".into(),
                )
            })?;
            env.decrypt(pass)?
        } else {
            raw
        };
        let state: LocalNodeState = serde_json::from_slice(&json_bytes)?;
        state.identity_chain.verify()?;
        Ok(Some(state))
    }

    fn save(&self, state: &LocalNodeState) -> Result<(), StorageError> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json_bytes = serde_json::to_vec_pretty(state)?;
        let out_bytes = if let Some(pass) = self.passphrase.as_deref() {
            let envelope = EncryptedAtRestEnvelope::encrypt(&json_bytes, pass)?;
            serde_json::to_vec_pretty(&envelope)?
        } else {
            json_bytes
        };
        let tmp_path = self.path.with_extension("json.tmp");
        std::fs::write(&tmp_path, out_bytes)?;
        restrict_permissions(&tmp_path);
        std::fs::rename(&tmp_path, &self.path)?;
        restrict_permissions(&self.path);
        Ok(())
    }
}

/// High-level local store coordinating hybrid classical+PQ identity, E2EE conversation key rings,
/// known peer chains, encrypted conversation DAGs, and account state.
pub struct LocalStore {
    backend: Box<dyn StorageBackend>,
    state: LocalNodeState,
    device_keypair: Keypair,
    root_keypair: Option<Keypair>,
    device_pq_signing_keypair: PqSigningKeypair,
    device_hybrid_kem_keypair: HybridKemKeypair,
}

impl LocalStore {
    /// Load existing persisted state (automatically migrating legacy pre-PQ state files by
    /// generating and authorizing missing ML-DSA-65 and Hybrid X25519+ML-KEM-1024 keys) or
    /// initialize a fresh hybrid classical + post-quantum identity.
    pub fn load_or_init(
        display_name: String,
        device_name: String,
        backend: Box<dyn StorageBackend>,
    ) -> Result<Self, StorageError> {
        if let Some(mut state) = backend.load()? {
            let device_keypair = Keypair::from_protobuf_encoding(&state.device_keypair_protobuf)
                .map_err(|e| StorageError::InvalidKeypair(e.to_string()))?;
            let root_keypair = match &state.root_keypair_protobuf {
                Some(bytes) => Some(
                    Keypair::from_protobuf_encoding(bytes)
                        .map_err(|e| StorageError::InvalidKeypair(e.to_string()))?,
                ),
                None => None,
            };

            let mut migrated = false;

            let device_pq_signing_keypair = match state.device_pq_signing_keypair.clone() {
                Some(kp) => kp,
                None => {
                    let kp = PqSigningKeypair::generate()?;
                    state.device_pq_signing_keypair = Some(kp.clone());
                    migrated = true;
                    kp
                }
            };

            let device_hybrid_kem_keypair = match state.device_hybrid_kem_keypair.clone() {
                Some(kp) => kp,
                None => {
                    let kp = HybridKemKeypair::generate()?;
                    state.device_hybrid_kem_keypair = Some(kp.clone());
                    migrated = true;
                    kp
                }
            };

            // If this device's IdentityChain entry predates PQ keys, publish the newly generated
            // ML-DSA-65 and X25519+ML-KEM-1024 public keys by appending an AuthorizeDevice entry.
            let local_peer_id = device_keypair.public().to_peer_id();
            let needs_chain_upgrade = state
                .identity_chain
                .device_pq_signing_key(&local_peer_id)
                .is_none()
                || state
                    .identity_chain
                    .device_kem_public_key(&local_peer_id)
                    .is_none();

            if needs_chain_upgrade && state.identity_chain.is_device_authorized(&local_peer_id) {
                let signer = root_keypair.as_ref().unwrap_or(&device_keypair);
                // Signer did not yet have a PQ key bound on the chain before this upgrade entry.
                let existing_signer_pq = if root_keypair.is_some()
                    && state.identity_chain.root_pq_signing_public_key.is_some()
                {
                    state.root_pq_signing_keypair.as_ref()
                } else if state
                    .identity_chain
                    .device_pq_signing_key(&local_peer_id)
                    .is_some()
                {
                    Some(&device_pq_signing_keypair)
                } else {
                    None
                };

                state.identity_chain.authorize_device_hybrid(
                    signer,
                    existing_signer_pq,
                    &device_keypair.public(),
                    Some(device_pq_signing_keypair.public.clone()),
                    Some(device_hybrid_kem_keypair.public.clone()),
                    state.device_name.clone(),
                    now_ms(),
                )?;
                state.known_identities.insert(
                    state.identity_chain.user_id.clone(),
                    state.identity_chain.clone(),
                );
                migrated = true;
            }

            // Ensure every pre-existing conversation has a ConversationKeyRing ready for E2EE.
            let existing_conv_ids: Vec<ConversationId> =
                state.conversations.keys().cloned().collect();
            for conv_id in existing_conv_ids {
                if !state.conversation_keys.contains_key(&conv_id) {
                    state
                        .conversation_keys
                        .insert(conv_id, ConversationKeyRing::generate_initial()?);
                    migrated = true;
                }
            }

            if migrated {
                backend.save(&state)?;
            }

            return Ok(Self {
                backend,
                state,
                device_keypair,
                root_keypair,
                device_pq_signing_keypair,
                device_hybrid_kem_keypair,
            });
        }

        let root_keypair = Keypair::generate_ed25519();
        let root_pq_signing_keypair = PqSigningKeypair::generate()?;
        let device_keypair = Keypair::generate_ed25519();
        let device_pq_signing_keypair = PqSigningKeypair::generate()?;
        let device_hybrid_kem_keypair = HybridKemKeypair::generate()?;

        let ts = now_ms();
        let identity_chain = IdentityChain::create_hybrid(
            &root_keypair,
            Some(&root_pq_signing_keypair),
            &device_keypair,
            Some(device_pq_signing_keypair.public.clone()),
            Some(device_hybrid_kem_keypair.public.clone()),
            device_name.clone(),
            ts,
        )?;

        let mut account_state = AccountStateLog::new();
        account_state.append_local(
            &device_keypair,
            ts,
            AccountStateOp::SetDisplayName {
                name: display_name.clone(),
                updated_at_ms: ts,
            },
        )?;

        let mut known_identities = BTreeMap::new();
        known_identities.insert(identity_chain.user_id.clone(), identity_chain.clone());

        let state = LocalNodeState {
            display_name,
            device_name,
            root_keypair_protobuf: Some(
                root_keypair
                    .to_protobuf_encoding()
                    .map_err(|e| StorageError::InvalidKeypair(e.to_string()))?,
            ),
            root_pq_signing_keypair: Some(root_pq_signing_keypair),
            device_keypair_protobuf: device_keypair
                .to_protobuf_encoding()
                .map_err(|e| StorageError::InvalidKeypair(e.to_string()))?,
            device_pq_signing_keypair: Some(device_pq_signing_keypair.clone()),
            device_hybrid_kem_keypair: Some(device_hybrid_kem_keypair.clone()),
            identity_chain,
            known_identities,
            peer_display_names: BTreeMap::new(),
            conversation_keys: BTreeMap::new(),
            conversations: BTreeMap::new(),
            account_state,
            media_settings: MediaSettings::default(),
        };

        backend.save(&state)?;
        Ok(Self {
            backend,
            state,
            device_keypair,
            root_keypair: Some(root_keypair),
            device_pq_signing_keypair,
            device_hybrid_kem_keypair,
        })
    }

    pub fn save(&self) -> Result<(), StorageError> {
        self.backend.save(&self.state)
    }

    pub fn user_id(&self) -> &UserId {
        &self.state.identity_chain.user_id
    }

    pub fn device_peer_id(&self) -> PeerId {
        self.device_keypair.public().to_peer_id()
    }

    pub fn device_keypair(&self) -> &Keypair {
        &self.device_keypair
    }

    pub fn root_keypair(&self) -> Option<&Keypair> {
        self.root_keypair.as_ref()
    }

    pub fn device_pq_signing_public_key(&self) -> &PqSigningPublicKey {
        &self.device_pq_signing_keypair.public
    }

    pub fn device_hybrid_kem_public_key(&self) -> &HybridKemPublicKey {
        &self.device_hybrid_kem_keypair.public
    }

    pub fn display_name(&self) -> String {
        self.state
            .account_state
            .materialize()
            .display_name
            .unwrap_or_else(|| self.state.display_name.clone())
    }

    pub fn device_name(&self) -> &str {
        &self.state.device_name
    }

    pub fn media_settings(&self) -> &MediaSettings {
        &self.state.media_settings
    }

    pub fn update_media_settings(
        &mut self,
        mut settings: MediaSettings,
    ) -> Result<MediaSettings, StorageError> {
        settings.sanitize();
        self.state.media_settings = settings.clone();
        self.save()?;
        Ok(settings)
    }

    /// Encrypt a real-time audio or video frame under the conversation's active post-quantum
    /// `ConversationKey` using AES-256-GCM + HKDF-SHA512 with bound `aad`.
    pub fn encrypt_media_frame(
        &mut self,
        conversation_id: &ConversationId,
        plaintext: &[u8],
        aad: &[u8],
    ) -> Result<(u64, ContentHash, [u8; 12], [u8; 16], Vec<u8>), StorageError> {
        let key = self.ensure_conversation_key(conversation_id)?;
        let (nonce, salt, ciphertext) = key.encrypt_with_aad(plaintext, aad)?;
        Ok((key.epoch, key.key_id, nonce, salt, ciphertext))
    }

    /// Decrypt an inbound real-time audio or video frame using the conversation's `ConversationKeyRing`.
    pub fn decrypt_media_frame(
        &self,
        conversation_id: &ConversationId,
        key_id: &ContentHash,
        nonce: &[u8; 12],
        salt: &[u8; 16],
        ciphertext: &[u8],
        aad: &[u8],
    ) -> Result<Vec<u8>, StorageError> {
        let ring = self.state.conversation_keys.get(conversation_id).ok_or_else(|| {
            StorageError::Crypto(format!("missing conversation key ring for {conversation_id}"))
        })?;
        let key = ring.get(key_id).ok_or_else(|| {
            StorageError::Crypto(format!("missing conversation key {}", key_id.short()))
        })?;
        key.decrypt_with_aad(nonce, salt, ciphertext, aad)
    }

    pub fn identity_chain(&self) -> &IdentityChain {
        &self.state.identity_chain
    }

    pub fn known_identity(&self, user_id: &UserId) -> Option<&IdentityChain> {
        if user_id == self.user_id() {
            Some(&self.state.identity_chain)
        } else {
            self.state.known_identities.get(user_id)
        }
    }

    pub fn all_known_identities(&self) -> Vec<IdentityChain> {
        self.state.known_identities.values().cloned().collect()
    }

    pub fn user_id_for_device(&self, peer_id: &PeerId) -> Option<UserId> {
        if self.state.identity_chain.is_device_authorized(peer_id) {
            return Some(self.state.identity_chain.user_id.clone());
        }
        for (uid, chain) in &self.state.known_identities {
            if chain.is_device_authorized(peer_id) {
                return Some(uid.clone());
            }
        }
        None
    }

    pub fn upsert_identity_chain(&mut self, chain: IdentityChain) -> Result<bool, StorageError> {
        chain.verify()?;
        let changed = if chain.user_id == self.state.identity_chain.user_id {
            let updated = self.state.identity_chain.merge(&chain)?;
            if updated {
                self.state
                    .known_identities
                    .insert(chain.user_id.clone(), self.state.identity_chain.clone());
            }
            updated
        } else if let Some(existing) = self.state.known_identities.get_mut(&chain.user_id) {
            existing.merge(&chain)?
        } else {
            self.state
                .known_identities
                .insert(chain.user_id.clone(), chain);
            true
        };
        if changed {
            self.save()?;
        }
        Ok(changed)
    }

    /// Authorize a newly paired device (binding its Ed25519, ML-DSA-65, and X25519+ML-KEM-1024 keys).
    pub fn authorize_new_device(
        &mut self,
        device_public_key_protobuf: &[u8],
        device_pq_signing_key: Option<PqSigningPublicKey>,
        device_kem_key: Option<HybridKemPublicKey>,
        device_name: String,
    ) -> Result<IdentityChain, StorageError> {
        let pubkey = libp2p::identity::PublicKey::try_decode_protobuf(device_public_key_protobuf)
            .map_err(|e| StorageError::InvalidPublicKey(e.to_string()))?;
        let (signer, pq_signer) = match (&self.root_keypair, &self.state.root_pq_signing_keypair) {
            (Some(rk), Some(rpq)) if self.state.identity_chain.root_pq_signing_public_key.is_some() => {
                (rk, Some(rpq))
            }
            (Some(rk), _) if self.state.identity_chain.root_pq_signing_public_key.is_none() => {
                (rk, None)
            }
            _ => (&self.device_keypair, Some(&self.device_pq_signing_keypair)),
        };
        self.state.identity_chain.authorize_device_hybrid(
            signer,
            pq_signer,
            &pubkey,
            device_pq_signing_key,
            device_kem_key,
            device_name,
            now_ms(),
        )?;
        self.state.known_identities.insert(
            self.state.identity_chain.user_id.clone(),
            self.state.identity_chain.clone(),
        );
        self.save()?;
        Ok(self.state.identity_chain.clone())
    }

    /// Revoke an authorized device from our `IdentityChain` and rotate all active conversation keys
    /// for Post-Compromise Security.
    pub fn revoke_device(
        &mut self,
        device_peer_id: PeerId,
        reason: Option<String>,
    ) -> Result<IdentityChain, StorageError> {
        let (signer, pq_signer) = match (&self.root_keypair, &self.state.root_pq_signing_keypair) {
            (Some(rk), Some(rpq)) if self.state.identity_chain.root_pq_signing_public_key.is_some() => {
                (rk, Some(rpq))
            }
            (Some(rk), _) if self.state.identity_chain.root_pq_signing_public_key.is_none() => {
                (rk, None)
            }
            _ => (&self.device_keypair, Some(&self.device_pq_signing_keypair)),
        };
        self.state.identity_chain.revoke_device_hybrid(
            signer,
            pq_signer,
            device_peer_id,
            reason,
            now_ms(),
        )?;
        self.state.known_identities.insert(
            self.state.identity_chain.user_id.clone(),
            self.state.identity_chain.clone(),
        );
        // Rotate every conversation's active epoch key so the revoked device cannot decrypt future messages.
        for ring in self.state.conversation_keys.values_mut() {
            let _ = ring.rotate();
        }
        self.save()?;
        Ok(self.state.identity_chain.clone())
    }

    /// Ensure a `ConversationKeyRing` exists for `conversation_id`, generating a fresh 256-bit key if new.
    pub fn ensure_conversation_key(
        &mut self,
        conversation_id: &ConversationId,
    ) -> Result<ConversationKey, StorageError> {
        if let Some(key) = self
            .state
            .conversation_keys
            .get(conversation_id)
            .and_then(|r| r.active())
            .cloned()
        {
            return Ok(key);
        }
        let ring = ConversationKeyRing::generate_initial()?;
        let active = ring.active().unwrap().clone();
        self.state
            .conversation_keys
            .insert(conversation_id.clone(), ring);
        self.save()?;
        Ok(active)
    }

    pub fn conversation_key_ring(
        &self,
        conversation_id: &ConversationId,
    ) -> Option<&ConversationKeyRing> {
        self.state.conversation_keys.get(conversation_id)
    }

    /// Snapshot all local conversation key rings (used to populate the lock-free/RwLock media key cache).
    pub fn all_conversation_keys(&self) -> BTreeMap<ConversationId, ConversationKeyRing> {
        self.state.conversation_keys.clone()
    }

    /// Snapshot every known authorized device `PeerId -> UserId` mapping (own + remote contacts).
    pub fn all_authorized_device_users(&self) -> BTreeMap<PeerId, UserId> {
        let mut map = BTreeMap::new();
        let local_uid = self.state.identity_chain.user_id.clone();
        for dev in self.state.identity_chain.active_devices() {
            map.insert(dev.peer_id, local_uid.clone());
        }
        for (uid, chain) in &self.state.known_identities {
            for dev in chain.active_devices() {
                map.insert(dev.peer_id, uid.clone());
            }
        }
        map
    }

    /// Return any encryption `key_id`s referenced by encrypted blocks in `conversation_id`
    /// that are not yet present in our local `ConversationKeyRing`.
    pub fn missing_key_ids(&self, conversation_id: &ConversationId) -> Vec<crate::hash::ContentHash> {
        let Some(log) = self.state.conversations.get(conversation_id) else {
            return Vec::new();
        };
        let ring = self.state.conversation_keys.get(conversation_id);
        let mut missing = std::collections::BTreeSet::new();
        for block in log.blocks.values() {
            if let MessagePayload::Encrypted { key_id, .. } = &block.payload {
                let have = ring.and_then(|r| r.get(key_id)).is_some();
                if !have {
                    missing.insert(*key_id);
                }
            }
        }
        missing.into_iter().collect()
    }

    /// Return `(conversation_id, key_id)` pairs for every encrypted block across all local
    /// conversations whose decryption key is still missing.
    pub fn all_missing_keys(&self) -> Vec<(ConversationId, crate::hash::ContentHash)> {
        let mut out = Vec::new();
        for conv_id in self.state.conversations.keys() {
            for key_id in self.missing_key_ids(conv_id) {
                out.push((conv_id.clone(), key_id));
            }
        }
        out
    }

    /// Wrap a specific `key_id` (or all retained keys for `conversation_id` if `key_id` is None)
    /// to a recipient device's Hybrid X25519 + ML-KEM-1024 public key.
    pub fn wrap_conversation_keys_for_kem(
        &self,
        conversation_id: &ConversationId,
        key_id: Option<&crate::hash::ContentHash>,
        recipient_kem_public: &HybridKemPublicKey,
    ) -> Result<Vec<WrappedConversationKey>, StorageError> {
        let Some(ring) = self.state.conversation_keys.get(conversation_id) else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        if let Some(kid) = key_id {
            if let Some(key) = ring.get(kid) {
                out.push(key.wrap_for_recipient(
                    conversation_id.clone(),
                    self.user_id().clone(),
                    recipient_kem_public,
                )?);
            }
        } else {
            for key in ring.keys.values() {
                out.push(key.wrap_for_recipient(
                    conversation_id.clone(),
                    self.user_id().clone(),
                    recipient_kem_public,
                )?);
            }
        }
        Ok(out)
    }

    /// Update a remote peer's advertised display name. Also updates their DM `ContactRecord`
    /// nickname if they are in our contacts list.
    pub fn update_peer_display_name(
        &mut self,
        user_id: UserId,
        display_name: String,
    ) -> Result<bool, StorageError> {
        let clean = display_name.trim().to_string();
        if clean.is_empty() || &user_id == self.user_id() {
            return Ok(false);
        }

        let changed = self
            .state
            .peer_display_names
            .get(&user_id)
            .map(|prev| prev != &clean)
            .unwrap_or(true);
        if changed {
            self.state
                .peer_display_names
                .insert(user_id.clone(), clean.clone());
        }

        if let Some(mut contact) = self.account_state_view().contacts.remove(&user_id) {
            if contact.nickname != clean {
                contact.nickname = clean;
                contact.updated_at_ms = now_ms();
                self.upsert_contact(contact)?;
                return Ok(true);
            }
        }

        if changed {
            self.save()?;
        }
        Ok(changed)
    }

    pub fn known_display_names(&self) -> BTreeMap<UserId, String> {
        let mut names = self.state.peer_display_names.clone();
        for (uid, contact) in self.account_state_view().contacts {
            names.insert(uid, contact.nickname);
        }
        names
    }

    /// Wrap the active key of `conversation_id` to a specific recipient device's Hybrid KEM public key.
    pub fn wrap_conversation_key_for_kem(
        &self,
        conversation_id: &ConversationId,
        recipient_kem_public: &HybridKemPublicKey,
    ) -> Result<Option<WrappedConversationKey>, StorageError> {
        let Some(active) = self
            .state
            .conversation_keys
            .get(conversation_id)
            .and_then(|r| r.active())
        else {
            return Ok(None);
        };
        let wrapped = active.wrap_for_recipient(
            conversation_id.clone(),
            self.user_id().clone(),
            recipient_kem_public,
        )?;
        Ok(Some(wrapped))
    }

    /// Wrap ALL retained epoch keys across all conversations for a newly paired sibling device
    /// using **Hybrid X25519 + ML-KEM-1024**.
    pub fn export_wrapped_keys_for_device(
        &self,
        recipient_kem_public: &HybridKemPublicKey,
    ) -> Result<Vec<WrappedConversationKey>, StorageError> {
        let mut out = Vec::new();
        for (conv_id, ring) in &self.state.conversation_keys {
            for key in ring.keys.values() {
                out.push(key.wrap_for_recipient(
                    conv_id.clone(),
                    self.user_id().clone(),
                    recipient_kem_public,
                )?);
            }
        }
        Ok(out)
    }

    /// Decapsulate a `WrappedConversationKey` using our local `HybridKemKeypair` and store it.
    pub fn unwrap_and_store_conversation_key(
        &mut self,
        wrapped: &WrappedConversationKey,
    ) -> Result<ConversationKey, StorageError> {
        let key = wrapped.unwrap(&self.device_hybrid_kem_keypair)?;
        self.state
            .conversation_keys
            .entry(wrapped.conversation_id.clone())
            .and_modify(|ring| ring.insert(key.clone()))
            .or_insert_with(|| ConversationKeyRing::from_key(key.clone()));
        self.save()?;
        Ok(key)
    }

    /// Adopt an existing `IdentityChain`, known peer chains, hybrid-wrapped conversation keys,
    /// conversations, and `AccountStateLog` received during device pairing.
    pub fn adopt_paired_account(
        &mut self,
        identity_chain: IdentityChain,
        known_identities: Vec<IdentityChain>,
        wrapped_keys: Vec<WrappedConversationKey>,
        conversations: Vec<ConversationLog>,
        account_state: AccountStateLog,
    ) -> Result<(), StorageError> {
        identity_chain.verify()?;
        if !identity_chain.is_device_authorized(&self.device_peer_id()) {
            return Err(StorageError::UnauthorizedDevice(
                self.device_peer_id().to_base58(),
            ));
        }

        self.root_keypair = None;
        self.state.root_keypair_protobuf = None;
        self.state.root_pq_signing_keypair = None;
        self.state.identity_chain = identity_chain.clone();
        self.state
            .known_identities
            .insert(identity_chain.user_id.clone(), identity_chain);

        for peer_chain in known_identities {
            if peer_chain.verify().is_ok() {
                self.state
                    .known_identities
                    .insert(peer_chain.user_id.clone(), peer_chain);
            }
        }

        for wrapped in wrapped_keys {
            if let Ok(key) = wrapped.unwrap(&self.device_hybrid_kem_keypair) {
                self.state
                    .conversation_keys
                    .entry(wrapped.conversation_id)
                    .and_modify(|ring| ring.insert(key.clone()))
                    .or_insert_with(|| ConversationKeyRing::from_key(key));
            }
        }

        for conv in conversations {
            let entry = self
                .state
                .conversations
                .entry(conv.conversation_id.clone())
                .or_insert_with(|| ConversationLog::new(conv.conversation_id.clone()));
            for block in conv.blocks.into_values() {
                if !entry.blocks.contains_key(&block.id) {
                    if let Some(chain) = self.state.known_identities.get(&block.author_user_id) {
                        let _ = entry.insert_verified(block, chain);
                    }
                }
            }
        }

        for entry in account_state.entries.into_values() {
            let _ = self
                .state
                .account_state
                .insert_verified(entry, &self.state.identity_chain);
        }

        if let Some(name) = self.state.account_state.materialize().display_name {
            self.state.display_name = name;
        }

        self.save()?;
        Ok(())
    }

    pub fn all_conversations(&self) -> Vec<ConversationLog> {
        self.state.conversations.values().cloned().collect()
    }

    pub fn conversation(&self, id: &ConversationId) -> Option<&ConversationLog> {
        self.state.conversations.get(id)
    }

    pub fn conversation_mut(&mut self, id: &ConversationId) -> &mut ConversationLog {
        self.state
            .conversations
            .entry(id.clone())
            .or_insert_with(|| ConversationLog::new(id.clone()))
    }

    /// Append a structural (unencrypted) hybrid-signed block (used for Genesis / InviteMember).
    pub fn append_message(
        &mut self,
        conversation_id: ConversationId,
        payload: MessagePayload,
    ) -> Result<MessageBlock, StorageError> {
        let user_id = self.state.identity_chain.user_id.clone();
        let pq_signer = self.device_pq_signing_keypair.clone();
        let log = self
            .state
            .conversations
            .entry(conversation_id.clone())
            .or_insert_with(|| ConversationLog::new(conversation_id));
        let block = log.append_local_hybrid(
            user_id,
            &self.device_keypair,
            Some(&pq_signer),
            now_ms(),
            payload,
        )?;
        self.save()?;
        Ok(block)
    }

    /// Append an **end-to-end encrypted (AES-256-GCM + AAD)** and **hybrid-signed
    /// (Ed25519 + ML-DSA-65)** message block using the conversation's active 256-bit key.
    pub fn append_encrypted_message(
        &mut self,
        conversation_id: ConversationId,
        inner_payload: MessagePayload,
    ) -> Result<MessageBlock, StorageError> {
        let conv_key = self.ensure_conversation_key(&conversation_id)?;
        let user_id = self.state.identity_chain.user_id.clone();
        let pq_signer = self.device_pq_signing_keypair.clone();
        let log = self
            .state
            .conversations
            .entry(conversation_id.clone())
            .or_insert_with(|| ConversationLog::new(conversation_id));
        let block = log.append_local_encrypted(
            user_id,
            &self.device_keypair,
            Some(&pq_signer),
            &conv_key,
            now_ms(),
            &inner_payload,
        )?;
        self.save()?;
        Ok(block)
    }

    /// Return a block with its payload decrypted in memory (if encrypted and key is available).
    pub fn decrypt_block(&self, block: &MessageBlock) -> MessageBlock {
        if !block.is_encrypted() {
            return block.clone();
        }
        let ring = self.state.conversation_keys.get(&block.conversation_id);
        match block.decrypt_payload(ring) {
            Ok(inner_payload) => {
                let mut view = block.clone();
                view.payload = inner_payload;
                view
            }
            Err(_) => block.clone(),
        }
    }

    /// Return ordered blocks for `conversation_id` with encrypted payloads decrypted for display.
    pub fn decrypted_messages_for(&self, conversation_id: &ConversationId) -> Vec<MessageBlock> {
        self.state
            .conversations
            .get(conversation_id)
            .map(|log| {
                log.ordered_blocks()
                    .into_iter()
                    .map(|b| self.decrypt_block(b))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn insert_remote_block(&mut self, block: MessageBlock) -> Result<bool, StorageError> {
        let author_chain = self
            .known_identity(&block.author_user_id)
            .cloned()
            .ok_or_else(|| StorageError::UnauthorizedDevice(block.author_device.to_base58()))?;
        let log = self
            .state
            .conversations
            .entry(block.conversation_id.clone())
            .or_insert_with(|| ConversationLog::new(block.conversation_id.clone()));
        let inserted = log.insert_verified(block, &author_chain)?;
        if inserted {
            self.save()?;
        }
        Ok(inserted)
    }

    pub fn account_state(&self) -> &AccountStateLog {
        &self.state.account_state
    }

    pub fn account_state_view(&self) -> AccountStateView {
        self.state.account_state.materialize()
    }

    pub fn append_account_op(
        &mut self,
        op: AccountStateOp,
    ) -> Result<AccountStateEntry, StorageError> {
        let entry = self
            .state
            .account_state
            .append_local(&self.device_keypair, now_ms(), op)?;
        self.save()?;
        Ok(entry)
    }

    pub fn insert_remote_account_entry(
        &mut self,
        entry: AccountStateEntry,
    ) -> Result<bool, StorageError> {
        let inserted = self
            .state
            .account_state
            .insert_verified(entry, &self.state.identity_chain)?;
        if inserted {
            self.save()?;
        }
        Ok(inserted)
    }

    pub fn upsert_contact(
        &mut self,
        record: ContactRecord,
    ) -> Result<AccountStateEntry, StorageError> {
        self.append_account_op(AccountStateOp::UpsertContact(record))
    }

    pub fn remove_contact(&mut self, user_id: UserId) -> Result<AccountStateEntry, StorageError> {
        self.append_account_op(AccountStateOp::RemoveContact {
            user_id,
            removed_at_ms: now_ms(),
        })
    }

    pub fn set_display_name(&mut self, name: String) -> Result<AccountStateEntry, StorageError> {
        self.state.display_name = name.clone();
        self.append_account_op(AccountStateOp::SetDisplayName {
            name,
            updated_at_ms: now_ms(),
        })
    }

    /// Create (or join) a text channel, generating its initial 256-bit E2EE conversation key,
    /// appending a hybrid-signed Genesis block, and recording `JoinChannel` in `AccountStateLog`.
    pub fn create_channel(
        &mut self,
        raw_name: String,
    ) -> Result<(ConversationId, MessageBlock), StorageError> {
        self.create_channel_with_kind(raw_name, ChannelKind::Text)
    }

    /// Create (or join) a Text, Voice, or Video channel.
    pub fn create_channel_with_kind(
        &mut self,
        raw_name: String,
        kind: ChannelKind,
    ) -> Result<(ConversationId, MessageBlock), StorageError> {
        let clean = raw_name
            .trim()
            .trim_start_matches('#')
            .trim()
            .to_string();
        let name = if clean.is_empty() {
            match kind {
                ChannelKind::Text => "general".to_string(),
                ChannelKind::Voice => "voice-lounge".to_string(),
                ChannelKind::Video => "video-room".to_string(),
            }
        } else {
            clean
        };
        let conv_id = ConversationId::channel_with_kind(&name.to_lowercase(), kind);
        let local_uid = self.state.identity_chain.user_id.clone();

        let _ = self.ensure_conversation_key(&conv_id)?;

        let existing_first = self
            .state
            .conversations
            .get(&conv_id)
            .and_then(|c| c.ordered_blocks().first().cloned().cloned());

        let persisted_kind = match kind {
            ChannelKind::Text => None,
            other => Some(other),
        };

        let block = if let Some(b) = existing_first {
            b
        } else {
            self.append_message(
                conv_id.clone(),
                MessagePayload::Genesis {
                    title: Some(name.clone()),
                    participants: vec![local_uid],
                    channel_kind: persisted_kind,
                },
            )?
        };

        self.append_account_op(AccountStateOp::JoinChannel {
            conversation_id: conv_id.clone(),
            name,
            kind: persisted_kind,
            joined_at_ms: now_ms(),
        })?;

        Ok((conv_id, block))
    }

    pub fn channel_kind(&self, conversation_id: &ConversationId) -> ChannelKind {
        if let Some(kind) = self.account_state_view().channel_kinds.get(conversation_id) {
            return *kind;
        }
        if let Some(log) = self.state.conversations.get(conversation_id) {
            return log.channel_kind();
        }
        conversation_id.channel_kind().unwrap_or(ChannelKind::Text)
    }

    pub fn channels_with_kind(&self) -> Vec<ChannelInfo> {
        self.account_state_view().channel_infos()
    }

    pub fn leave_channel(
        &mut self,
        conversation_id: ConversationId,
    ) -> Result<AccountStateEntry, StorageError> {
        self.append_account_op(AccountStateOp::LeaveChannel {
            conversation_id,
            left_at_ms: now_ms(),
        })
    }

    pub fn invite_to_channel(
        &mut self,
        conversation_id: &ConversationId,
        channel_name: String,
        invitee: UserId,
    ) -> Result<MessageBlock, StorageError> {
        let _ = self.ensure_conversation_key(conversation_id)?;
        let kind = self.channel_kind(conversation_id);
        let persisted_kind = match kind {
            ChannelKind::Text => None,
            other => Some(other),
        };
        self.append_message(
            conversation_id.clone(),
            MessagePayload::InviteMember {
                user_id: invitee,
                channel_name,
                channel_kind: persisted_kind,
            },
        )
    }

    /// Verify and accept an inbound channel invitation, unwrapping its Hybrid PQ wrapped key(s),
    /// importing verified blocks, and joining the channel in `AccountStateLog`.
    #[allow(clippy::too_many_arguments)]
    pub fn accept_channel_invite(
        &mut self,
        conversation_id: ConversationId,
        channel_name: String,
        inviter_chain: IdentityChain,
        wrapped_keys: Vec<WrappedConversationKey>,
        blocks: Vec<MessageBlock>,
        author_chains: Vec<IdentityChain>,
    ) -> Result<usize, StorageError> {
        self.accept_channel_invite_with_kind(
            conversation_id,
            channel_name,
            None,
            inviter_chain,
            wrapped_keys,
            blocks,
            author_chains,
        )
    }

    /// Verify and accept an inbound channel invitation with an explicit optional `ChannelKind`.
    #[allow(clippy::too_many_arguments)]
    pub fn accept_channel_invite_with_kind(
        &mut self,
        conversation_id: ConversationId,
        channel_name: String,
        channel_kind: Option<ChannelKind>,
        inviter_chain: IdentityChain,
        wrapped_keys: Vec<WrappedConversationKey>,
        blocks: Vec<MessageBlock>,
        author_chains: Vec<IdentityChain>,
    ) -> Result<usize, StorageError> {
        self.upsert_identity_chain(inviter_chain)?;
        for chain in author_chains {
            let _ = self.upsert_identity_chain(chain);
        }
        for wrapped in wrapped_keys {
            let _ = self.unwrap_and_store_conversation_key(&wrapped);
        }

        let mut added = 0usize;
        for block in blocks {
            if let Ok(true) = self.insert_remote_block(block) {
                added += 1;
            }
        }

        let resolved_kind = channel_kind
            .or_else(|| {
                self.state
                    .conversations
                    .get(&conversation_id)
                    .map(|l| l.channel_kind())
            })
            .or_else(|| conversation_id.channel_kind())
            .unwrap_or(ChannelKind::Text);
        let persisted_kind = match resolved_kind {
            ChannelKind::Text => None,
            other => Some(other),
        };

        self.append_account_op(AccountStateOp::JoinChannel {
            conversation_id,
            name: channel_name,
            kind: persisted_kind,
            joined_at_ms: now_ms(),
        })?;

        Ok(added)
    }

    pub fn channel_participants(&self, conversation_id: &ConversationId) -> Vec<UserId> {
        self.state
            .conversations
            .get(conversation_id)
            .map(|c| c.participants())
            .unwrap_or_default()
    }

    pub fn sibling_device_peer_ids(&self) -> Vec<PeerId> {
        let me = self.device_peer_id();
        self.state
            .identity_chain
            .active_devices()
            .into_iter()
            .map(|d| d.peer_id)
            .filter(|pid| *pid != me)
            .collect()
    }

    pub fn device_peer_ids_for_user(&self, user_id: &UserId) -> Vec<PeerId> {
        self.known_identity(user_id)
            .map(|chain| chain.active_devices().into_iter().map(|d| d.peer_id).collect())
            .unwrap_or_default()
    }

    /// Look up the Hybrid X25519 + ML-KEM-1024 public key for a known device `PeerId`.
    pub fn device_kem_public_key(&self, peer_id: &PeerId) -> Option<HybridKemPublicKey> {
        if let Some(k) = self.state.identity_chain.device_kem_public_key(peer_id) {
            return Some(k);
        }
        for chain in self.state.known_identities.values() {
            if let Some(k) = chain.device_kem_public_key(peer_id) {
                return Some(k);
            }
        }
        None
    }
}
