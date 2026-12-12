pub mod error;
pub mod messages;
pub mod users;

use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use futures_channel::mpsc::{self, UnboundedReceiver};
use libp2p::{Multiaddr, PeerId};
use streuen_storage::{
    AccountStateView, ContactRecord, ConversationId, IdentityChain, LocalStore, MailboxEnvelope,
    MailboxStore, MemoryStorage, MessageBlock, MessagePayload, StorageBackend, UserId, now_ms,
};

use crate::discovery::{ContactTicket, PairingTicket};
use crate::libp2p::behaviour::InnerChatBehavior;
pub use crate::libp2p::behaviour::ToChat;
use crate::libp2p::{ActivePairing, SharedSwarmState};

/// Default TTL for a generated device pairing ticket (5 minutes).
pub const DEFAULT_PAIRING_TTL_MS: u64 = 5 * 60 * 1000;

/// Core Streuen chat application handle combining persistent decentralized storage,
/// two-tier multi-device identity, peer discovery, and the background libp2p swarm.
pub struct ChatApp {
    store: Arc<Mutex<LocalStore>>,
    listen_addrs: Arc<Mutex<Vec<Multiaddr>>>,
    connected_peers: Arc<Mutex<HashSet<PeerId>>>,
    active_pairing: Arc<Mutex<Option<ActivePairing>>>,
    app_rx: UnboundedReceiver<ToApp>,
    app_callbacks: Vec<AppCallback>,
    chat_behavior: InnerChatBehavior,
}

impl ChatApp {
    /// Initialize a `ChatApp` backed by in-memory storage (convenient for WASM and tests).
    pub fn new(name: String) -> Result<Self, error::ChatAppError> {
        Self::with_storage(name, "default-device".to_string(), Box::new(MemoryStorage::new()))
    }

    /// Initialize a `ChatApp` backed by a persistent `StorageBackend` (e.g., `FileStorage` on native).
    pub fn with_storage(
        name: String,
        device_name: String,
        backend: Box<dyn StorageBackend>,
    ) -> Result<Self, error::ChatAppError> {
        let local_store = LocalStore::load_or_init(name, device_name, backend)?;
        let device_keypair = local_store.device_keypair().clone();

        let store = Arc::new(Mutex::new(local_store));
        let listen_addrs = Arc::new(Mutex::new(Vec::new()));
        let connected_peers = Arc::new(Mutex::new(HashSet::new()));
        let active_pairing = Arc::new(Mutex::new(None));
        let mailbox = Arc::new(Mutex::new(MailboxStore::new()));
        let (app_tx, app_rx) = mpsc::unbounded();

        let shared = SharedSwarmState {
            store: store.clone(),
            listen_addrs: listen_addrs.clone(),
            connected_peers: connected_peers.clone(),
            active_pairing: active_pairing.clone(),
            mailbox,
            app_tx,
        };

        let chat_behavior = crate::libp2p::run_swarm(device_keypair, shared)?;

        Ok(Self {
            store,
            listen_addrs,
            connected_peers,
            active_pairing,
            app_rx,
            app_callbacks: Vec::new(),
            chat_behavior,
        })
    }

    pub fn current_user(&self) -> users::User {
        let store = self.store.lock().unwrap();
        users::User::new(
            store.display_name(),
            store.user_id().clone(),
            store.device_peer_id(),
        )
    }

    pub fn user_id(&self) -> UserId {
        self.store.lock().unwrap().user_id().clone()
    }

    pub fn device_peer_id(&self) -> PeerId {
        self.store.lock().unwrap().device_peer_id()
    }

    pub fn identity_chain(&self) -> IdentityChain {
        self.store.lock().unwrap().identity_chain().clone()
    }

    pub fn known_identity(&self, user_id: &UserId) -> Option<IdentityChain> {
        self.store.lock().unwrap().known_identity(user_id).cloned()
    }

    pub fn listen_addrs(&self) -> Vec<Multiaddr> {
        self.listen_addrs.lock().unwrap().clone()
    }

    pub fn account_state_view(&self) -> AccountStateView {
        self.store.lock().unwrap().account_state_view()
    }

    pub fn contacts(&self) -> Vec<ContactRecord> {
        self.account_state_view()
            .contacts
            .into_values()
            .collect()
    }

    pub fn channels(&self) -> Vec<(ConversationId, String)> {
        self.account_state_view()
            .channels
            .into_iter()
            .collect()
    }

    pub fn channel_participants(&self, conversation_id: &ConversationId) -> Vec<UserId> {
        self.store
            .lock()
            .unwrap()
            .channel_participants(conversation_id)
    }

    pub fn connected_peer_count(&self) -> usize {
        self.connected_peers.lock().unwrap().len()
    }

    pub fn is_user_online(&self, user_id: &UserId) -> bool {
        let connected = self.connected_peers.lock().unwrap();
        let store = self.store.lock().unwrap();
        store
            .device_peer_ids_for_user(user_id)
            .into_iter()
            .any(|pid| connected.contains(&pid))
    }

