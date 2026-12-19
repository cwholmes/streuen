use std::collections::{BTreeMap, BTreeSet};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use libp2p::PeerId;
use libp2p::identity::Keypair;
use serde::{Deserialize, Serialize};

use crate::dag::ConversationId;
use crate::error::StorageError;
use crate::hash::ContentHash;
use crate::identity::{IdentityChain, UserId};
use crate::media::{ChannelInfo, ChannelKind};

/// Contact record synchronized across a user's own devices.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactRecord {
    pub user_id: UserId,
    pub nickname: String,
    pub updated_at_ms: u64,
    /// Shared secret derived during initial contact ticket exchange for private rendezvous topics.
    pub shared_secret: Option<[u8; 32]>,
    /// Last-known multiaddr strings for dialing this contact's devices.
    pub hint_addrs: Vec<String>,
}

/// CRDT operation recorded in the user's private Account State log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AccountStateOp {
    UpsertContact(ContactRecord),
    RemoveContact {
        user_id: UserId,
        removed_at_ms: u64,
    },
    JoinChannel {
        conversation_id: ConversationId,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<ChannelKind>,
        joined_at_ms: u64,
    },
    LeaveChannel {
        conversation_id: ConversationId,
        left_at_ms: u64,
    },
    SetMuted {
        conversation_id: ConversationId,
        muted: bool,
        updated_at_ms: u64,
    },
    MarkRead {
        conversation_id: ConversationId,
        head: ContentHash,
        lamport_clock: u64,
    },
    SetDisplayName {
        name: String,
        updated_at_ms: u64,
    },
}

#[derive(Serialize)]
struct AccountStateEntryBody<'a> {
    parents: &'a [ContentHash],
    author_device: &'a PeerId,
    lamport_clock: u64,
    timestamp_ms: u64,
    op: &'a AccountStateOp,
}

/// Signed, hash-linked entry in the user's private Account State log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountStateEntry {
    pub id: ContentHash,
    pub parents: Vec<ContentHash>,
    pub author_device: PeerId,
    pub lamport_clock: u64,
    pub timestamp_ms: u64,
    pub op: AccountStateOp,
    pub signature: Vec<u8>,
}

impl AccountStateEntry {
    pub fn new_signed(
        mut parents: Vec<ContentHash>,
        device_keypair: &Keypair,
        lamport_clock: u64,
        timestamp_ms: u64,
        op: AccountStateOp,
    ) -> Result<Self, StorageError> {
        parents.sort();
        parents.dedup();
        let author_device = device_keypair.public().to_peer_id();
        let body = AccountStateEntryBody {
            parents: &parents,
            author_device: &author_device,
            lamport_clock,
            timestamp_ms,
            op: &op,
        };
        let canonical = serde_json::to_vec(&body)?;
        let id = ContentHash::digest(&canonical);
        let signature = device_keypair
            .sign(&canonical)
            .map_err(|e| StorageError::SigningFailed(e.to_string()))?;

        Ok(Self {
            id,
            parents,
            author_device,
            lamport_clock,
            timestamp_ms,
            op,
            signature,
        })
    }

    pub fn verify(&self, owner_chain: &IdentityChain) -> Result<(), StorageError> {
        let body = AccountStateEntryBody {
            parents: &self.parents,
            author_device: &self.author_device,
            lamport_clock: self.lamport_clock,
            timestamp_ms: self.timestamp_ms,
            op: &self.op,
        };
        let canonical = serde_json::to_vec(&body)?;
        let computed = ContentHash::digest(&canonical);
        if computed != self.id {
            return Err(StorageError::InvalidHash {
                expected: self.id,
                computed,
            });
        }
        let pubkey = owner_chain
            .device_public_key(&self.author_device)
            .ok_or_else(|| StorageError::UnauthorizedDevice(self.author_device.to_base58()))?;
        if !pubkey.verify(&canonical, &self.signature) {
            return Err(StorageError::InvalidSignature);
        }
        Ok(())
    }

    /// Encrypt this entry with AES-256-GCM for confidential storage or sync between own devices.
    pub fn encrypt(&self, key: &[u8; 32]) -> Result<EncryptedAccountEntry, StorageError> {
        let plaintext = serde_json::to_vec(self)?;
        let mut nonce_bytes = [0u8; 12];
        getrandom::fill(&mut nonce_bytes)
            .map_err(|e| StorageError::Crypto(format!("rng failed: {e}")))?;
        let cipher = Aes256Gcm::new_from_slice(key)
            .map_err(|e| StorageError::Crypto(e.to_string()))?;
        let ciphertext = cipher
            .encrypt(&Nonce::from(nonce_bytes), plaintext.as_ref())
            .map_err(|e| StorageError::Crypto(e.to_string()))?;
        Ok(EncryptedAccountEntry {
            id: self.id,
            nonce: nonce_bytes,
            ciphertext,
        })
    }
}

