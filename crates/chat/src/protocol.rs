use serde::{Deserialize, Serialize};
use streuen_storage::{
    AccountStateEntry, AccountStateLog, ChannelKind, ContentHash, ConversationId, ConversationLog,
    HybridKemPublicKey, IdentityChain, MailboxEnvelope, MessageBlock, PeerId, PqSigningPublicKey,
    UserId, WrappedConversationKey,
};

use crate::call::{CallParticipantWire, CallSignalAction, EncryptedMediaKind};

/// Transport-agnostic wire-level control & sync request protocol (`/streuen/sync/0.1.0`)
/// supporting hybrid post-quantum identity exchange, E2EE Merkle DAG replication,
/// multi-device pairing/self-sync, channel invitations, call signaling, and blind mailboxes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SyncRequest {
    /// Exchange hybrid-signed `IdentityChain`s (containing Ed25519, ML-DSA-65, and X25519+ML-KEM-1024 keys),
    /// current display name, and sender's Hybrid KEM public key.
    ExchangeIdentity {
        chain: IdentityChain,
        #[serde(default)]
        display_name: Option<String>,
        #[serde(default)]
        sender_kem_public: Option<HybridKemPublicKey>,
    },
    /// Broadcast a display-name/profile update to connected contacts and peers.
    AnnounceProfile {
        display_name: String,
        updated_at_ms: u64,
    },
    /// Push newly authored or forwarded E2EE message block(s) directly to an online peer device,
    /// along with self-verifying `author_chains` and Hybrid X25519+ML-KEM-1024 `wrapped_keys`.
    PushBlocks {
        conversation_id: ConversationId,
        blocks: Vec<MessageBlock>,
        author_chains: Vec<IdentityChain>,
        #[serde(default)]
        wrapped_keys: Vec<WrappedConversationKey>,
    },
    /// Compare conversation DAG frontier heads to detect missed history.
    SyncHeads {
        conversation_id: ConversationId,
        heads: Vec<ContentHash>,
    },
    /// Request specific missing `MessageBlock`s by content hash.
    RequestBlocks {
        conversation_id: ConversationId,
        hashes: Vec<ContentHash>,
    },
    /// Deliver Hybrid X25519+ML-KEM-1024 wrapped conversation epoch keys (e.g., after key rotation or sibling sync).
    DeliverConversationKeys {
        wrapped_keys: Vec<WrappedConversationKey>,
    },
    /// Request a missing conversation decryption key by `key_id` (wrapped to our Hybrid KEM public key).
    RequestConversationKey {
        conversation_id: ConversationId,
        key_id: ContentHash,
        #[serde(default)]
        requester_kem_public: Option<HybridKemPublicKey>,
    },
    /// Compare private `AccountStateLog` heads between sibling devices of the same `UserId`.
    SyncAccountHeads {
        heads: Vec<ContentHash>,
    },
    /// Request missing `AccountStateEntry` blocks from a sibling device.
    RequestAccountEntries {
        hashes: Vec<ContentHash>,
    },
    /// Push newly created `AccountStateEntry` blocks to sibling devices.
    PushAccountEntries {
        entries: Vec<AccountStateEntry>,
    },
    /// Device pairing handshake initiated by a new device redeeming a `PairingTicket`.
    PairDevice {
        pairing_secret: [u8; 32],
        new_device_peer_id: PeerId,
        new_device_public_key: Vec<u8>,
        #[serde(default)]
        new_device_pq_signing_key: Option<PqSigningPublicKey>,
        #[serde(default)]
        new_device_kem_key: Option<HybridKemPublicKey>,
        device_name: String,
    },
    /// Invite a contact to a channel (Text, Voice, or Video), delivering the channel's Hybrid PQ wrapped keys and verified history.
    ChannelInvite {
        conversation_id: ConversationId,
        channel_name: String,
        #[serde(default)]
        channel_kind: Option<ChannelKind>,
        inviter_chain: IdentityChain,
        #[serde(default)]
        wrapped_keys: Vec<WrappedConversationKey>,
        blocks: Vec<MessageBlock>,
        author_chains: Vec<IdentityChain>,
    },
    /// Real-time call signaling (join, leave, mute/deafen/video/speaking state, roster query).
    CallSignal {
        conversation_id: ConversationId,
        action: CallSignalAction,
    },
    /// Real-time end-to-end encrypted audio/video media packet (AES-256-GCM + HKDF-SHA512 + AAD
    /// using the channel's post-quantum `ConversationKey`).
    EncryptedMediaPacket {
        conversation_id: ConversationId,
        media_kind: EncryptedMediaKind,
        sequence: u64,
        epoch: u64,
        key_id: ContentHash,
        nonce: [u8; 12],
        salt: [u8; 16],
        ciphertext: Vec<u8>,
    },
    /// Deposit an end-to-end encrypted envelope at a Blind Mailbox node for an offline recipient.
    StoreMailboxEnvelope {
        envelope: MailboxEnvelope,
    },
    /// Drain queued encrypted envelopes from a Blind Mailbox node.
    FetchMailboxEnvelopes {
        recipient_user_id: UserId,
    },
}

/// Transport-agnostic wire-level response corresponding to [`SyncRequest`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SyncResponse {
    IdentityAck {
        chain: IdentityChain,
        #[serde(default)]
        display_name: Option<String>,
        #[serde(default)]
        sender_kem_public: Option<HybridKemPublicKey>,
    },
    ProfileAck,
    BlocksAck {
        conversation_id: ConversationId,
        accepted: usize,
        missing: Vec<ContentHash>,
    },
    HeadsDiff {
        conversation_id: ConversationId,
        local_heads: Vec<ContentHash>,
        missing_from_local: Vec<ContentHash>,
    },
    Blocks {
        conversation_id: ConversationId,
        blocks: Vec<MessageBlock>,
        author_chains: Vec<IdentityChain>,
        #[serde(default)]
        wrapped_keys: Vec<WrappedConversationKey>,
    },
    KeysAck {
        accepted: usize,
    },
    ConversationKeys {
        conversation_id: ConversationId,
        wrapped_keys: Vec<WrappedConversationKey>,
    },
    AccountHeadsDiff {
        local_heads: Vec<ContentHash>,
        missing_from_local: Vec<ContentHash>,
    },
    AccountEntries {
        entries: Vec<AccountStateEntry>,
    },
    AccountAck {
        accepted: usize,
    },
    PairAccepted {
        identity_chain: IdentityChain,
        known_identities: Vec<IdentityChain>,
        #[serde(default)]
        wrapped_keys: Vec<WrappedConversationKey>,
        conversations: Vec<ConversationLog>,
        account_state: AccountStateLog,
    },
    PairRejected {
        reason: String,
    },
    ChannelInviteAck {
        conversation_id: ConversationId,
        accepted: bool,
    },
    CallAck {
        conversation_id: ConversationId,
        active_participants: Vec<CallParticipantWire>,
    },
    MediaAck,
    MailboxStored,
    MailboxEnvelopes {
        envelopes: Vec<MailboxEnvelope>,
    },
    Error {
        message: String,
    },
}
