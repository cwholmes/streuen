//! High-level local node store and pluggable persistence backends.

mod account;
mod backend;
mod channels;
mod identity;
mod keys;

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use serde::{Deserialize, Serialize};

#[cfg(not(target_arch = "wasm32"))]
pub use backend::FileStorage;
pub use backend::{MemoryStorage, StorageBackend};
pub use keys::EncryptedMediaFrame;

use crate::account_state::{AccountStateLog, AccountStateOp};
use crate::crypto::{
    ConversationKeyRing, HybridKemKeypair, HybridKemPublicKey, PqSigningKeypair,
    PqSigningPublicKey,
};
use crate::dag::{ConversationId, ConversationLog};
use crate::error::StorageError;
use crate::identity::{IdentityChain, PeerId, SigningKeypair, UserId};
use crate::media::MediaSettings;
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

/// High-level local store coordinating hybrid classical+PQ identity, E2EE conversation key rings,
/// known peer chains, encrypted conversation DAGs, and account state.
pub struct LocalStore {
    pub(super) backend: Box<dyn StorageBackend>,
    pub(super) state: LocalNodeState,
    pub(super) device_keypair: SigningKeypair,
    pub(super) root_keypair: Option<SigningKeypair>,
    pub(super) device_pq_signing_keypair: PqSigningKeypair,
    pub(super) device_hybrid_kem_keypair: HybridKemKeypair,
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
        if let Some(state) = backend.load()? {
            return Self::load_existing_state(state, backend);
        }
        Self::init_fresh_state(display_name, device_name, backend)
    }

    fn load_existing_state(
        mut state: LocalNodeState,
        backend: Box<dyn StorageBackend>,
    ) -> Result<Self, StorageError> {
        let device_keypair =
            SigningKeypair::from_protobuf_encoding(&state.device_keypair_protobuf)?;
        let root_keypair = state
            .root_keypair_protobuf
            .as_deref()
            .map(SigningKeypair::from_protobuf_encoding)
            .transpose()?;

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
        if let Some(existing_device) = state.identity_chain.authorized_device(&local_peer_id) {
            let needs_chain_upgrade = existing_device.pq_signing_public_key.is_none()
                || existing_device.hybrid_kem_public_key.is_none();

            if needs_chain_upgrade {
                let (signer, existing_signer_pq) = if let Some(rk) = root_keypair.as_ref() {
                    let pq = if state.identity_chain.root_pq_signing_public_key.is_some() {
                        state.root_pq_signing_keypair.as_ref()
                    } else {
                        None
                    };
                    (rk, pq)
                } else {
                    let pq = if existing_device.pq_signing_public_key.is_some() {
                        Some(&device_pq_signing_keypair)
                    } else {
                        None
                    };
                    (&device_keypair, pq)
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
        }

        // Ensure every pre-existing conversation has a ConversationKeyRing ready for E2EE.
        let existing_conv_ids: Vec<ConversationId> = state.conversations.keys().cloned().collect();
        for conv_id in existing_conv_ids {
            if let Entry::Vacant(e) = state.conversation_keys.entry(conv_id) {
                e.insert(ConversationKeyRing::generate_initial()?);
                migrated = true;
            }
        }

        if migrated {
            backend.save(&state)?;
        }

        Ok(Self {
            backend,
            state,
            device_keypair,
            root_keypair,
            device_pq_signing_keypair,
            device_hybrid_kem_keypair,
        })
    }

    fn init_fresh_state(
        display_name: String,
        device_name: String,
        backend: Box<dyn StorageBackend>,
    ) -> Result<Self, StorageError> {
        let root_keypair = SigningKeypair::generate_ed25519();
        let root_pq_signing_keypair = PqSigningKeypair::generate()?;
        let device_keypair = SigningKeypair::generate_ed25519();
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
            root_keypair_protobuf: Some(root_keypair.to_protobuf_encoding()?),
            root_pq_signing_keypair: Some(root_pq_signing_keypair),
            device_keypair_protobuf: device_keypair.to_protobuf_encoding()?,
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

    /// Persist the current `LocalNodeState` snapshot to the configured backend.
    pub fn save(&self) -> Result<(), StorageError> {
        self.backend.save(&self.state)
    }

    pub fn user_id(&self) -> &UserId {
        &self.state.identity_chain.user_id
    }

    pub fn device_peer_id(&self) -> PeerId {
        self.device_keypair.public().to_peer_id()
    }

    pub fn device_keypair(&self) -> &SigningKeypair {
        &self.device_keypair
    }

    pub fn root_keypair(&self) -> Option<&SigningKeypair> {
        self.root_keypair.as_ref()
    }

    pub fn device_pq_signing_public_key(&self) -> &PqSigningPublicKey {
        &self.device_pq_signing_keypair.public
    }

    pub fn device_hybrid_kem_public_key(&self) -> &HybridKemPublicKey {
        &self.device_hybrid_kem_keypair.public
    }

    pub fn device_name(&self) -> &str {
        &self.state.device_name
    }

    /// Select the active classical + optional post-quantum keypair authorized to append to
    /// our own [`IdentityChain`].
    pub(super) fn chain_signer(&self) -> (&SigningKeypair, Option<&PqSigningKeypair>) {
        match (&self.root_keypair, &self.state.root_pq_signing_keypair) {
            (Some(rk), Some(rpq))
                if self.state.identity_chain.root_pq_signing_public_key.is_some() =>
            {
                (rk, Some(rpq))
            }
            (Some(rk), _) if self.state.identity_chain.root_pq_signing_public_key.is_none() => {
                (rk, None)
            }
            _ => (&self.device_keypair, Some(&self.device_pq_signing_keypair)),
        }
    }
}
