//! Shareable Contact & Pairing tickets and privacy-preserving rotating discovery tokens.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use streuen_storage::{PeerId, UserId};

use crate::app::error::ChatAppError;
use crate::network::NetworkAddr;

pub const CONTACT_TICKET_PREFIX: &str = "streuen://contact/";
pub const PAIRING_TICKET_PREFIX: &str = "streuen://pair/";

fn encode_ticket<T: Serialize>(prefix: &str, ticket: &T) -> Result<String, ChatAppError> {
    let json = serde_json::to_vec(ticket)?;
    Ok(format!("{prefix}{}", URL_SAFE_NO_PAD.encode(json)))
}

fn decode_ticket<T: DeserializeOwned>(prefix: &str, input: &str) -> Result<T, ChatAppError> {
    let encoded = input
        .trim()
        .strip_prefix(prefix)
        .ok_or_else(|| ChatAppError::TicketError(format!("missing {prefix} prefix")))?;
    let bytes = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|e| ChatAppError::TicketError(e.to_string()))?;
    Ok(serde_json::from_slice(&bytes)?)
}

/// Shareable invite/contact ticket (suitable for copy/paste links or QR codes).
///
/// Encodes the user's Root `UserId`, a current device `PeerId`, connection hints (`NetworkAddr`s),
/// and a one-time invite secret used to derive private rotating rendezvous topics.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactTicket {
    pub user_id: UserId,
    pub device_peer_id: PeerId,
    pub display_name: String,
    pub addrs: Vec<NetworkAddr>,
    pub invite_secret: [u8; 16],
}

impl ContactTicket {
    pub fn new(
        user_id: UserId,
        device_peer_id: PeerId,
        display_name: String,
        addrs: Vec<NetworkAddr>,
    ) -> Result<Self, ChatAppError> {
        let mut invite_secret = [0u8; 16];
        getrandom::fill(&mut invite_secret)
            .map_err(|e| ChatAppError::TicketError(format!("rng failed: {e}")))?;
        Ok(Self {
            user_id,
            device_peer_id,
            display_name,
            addrs,
            invite_secret,
        })
    }

    pub fn encode(&self) -> Result<String, ChatAppError> {
        encode_ticket(CONTACT_TICKET_PREFIX, self)
    }

    pub fn decode(input: &str) -> Result<Self, ChatAppError> {
        decode_ticket(CONTACT_TICKET_PREFIX, input)
    }

    /// Derive a deterministic 32-byte shared secret from the ticket's invite secret and both `UserId`s.
    pub fn derive_shared_secret(&self, local_user_id: &UserId) -> [u8; 32] {
        derive_contact_shared_secret(&self.invite_secret, local_user_id, &self.user_id)
    }
}

/// Short-lived pairing ticket displayed on an existing device (e.g., Desktop) and scanned on
/// a new device (e.g., Phone) to join the same `UserId` and sync all local history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingTicket {
    pub user_id: UserId,
    pub host_peer_id: PeerId,
    pub addrs: Vec<NetworkAddr>,
    pub pairing_secret: [u8; 32],
    pub expires_at_ms: u64,
}

impl PairingTicket {
    pub fn new(
        user_id: UserId,
        host_peer_id: PeerId,
        addrs: Vec<NetworkAddr>,
        ttl_ms: u64,
    ) -> Result<Self, ChatAppError> {
        let mut pairing_secret = [0u8; 32];
        getrandom::fill(&mut pairing_secret)
            .map_err(|e| ChatAppError::TicketError(format!("rng failed: {e}")))?;
        let expires_at_ms = streuen_storage::now_ms().saturating_add(ttl_ms);
        Ok(Self {
            user_id,
            host_peer_id,
            addrs,
            pairing_secret,
            expires_at_ms,
        })
    }

    pub fn encode(&self) -> Result<String, ChatAppError> {
        encode_ticket(PAIRING_TICKET_PREFIX, self)
    }

    pub fn decode(input: &str) -> Result<Self, ChatAppError> {
        decode_ticket(PAIRING_TICKET_PREFIX, input)
    }
}

