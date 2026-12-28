//! High-level [`ChatApp`] facade, event types, and error definitions.

mod calls;
pub mod error;
pub mod users;

/// Re-exports of Merkle DAG conversation types from `streuen-storage`.
pub mod messages {
    pub use streuen_storage::{ConversationId, ConversationLog, MessageBlock, MessagePayload};
}

use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;
use std::sync::{
    Arc, Mutex,
    atomic::AtomicU32,
};

use futures_channel::mpsc::{self, UnboundedReceiver};
use streuen_storage::{
    AccountStateView, ChannelInfo, ChannelKind, ContactRecord, ConversationId, IdentityChain,
    LocalStore, MailboxEnvelope, MailboxStore, MessageBlock, MessagePayload, PeerId,
    StorageBackend, UserId, now_ms,
};
#[cfg(feature = "libp2p-backend")]
use streuen_storage::MemoryStorage;

#[cfg(not(target_arch = "wasm32"))]
use calls::{OutboundScreenEncoder, OutboundVideoEncoder};
use crate::call::CallRegistry;
use crate::discovery::{ContactTicket, PairingTicket};
pub use crate::engine::ToChat;
use crate::engine::{ActivePairing, EngineCommandSender, SharedNodeState, start_node_engine};
use crate::media::AudioMixer;
#[cfg(not(target_arch = "wasm32"))]
use crate::media::{
    NativeCallMediaHandle, NativeCameraTestHandle, NativeMicTestHandle, NativeScreenShareHandle,
};
use crate::media_plane::{MediaKeyCache, MediaPlaneHandle};
use crate::network::{NetworkAddr, NetworkBackend};

/// Default TTL for a generated device pairing ticket (5 minutes).
pub const DEFAULT_PAIRING_TTL_MS: u64 = 5 * 60 * 1000;

/// Core Streuen chat application handle combining persistent decentralized storage,
/// two-tier multi-device identity, peer discovery, and a pluggable peer-to-peer [`NetworkBackend`]
/// (defaulting to libp2p).
pub struct ChatApp {
    backend_name: &'static str,
    default_listen_addrs: Vec<NetworkAddr>,
    default_bootstrap_addrs: Vec<NetworkAddr>,
    pub(super) store: Arc<Mutex<LocalStore>>,
    local_peer_id: PeerId,
    pub(super) media_keys: MediaKeyCache,
    listen_addrs: Arc<Mutex<Vec<NetworkAddr>>>,
    pub(super) connected_peers: Arc<Mutex<HashSet<PeerId>>>,
    active_pairing: Arc<Mutex<Option<ActivePairing>>>,
    pub(super) calls: Arc<Mutex<CallRegistry>>,
    pub(super) audio_mixer: Arc<Mutex<AudioMixer>>,
    pub(super) app_tx: mpsc::UnboundedSender<ToApp>,
    app_rx: UnboundedReceiver<ToApp>,
    app_callbacks: Vec<AppCallback>,
    pub(super) engine_sender: EngineCommandSender,
    pub(super) media_plane: MediaPlaneHandle,
    pub(super) video_bitrate_kbps: Arc<AtomicU32>,
    pub(super) screen_bitrate_kbps: Arc<AtomicU32>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) media_handle: Option<NativeCallMediaHandle>,
    #[cfg(not(target_arch = "wasm32"))]
    video_encoder: Option<OutboundVideoEncoder>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) screen_share_handle: Option<NativeScreenShareHandle>,
    #[cfg(not(target_arch = "wasm32"))]
    screen_encoder: Option<OutboundScreenEncoder>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) mic_test: Option<NativeMicTestHandle>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) camera_test: Option<NativeCameraTestHandle>,
}

impl ChatApp {
    /// Initialize a `ChatApp` backed by in-memory storage and the default `libp2p` network backend
    /// (convenient for WASM and tests).
    #[cfg(feature = "libp2p-backend")]
    pub fn new(name: String) -> Result<Self, error::ChatAppError> {
        Self::with_storage(
            name,
            "default-device".to_string(),
            Box::new(MemoryStorage::new()),
        )
    }

    /// Initialize a `ChatApp` backed by a persistent [`StorageBackend`] and the default `libp2p`
    /// network backend.
    #[cfg(feature = "libp2p-backend")]
    pub fn with_storage(
        name: String,
        device_name: String,
        backend: Box<dyn StorageBackend>,
    ) -> Result<Self, error::ChatAppError> {
        Self::with_storage_and_backend(
            name,
            device_name,
            backend,
            crate::network::default_network_backend(),
        )
    }

