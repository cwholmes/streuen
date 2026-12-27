//! Backend-agnostic cryptographic peer identity and two-tier hybrid-signed Identity Chains.

mod chain;
mod keys;
mod peer_id;

pub use chain::{AuthorizedDevice, IdentityAction, IdentityChain, IdentityEntry, UserId};
pub use keys::{SigningKeypair, SigningPublicKey};
pub use peer_id::{MAX_PEER_ID_BYTES, PeerId};

/// Format an identifier string as `prefix...suffix` when longer than 12 characters.
pub(crate) fn abbreviate_id(s: &str) -> String {
    if s.len() > 12 {
        format!("{}...{}", &s[..6], &s[s.len() - 4..])
    } else {
        s.to_string()
    }
}