    pub fn known_display_names(&self) -> BTreeMap<UserId, String> {
        self.store.lock().unwrap().known_display_names()
    }

    pub fn set_display_name(&mut self, name: String) -> Result<(), error::ChatAppError> {
        self.store.lock().unwrap().set_display_name(name.clone())?;
        self.chat_dispatch(ToChat::BroadcastAccountState);
        self.chat_dispatch(ToChat::BroadcastProfile { display_name: name });
        Ok(())
    }

    /// Manually add a direct-message contact (e.g., by `UserId` / `PeerId` and optional `Multiaddr`s).
    pub fn add_manual_contact(
        &mut self,
        user_id: UserId,
        nickname: String,
        hint_addrs: Vec<Multiaddr>,
        dial_peer_id: Option<PeerId>,
    ) -> Result<ContactRecord, error::ChatAppError> {
        let record = ContactRecord {
            user_id,
            nickname,
            updated_at_ms: now_ms(),
            shared_secret: None,
            hint_addrs: hint_addrs.iter().map(|a| a.to_string()).collect(),
        };
        self.store.lock().unwrap().upsert_contact(record.clone())?;
        self.chat_dispatch(ToChat::BroadcastAccountState);
        for addr in hint_addrs {
            self.chat_dispatch(ToChat::DialAddr(addr));
        }
        if let Some(pid) = dial_peer_id {
            self.chat_dispatch(ToChat::Connect(pid));
        }
        Ok(record)
    }

    pub fn remove_contact(&mut self, user_id: UserId) -> Result<(), error::ChatAppError> {
        self.store.lock().unwrap().remove_contact(user_id)?;
        self.chat_dispatch(ToChat::BroadcastAccountState);
        Ok(())
    }

    /// Create a new channel with a signed Genesis block and sync membership to sibling devices.
    pub fn create_channel(
        &mut self,
        name: String,
    ) -> Result<(ConversationId, MessageBlock), error::ChatAppError> {
        let (conv_id, block) = self.store.lock().unwrap().create_channel(name)?;
        self.chat_dispatch(ToChat::BroadcastAccountState);
        self.chat_dispatch(ToChat::BroadcastBlock {
            conversation_id: conv_id.clone(),
            block: block.clone(),
            recipient_user: None,
        });
        Ok((conv_id, block))
    }

    /// Leave a channel (removes it from the user's synced `AccountStateLog`).
    pub fn leave_channel(
        &mut self,
        conversation_id: ConversationId,
    ) -> Result<(), error::ChatAppError> {
        self.store.lock().unwrap().leave_channel(conversation_id)?;
        self.chat_dispatch(ToChat::BroadcastAccountState);
        Ok(())
    }

    /// Invite a contact from Direct Messages to a channel, recording a signed `InviteMember` block
    /// and sending the channel invite + history over libp2p to the contact's online devices.
    pub fn invite_user_to_channel(
        &mut self,
        conversation_id: ConversationId,
        channel_name: String,
        invitee_user_id: UserId,
    ) -> Result<MessageBlock, error::ChatAppError> {
        let block = self.store.lock().unwrap().invite_to_channel(
            &conversation_id,
            channel_name.clone(),
            invitee_user_id.clone(),
        )?;
        self.chat_dispatch(ToChat::SendChannelInvite {
            conversation_id,
            channel_name,
            invitee_user_id,
        });
        Ok(block)
    }

    /// Return ordered blocks for `conversation_id` with end-to-end encrypted payloads decrypted
    /// in memory for display.
    pub fn messages_for(&self, conversation_id: &ConversationId) -> Vec<MessageBlock> {
        self.store
            .lock()
            .unwrap()
            .decrypted_messages_for(conversation_id)
    }