    /// Initialize a `ChatApp` backed by any [`StorageBackend`] and any pluggable [`NetworkBackend`].
    pub fn with_storage_and_backend(
        name: String,
        device_name: String,
        storage_backend: Box<dyn StorageBackend>,
        network_backend: Box<dyn NetworkBackend>,
    ) -> Result<Self, error::ChatAppError> {
        let backend_name = network_backend.name();
        let default_listen_addrs = network_backend.default_listen_addrs();
        let default_bootstrap_addrs = network_backend.default_bootstrap_addrs();

        let local_store = LocalStore::load_or_init(name, device_name, storage_backend)?;
        let device_keypair = local_store.device_keypair().clone();
        let local_peer_id = local_store.device_peer_id();
        let media_keys = MediaKeyCache::from_store(&local_store);

        let store = Arc::new(Mutex::new(local_store));
        let listen_addrs = Arc::new(Mutex::new(Vec::new()));
        let connected_peers = Arc::new(Mutex::new(HashSet::new()));
        let active_pairing = Arc::new(Mutex::new(None));
        let mailbox = Arc::new(Mutex::new(MailboxStore::new()));
        let calls = Arc::new(Mutex::new(CallRegistry::new()));
        let (sample_rate, initial_bitrate, initial_screen_bitrate) = {
            let guard = store.lock().unwrap();
            let ms = guard.media_settings();
            (
                ms.sample_rate_hz,
                ms.video_bitrate_kbps,
                ms.screen_share_bitrate_kbps,
            )
        };
        let audio_mixer = Arc::new(Mutex::new(AudioMixer::new(sample_rate)));
        let (app_tx, app_rx) = mpsc::unbounded();

        let shared = SharedNodeState {
            store: store.clone(),
            media_keys: media_keys.clone(),
            listen_addrs: listen_addrs.clone(),
            connected_peers: connected_peers.clone(),
            active_pairing: active_pairing.clone(),
            mailbox,
            calls: calls.clone(),
            audio_mixer: audio_mixer.clone(),
            app_tx: app_tx.clone(),
        };

        let (engine_sender, media_plane) =
            start_node_engine(device_keypair, network_backend, shared)?;

        Ok(Self {
            backend_name,
            default_listen_addrs,
            default_bootstrap_addrs,
            store,
            local_peer_id,
            media_keys,
            listen_addrs,
            connected_peers,
            active_pairing,
            calls,
            audio_mixer,
            app_tx,
            app_rx,
            app_callbacks: Vec::new(),
            engine_sender,
            media_plane,
            video_bitrate_kbps: Arc::new(AtomicU32::new(initial_bitrate)),
            screen_bitrate_kbps: Arc::new(AtomicU32::new(initial_screen_bitrate)),
            #[cfg(not(target_arch = "wasm32"))]
            media_handle: None,
            #[cfg(not(target_arch = "wasm32"))]
            video_encoder: None,
            #[cfg(not(target_arch = "wasm32"))]
            screen_share_handle: None,
            #[cfg(not(target_arch = "wasm32"))]
            screen_encoder: None,
            #[cfg(not(target_arch = "wasm32"))]
            mic_test: None,
            #[cfg(not(target_arch = "wasm32"))]
            camera_test: None,
        })
    }

