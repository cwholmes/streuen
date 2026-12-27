use std::collections::BTreeMap;

use crate::account_state::AccountStateLog;
use crate::crypto::{
    ConversationKeyRing, HybridKemPublicKey, PqSigningPublicKey, WrappedConversationKey,
};
use crate::dag::ConversationLog;
use crate::error::StorageError;
use crate::identity::{IdentityChain, PeerId, SigningPublicKey, UserId};
use crate::now_ms;

use super::LocalStore;

impl LocalStore {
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

    /// Verify and merge an identity chain into memory without immediately saving to disk.
    pub(super) fn upsert_identity_chain_unsaved(
        &mut self,
        chain: IdentityChain,
    ) -> Result<bool, StorageError> {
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
        Ok(changed)
    }

    pub fn upsert_identity_chain(&mut self, chain: IdentityChain) -> Result<bool, StorageError> {
        let changed = self.upsert_identity_chain_unsaved(chain)?;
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
        let pubkey = SigningPublicKey::try_decode_protobuf(device_public_key_protobuf)?;
        let (signer, pq_signer) = self.chain_signer();
        let mut chain = self.state.identity_chain.clone();
        chain.authorize_device_hybrid(
            signer,
            pq_signer,
            &pubkey,
            device_pq_signing_key,
            device_kem_key,
            device_name,
            now_ms(),
        )?;
        self.state.identity_chain = chain.clone();
        self.state
            .known_identities
            .insert(chain.user_id.clone(), chain.clone());
        self.save()?;
        Ok(chain)
    }

    /// Revoke an authorized device from our `IdentityChain` and rotate all active conversation keys
    /// for Post-Compromise Security.
    pub fn revoke_device(
        &mut self,
        device_peer_id: PeerId,
        reason: Option<String>,
    ) -> Result<IdentityChain, StorageError> {
        let (signer, pq_signer) = self.chain_signer();
        let mut chain = self.state.identity_chain.clone();
        chain.revoke_device_hybrid(signer, pq_signer, device_peer_id, reason, now_ms())?;
        self.state.identity_chain = chain.clone();
        self.state
            .known_identities
            .insert(chain.user_id.clone(), chain.clone());
        // Rotate every conversation's active epoch key so the revoked device cannot decrypt future messages.
        for ring in self.state.conversation_keys.values_mut() {
            ring.rotate()?;
        }
        self.save()?;
        Ok(chain)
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
                if !entry.blocks.contains_key(&block.id)
                    && let Some(chain) = self.state.known_identities.get(&block.author_user_id)
                {
                    let _ = entry.insert_verified(block, chain);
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
