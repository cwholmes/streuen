use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use libp2p::PeerId;
use libp2p::identity::Keypair;
use serde::{Deserialize, Serialize};

use crate::crypto::{ConversationKey, ConversationKeyRing, PqSigningKeypair};
use crate::error::StorageError;
use crate::hash::ContentHash;
use crate::identity::{IdentityChain, UserId};
use crate::media::ChannelKind;

/// Unique identifier for a direct message thread or multi-user channel.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ConversationId(String);

impl ConversationId {
    /// Deterministic conversation ID for a 1-to-1 direct message between two `UserId`s.
    pub fn direct(a: &UserId, b: &UserId) -> Self {
        let mut pair = [a.as_str(), b.as_str()];
        pair.sort();
        let hash = ContentHash::digest(format!("dm:{}:{}", pair[0], pair[1]).as_bytes());
        Self(format!("dm:{}", hash.short()))
    }

    /// Identifier for a named group text channel.
    pub fn channel(name: &str) -> Self {
        Self::channel_with_kind(name, ChannelKind::Text)
    }

    /// Identifier for a named channel of a specific kind (Text, Voice, or Video).
    pub fn channel_with_kind(name: &str, kind: ChannelKind) -> Self {
        let prefix = match kind {
            ChannelKind::Text => "chan",
            ChannelKind::Voice => "voice",
            ChannelKind::Video => "video",
        };
        Self(format!("{prefix}:{}", name.trim()))
    }

    /// Returns `true` if this conversation is a text, voice, or video channel (not a DM).
    pub fn is_channel(&self) -> bool {
        self.channel_kind().is_some()
    }

    /// Infer the channel kind from the `ConversationId` prefix (if it is a channel).
    pub fn channel_kind(&self) -> Option<ChannelKind> {
        if self.0.starts_with("chan:") {
            Some(ChannelKind::Text)
        } else if self.0.starts_with("voice:") {
            Some(ChannelKind::Voice)
        } else if self.0.starts_with("video:") {
            Some(ChannelKind::Video)
        } else {
            None
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<String> for ConversationId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl fmt::Display for ConversationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Payload stored inside a `MessageBlock`.
///
/// For end-to-end encrypted messaging, `Text`, `Edit`, and `Reaction` payloads are wrapped in
/// `MessagePayload::Encrypted` (AES-256-GCM with per-message HKDF-SHA512 keys and bound AAD)
/// before leaving the author's device or entering the replicated Merkle DAG.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MessagePayload {
    Genesis {
        title: Option<String>,
        participants: Vec<UserId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel_kind: Option<ChannelKind>,
    },
    InviteMember {
        user_id: UserId,
        channel_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel_kind: Option<ChannelKind>,
    },
    Text {
        body: String,
    },
    Edit {
        target: ContentHash,
        new_body: String,
    },
    Reaction {
        target: ContentHash,
        emoji: String,
    },
    /// Post-quantum E2EE encrypted payload (AES-256-GCM with per-message HKDF-SHA512 key + AAD).
    Encrypted {
        epoch: u64,
        key_id: ContentHash,
        nonce: [u8; 12],
        salt: [u8; 16],
        ciphertext: Vec<u8>,
    },
}

#[derive(Serialize)]
struct MessageBlockBody<'a> {
    conversation_id: &'a ConversationId,
    parents: &'a [ContentHash],
    author_user_id: &'a UserId,
    author_device: &'a PeerId,
    lamport_clock: u64,
    timestamp_ms: u64,
    payload: &'a MessagePayload,
}

#[derive(Serialize)]
struct MessageAad<'a> {
    conversation_id: &'a ConversationId,
    parents: &'a [ContentHash],
    author_user_id: &'a UserId,
    author_device: &'a PeerId,
    lamport_clock: u64,
    timestamp_ms: u64,
}

