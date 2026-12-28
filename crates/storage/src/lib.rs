//! Decentralized local persistence and hybrid post-quantum cryptographic data model for Streuen.
//!
//! Zero dependency on `libp2p`: provides backend-agnostic [`PeerId`], [`SigningKeypair`],
//! two-tier [`IdentityChain`], Hybrid X25519 + ML-KEM-1024 and ML-DSA-65 primitives,
//! signed Merkle DAG [`ConversationLog`]s, CRDT [`AccountStateLog`]s, Blind Mailboxes,
//! and pluggable [`StorageBackend`] implementations.

pub mod account_state;
pub mod crypto;
pub mod dag;
pub(crate) mod dag_util;
pub mod error;
pub mod hash;
pub mod identity;
pub mod mailbox;
pub mod media;
pub mod store;

pub use account_state::{
    AccountStateEntry, AccountStateLog, AccountStateOp, AccountStateView, ContactRecord,
    EncryptedAccountEntry,
};
pub use crypto::{
    AeadCiphertext, ConversationKey, ConversationKeyRing, EncryptedAtRestEnvelope,
    HybridKemCiphertext, HybridKemKeypair, HybridKemPublicKey, PqSigningKeypair,
    PqSigningPublicKey, WrappedConversationKey,
};
pub use dag::{ConversationId, ConversationLog, MessageBlock, MessagePayload};
pub use error::StorageError;
pub use hash::ContentHash;
pub use identity::{
    AuthorizedDevice, IdentityAction, IdentityChain, IdentityEntry, PeerId, SigningKeypair,
    SigningPublicKey, UserId,
};
pub use mailbox::{MailboxEnvelope, MailboxStore};
pub use media::{
    ChannelInfo, ChannelKind, MediaSettings, SUPPORTED_SAMPLE_RATES,
    SUPPORTED_SCREEN_BITRATES_KBPS, SUPPORTED_VIDEO_BITRATES_KBPS, SUPPORTED_VIDEO_FPS,
    ScreenShareResolution, VideoResolution,
};
#[cfg(not(target_arch = "wasm32"))]
pub use store::FileStorage;
pub use store::{EncryptedMediaFrame, LocalNodeState, LocalStore, MemoryStorage, StorageBackend};

/// Cross-platform millisecond UTC timestamp helper.
pub fn now_ms() -> u64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }

    #[cfg(target_arch = "wasm32")]
    {
        let ms = js_sys::Date::now();
        if ms.is_finite() && ms >= 0.0 {
            ms as u64
        } else {
            0
        }
    }
}