/// AES-256-GCM encrypted wrapper around an `AccountStateEntry`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptedAccountEntry {
    pub id: ContentHash,
    pub nonce: [u8; 12],
    pub ciphertext: Vec<u8>,
}

impl EncryptedAccountEntry {
    pub fn decrypt(&self, key: &[u8; 32]) -> Result<AccountStateEntry, StorageError> {
        let cipher = Aes256Gcm::new_from_slice(key)
            .map_err(|e| StorageError::Crypto(e.to_string()))?;
        let plaintext = cipher
            .decrypt(&Nonce::from(self.nonce), self.ciphertext.as_ref())
            .map_err(|e| StorageError::Crypto(e.to_string()))?;
        let entry: AccountStateEntry = serde_json::from_slice(&plaintext)?;
        Ok(entry)
    }
}

/// Materialized CRDT view computed deterministically from an `AccountStateLog`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountStateView {
    pub display_name: Option<String>,
    pub contacts: BTreeMap<UserId, ContactRecord>,
    pub channels: BTreeMap<ConversationId, String>,
    pub channel_kinds: BTreeMap<ConversationId, ChannelKind>,
    pub muted: BTreeSet<ConversationId>,
    pub read_markers: BTreeMap<ConversationId, (u64, ContentHash)>,
}

impl AccountStateView {
    /// Return all joined channels with their resolved `ChannelKind`.
    pub fn channel_infos(&self) -> Vec<ChannelInfo> {
        self.channels
            .iter()
            .map(|(cid, name)| {
                let kind = self
                    .channel_kinds
                    .get(cid)
                    .copied()
                    .or_else(|| cid.channel_kind())
                    .unwrap_or(ChannelKind::Text);
                ChannelInfo {
                    conversation_id: cid.clone(),
                    name: name.clone(),
                    kind,
                }
            })
            .collect()
    }
}

/// Hash-linked CRDT log storing private account metadata synced across a user's own devices.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountStateLog {
    pub entries: BTreeMap<ContentHash, AccountStateEntry>,
    pub heads: BTreeSet<ContentHash>,
}