/// Immutable, content-addressed, hybrid-signed (Ed25519 + ML-DSA-65) entry in a conversation Merkle DAG.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageBlock {
    pub id: ContentHash,
    pub conversation_id: ConversationId,
    pub parents: Vec<ContentHash>,
    pub author_user_id: UserId,
    pub author_device: PeerId,
    pub lamport_clock: u64,
    pub timestamp_ms: u64,
    pub payload: MessagePayload,
    pub signature: Vec<u8>,
    /// Post-quantum NIST FIPS 204 ML-DSA-65 signature over the canonical block body.
    #[serde(default)]
    pub pq_signature: Option<Vec<u8>>,
}

impl MessageBlock {
    fn compute_aad(
        conversation_id: &ConversationId,
        parents: &[ContentHash],
        author_user_id: &UserId,
        author_device: &PeerId,
        lamport_clock: u64,
        timestamp_ms: u64,
    ) -> Result<Vec<u8>, StorageError> {
        let aad = MessageAad {
            conversation_id,
            parents,
            author_user_id,
            author_device,
            lamport_clock,
            timestamp_ms,
        };
        Ok(serde_json::to_vec(&aad)?)
    }

    /// Construct and sign a new `MessageBlock` (classical Ed25519 only; prefer `new_hybrid_signed`).
    pub fn new_signed(
        conversation_id: ConversationId,
        parents: Vec<ContentHash>,
        author_user_id: UserId,
        device_keypair: &Keypair,
        lamport_clock: u64,
        timestamp_ms: u64,
        payload: MessagePayload,
    ) -> Result<Self, StorageError> {
        Self::new_hybrid_signed(
            conversation_id,
            parents,
            author_user_id,
            device_keypair,
            None,
            lamport_clock,
            timestamp_ms,
            payload,
        )
    }

    /// Construct and hybrid-sign (Ed25519 + ML-DSA-65) a `MessageBlock`.
    #[allow(clippy::too_many_arguments)]
    pub fn new_hybrid_signed(
        conversation_id: ConversationId,
        mut parents: Vec<ContentHash>,
        author_user_id: UserId,
        device_keypair: &Keypair,
        pq_signing_keypair: Option<&PqSigningKeypair>,
        lamport_clock: u64,
        timestamp_ms: u64,
        payload: MessagePayload,
    ) -> Result<Self, StorageError> {
        parents.sort();
        parents.dedup();
        let author_device = device_keypair.public().to_peer_id();
        let body = MessageBlockBody {
            conversation_id: &conversation_id,
            parents: &parents,
            author_user_id: &author_user_id,
            author_device: &author_device,
            lamport_clock,
            timestamp_ms,
            payload: &payload,
        };
        let canonical = serde_json::to_vec(&body)?;
        let id = ContentHash::digest(&canonical);
        let signature = device_keypair
            .sign(&canonical)
            .map_err(|e| StorageError::SigningFailed(e.to_string()))?;
        let pq_signature = match pq_signing_keypair {
            Some(pq) => Some(pq.sign(&canonical)?),
            None => None,
        };

        Ok(Self {
            id,
            conversation_id,
            parents,
            author_user_id,
            author_device,
            lamport_clock,
            timestamp_ms,
            payload,
            signature,
            pq_signature,
        })
    }

    /// Encrypt `inner_payload` with AES-256-GCM + bound AAD under `conv_key`, then construct
    /// and hybrid-sign (Ed25519 + ML-DSA-65) the resulting `MessageBlock`.
    #[allow(clippy::too_many_arguments)]
    pub fn new_encrypted_signed(
        conversation_id: ConversationId,
        mut parents: Vec<ContentHash>,
        author_user_id: UserId,
        device_keypair: &Keypair,
        pq_signing_keypair: Option<&PqSigningKeypair>,
        conv_key: &ConversationKey,
        lamport_clock: u64,
        timestamp_ms: u64,
        inner_payload: &MessagePayload,
    ) -> Result<Self, StorageError> {
        parents.sort();
        parents.dedup();
        let author_device = device_keypair.public().to_peer_id();
        let aad = Self::compute_aad(
            &conversation_id,
            &parents,
            &author_user_id,
            &author_device,
            lamport_clock,
            timestamp_ms,
        )?;
        let plaintext = serde_json::to_vec(inner_payload)?;
        let (nonce, salt, ciphertext) = conv_key.encrypt_with_aad(&plaintext, &aad)?;
        let encrypted_payload = MessagePayload::Encrypted {
            epoch: conv_key.epoch,
            key_id: conv_key.key_id,
            nonce,
            salt,
            ciphertext,
        };

        Self::new_hybrid_signed(
            conversation_id,
            parents,
            author_user_id,
            device_keypair,
            pq_signing_keypair,
            lamport_clock,
            timestamp_ms,
            encrypted_payload,
        )
    }