/// Derive a 32-byte shared secret from an invite secret and a sorted pair of `UserId`s.
pub fn derive_contact_shared_secret(
    invite_secret: &[u8; 16],
    user_a: &UserId,
    user_b: &UserId,
) -> [u8; 32] {
    let mut pair = [user_a.as_str(), user_b.as_str()];
    pair.sort();
    let mut hasher = Sha256::new();
    hasher.update(b"streuen-contact-secret-v1");
    hasher.update(invite_secret);
    hasher.update(pair[0].as_bytes());
    hasher.update(b":");
    hasher.update(pair[1].as_bytes());
    let out = hasher.finalize();
    let mut key = [0u8; 32];
    key.copy_from_slice(&out);
    key
}

/// Compute the current UTC day number (`timestamp_ms / 86_400_000`) for rotating discovery topics.
pub fn epoch_day(timestamp_ms: u64) -> u64 {
    timestamp_ms / 86_400_000
}

/// Derive an opaque, privacy-preserving Rendezvous namespace string for a given shared secret and day.
///
/// Both contacts compute the same opaque string each day without revealing their identities
/// or social graph to rendezvous servers or DHT observers.
pub fn derive_rendezvous_namespace(shared_secret: &[u8; 32], day: u64) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"streuen-rdv-namespace-v1");
    hasher.update(shared_secret);
    hasher.update(day.to_be_bytes());
    let out = hasher.finalize();
    format!("s-{}", hex::encode(&out[..16]))
}

/// Derive a Kademlia provider record key for the same rotating private discovery slot.
pub fn derive_kad_provider_key(shared_secret: &[u8; 32], day: u64) -> Vec<u8> {
    let mut hasher = Sha256::new();
    hasher.update(b"streuen-kad-discovery-v1");
    hasher.update(shared_secret);
    hasher.update(day.to_be_bytes());
    hasher.finalize().to_vec()
}

#[cfg(test)]
mod tests {
    use streuen_storage::SigningKeypair;

    use super::*;

    #[test]
    fn contact_and_pairing_ticket_roundtrip() {
        let root = SigningKeypair::generate_ed25519();
        let dev = SigningKeypair::generate_ed25519();
        let uid = UserId::from_root_keypair(&root);
        let peer = dev.public().to_peer_id();
        let addr: NetworkAddr = "/ip4/127.0.0.1/tcp/4001".parse().unwrap();

        let contact = ContactTicket::new(uid.clone(), peer, "Alice".into(), vec![addr.clone()])
            .unwrap();
        let encoded_c = contact.encode().unwrap();
        assert!(encoded_c.starts_with(CONTACT_TICKET_PREFIX));
        assert_eq!(ContactTicket::decode(&encoded_c).unwrap(), contact);

        let pairing = PairingTicket::new(uid, peer, vec![addr], 60_000).unwrap();
        let encoded_p = pairing.encode().unwrap();
        assert!(encoded_p.starts_with(PAIRING_TICKET_PREFIX));
        assert_eq!(PairingTicket::decode(&encoded_p).unwrap(), pairing);
    }

    #[test]
    fn private_rotating_rendezvous_topic_is_symmetric_and_rotates_daily() {
        let alice = UserId::from_root_keypair(&SigningKeypair::generate_ed25519());
        let bob = UserId::from_root_keypair(&SigningKeypair::generate_ed25519());
        let invite_secret = [9u8; 16];

        let s_ab = derive_contact_shared_secret(&invite_secret, &alice, &bob);
        let s_ba = derive_contact_shared_secret(&invite_secret, &bob, &alice);
        assert_eq!(s_ab, s_ba);

        let day1 = epoch_day(1_700_000_000_000);
        let day2 = day1 + 1;
        assert_eq!(
            derive_rendezvous_namespace(&s_ab, day1),
            derive_rendezvous_namespace(&s_ba, day1)
        );
        assert_ne!(
            derive_rendezvous_namespace(&s_ab, day1),
            derive_rendezvous_namespace(&s_ab, day2)
        );
    }
}
