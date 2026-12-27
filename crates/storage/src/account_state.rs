use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::crypto::{aead_decrypt, aead_encrypt};
use crate::dag::ConversationId;
use crate::dag_util::{
    DagNode, collect_dag_nodes, insert_dag_node, missing_dag_hashes, next_parents_and_clock,
};
use crate::error::StorageError;
use crate::hash::ContentHash;
use crate::identity::{IdentityChain, PeerId, SigningKeypair, UserId};
use crate::media::{ChannelInfo, ChannelKind};

/// Contact record synchronized across a user's own devices.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactRecord {
    pub user_id: UserId,
    pub nickname: String,
    pub updated_at_ms: u64,
    /// Shared secret derived during initial contact ticket exchange for private rendezvous topics.
    pub shared_secret: Option<[u8; 32]>,
    /// Last-known network address hints for dialing this contact's devices.
    pub hint_addrs: Vec<String>,
}

impl fmt::Debug for ContactRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ContactRecord")
            .field("user_id", &self.user_id)
            .field("nickname", &self.nickname)
            .field("updated_at_ms", &self.updated_at_ms)
            .field("has_shared_secret", &self.shared_secret.is_some())
            .field("hint_addrs", &self.hint_addrs)
            .finish()
    }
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

impl DagNode for AccountStateEntry {
    fn node_id(&self) -> ContentHash {
        self.id
    }

    fn node_parents(&self) -> &[ContentHash] {
        &self.parents
    }

    fn node_lamport_clock(&self) -> u64 {
        self.lamport_clock
    }
}

impl AccountStateEntry {
    /// Construct and sign a new `AccountStateEntry`.
    pub fn new_signed(
        mut parents: Vec<ContentHash>,
        device_keypair: &SigningKeypair,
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
        let signature = device_keypair.sign(&canonical)?;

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

    /// Verify content hash and Ed25519 signature against `owner_chain`.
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
        let (nonce, ciphertext) = aead_encrypt(key, &plaintext, &[])?;
        Ok(EncryptedAccountEntry {
            id: self.id,
            nonce,
            ciphertext,
        })
    }
}

/// AES-256-GCM encrypted wrapper around an [`AccountStateEntry`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptedAccountEntry {
    pub id: ContentHash,
    pub nonce: [u8; 12],
    pub ciphertext: Vec<u8>,
}

impl EncryptedAccountEntry {
    /// Decrypt and deserialize the inner [`AccountStateEntry`].
    pub fn decrypt(&self, key: &[u8; 32]) -> Result<AccountStateEntry, StorageError> {
        let plaintext = aead_decrypt(key, &self.nonce, &self.ciphertext, &[])?;
        Ok(serde_json::from_slice(&plaintext)?)
    }
}

/// Materialized CRDT view computed deterministically from an [`AccountStateLog`].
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
    /// Return all joined channels with their resolved [`ChannelKind`].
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

type LwwRank = (u64, u64, ContentHash);