    /// Name of the active [`NetworkBackend`] (e.g., `"libp2p"`).
    pub fn backend_name(&self) -> &'static str {
        self.backend_name
    }

    /// Start the active network backend's default bootstrap peers and listeners for this platform.
    pub fn start_default_networking(&mut self) {
        if !self.default_bootstrap_addrs.is_empty() {
            let addrs = self.default_bootstrap_addrs.clone();
            self.chat_dispatch(ToChat::AddBootstrapPeers(addrs));
        }
        for addr in self.default_listen_addrs.clone() {
            self.chat_dispatch(ToChat::ListenOn(addr));
        }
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
        self.local_peer_id
    }

    pub fn identity_chain(&self) -> IdentityChain {
        self.store.lock().unwrap().identity_chain().clone()
    }

    pub fn known_identity(&self, user_id: &UserId) -> Option<IdentityChain> {
        self.store.lock().unwrap().known_identity(user_id).cloned()
    }

    pub fn listen_addrs(&self) -> Vec<NetworkAddr> {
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

    pub fn channels_with_info(&self) -> Vec<ChannelInfo> {
        self.store.lock().unwrap().channels_with_kind()
    }

    pub fn channel_kind(&self, conversation_id: &ConversationId) -> ChannelKind {
        self.store.lock().unwrap().channel_kind(conversation_id)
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

    /// Manually add a direct-message contact (e.g., by `UserId` / `PeerId` and optional `NetworkAddr`s).
    pub fn add_manual_contact(
        &mut self,
        user_id: UserId,
        nickname: String,
        hint_addrs: Vec<NetworkAddr>,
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
        if let Some(pid) = dial_peer_id {
            self.chat_dispatch(ToChat::DialPeerAddrs {
                peer_id: pid,
                addrs: hint_addrs,
            });
        } else {
            for addr in hint_addrs {
                self.chat_dispatch(ToChat::DialAddr(addr));
            }
        }
        Ok(record)
    }

    pub fn remove_contact(&mut self, user_id: UserId) -> Result<(), error::ChatAppError> {
        self.store.lock().unwrap().remove_contact(user_id)?;
        self.chat_dispatch(ToChat::BroadcastAccountState);
        Ok(())
    }

    /// Create a new text channel with a signed Genesis block and sync membership to sibling devices.
    pub fn create_channel(
        &mut self,
        name: String,
    ) -> Result<(ConversationId, MessageBlock), error::ChatAppError> {
        self.create_channel_with_kind(name, ChannelKind::Text)
    }

    /// Create a new Text, Voice, or Video channel with a signed Genesis block and sync membership.
    pub fn create_channel_with_kind(
        &mut self,
        name: String,
        kind: ChannelKind,
    ) -> Result<(ConversationId, MessageBlock), error::ChatAppError> {
        let (conv_id, block) = {
            let mut store = self.store.lock().unwrap();
            let res = store.create_channel_with_kind(name, kind)?;
            self.media_keys.sync_from_store(&store);
            res
        };
        self.chat_dispatch(ToChat::BroadcastAccountState);
        self.chat_dispatch(ToChat::BroadcastBlock {
            conversation_id: conv_id.clone(),
            block: Box::new(block.clone()),
            recipient_user: None,
        });
        Ok((conv_id, block))
    }

    /// Leave a channel (drops from any active call in that channel first and removes it from `AccountStateLog`).
    pub fn leave_channel(
        &mut self,
        conversation_id: ConversationId,
    ) -> Result<(), error::ChatAppError> {
        if self.calls.lock().unwrap().active_conversation_id().as_ref() == Some(&conversation_id) {
            let _ = self.drop_call();
        }
        self.store.lock().unwrap().leave_channel(conversation_id)?;
        self.chat_dispatch(ToChat::BroadcastAccountState);
        Ok(())
    }

    /// Invite a contact from Direct Messages to a channel (Text, Voice, or Video), recording a signed
    /// `InviteMember` block and sending the channel invite + history over the network.
    pub fn invite_user_to_channel(
        &mut self,
        conversation_id: ConversationId,
        channel_name: String,
        invitee_user_id: UserId,
    ) -> Result<MessageBlock, error::ChatAppError> {
        let (block, channel_kind) = {
            let mut store = self.store.lock().unwrap();
            let kind = store.channel_kind(&conversation_id);
            let block = store.invite_to_channel(
                &conversation_id,
                channel_name.clone(),
                invitee_user_id.clone(),
            )?;
            self.media_keys.sync_from_store(&store);
            (block, kind)
        };
        self.chat_dispatch(ToChat::SendChannelInvite {
            conversation_id,
            channel_name,
            channel_kind,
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
        let chain = {
            let mut store = self.store.lock().unwrap();
            let chain = store.revoke_device(device_peer_id, reason)?;
            self.media_keys.sync_from_store(&store);
            chain
        };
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
            block: Box::new(block.clone()),
            recipient_user,
        });
        Ok(block)
    }

    pub fn chat_dispatch(&mut self, event: ToChat) {
        self.engine_sender.send(event);
    }

    pub fn register_app_handler(&mut self, cb: AppCallback) {
        self.app_callbacks.push(cb);
    }

    /// Drain all pending `ToApp` events emitted by the background engine loop,
    /// also invoking any registered `AppCallback` handlers.
    pub fn drain_events(&mut self) -> Vec<ToApp> {
        let mut events = Vec::new();
        while let Ok(ev) = self.app_rx.try_recv() {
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
        let _ = self.drop_call();
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.mic_test = None;
            self.camera_test = None;
        }
        self.media_plane.shutdown();
        self.engine_sender.send(ToChat::Shutdown);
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

/// Application-level events delivered from the background node engine back to frontends.
#[derive(Clone, Debug)]
pub enum ToApp {
    ListeningOn(NetworkAddr),
    PeerConnected(PeerId),
    PeerDisconnected(PeerId),
    IdentitySynced {
        user_id: UserId,
        device_count: usize,
    },
    MessageReceived {
        conversation_id: ConversationId,
        block: Box<MessageBlock>,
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
        channel_kind: ChannelKind,
        inviter_user_id: UserId,
    },
    CallParticipantsUpdated {
        conversation_id: ConversationId,
    },
    CallMediaUpdated {
        conversation_id: ConversationId,
    },
    ScreenShareEnded {
        conversation_id: ConversationId,
        reason: String,
    },
    AudioFrameReceived {
        conversation_id: ConversationId,
        sender_user_id: UserId,
        sample_rate_hz: u32,
        mulaw_bytes: Vec<u8>,
    },
    MailboxEnvelopesReceived(Vec<MailboxEnvelope>),
    Error(String),
}