    /// Decrypt an encrypted block's payload using the conversation's `ConversationKeyRing`.
    /// If the block's payload is already unencrypted (e.g., structural `Genesis`/`InviteMember`),
    /// returns a clone of it directly.
    pub fn decrypt_payload(
        &self,
        key_ring: Option<&ConversationKeyRing>,
    ) -> Result<MessagePayload, StorageError> {
        match &self.payload {
            MessagePayload::Encrypted {
                key_id,
                nonce,
                salt,
                ciphertext,
                ..
            } => {
                let ring = key_ring.ok_or_else(|| {
                    StorageError::Crypto(format!(
                        "missing conversation key ring for {}",
                        self.conversation_id
                    ))
                })?;
                let key = ring.get(key_id).ok_or_else(|| {
                    StorageError::Crypto(format!("missing conversation key {}", key_id.short()))
                })?;
                let aad = Self::compute_aad(
                    &self.conversation_id,
                    &self.parents,
                    &self.author_user_id,
                    &self.author_device,
                    self.lamport_clock,
                    self.timestamp_ms,
                )?;
                let plaintext = key.decrypt_with_aad(nonce, salt, ciphertext, &aad)?;
                let inner: MessagePayload = serde_json::from_slice(&plaintext)?;
                Ok(inner)
            }
            plain => Ok(plain.clone()),
        }
    }

    /// Recompute the content hash and verify **both** the Ed25519 signature and (when the author
    /// device has a PQ key in `author_chain`) the NIST FIPS 204 ML-DSA-65 signature.
    pub fn verify(&self, author_chain: &IdentityChain) -> Result<(), StorageError> {
        if author_chain.user_id != self.author_user_id {
            return Err(StorageError::UnauthorizedDevice(format!(
                "identity chain user {} does not match block author {}",
                author_chain.user_id, self.author_user_id
            )));
        }

        let body = MessageBlockBody {
            conversation_id: &self.conversation_id,
            parents: &self.parents,
            author_user_id: &self.author_user_id,
            author_device: &self.author_device,
            lamport_clock: self.lamport_clock,
            timestamp_ms: self.timestamp_ms,
            payload: &self.payload,
        };
        let canonical = serde_json::to_vec(&body)?;
        let computed = ContentHash::digest(&canonical);
        if computed != self.id {
            return Err(StorageError::InvalidHash {
                expected: self.id,
                computed,
            });
        }

        let device_pub = author_chain
            .device_public_key(&self.author_device)
            .ok_or_else(|| StorageError::UnauthorizedDevice(self.author_device.to_base58()))?;

        if !device_pub.verify(&canonical, &self.signature) {
            return Err(StorageError::InvalidSignature);
        }

        if let Some(pq_pub) = author_chain.device_pq_signing_key(&self.author_device) {
            if let Some(pq_sig) = self.pq_signature.as_deref() {
                pq_pub.verify(&canonical, pq_sig)?;
            } else {
                // Require ML-DSA-65 signature on all blocks from native PQ accounts and on all
                // blocks authored at or after a legacy device's PQ key upgrade timestamp.
                let legacy_pre_upgrade = author_chain.root_pq_signing_public_key.is_none()
                    && author_chain
                        .active_devices()
                        .into_iter()
                        .find(|d| d.peer_id == self.author_device)
                        .map(|d| self.timestamp_ms < d.authorized_at_ms)
                        .unwrap_or(false);
                if !legacy_pre_upgrade {
                    return Err(StorageError::InvalidSignature);
                }
            }
        }

        Ok(())
    }

