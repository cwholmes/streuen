pub mod error;
pub mod messages;
pub mod users;

use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU32, Ordering},
};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Condvar;

use futures_channel::mpsc::{self, UnboundedReceiver};
use streuen_storage::{
    AccountStateView, ChannelInfo, ChannelKind, ContactRecord, ConversationId, IdentityChain,
    LocalStore, MailboxEnvelope, MailboxStore, MediaSettings, MessageBlock, MessagePayload,
    PeerId, StorageBackend, UserId, now_ms,
};
#[cfg(feature = "libp2p-backend")]
use streuen_storage::MemoryStorage;

use crate::call::{
    ActiveCallSnapshot, CallParticipant, CallReadHandle, CallRegistry, CallSignalAction,
    EncryptedMediaKind, LocalCallSession, VideoFrame,
};
use crate::discovery::{ContactTicket, PairingTicket};
pub use crate::engine::ToChat;
use crate::engine::{ActivePairing, EngineCommandSender, SharedNodeState, start_node_engine};
use crate::media::{
    AudioMixer, DeviceInventory, encode_video_frame_jpeg, enumerate_media_devices,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::media::{
    NativeCallMediaHandle, NativeCameraTestHandle, NativeMicTestHandle, OutboundMediaEvent,
    play_speaker_test_tone,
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
    store: Arc<Mutex<LocalStore>>,
    local_peer_id: PeerId,
    media_keys: MediaKeyCache,
    listen_addrs: Arc<Mutex<Vec<NetworkAddr>>>,
    connected_peers: Arc<Mutex<HashSet<PeerId>>>,
    active_pairing: Arc<Mutex<Option<ActivePairing>>>,
    calls: Arc<Mutex<CallRegistry>>,
    audio_mixer: Arc<Mutex<AudioMixer>>,
    app_tx: mpsc::UnboundedSender<ToApp>,
    app_rx: UnboundedReceiver<ToApp>,
    app_callbacks: Vec<AppCallback>,
    engine_sender: EngineCommandSender,
    media_plane: MediaPlaneHandle,
    video_bitrate_kbps: Arc<AtomicU32>,
    #[cfg(not(target_arch = "wasm32"))]
    media_handle: Option<NativeCallMediaHandle>,
    #[cfg(not(target_arch = "wasm32"))]
    video_encoder_slot: Option<Arc<(Mutex<(Option<VideoFrame>, bool)>, Condvar)>>,
    #[cfg(not(target_arch = "wasm32"))]
    mic_test: Option<NativeMicTestHandle>,
    #[cfg(not(target_arch = "wasm32"))]
    camera_test: Option<NativeCameraTestHandle>,
}

impl ChatApp {
    /// Initialize a `ChatApp` backed by in-memory storage and the default `libp2p` network backend
    /// (convenient for WASM and tests).
    #[cfg(feature = "libp2p-backend")]
    pub fn new(name: String) -> Result<Self, error::ChatAppError> {
        Self::with_storage(name, "default-device".to_string(), Box::new(MemoryStorage::new()))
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
        let (sample_rate, initial_bitrate) = {
            let guard = store.lock().unwrap();
            let ms = guard.media_settings();
            (ms.sample_rate_hz, ms.video_bitrate_kbps)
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
            #[cfg(not(target_arch = "wasm32"))]
            media_handle: None,
            #[cfg(not(target_arch = "wasm32"))]
            video_encoder_slot: None,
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
            block: block.clone(),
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
    /// `InviteMember` block and sending the channel invite + history over libp2p.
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

    // ========================================================================
    // Voice / Video Call Management & Device Settings
    // ========================================================================

    /// Return the current persisted audio/video device & DSP settings.
    pub fn media_settings(&self) -> MediaSettings {
        self.store.lock().unwrap().media_settings().clone()
    }

    /// Persist updated audio/video device settings and hot-apply them to any active call.
    pub fn update_media_settings(
        &mut self,
        settings: MediaSettings,
    ) -> Result<MediaSettings, error::ChatAppError> {
        let prev = self.media_settings();
        let saved = self.store.lock().unwrap().update_media_settings(settings)?;

        let device_changed = prev.input_device != saved.input_device
            || prev.output_device != saved.output_device
            || prev.video_device != saved.video_device;

        self.video_bitrate_kbps
            .store(saved.video_bitrate_kbps, Ordering::Relaxed);

        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.mic_test.is_some() {
                self.mic_test = Some(NativeMicTestHandle::start(saved.clone()));
            }
            if let Some(ref cam) = self.camera_test {
                if prev.video_device != saved.video_device {
                    self.camera_test = Some(NativeCameraTestHandle::start(saved.clone()));
                } else {
                    cam.update_settings(saved.clone());
                }
            }
            if let Some(ref handle) = self.media_handle {
                if !device_changed {
                    handle.update_settings(saved.clone());
                }
            }
        }

        // If hardware device selection changed during an active call, restart media engine seamlessly.
        if device_changed {
            let active_id = self.calls.lock().unwrap().active_conversation_id();
            if let Some(cid) = active_id {
                self.restart_native_media_engine(&cid);
            }
        } else {
            let _ = device_changed;
        }

        Ok(saved)
    }

    /// Enumerate available OS microphones, speakers, and cameras.
    pub fn enumerate_media_devices(&self) -> DeviceInventory {
        enumerate_media_devices()
    }

    /// Start a standalone microphone test (for Settings UI level meter).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start_mic_test(&mut self) {
        let settings = self.media_settings();
        self.mic_test = Some(NativeMicTestHandle::start(settings));
    }

    /// Stop the standalone microphone test.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn stop_mic_test(&mut self) {
        self.mic_test = None;
    }

    /// Return `(active, level_0_to_100, speaking, status_label)` for the Settings mic test.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn mic_test_status(&self) -> (bool, u8, bool, String) {
        match &self.mic_test {
            Some(h) => (true, h.level(), h.speaking(), h.status().to_string()),
            None => (false, 0, false, "Mic test stopped".to_string()),
        }
    }

    /// Play a short 2-note test chime on the configured Audio Output Device.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn test_speaker(&self) -> Result<String, error::ChatAppError> {
        let settings = self.media_settings();
        play_speaker_test_tone(&settings).map_err(error::ChatAppError::CallError)
    }

    /// Start a standalone live camera preview (for the Settings panel).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start_camera_test(&mut self) {
        let settings = self.media_settings();
        self.camera_test = Some(NativeCameraTestHandle::start(settings));
    }

    /// Stop the standalone live camera preview.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn stop_camera_test(&mut self) {
        self.camera_test = None;
    }

    /// Return `(active, latest_frame, status_label)` for the Settings live camera preview.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn camera_test_status(&self) -> (bool, Option<VideoFrame>, String) {
        match &self.camera_test {
            Some(h) => (true, h.latest_frame(), h.status().to_string()),
            None => (false, None, "Camera preview stopped".to_string()),
        }
    }

    /// Return `(active, frame_gen, changed_frame, status_label)` without cloning RGB bytes if unchanged.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn camera_test_status_if_changed(
        &self,
        last_gen: u64,
    ) -> (bool, u64, Option<VideoFrame>, String) {
        match &self.camera_test {
            Some(h) => {
                let (gen_id, frame) = h.latest_frame_if_changed(last_gen);
                (true, gen_id, frame, h.status().to_string())
            }
            None => (false, 0, None, "Camera preview stopped".to_string()),
        }
    }

    /// Join an active voice or video call in `conversation_id`.
    /// If already in another call, automatically drops the previous call first.
    pub fn join_call(
        &mut self,
        conversation_id: ConversationId,
    ) -> Result<ActiveCallSnapshot, error::ChatAppError> {
        let (channel_name, channel_kind, settings, local_uid, local_peer, display_name) = {
            let mut store = self.store.lock().unwrap();
            let kind = store.channel_kind(&conversation_id);
            if !kind.is_call_channel() {
                return Err(error::ChatAppError::CallError(format!(
                    "Channel {conversation_id} is a Text channel; create a Voice or Video channel to start a call"
                )));
            }
            let _ = store.ensure_conversation_key(&conversation_id)?;
            self.media_keys.sync_from_store(&store);
            let name = store
                .account_state_view()
                .channels
                .get(&conversation_id)
                .cloned()
                .or_else(|| {
                    store
                        .conversation(&conversation_id)
                        .and_then(|l| l.title())
                })
                .unwrap_or_else(|| conversation_id.as_str().to_string());
            (
                name,
                kind,
                store.media_settings().clone(),
                store.user_id().clone(),
                store.device_peer_id(),
                store.display_name(),
            )
        };

        // If already in this exact call, return the live snapshot.
        if self.calls.lock().unwrap().active_conversation_id().as_ref() == Some(&conversation_id) {
            if let Some(snap) = self.active_call() {
                return Ok(snap);
            }
        }

        // Stop standalone Settings mic/camera tests before opening live call devices.
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.mic_test = None;
            self.camera_test = None;
        }

        // If in a different call, drop it cleanly first.
        if self.calls.lock().unwrap().active_session.is_some() {
            let _ = self.drop_call();
        }

        let muted = settings.input_muted;
        let deafened = settings.output_deafened;
        let video_enabled = channel_kind.supports_video() && settings.camera_enabled_on_join;

        let ts = now_ms();
        {
            let mut calls = self.calls.lock().unwrap();
            calls.active_session = Some(LocalCallSession {
                conversation_id: conversation_id.clone(),
                channel_name,
                channel_kind,
                muted,
                deafened,
                video_enabled,
                speaking: false,
                audio_level: 0,
                audio_engine_status: "Initializing audio...".to_string(),
                video_engine_status: if channel_kind.supports_video() {
                    "Initializing camera...".to_string()
                } else {
                    "Voice only".to_string()
                },
                local_video_frame: None,
                remote_video_frames: BTreeMap::new(),
                tx_audio_packets: 0,
                rx_audio_packets: 0,
                tx_video_frames: 0,
                rx_video_frames: 0,
                relayed_tx_packets: 0,
                relayed_rx_packets: 0,
                audio_seq: 0,
                video_seq: 0,
                local_video_gen: 0,
                remote_video_gens: BTreeMap::new(),
            });
            calls.upsert_participant(
                &conversation_id,
                CallParticipant {
                    user_id: local_uid,
                    device_peer_id: local_peer,
                    display_name,
                    muted,
                    deafened,
                    video_enabled,
                    speaking: false,
                    audio_level: 0,
                    joined_at_ms: ts,
                    last_seen_ms: ts,
                    direct_peers: Vec::new(),
                },
            );
        }

        self.restart_native_media_engine(&conversation_id);

        // Broadcast Join signal to channel peers and query their current call state.
        self.chat_dispatch(ToChat::SendCallSignal {
            conversation_id: conversation_id.clone(),
            action: CallSignalAction::Join {
                muted,
                deafened,
                video_enabled,
                direct_peers: Vec::new(),
            },
        });
        let _ = self.app_tx.unbounded_send(ToApp::CallParticipantsUpdated {
            conversation_id,
        });

        self.active_call()
            .ok_or_else(|| error::ChatAppError::CallError("failed to initialize call".into()))
    }

    /// Drop (leave) the currently active voice/video call without leaving the channel.
    pub fn drop_call(&mut self) -> Result<(), error::ChatAppError> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(slot) = self.video_encoder_slot.take() {
                let (lock, cvar) = &*slot;
                lock.lock().unwrap().1 = true;
                cvar.notify_all();
            }
            if let Some(handle) = self.media_handle.take() {
                handle.stop();
            }
        }
        self.audio_mixer.lock().unwrap().clear();

        let local_peer = self.device_peer_id();
        let left_conv = {
            let mut calls = self.calls.lock().unwrap();
            if let Some(session) = calls.active_session.take() {
                calls.remove_participant(&session.conversation_id, &local_peer);
                Some(session.conversation_id)
            } else {
                None
            }
        };

        if let Some(conversation_id) = left_conv {
            self.chat_dispatch(ToChat::SendCallSignal {
                conversation_id: conversation_id.clone(),
                action: CallSignalAction::Leave,
            });
            let _ = self.app_tx.unbounded_send(ToApp::CallParticipantsUpdated {
                conversation_id,
            });
        }
        Ok(())
    }

    /// Toggle microphone mute during an active call. Returns the new `muted` state.
    pub fn toggle_mute(&mut self) -> Result<bool, error::ChatAppError> {
        let local_peer = self.device_peer_id();
        let updated = {
            let mut calls = self.calls.lock().unwrap();
            let Some(session) = calls.active_session.as_mut() else {
                return Err(error::ChatAppError::CallError("not in an active call".into()));
            };
            session.muted = !session.muted;
            if session.muted {
                session.speaking = false;
                session.audio_level = 0;
            }
            let cid = session.conversation_id.clone();
            let muted = session.muted;
            let deafened = session.deafened;
            let video_enabled = session.video_enabled;
            if let Some(p) = calls
                .rosters
                .get_mut(&cid)
                .and_then(|m| m.get_mut(&local_peer))
            {
                p.muted = muted;
                if muted {
                    p.speaking = false;
                    p.audio_level = 0;
                }
            }
            (cid, muted, deafened, video_enabled)
        };

        #[cfg(not(target_arch = "wasm32"))]
        if let Some(ref handle) = self.media_handle {
            handle.set_muted(updated.1);
        }

        self.chat_dispatch(ToChat::SendCallSignal {
            conversation_id: updated.0.clone(),
            action: CallSignalAction::StateUpdate {
                muted: updated.1,
                deafened: updated.2,
                video_enabled: updated.3,
                speaking: false,
                audio_level: 0,
                direct_peers: Vec::new(),
            },
        });
        let _ = self.app_tx.unbounded_send(ToApp::CallParticipantsUpdated {
            conversation_id: updated.0,
        });
        Ok(updated.1)
    }

    /// Toggle speaker deafen during an active call. Returns the new `deafened` state.
    pub fn toggle_deafen(&mut self) -> Result<bool, error::ChatAppError> {
        let local_peer = self.device_peer_id();
        let updated = {
            let mut calls = self.calls.lock().unwrap();
            let Some(session) = calls.active_session.as_mut() else {
                return Err(error::ChatAppError::CallError("not in an active call".into()));
            };
            session.deafened = !session.deafened;
            let cid = session.conversation_id.clone();
            let muted = session.muted;
            let deafened = session.deafened;
            let video_enabled = session.video_enabled;
            let speaking = session.speaking;
            let audio_level = session.audio_level;
            if let Some(p) = calls
                .rosters
                .get_mut(&cid)
                .and_then(|m| m.get_mut(&local_peer))
            {
                p.deafened = deafened;
            }
            (cid, muted, deafened, video_enabled, speaking, audio_level)
        };

        #[cfg(not(target_arch = "wasm32"))]
        if let Some(ref handle) = self.media_handle {
            handle.set_deafened(updated.2);
        }

        self.chat_dispatch(ToChat::SendCallSignal {
            conversation_id: updated.0.clone(),
            action: CallSignalAction::StateUpdate {
                muted: updated.1,
                deafened: updated.2,
                video_enabled: updated.3,
                speaking: updated.4,
                audio_level: updated.5,
                direct_peers: Vec::new(),
            },
        });
        let _ = self.app_tx.unbounded_send(ToApp::CallParticipantsUpdated {
            conversation_id: updated.0,
        });
        Ok(updated.2)
    }

    /// Toggle camera on/off during an active Video channel call. Returns the new `video_enabled` state.
    pub fn toggle_video(&mut self) -> Result<bool, error::ChatAppError> {
        let local_peer = self.device_peer_id();
        let updated = {
            let mut calls = self.calls.lock().unwrap();
            let Some(session) = calls.active_session.as_mut() else {
                return Err(error::ChatAppError::CallError("not in an active call".into()));
            };
            if !session.channel_kind.supports_video() {
                return Err(error::ChatAppError::CallError(
                    "camera is only available in Video channels".into(),
                ));
            }
            session.video_enabled = !session.video_enabled;
            if !session.video_enabled {
                session.local_video_frame = None;
                session.local_video_gen = session.local_video_gen.wrapping_add(1);
            }
            let cid = session.conversation_id.clone();
            let muted = session.muted;
            let deafened = session.deafened;
            let video_enabled = session.video_enabled;
            let speaking = session.speaking;
            let audio_level = session.audio_level;
            if let Some(p) = calls
                .rosters
                .get_mut(&cid)
                .and_then(|m| m.get_mut(&local_peer))
            {
                p.video_enabled = video_enabled;
            }
            (cid, muted, deafened, video_enabled, speaking, audio_level)
        };

        #[cfg(not(target_arch = "wasm32"))]
        if let Some(ref handle) = self.media_handle {
            handle.set_video_enabled(updated.3);
        }

        self.chat_dispatch(ToChat::SendCallSignal {
            conversation_id: updated.0.clone(),
            action: CallSignalAction::StateUpdate {
                muted: updated.1,
                deafened: updated.2,
                video_enabled: updated.3,
                speaking: updated.4,
                audio_level: updated.5,
                direct_peers: Vec::new(),
            },
        });
        let _ = self.app_tx.unbounded_send(ToApp::CallParticipantsUpdated {
            conversation_id: updated.0,
        });
        Ok(updated.3)
    }

    /// Snapshot of the currently active voice/video call (if joined).
    pub fn active_call(&self) -> Option<ActiveCallSnapshot> {
        self.calls.lock().unwrap().snapshot()
    }

    /// Lightweight snapshot of active call metadata without cloning large RGB video buffers,
    /// paired with `(local_video_gen, remote_video_gens)` for fast change detection.
    pub fn active_call_light(&self) -> Option<(ActiveCallSnapshot, u64, BTreeMap<UserId, u64>)> {
        self.calls.lock().unwrap().snapshot_without_frames()
    }

    /// Fetch the latest local video frame for the active call (only call when `local_video_gen` changes).
    pub fn active_call_local_frame(&self) -> Option<VideoFrame> {
        self.calls.lock().unwrap().local_video_frame()
    }

    /// Fetch the latest remote video frame for `user_id` (only call when `remote_video_gens[user_id]` changes).
    pub fn active_call_remote_frame(&self, user_id: &UserId) -> Option<VideoFrame> {
        self.calls.lock().unwrap().remote_video_frame(user_id)
    }

    /// Create a thread-safe, read-only handle for observing active call state and video frames
    /// from an external or popped-out call window UI without locking `LocalStore` on the hot path.
    pub fn call_read_handle(&self) -> CallReadHandle {
        CallReadHandle::new(
            self.user_id(),
            self.calls.clone(),
            self.store.clone(),
        )
    }

    /// List active call participants for any voice/video channel (even if we have not joined).
    pub fn call_participants_for(&self, conversation_id: &ConversationId) -> Vec<CallParticipant> {
        self.calls.lock().unwrap().participants_for(conversation_id)
    }

    /// Map of `ConversationId -> participant_count` for all channels with active callers.
    pub fn all_call_counts(&self) -> BTreeMap<ConversationId, usize> {
        self.calls.lock().unwrap().all_call_counts()
    }

    /// Submit a locally captured audio frame (G.711 μ-law bytes) from an external capture source
    /// (such as browser WebAudio/MediaDevices on WASM or integration tests) for E2EE P2P broadcast.
    pub fn push_external_audio_frame(
        &mut self,
        mulaw_bytes: Vec<u8>,
        sample_rate_hz: u32,
        speaking: bool,
        audio_level: u8,
    ) {
        let local_peer = self.device_peer_id();
        let active_cid = {
            let mut calls = self.calls.lock().unwrap();
            if let Some(session) = calls.active_session.as_mut() {
                if session.muted {
                    return;
                }
                session.speaking = speaking;
                session.audio_level = audio_level;
                let cid = session.conversation_id.clone();
                if let Some(p) = calls
                    .rosters
                    .get_mut(&cid)
                    .and_then(|m| m.get_mut(&local_peer))
                {
                    p.speaking = speaking;
                    p.audio_level = audio_level;
                    p.last_seen_ms = now_ms();
                }
                Some(cid)
            } else {
                None
            }
        };
        if let Some(conversation_id) = active_cid {
            self.media_plane
                .send_audio(conversation_id, sample_rate_hz, mulaw_bytes);
        }
    }

    /// Submit a locally captured RGB24 `VideoFrame` from an external capture source
    /// (such as browser `<canvas>` / `getUserMedia` on WASM or integration tests) for E2EE P2P broadcast.
    pub fn push_external_video_frame(&mut self, frame: VideoFrame) {
        if !frame.is_valid() {
            return;
        }
        let active_cid = {
            let mut calls = self.calls.lock().unwrap();
            if let Some(session) = calls.active_session.as_mut() {
                if !session.video_enabled || !session.channel_kind.supports_video() {
                    return;
                }
                session.local_video_frame = Some(frame.clone());
                session.local_video_gen = session.local_video_gen.wrapping_add(1);
                Some(session.conversation_id.clone())
            } else {
                None
            }
        };
        if let Some(conversation_id) = active_cid {
            let bitrate = self.video_bitrate_kbps.load(Ordering::Relaxed);
            let (media_kind, payload) = match encode_video_frame_jpeg(&frame, bitrate) {
                Some(jpeg) => (
                    EncryptedMediaKind::VideoJpeg {
                        width: frame.width,
                        height: frame.height,
                    },
                    jpeg,
                ),
                None => (
                    EncryptedMediaKind::VideoRgb {
                        width: frame.width,
                        height: frame.height,
                    },
                    frame.rgb,
                ),
            };
            self.media_plane
                .send_video(conversation_id.clone(), media_kind, payload);
            let _ = self.app_tx.unbounded_send(ToApp::CallMediaUpdated {
                conversation_id,
            });
        }
    }

    fn restart_native_media_engine(&mut self, conversation_id: &ConversationId) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(slot) = self.video_encoder_slot.take() {
                let (lock, cvar) = &*slot;
                lock.lock().unwrap().1 = true;
                cvar.notify_all();
            }
            if let Some(old) = self.media_handle.take() {
                old.stop();
            }

            let settings = self.media_settings();
            self.video_bitrate_kbps
                .store(settings.video_bitrate_kbps, Ordering::Relaxed);
            let local_peer = self.device_peer_id();
            let (muted, deafened, is_video_chan, video_enabled) = {
                let calls = self.calls.lock().unwrap();
                let Some(s) = &calls.active_session else {
                    return;
                };
                (
                    s.muted,
                    s.deafened,
                    s.channel_kind.supports_video(),
                    s.video_enabled,
                )
            };

            // Dedicated latest-frame-wins background JPEG encoder thread so outbound video
            // compression never stalls camera capture or local self-preview FPS.
            let encoder_slot: Option<Arc<(Mutex<(Option<VideoFrame>, bool)>, Condvar)>> =
                if is_video_chan {
                    let slot = Arc::new((Mutex::new((None::<VideoFrame>, false)), Condvar::new()));
                    let slot_worker = slot.clone();
                    let media_plane_enc = self.media_plane.clone();
                    let cid_enc = conversation_id.clone();
                    let bitrate_enc = self.video_bitrate_kbps.clone();
                    std::thread::Builder::new()
                        .name("streuen-video-encoder".into())
                        .spawn(move || {
                            let (lock, cvar) = &*slot_worker;
                            loop {
                                let frame = {
                                    let mut guard = lock.lock().unwrap();
                                    while guard.0.is_none() && !guard.1 {
                                        guard = cvar.wait(guard).unwrap();
                                    }
                                    if guard.1 {
                                        break;
                                    }
                                    guard.0.take()
                                };
                                let Some(frame) = frame else {
                                    continue;
                                };
                                let width = frame.width;
                                let height = frame.height;
                                let bitrate = bitrate_enc.load(Ordering::Relaxed);
                                let (media_kind, payload) =
                                    match encode_video_frame_jpeg(&frame, bitrate) {
                                        Some(jpeg) => {
                                            (EncryptedMediaKind::VideoJpeg { width, height }, jpeg)
                                        }
                                        None => (
                                            EncryptedMediaKind::VideoRgb { width, height },
                                            frame.rgb,
                                        ),
                                    };
                                media_plane_enc.send_video(cid_enc.clone(), media_kind, payload);
                            }
                        })
                        .ok();
                    self.video_encoder_slot = Some(slot.clone());
                    Some(slot)
                } else {
                    None
                };

            let calls_cb = self.calls.clone();
            let connected_cb = self.connected_peers.clone();
            let engine_cb = self.engine_sender.clone();
            let media_plane_cb = self.media_plane.clone();
            let app_tx_cb = self.app_tx.clone();
            let cid = conversation_id.clone();

            let handle = NativeCallMediaHandle::start(
                settings,
                muted,
                deafened,
                is_video_chan,
                video_enabled,
                self.audio_mixer.clone(),
                move |event| match event {
                    OutboundMediaEvent::AudioFrame {
                        mulaw_bytes,
                        sample_rate_hz,
                        speaking,
                        level,
                    } => {
                        {
                            let mut calls = calls_cb.lock().unwrap();
                            if let Some(s) = calls.active_session.as_mut() {
                                if s.conversation_id == cid {
                                    s.speaking = speaking;
                                    s.audio_level = level;
                                }
                            }
                            if let Some(p) = calls
                                .rosters
                                .get_mut(&cid)
                                .and_then(|m| m.get_mut(&local_peer))
                            {
                                p.speaking = speaking;
                                p.audio_level = level;
                                p.last_seen_ms = now_ms();
                            }
                        }
                        media_plane_cb.send_audio(cid.clone(), sample_rate_hz, mulaw_bytes);
                    }
                    OutboundMediaEvent::VoiceState { speaking, level } => {
                        let signal_info = {
                            let mut calls = calls_cb.lock().unwrap();
                            let mut out = None;
                            if let Some(s) = calls.active_session.as_mut() {
                                if s.conversation_id == cid {
                                    let changed = s.speaking != speaking;
                                    s.speaking = speaking;
                                    s.audio_level = level;
                                    if changed {
                                        out = Some((s.muted, s.deafened, s.video_enabled));
                                    }
                                }
                            }
                            if let Some(p) = calls
                                .rosters
                                .get_mut(&cid)
                                .and_then(|m| m.get_mut(&local_peer))
                            {
                                p.speaking = speaking;
                                p.audio_level = level;
                                p.last_seen_ms = now_ms();
                            }
                            out
                        };
                        if let Some((m, d, v)) = signal_info {
                            engine_cb.send(ToChat::SendCallSignal {
                                conversation_id: cid.clone(),
                                action: CallSignalAction::StateUpdate {
                                    muted: m,
                                    deafened: d,
                                    video_enabled: v,
                                    speaking,
                                    audio_level: level,
                                    direct_peers: Vec::new(),
                                },
                            });
                        }
                    }
                    OutboundMediaEvent::VideoFrame(frame) => {
                        // 1. Update local self-preview immediately with zero encoding delay.
                        //    Only clone the frame when handing off to the background encoder
                        //    for active remote call participants.
                        let frame_for_network = {
                            let connected = connected_cb.lock().unwrap();
                            let mut calls = calls_cb.lock().unwrap();
                            let has_peer = calls
                                .rosters
                                .get(&cid)
                                .map(|m| {
                                    m.keys()
                                        .any(|pid| *pid != local_peer && connected.contains(pid))
                                })
                                .unwrap_or(false);
                            let network_copy = if has_peer { Some(frame.clone()) } else { None };
                            if let Some(s) = calls.active_session.as_mut() {
                                if s.conversation_id == cid {
                                    s.local_video_frame = Some(frame);
                                    s.local_video_gen = s.local_video_gen.wrapping_add(1);
                                }
                            }
                            network_copy
                        };
                        let _ = app_tx_cb.unbounded_send(ToApp::CallMediaUpdated {
                            conversation_id: cid.clone(),
                        });

                        // 2. Skip JPEG encoding entirely when alone in a call; otherwise hand
                        //    to the non-blocking latest-frame-wins background encoder thread.
                        if let Some(net_frame) = frame_for_network {
                            if let Some(ref slot) = encoder_slot {
                                let (lock, cvar) = &**slot;
                                if let Ok(mut guard) = lock.lock() {
                                    if !guard.1 {
                                        guard.0 = Some(net_frame);
                                        cvar.notify_one();
                                    }
                                }
                            }
                        }
                    }
                },
            );

            {
                let mut calls = self.calls.lock().unwrap();
                if let Some(s) = calls.active_session.as_mut() {
                    if &s.conversation_id == conversation_id {
                        s.audio_engine_status = handle.audio_status().to_string();
                        s.video_engine_status = handle.video_status().to_string();
                    }
                }
            }
            self.media_handle = Some(handle);
        }

        #[cfg(target_arch = "wasm32")]
        {
            let mut calls = self.calls.lock().unwrap();
            if let Some(s) = calls.active_session.as_mut() {
                if &s.conversation_id == conversation_id {
                    s.audio_engine_status = "Browser WebAudio (ready)".to_string();
                    s.video_engine_status = if s.channel_kind.supports_video() {
                        "Browser MediaDevices (ready)".to_string()
                    } else {
                        "Voice only".to_string()
                    };
                }
            }
        }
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
            block: block.clone(),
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

    /// Drain all pending `ToApp` events emitted by the background swarm loop,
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

    #[cfg(all(test, feature = "libp2p-backend"))]
    pub(crate) fn store_handle_for_test(&self) -> Arc<Mutex<LocalStore>> {
        self.store.clone()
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
        channel_kind: ChannelKind,
        inviter_user_id: UserId,
    },
    CallParticipantsUpdated {
        conversation_id: ConversationId,
    },
    CallMediaUpdated {
        conversation_id: ConversationId,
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