impl AccountStateLog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn append_local(
        &mut self,
        device_keypair: &Keypair,
        timestamp_ms: u64,
        op: AccountStateOp,
    ) -> Result<AccountStateEntry, StorageError> {
        let parents: Vec<ContentHash> = self.heads.iter().copied().collect();
        let max_clock = parents
            .iter()
            .filter_map(|h| self.entries.get(h))
            .map(|e| e.lamport_clock)
            .max()
            .unwrap_or(0);
        let entry = AccountStateEntry::new_signed(
            parents,
            device_keypair,
            max_clock + 1,
            timestamp_ms,
            op,
        )?;
        self.insert_unchecked(entry.clone());
        Ok(entry)
    }

    pub fn insert_verified(
        &mut self,
        entry: AccountStateEntry,
        owner_chain: &IdentityChain,
    ) -> Result<bool, StorageError> {
        if self.entries.contains_key(&entry.id) {
            return Ok(false);
        }
        entry.verify(owner_chain)?;
        self.insert_unchecked(entry);
        Ok(true)
    }

    fn insert_unchecked(&mut self, entry: AccountStateEntry) {
        let id = entry.id;
        let parents = entry.parents.clone();
        self.entries.insert(id, entry);
        for p in &parents {
            self.heads.remove(p);
        }
        let referenced = self
            .entries
            .values()
            .any(|e| e.parents.iter().any(|p| *p == id));
        if !referenced {
            self.heads.insert(id);
        }
    }

    pub fn heads(&self) -> Vec<ContentHash> {
        self.heads.iter().copied().collect()
    }

    pub fn missing_hashes(&self, remote_heads: &[ContentHash]) -> Vec<ContentHash> {
        let mut missing = BTreeSet::new();
        for h in remote_heads {
            if !self.entries.contains_key(h) {
                missing.insert(*h);
            }
        }
        for e in self.entries.values() {
            for p in &e.parents {
                if !self.entries.contains_key(p) {
                    missing.insert(*p);
                }
            }
        }
        missing.into_iter().collect()
    }

    pub fn entries_for_hashes(&self, wanted: &[ContentHash]) -> Vec<AccountStateEntry> {
        wanted
            .iter()
            .filter_map(|h| self.entries.get(h).cloned())
            .collect()
    }

    /// Deterministically reduce all CRDT entries into a converged `AccountStateView`.
    pub fn materialize(&self) -> AccountStateView {
        let mut view = AccountStateView::default();

        // Sort deterministically by (lamport_clock, timestamp_ms, id) so LWW rules converge identically everywhere.
        let mut ordered: Vec<&AccountStateEntry> = self.entries.values().collect();
        ordered.sort_by_key(|e| (e.lamport_clock, e.timestamp_ms, e.id));

        let mut contact_ts: BTreeMap<UserId, (u64, u64, ContentHash)> = BTreeMap::new();
        let mut channel_ts: BTreeMap<ConversationId, (u64, u64, ContentHash)> = BTreeMap::new();
        let mut mute_ts: BTreeMap<ConversationId, (u64, u64, ContentHash)> = BTreeMap::new();
        let mut display_name_ts: Option<(u64, u64, ContentHash)> = None;

        for entry in ordered {
            match &entry.op {
                AccountStateOp::UpsertContact(record) => {
                    let rank = (record.updated_at_ms, entry.lamport_clock, entry.id);
                    let replace = contact_ts
                        .get(&record.user_id)
                        .map(|prev| rank >= *prev)
                        .unwrap_or(true);
                    if replace {
                        contact_ts.insert(record.user_id.clone(), rank);
                        view.contacts.insert(record.user_id.clone(), record.clone());
                    }
                }
                AccountStateOp::RemoveContact {
                    user_id,
                    removed_at_ms,
                } => {
                    let rank = (*removed_at_ms, entry.lamport_clock, entry.id);
                    let replace = contact_ts
                        .get(user_id)
                        .map(|prev| rank >= *prev)
                        .unwrap_or(true);
                    if replace {
                        contact_ts.insert(user_id.clone(), rank);
                        view.contacts.remove(user_id);
                    }
                }
                AccountStateOp::JoinChannel {
                    conversation_id,
                    name,
                    kind,
                    joined_at_ms,
                } => {
                    let rank = (*joined_at_ms, entry.lamport_clock, entry.id);
                    let replace = channel_ts
                        .get(conversation_id)
                        .map(|prev| rank >= *prev)
                        .unwrap_or(true);
                    if replace {
                        channel_ts.insert(conversation_id.clone(), rank);
                        view.channels.insert(conversation_id.clone(), name.clone());
                        let resolved_kind = kind
                            .or_else(|| conversation_id.channel_kind())
                            .unwrap_or(ChannelKind::Text);
                        view.channel_kinds
                            .insert(conversation_id.clone(), resolved_kind);
                    }
                }
                AccountStateOp::LeaveChannel {
                    conversation_id,
                    left_at_ms,
                } => {
                    let rank = (*left_at_ms, entry.lamport_clock, entry.id);
                    let replace = channel_ts
                        .get(conversation_id)
                        .map(|prev| rank >= *prev)
                        .unwrap_or(true);
                    if replace {
                        channel_ts.insert(conversation_id.clone(), rank);
                        view.channels.remove(conversation_id);
                        view.channel_kinds.remove(conversation_id);
                    }
                }
                AccountStateOp::SetMuted {
                    conversation_id,
                    muted,
                    updated_at_ms,
                } => {
                    let rank = (*updated_at_ms, entry.lamport_clock, entry.id);
                    let replace = mute_ts
                        .get(conversation_id)
                        .map(|prev| rank >= *prev)
                        .unwrap_or(true);
                    if replace {
                        mute_ts.insert(conversation_id.clone(), rank);
                        if *muted {
                            view.muted.insert(conversation_id.clone());
                        } else {
                            view.muted.remove(conversation_id);
                        }
                    }
                }
                AccountStateOp::MarkRead {
                    conversation_id,
                    head,
                    lamport_clock,
                } => {
                    let replace = view
                        .read_markers
                        .get(conversation_id)
                        .map(|(prev_clock, prev_head)| {
                            (*lamport_clock, *head) > (*prev_clock, *prev_head)
                        })
                        .unwrap_or(true);
                    if replace {
                        view.read_markers
                            .insert(conversation_id.clone(), (*lamport_clock, *head));
                    }
                }
                AccountStateOp::SetDisplayName {
                    name,
                    updated_at_ms,
                } => {
                    let rank = (*updated_at_ms, entry.lamport_clock, entry.id);
                    let replace = display_name_ts.map(|prev| rank >= prev).unwrap_or(true);
                    if replace {
                        display_name_ts = Some(rank);
                        view.display_name = Some(name.clone());
                    }
                }
            }
        }

        view
    }
}