    pub fn is_encrypted(&self) -> bool {
        matches!(self.payload, MessagePayload::Encrypted { .. })
    }

    pub fn text_body(&self) -> Option<&str> {
        match &self.payload {
            MessagePayload::Text { body } => Some(body.as_str()),
            MessagePayload::Edit { new_body, .. } => Some(new_body.as_str()),
            _ => None,
        }
    }
}

/// Locally replicated, hash-linked Merkle DAG of messages for a single conversation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationLog {
    pub conversation_id: ConversationId,
    pub blocks: BTreeMap<ContentHash, MessageBlock>,
    pub heads: BTreeSet<ContentHash>,
}

impl ConversationLog {
    pub fn new(conversation_id: ConversationId) -> Self {
        Self {
            conversation_id,
            blocks: BTreeMap::new(),
            heads: BTreeSet::new(),
        }
    }

    fn next_parents_and_clock(&self) -> (Vec<ContentHash>, u64) {
        let parents: Vec<ContentHash> = self.heads.iter().copied().collect();
        let max_parent_clock = parents
            .iter()
            .filter_map(|h| self.blocks.get(h))
            .map(|b| b.lamport_clock)
            .max()
            .unwrap_or(0);
        (parents, max_parent_clock + 1)
    }

    /// Append a locally authored block pointing to all current DAG heads (merging concurrent forks).
    pub fn append_local(
        &mut self,
        author_user_id: UserId,
        device_keypair: &Keypair,
        timestamp_ms: u64,
        payload: MessagePayload,
    ) -> Result<MessageBlock, StorageError> {
        self.append_local_hybrid(author_user_id, device_keypair, None, timestamp_ms, payload)
    }

    /// Append a locally authored, hybrid-signed (Ed25519 + ML-DSA-65) block.
    pub fn append_local_hybrid(
        &mut self,
        author_user_id: UserId,
        device_keypair: &Keypair,
        pq_signing_keypair: Option<&PqSigningKeypair>,
        timestamp_ms: u64,
        payload: MessagePayload,
    ) -> Result<MessageBlock, StorageError> {
        let (parents, lamport_clock) = self.next_parents_and_clock();
        let block = MessageBlock::new_hybrid_signed(
            self.conversation_id.clone(),
            parents,
            author_user_id,
            device_keypair,
            pq_signing_keypair,
            lamport_clock,
            timestamp_ms,
            payload,
        )?;
        self.insert_unchecked(block.clone());
        Ok(block)
    }

    /// Append a locally authored, **end-to-end encrypted (AES-256-GCM)** and **hybrid-signed
    /// (Ed25519 + ML-DSA-65)** block.
    pub fn append_local_encrypted(
        &mut self,
        author_user_id: UserId,
        device_keypair: &Keypair,
        pq_signing_keypair: Option<&PqSigningKeypair>,
        conv_key: &ConversationKey,
        timestamp_ms: u64,
        inner_payload: &MessagePayload,
    ) -> Result<MessageBlock, StorageError> {
        let (parents, lamport_clock) = self.next_parents_and_clock();
        let block = MessageBlock::new_encrypted_signed(
            self.conversation_id.clone(),
            parents,
            author_user_id,
            device_keypair,
            pq_signing_keypair,
            conv_key,
            lamport_clock,
            timestamp_ms,
            inner_payload,
        )?;
        self.insert_unchecked(block.clone());
        Ok(block)
    }

    /// Verify a block against its author's `IdentityChain` and insert it into the DAG.
    pub fn insert_verified(
        &mut self,
        block: MessageBlock,
        author_chain: &IdentityChain,
    ) -> Result<bool, StorageError> {
        if block.conversation_id != self.conversation_id {
            return Err(StorageError::InvalidIdentityChain(format!(
                "block conversation {} does not match log {}",
                block.conversation_id, self.conversation_id
            )));
        }
        if self.blocks.contains_key(&block.id) {
            return Ok(false);
        }
        block.verify(author_chain)?;
        self.insert_unchecked(block);
        Ok(true)
    }