fn lww_wins<K: Ord>(ranks: &mut BTreeMap<K, LwwRank>, key: K, rank: LwwRank) -> bool {
    if ranks.get(&key).is_none_or(|prev| rank >= *prev) {
        ranks.insert(key, rank);
        true
    } else {
        false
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

    /// Append a locally authored CRDT operation pointing to all current heads.
    pub fn append_local(
        &mut self,
        device_keypair: &SigningKeypair,
        timestamp_ms: u64,
        op: AccountStateOp,
    ) -> Result<AccountStateEntry, StorageError> {
        let (parents, lamport_clock) = next_parents_and_clock(&self.entries, &self.heads);
        let entry = AccountStateEntry::new_signed(
            parents,
            device_keypair,
            lamport_clock,
            timestamp_ms,
            op,
        )?;
        insert_dag_node(&mut self.entries, &mut self.heads, entry.clone());
        Ok(entry)
    }

    /// Verify an entry against `owner_chain` and insert it into the log if not already present.
    pub fn insert_verified(
        &mut self,
        entry: AccountStateEntry,
        owner_chain: &IdentityChain,
    ) -> Result<bool, StorageError> {
        if self.entries.contains_key(&entry.id) {
            return Ok(false);
        }
        entry.verify(owner_chain)?;
        insert_dag_node(&mut self.entries, &mut self.heads, entry);
        Ok(true)
    }

    pub fn heads(&self) -> Vec<ContentHash> {
        self.heads.iter().copied().collect()
    }

    pub fn missing_hashes(&self, remote_heads: &[ContentHash]) -> Vec<ContentHash> {
        missing_dag_hashes(&self.entries, remote_heads)
    }

    pub fn entries_for_hashes(&self, wanted: &[ContentHash]) -> Vec<AccountStateEntry> {
        collect_dag_nodes(&self.entries, wanted)
    }

    /// Deterministically reduce all CRDT entries into a converged [`AccountStateView`].
    pub fn materialize(&self) -> AccountStateView {
        let mut view = AccountStateView::default();

        // Sort deterministically by (lamport_clock, timestamp_ms, id) so LWW rules converge identically everywhere.
        let mut ordered: Vec<&AccountStateEntry> = self.entries.values().collect();
        ordered.sort_by_key(|e| (e.lamport_clock, e.timestamp_ms, e.id));

        let mut contact_ts: BTreeMap<UserId, LwwRank> = BTreeMap::new();
        let mut channel_ts: BTreeMap<ConversationId, LwwRank> = BTreeMap::new();
        let mut mute_ts: BTreeMap<ConversationId, LwwRank> = BTreeMap::new();
        let mut display_name_ts: Option<LwwRank> = None;

        for entry in ordered {
            match &entry.op {
                AccountStateOp::UpsertContact(record) => {
                    let rank = (record.updated_at_ms, entry.lamport_clock, entry.id);
                    if lww_wins(&mut contact_ts, record.user_id.clone(), rank) {
                        view.contacts.insert(record.user_id.clone(), record.clone());
                    }
                }
                AccountStateOp::RemoveContact {
                    user_id,
                    removed_at_ms,
                } => {
                    let rank = (*removed_at_ms, entry.lamport_clock, entry.id);
                    if lww_wins(&mut contact_ts, user_id.clone(), rank) {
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
                    if lww_wins(&mut channel_ts, conversation_id.clone(), rank) {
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
                    if lww_wins(&mut channel_ts, conversation_id.clone(), rank) {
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
                    if lww_wins(&mut mute_ts, conversation_id.clone(), rank) {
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
                    if view
                        .read_markers
                        .get(conversation_id)
                        .is_none_or(|(prev_clock, prev_head)| {
                            (*lamport_clock, *head) > (*prev_clock, *prev_head)
                        })
                    {
                        view.read_markers
                            .insert(conversation_id.clone(), (*lamport_clock, *head));
                    }
                }
                AccountStateOp::SetDisplayName {
                    name,
                    updated_at_ms,
                } => {
                    let rank = (*updated_at_ms, entry.lamport_clock, entry.id);
                    if display_name_ts.is_none_or(|prev| rank >= prev) {
                        display_name_ts = Some(rank);
                        view.display_name = Some(name.clone());
                    }
                }
            }
        }

        view
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_state_crdt_and_encryption_roundtrip() {
        let root = SigningKeypair::generate_ed25519();
        let desktop = SigningKeypair::generate_ed25519();
        let phone = SigningKeypair::generate_ed25519();
        let mut chain = IdentityChain::create(&root, &desktop, "Desktop", 100).unwrap();
        chain
            .authorize_device(&desktop, &phone.public(), "Phone", 200)
            .unwrap();

        let account_key = UserId::derive_account_key(&root).unwrap();
        let friend_id = UserId::from_root_keypair(&SigningKeypair::generate_ed25519());

        let mut desktop_state = AccountStateLog::new();
        let mut phone_state = AccountStateLog::new();

        let e1 = desktop_state
            .append_local(
                &desktop,
                1000,
                AccountStateOp::UpsertContact(ContactRecord {
                    user_id: friend_id.clone(),
                    nickname: "Alice".into(),
                    updated_at_ms: 1000,
                    shared_secret: Some([7u8; 32]),
                    hint_addrs: vec![],
                }),
            )
            .unwrap();
        let e2 = phone_state
            .append_local(
                &phone,
                1500,
                AccountStateOp::UpsertContact(ContactRecord {
                    user_id: friend_id.clone(),
                    nickname: "Alice (Mobile)".into(),
                    updated_at_ms: 1500,
                    shared_secret: Some([7u8; 32]),
                    hint_addrs: vec![],
                }),
            )
            .unwrap();

        let encrypted = e1.encrypt(&account_key).unwrap();
        let decrypted = encrypted.decrypt(&account_key).unwrap();
        assert_eq!(decrypted, e1);

        desktop_state.insert_verified(e2, &chain).unwrap();
        phone_state.insert_verified(decrypted, &chain).unwrap();
        assert_eq!(desktop_state.materialize(), phone_state.materialize());
        assert_eq!(
            desktop_state.materialize().contacts[&friend_id].nickname,
            "Alice (Mobile)"
        );
    }
}
