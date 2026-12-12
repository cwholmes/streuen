use libp2p::PeerId;
use streuen_storage::UserId;

/// Lightweight view of a Streuen user combining their Root `UserId` with a current device `PeerId`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    name: String,
    user_id: UserId,
    peer_id: PeerId,
}

impl User {
    pub fn new(name: String, user_id: UserId, peer_id: PeerId) -> Self {
        Self {
            name,
            user_id,
            peer_id,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn user_id(&self) -> &UserId {
        &self.user_id
    }

    pub fn peer_id(&self) -> PeerId {
        self.peer_id
    }
}