    fn insert_unchecked(&mut self, block: MessageBlock) {
        let id = block.id;
        let parents = block.parents.clone();
        self.blocks.insert(id, block);

        for parent in &parents {
            self.heads.remove(parent);
        }

        let already_referenced = self
            .blocks
            .values()
            .any(|b| b.parents.iter().any(|p| *p == id));
        if !already_referenced {
            self.heads.insert(id);
        }
    }

    pub fn heads(&self) -> Vec<ContentHash> {
        self.heads.iter().copied().collect()
    }

    pub fn len(&self) -> usize {
        self.blocks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    pub fn get(&self, id: &ContentHash) -> Option<&MessageBlock> {
        self.blocks.get(id)
    }

    pub fn missing_hashes(&self, remote_heads: &[ContentHash]) -> Vec<ContentHash> {
        let mut missing = BTreeSet::new();
        for h in remote_heads {
            if !self.blocks.contains_key(h) {
                missing.insert(*h);
            }
        }
        for block in self.blocks.values() {
            for p in &block.parents {
                if !self.blocks.contains_key(p) {
                    missing.insert(*p);
                }
            }
        }
        missing.into_iter().collect()
    }

    pub fn blocks_for_hashes(&self, wanted: &[ContentHash]) -> Vec<MessageBlock> {
        wanted
            .iter()
            .filter_map(|h| self.blocks.get(h).cloned())
            .collect()
    }

    pub fn participants(&self) -> Vec<UserId> {
        let mut set = BTreeSet::new();
        for block in self.blocks.values() {
            set.insert(block.author_user_id.clone());
            match &block.payload {
                MessagePayload::Genesis { participants, .. } => {
                    for uid in participants {
                        set.insert(uid.clone());
                    }
                }
                MessagePayload::InviteMember { user_id, .. } => {
                    set.insert(user_id.clone());
                }
                _ => {}
            }
        }
        set.into_iter().collect()
    }

    pub fn title(&self) -> Option<String> {
        for block in self.ordered_blocks() {
            match &block.payload {
                MessagePayload::Genesis { title: Some(t), .. } => return Some(t.clone()),
                MessagePayload::InviteMember { channel_name, .. } => {
                    return Some(channel_name.clone());
                }
                _ => {}
            }
        }
        None
    }

    pub fn channel_kind(&self) -> ChannelKind {
        for block in self.ordered_blocks() {
            match &block.payload {
                MessagePayload::Genesis {
                    channel_kind: Some(k),
                    ..
                }
                | MessagePayload::InviteMember {
                    channel_kind: Some(k),
                    ..
                } => return *k,
                _ => {}
            }
        }
        self.conversation_id
            .channel_kind()
            .unwrap_or(ChannelKind::Text)
    }

    pub fn ordered_blocks(&self) -> Vec<&MessageBlock> {
        let mut in_degree: BTreeMap<ContentHash, usize> = BTreeMap::new();
        let mut children: BTreeMap<ContentHash, Vec<ContentHash>> = BTreeMap::new();

        for (id, block) in &self.blocks {
            let mut deg = 0usize;
            for p in &block.parents {
                if self.blocks.contains_key(p) {
                    deg += 1;
                    children.entry(*p).or_default().push(*id);
                }
            }
            in_degree.insert(*id, deg);
        }

        let mut ready: BTreeSet<(u64, ContentHash)> = BTreeSet::new();
        for (id, &deg) in &in_degree {
            if deg == 0 {
                let clock = self.blocks[id].lamport_clock;
                ready.insert((clock, *id));
            }
        }

        let mut ordered = Vec::with_capacity(self.blocks.len());
        while let Some((_clock, id)) = ready.pop_first() {
            let block = &self.blocks[&id];
            ordered.push(block);
            if let Some(child_ids) = children.get(&id) {
                for child_id in child_ids {
                    if let Some(deg) = in_degree.get_mut(child_id) {
                        *deg -= 1;
                        if *deg == 0 {
                            let child_clock = self.blocks[child_id].lamport_clock;
                            ready.insert((child_clock, *child_id));
                        }
                    }
                }
            }
        }

        ordered
    }
}