    /// Return the raw stored blocks (with `MessagePayload::Encrypted` ciphertext intact)
    /// for auditing or wire verification.
    pub fn raw_messages_for(&self, conversation_id: &ConversationId) -> Vec<MessageBlock> {
        let store = self.store.lock().unwrap();
        store
            .conversation(conversation_id)
            .map(|log| log.ordered_blocks().into_iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Generate a shareable `ContactTicket` (`streuen://contact/...`) for initial friend introduction.
    pub fn create_contact_ticket(&self) -> Result<ContactTicket, error::ChatAppError> {
        let (user_id, device_peer_id, display_name) = {
            let store = self.store.lock().unwrap();
            (
                store.user_id().clone(),
                store.device_peer_id(),
                store.display_name(),
            )
        };
        let addrs = self.listen_addrs();
        ContactTicket::new(user_id, device_peer_id, display_name, addrs)
    }

    /// Generate a short-lived `PairingTicket` (`streuen://pair/...`) to link a new device (e.g., phone)
    /// to this account's `UserId` and synchronize all local history.
    pub fn create_pairing_ticket(&mut self) -> Result<PairingTicket, error::ChatAppError> {
        let (user_id, host_peer_id) = {
            let store = self.store.lock().unwrap();
            (store.user_id().clone(), store.device_peer_id())
        };
        let addrs = self.listen_addrs();
        let ticket = PairingTicket::new(user_id, host_peer_id, addrs, DEFAULT_PAIRING_TTL_MS)?;
        *self.active_pairing.lock().unwrap() = Some(ActivePairing {
            secret: ticket.pairing_secret,
            expires_at_ms: ticket.expires_at_ms,
        });
        Ok(ticket)
    }

    /// Add a contact from a decoded `ContactTicket`, save it to our synced `AccountStateLog`,
    /// and immediately dial the contact's device.
    pub fn add_contact_ticket(
        &mut self,
        ticket: ContactTicket,
    ) -> Result<ContactRecord, error::ChatAppError> {
        let local_uid = self.user_id();
        let shared_secret = ticket.derive_shared_secret(&local_uid);
        let record = ContactRecord {
            user_id: ticket.user_id.clone(),
            nickname: ticket.display_name.clone(),
            updated_at_ms: now_ms(),
            shared_secret: Some(shared_secret),
            hint_addrs: ticket.addrs.iter().map(|a| a.to_string()).collect(),
        };
        self.store.lock().unwrap().upsert_contact(record.clone())?;
        self.chat_dispatch(ToChat::BroadcastAccountState);
        self.chat_dispatch(ToChat::ConnectContactTicket(ticket));
        Ok(record)
    }

    /// Redeem a `PairingTicket` on a new device to join an existing user's `IdentityChain` and sync logs.
    pub fn pair_with_ticket(&mut self, ticket: PairingTicket) {
        self.chat_dispatch(ToChat::RedeemPairingTicket(ticket));
    }

    /// Revoke a linked device (e.g., lost phone) from our `IdentityChain`.
    pub fn revoke_device(
        &mut self,
        device_peer_id: PeerId,
        reason: Option<String>,
    ) -> Result<IdentityChain, error::ChatAppError> {
        let chain = self
            .store
            .lock()
            .unwrap()
            .revoke_device(device_peer_id, reason)?;
        self.chat_dispatch(ToChat::SyncAllPeers);
        Ok(chain)
    }

    /// Author, end-to-end encrypt (AES-256-GCM + AAD), hybrid-sign (Ed25519 + ML-DSA-65),
    /// persist, and broadcast a text message in a conversation (direct or channel).
    pub fn send_text_message(
        &mut self,
        conversation_id: ConversationId,
        text: String,
        recipient_user: Option<UserId>,
    ) -> Result<MessageBlock, error::ChatAppError> {
        let block = self.store.lock().unwrap().append_encrypted_message(
            conversation_id.clone(),
            MessagePayload::Text { body: text },
        )?;
        self.chat_dispatch(ToChat::BroadcastBlock {
            conversation_id,
            block: block.clone(),
            recipient_user,
        });
        Ok(block)
    }

    pub fn chat_dispatch(&mut self, event: ToChat) {
        self.chat_behavior.send(event);
    }

    pub fn register_app_handler(&mut self, cb: AppCallback) {
        self.app_callbacks.push(cb);
    }

    /// Drain all pending `ToApp` events emitted by the background swarm loop,
    /// also invoking any registered `AppCallback` handlers.
    pub fn drain_events(&mut self) -> Vec<ToApp> {
        let mut events = Vec::new();
        while let Ok(Some(ev)) = self.app_rx.try_next() {
            for cb in &self.app_callbacks {
                cb.emit(ev.clone());
            }
            events.push(ev);
        }
        events
    }
}

impl Drop for ChatApp {
    fn drop(&mut self) {
        self.chat_behavior.send(ToChat::Shutdown);
    }
}

pub struct AppCallback {
    cb: Rc<dyn Fn(ToApp)>,
}

impl AppCallback {
    pub fn emit(&self, event: ToApp) {
        (*self.cb)(event)
    }
}

impl<F: Fn(ToApp) + 'static> From<F> for AppCallback {
    fn from(func: F) -> Self {
        Self { cb: Rc::new(func) }
    }
}

impl Clone for AppCallback {
    fn clone(&self) -> Self {
        Self {
            cb: self.cb.clone(),
        }
    }
}

/// Application-level events delivered from the libp2p swarm back to frontends.
#[derive(Clone, Debug)]
pub enum ToApp {
    ListeningOn(Multiaddr),
    PeerConnected(PeerId),
    PeerDisconnected(PeerId),
    IdentitySynced {
        user_id: UserId,
        device_count: usize,
    },
    MessageReceived {
        conversation_id: ConversationId,
        block: MessageBlock,
    },
    HistorySynced {
        conversation_id: ConversationId,
        added_blocks: usize,
    },
    AccountStateSynced,
    DevicePaired {
        user_id: UserId,
        device_peer_id: PeerId,
    },
    ChannelInvited {
        conversation_id: ConversationId,
        channel_name: String,
        inviter_user_id: UserId,
    },
    MailboxEnvelopesReceived(Vec<MailboxEnvelope>),
    Error(String),
}
