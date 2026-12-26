use std::collections::{BTreeMap, HashMap, HashSet};
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use gpui::{
    App, ClipboardItem, Context, Entity, FocusHandle, Focusable, KeyBinding, RenderImage,
    ScrollHandle, Subscription, Window, actions, prelude::*,
};
use libp2p::{Multiaddr, PeerId, multiaddr::Protocol};
#[cfg(not(target_arch = "wasm32"))]
use streuen_call_ui::gpui::GpuiEmbeddedBackend;
#[cfg(target_arch = "wasm32")]
use streuen_call_ui::gpui::GpuiOverlayBackend;
use streuen_call_ui::{
    CallCommand, CallCommandSink, CallDataSource, CallWindowConfig, CallWindowController,
    CallWindowTheme, FnCommandSink, PopOutOutcome,
};
use streuen_chat::{
    ActiveCallSnapshot, CallParticipant, ChatApp, ContactTicket, DeviceInventory, PairingTicket,
    app::{ToApp, ToChat},
};
#[cfg(not(target_arch = "wasm32"))]
use streuen_storage::FileStorage;
use streuen_storage::{
    ChannelInfo, ChannelKind, ContactRecord, ConversationId, MediaSettings, MessageBlock, UserId,
};

#[cfg(not(target_arch = "wasm32"))]
use crate::config::ProjectConfig;
use crate::text_input::{TextInput, TextInputEvent};
use crate::theme::{AccentPreset, SurfaceTint, ThemeConfig, ThemeMode, ThemePalette};
use crate::video::video_frame_to_render_image;

actions!(
    streuen_app,
    [
        TabHome,
        TabDirectMessages,
        TabChannels,
        TabSettings,
        TabHelp,
        ToggleThemeMode,
        ToggleCallMute,
        ToggleCallDeafen,
        ToggleCallVideo,
        PopOutActiveCall,
        DockActiveCallWindow,
        DropActiveCall,
        CloseModal,
        QuitApp,
    ]
);

pub const APP_KEY_CONTEXT: &str = "StreuenApp";

pub fn bind_app_keys(cx: &mut App) {
    cx.bind_keys([
        // Tab switching (Cmd on macOS, Ctrl on Linux/Windows)
        KeyBinding::new("cmd-1", TabHome, Some(APP_KEY_CONTEXT)),
        KeyBinding::new("cmd-2", TabDirectMessages, Some(APP_KEY_CONTEXT)),
        KeyBinding::new("cmd-3", TabChannels, Some(APP_KEY_CONTEXT)),
        KeyBinding::new("cmd-4", TabSettings, Some(APP_KEY_CONTEXT)),
        KeyBinding::new("cmd-5", TabHelp, Some(APP_KEY_CONTEXT)),
        KeyBinding::new("ctrl-1", TabHome, Some(APP_KEY_CONTEXT)),
        KeyBinding::new("ctrl-2", TabDirectMessages, Some(APP_KEY_CONTEXT)),
        KeyBinding::new("ctrl-3", TabChannels, Some(APP_KEY_CONTEXT)),
        KeyBinding::new("ctrl-4", TabSettings, Some(APP_KEY_CONTEXT)),
        KeyBinding::new("ctrl-5", TabHelp, Some(APP_KEY_CONTEXT)),
        // Theme quick toggle
        KeyBinding::new("cmd-shift-t", ToggleThemeMode, Some(APP_KEY_CONTEXT)),
        KeyBinding::new("ctrl-shift-t", ToggleThemeMode, Some(APP_KEY_CONTEXT)),
        // Global active call controls
        KeyBinding::new("ctrl-u", ToggleCallMute, Some(APP_KEY_CONTEXT)),
        KeyBinding::new("ctrl-f", ToggleCallDeafen, Some(APP_KEY_CONTEXT)),
        KeyBinding::new("ctrl-shift-v", ToggleCallVideo, Some(APP_KEY_CONTEXT)),
        KeyBinding::new("ctrl-o", PopOutActiveCall, Some(APP_KEY_CONTEXT)),
        KeyBinding::new("cmd-shift-o", PopOutActiveCall, Some(APP_KEY_CONTEXT)),
        KeyBinding::new("ctrl-x", DropActiveCall, Some(APP_KEY_CONTEXT)),
        // Escape closes open modals
        KeyBinding::new("escape", CloseModal, Some(APP_KEY_CONTEXT)),
        // Quit
        KeyBinding::new("cmd-q", QuitApp, Some(APP_KEY_CONTEXT)),
        KeyBinding::new("ctrl-q", QuitApp, Some(APP_KEY_CONTEXT)),
    ]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActiveTab {
    Home,
    DirectMessages,
    Channels,
    Settings,
    Help,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsSection {
    Appearance,
    Identity,
    MediaDevices,
}

#[derive(Clone, Debug)]
pub enum ActiveModal {
    AddContact {
        target_input: Entity<TextInput>,
        nickname_input: Entity<TextInput>,
    },
    CreateChannel {
        name_input: Entity<TextInput>,
        kind: ChannelKind,
    },
    InviteContactToChannel {
        contact_user_id: UserId,
        contact_nickname: String,
    },
    InviteDmToChannel {
        channel_id: ConversationId,
        channel_name: String,
        channel_kind: ChannelKind,
    },
    ConnectOrPair {
        input: Entity<TextInput>,
    },
    ChangeDisplayName {
        input: Entity<TextInput>,
    },
}

pub struct StreuenApp {
    /// Kept alive for the lifetime of the native GUI so `streuen-chat`'s background libp2p swarm runs.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) _tokio_rt: Arc<tokio::runtime::Runtime>,
    pub(crate) chat_app: ChatApp,
    pub(crate) focus_handle: FocusHandle,

    // Theme & persistence
    pub(crate) theme_config: ThemeConfig,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) theme_path: PathBuf,

    // Navigation & UI toggles
    pub(crate) active_tab: ActiveTab,
    pub(crate) settings_section: SettingsSection,
    pub(crate) show_channel_members: bool,
    pub(crate) modal: Option<ActiveModal>,
    pub(crate) status_message: String,

    // Cached snapshot synced from ChatApp
    pub(crate) local_user_id: UserId,
    pub(crate) display_name: String,
    pub(crate) device_peer_id: PeerId,
    pub(crate) linked_devices: usize,
    pub(crate) connected_peers: usize,
    pub(crate) listen_addrs: Vec<Multiaddr>,

    pub(crate) contacts: Vec<ContactRecord>,
    pub(crate) channels: Vec<ChannelInfo>,
    pub(crate) online_users: HashSet<UserId>,
    pub(crate) nicknames: HashMap<UserId, String>,
    pub(crate) dm_messages: HashMap<ConversationId, Vec<MessageBlock>>,
    pub(crate) channel_messages: HashMap<ConversationId, Vec<MessageBlock>>,
    pub(crate) channel_members: HashMap<ConversationId, Vec<UserId>>,
    pub(crate) call_participants: HashMap<ConversationId, Vec<CallParticipant>>,
    pub(crate) active_call: Option<ActiveCallSnapshot>,

    // Popped-out call window controller & inbound command bridge
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) call_window: CallWindowController<GpuiEmbeddedBackend>,
    #[cfg(target_arch = "wasm32")]
    pub(crate) call_window: CallWindowController<GpuiOverlayBackend>,
    pub(crate) call_window_cmd_tx: mpsc::Sender<CallCommand>,
    pub(crate) call_window_cmd_rx: mpsc::Receiver<CallCommand>,

    #[cfg(target_arch = "wasm32")]
    pub(crate) web_audio_ctx: Option<web_sys::AudioContext>,
    #[cfg(target_arch = "wasm32")]
    pub(crate) web_video_tick: u64,

    pub(crate) selected_dm_user: Option<UserId>,
    pub(crate) selected_channel_id: Option<ConversationId>,

    // Media settings & live hardware tests
    pub(crate) media_settings: MediaSettings,
    pub(crate) device_inventory: DeviceInventory,
    pub(crate) mic_test_active: bool,
    pub(crate) mic_test_level: u8,
    pub(crate) mic_test_speaking: bool,
    pub(crate) mic_test_status: String,
    pub(crate) camera_test_active: bool,
    pub(crate) camera_test_status: String,

    // Cached GPU textures for live video frames (tracked via cheap generation counters, zero RGB byte comparisons)
    pub(crate) camera_preview_image: Option<Arc<RenderImage>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) last_camera_gen: u64,
    pub(crate) last_camera_dims: Option<(u16, u16)>,
    pub(crate) call_local_video_image: Option<Arc<RenderImage>>,
    pub(crate) last_call_local_gen: u64,
    pub(crate) call_remote_video_images: BTreeMap<UserId, Arc<RenderImage>>,
    pub(crate) last_call_remote_gens: BTreeMap<UserId, u64>,
    pub(crate) pending_drop_images: Vec<Arc<RenderImage>>,

    // Reusable persistent composers & scroll handles
    pub(crate) dm_composer: Entity<TextInput>,
    pub(crate) channel_composer: Entity<TextInput>,
    pub(crate) dm_scroll: ScrollHandle,
    pub(crate) channel_scroll: ScrollHandle,
    pub(crate) settings_scroll: ScrollHandle,
    pub(crate) _subscriptions: Vec<Subscription>,
    pub(crate) _modal_subscriptions: Vec<Subscription>,
}

impl StreuenApp {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(
        project_config: &ProjectConfig,
        tokio_rt: Arc<tokio::runtime::Runtime>,
        cx: &mut Context<Self>,
    ) -> color_eyre::Result<Self> {
        let storage = FileStorage::new(project_config.data_dir());
        let mut chat_app = {
            let _guard = tokio_rt.enter();
            ChatApp::with_storage(
                "Me".to_string(),
                "Desktop".to_string(),
                Box::new(storage),
            )?
        };

        // Seed #general on a fresh account so Channels is immediately usable (matches chat-cli).
        if chat_app.channels().is_empty() && chat_app.contacts().is_empty() {
            let _ = chat_app.create_channel("general".to_string());
        }

        // Dispatch bootstrap peers & listeners (matches chat-cli).
        let bootstrap_peers = [
            "QmNnooDu7bfjPFoTZYxMNLWUQJyrVwtbZg5gBMjTezGAJN",
            "QmQCU2EcMqAqQPR2i9bChDtGNJchTbq5TbXJJ16u19uLTa",
            "QmbLHAnMoJPWSCR5Zhtx6BHJX9KiKNN6tpvbUcqanj75Nb",
            "QmcZf59bWwK5XFi76CZX8cbJ4BhTzzA3gU1ZjYZcYW3dwt",
        ];
        let bootstrap_addrs: Vec<Multiaddr> = bootstrap_peers
            .iter()
            .filter_map(|peer| format!("/dnsaddr/bootstrap.libp2p.io/p2p/{peer}").parse().ok())
            .collect();
        chat_app.chat_dispatch(ToChat::AddBootstrapPeers(bootstrap_addrs));
        if let Ok(quic) = "/ip4/0.0.0.0/udp/0/quic-v1".parse() {
            chat_app.chat_dispatch(ToChat::ListenOn(quic));
        }
        if let Ok(tcp) = "/ip4/0.0.0.0/tcp/0".parse() {
            chat_app.chat_dispatch(ToChat::ListenOn(tcp));
        }

        let theme_path = project_config.theme_config_path();
        let theme_config = ThemeConfig::load_or_default(&theme_path);
        cx.set_global(theme_config.palette());

        let dm_composer = cx.new(|cx| TextInput::new(cx, "Write a direct message..."));
        let channel_composer = cx.new(|cx| TextInput::new(cx, "Message this channel..."));

        let dm_sub = cx.subscribe(&dm_composer, |this, _input, event: &TextInputEvent, cx| {
            if let TextInputEvent::Submit(_) = event {
                this.send_dm_composer(cx);
            }
        });
        let ch_sub = cx.subscribe(
            &channel_composer,
            |this, _input, event: &TextInputEvent, cx| {
                if let TextInputEvent::Submit(_) = event {
                    this.send_channel_composer(cx);
                }
            },
        );

        let local_user_id = chat_app.user_id();
        let display_name = chat_app.current_user().name().to_string();
        let device_peer_id = chat_app.device_peer_id();
        let linked_devices = chat_app.identity_chain().active_devices().len();
        let connected_peers = chat_app.connected_peer_count();
        let listen_addrs = chat_app.listen_addrs();
        let media_settings = chat_app.media_settings();
        let device_inventory = chat_app.enumerate_media_devices();

        let (call_window_cmd_tx, call_window_cmd_rx) = mpsc::channel();

        let mut app = Self {
            _tokio_rt: tokio_rt,
            chat_app,
            focus_handle: cx.focus_handle(),
            theme_config,
            theme_path,
            active_tab: ActiveTab::Home,
            settings_section: SettingsSection::Appearance,
            show_channel_members: true,
            modal: None,
            status_message: "Ready — decentralized P2P node listening".to_string(),
            local_user_id,
            display_name,
            device_peer_id,
            linked_devices,
            connected_peers,
            listen_addrs,
            contacts: Vec::new(),
            channels: Vec::new(),
            online_users: HashSet::new(),
            nicknames: HashMap::new(),
            dm_messages: HashMap::new(),
            channel_messages: HashMap::new(),
            channel_members: HashMap::new(),
            call_participants: HashMap::new(),
            active_call: None,
            call_window: CallWindowController::new(GpuiEmbeddedBackend::new()),
            call_window_cmd_tx,
            call_window_cmd_rx,
            selected_dm_user: None,
            selected_channel_id: None,
            media_settings,
            device_inventory,
            mic_test_active: false,
            mic_test_level: 0,
            mic_test_speaking: false,
            mic_test_status: "Stopped".to_string(),
            camera_test_active: false,
            camera_test_status: "Stopped".to_string(),
            camera_preview_image: None,
            last_camera_gen: 0,
            last_camera_dims: None,
            call_local_video_image: None,
            last_call_local_gen: 0,
            call_remote_video_images: BTreeMap::new(),
            last_call_remote_gens: BTreeMap::new(),
            pending_drop_images: Vec::new(),
            dm_composer,
            channel_composer,
            dm_scroll: ScrollHandle::new(),
            channel_scroll: ScrollHandle::new(),
            settings_scroll: ScrollHandle::new(),
            _subscriptions: vec![dm_sub, ch_sub],
            _modal_subscriptions: Vec::new(),
        };

        app.refresh_snapshot(&[]);

        // Spawn 60 Hz background poll loop to drain libp2p swarm events & live media updates.
        // Only triggers GPUI re-renders when state or a video/audio frame generation actually changes.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let keep_going = this.update(cx, |app, cx| {
                    app.poll_swarm_and_media(cx);
                });
                if keep_going.is_err() {
                    break;
                }
            }
        })
        .detach();

        Ok(app)
    }

    /// Initialize `StreuenApp` for WebAssembly (`gpui_platform_web`), backed by browser P2P transports
    /// (`webrtc-websys` / `websocket-websys`), in-memory `ChatApp` storage, and `localStorage` themes.
    #[cfg(target_arch = "wasm32")]
    pub fn new_web(cx: &mut Context<Self>) -> Self {
        let mut chat_app = ChatApp::new("Me".to_string())
            .expect("Failed to initialize Streuen P2P chat app in WebAssembly");

        if chat_app.channels().is_empty() && chat_app.contacts().is_empty() {
            let _ = chat_app.create_channel("general".to_string());
        }

        let theme_config = ThemeConfig::load_or_default_web();
        cx.set_global(theme_config.palette());

        let dm_composer = cx.new(|cx| TextInput::new(cx, "Write a direct message..."));
        let channel_composer = cx.new(|cx| TextInput::new(cx, "Message this channel..."));

        let dm_sub = cx.subscribe(&dm_composer, |this, _input, event: &TextInputEvent, cx| {
            if let TextInputEvent::Submit(_) = event {
                this.send_dm_composer(cx);
            }
        });
        let ch_sub = cx.subscribe(
            &channel_composer,
            |this, _input, event: &TextInputEvent, cx| {
                if let TextInputEvent::Submit(_) = event {
                    this.send_channel_composer(cx);
                }
            },
        );

        let local_user_id = chat_app.user_id();
        let display_name = chat_app.current_user().name().to_string();
        let device_peer_id = chat_app.device_peer_id();
        let linked_devices = chat_app.identity_chain().active_devices().len();
        let connected_peers = chat_app.connected_peer_count();
        let listen_addrs = chat_app.listen_addrs();
        let media_settings = chat_app.media_settings();
        let device_inventory = chat_app.enumerate_media_devices();
        let (call_window_cmd_tx, call_window_cmd_rx) = mpsc::channel();

        let mut app = Self {
            chat_app,
            focus_handle: cx.focus_handle(),
            theme_config,
            active_tab: ActiveTab::Home,
            settings_section: SettingsSection::Appearance,
            show_channel_members: true,
            modal: None,
            status_message: "Ready — GPUI WebAssembly P2P node active".to_string(),
            local_user_id,
            display_name,
            device_peer_id,
            linked_devices,
            connected_peers,
            listen_addrs,
            contacts: Vec::new(),
            channels: Vec::new(),
            online_users: HashSet::new(),
            nicknames: HashMap::new(),
            dm_messages: HashMap::new(),
            channel_messages: HashMap::new(),
            channel_members: HashMap::new(),
            call_participants: HashMap::new(),
            active_call: None,
            call_window: CallWindowController::new(GpuiOverlayBackend::new()),
            call_window_cmd_tx,
            call_window_cmd_rx,
            web_audio_ctx: None,
            web_video_tick: 0,
            selected_dm_user: None,
            selected_channel_id: None,
            media_settings,
            device_inventory,
            mic_test_active: false,
            mic_test_level: 0,
            mic_test_speaking: false,
            mic_test_status: "Available on native desktop".to_string(),
            camera_test_active: false,
            camera_test_status: "Available on native desktop".to_string(),
            camera_preview_image: None,
            last_camera_dims: None,
            call_local_video_image: None,
            last_call_local_gen: 0,
            call_remote_video_images: BTreeMap::new(),
            last_call_remote_gens: BTreeMap::new(),
            pending_drop_images: Vec::new(),
            dm_composer,
            channel_composer,
            dm_scroll: ScrollHandle::new(),
            channel_scroll: ScrollHandle::new(),
            settings_scroll: ScrollHandle::new(),
            _subscriptions: vec![dm_sub, ch_sub],
            _modal_subscriptions: Vec::new(),
        };

        app.refresh_snapshot(&[]);

        // Query browser audio/video hardware asynchronously and poll swarm/media smoothly.
        cx.spawn(async move |this, cx| {
            let inv = crate::web::enumerate_browser_devices().await;
            if !inv.audio_inputs.is_empty()
                || !inv.audio_outputs.is_empty()
                || !inv.video_inputs.is_empty()
            {
                let _ = this.update(cx, |app, cx| {
                    app.device_inventory = inv;
                    cx.notify();
                });
            }
            loop {
                futures_timer::Delay::new(Duration::from_millis(50)).await;
                let keep_going = this.update(cx, |app, cx| {
                    app.poll_swarm_and_media(cx);
                });
                if keep_going.is_err() {
                    break;
                }
            }
        })
        .detach();

        app
    }

    pub fn palette(&self, cx: &App) -> ThemePalette {
        *cx.global::<ThemePalette>()
    }

    fn poll_swarm_and_media(&mut self, cx: &mut Context<Self>) {
        // First handle any commands triggered from a popped-out call window.
        let mut pending_cmds = Vec::new();
        while let Ok(cmd) = self.call_window_cmd_rx.try_recv() {
            pending_cmds.push(cmd);
        }
        for cmd in pending_cmds {
            match cmd {
                CallCommand::ToggleMute => self.toggle_mute(cx),
                CallCommand::ToggleDeafen => self.toggle_deafen(cx),
                CallCommand::ToggleVideo => self.toggle_video(cx),
                CallCommand::DropCall => self.drop_call(cx),
                CallCommand::WindowClosed => {
                    self.call_window
                        .sync_has_active_call(self.active_call.is_some());
                    if self.active_call.is_some() {
                        self.status_message = "Call docked back into main window".to_string();
                    }
                    cx.notify();
                }
            }
        }

        #[cfg(target_arch = "wasm32")]
        {
            if let Some((call, _, _)) = self.chat_app.active_call_light()
                && call.channel_kind.supports_video()
                && call.local_video_enabled
            {
                let settings = self.chat_app.media_settings();
                let (pw, ph) = settings.video_resolution.preview_dimensions();
                let frame = streuen_chat::media::generate_test_pattern_frame(
                    pw,
                    ph,
                    self.web_video_tick,
                    call.local_audio_level,
                    settings.video_mirror,
                );
                self.web_video_tick = self.web_video_tick.wrapping_add(1);
                self.chat_app.push_external_video_frame(frame);
            }
        }

        let events = self.chat_app.drain_events();

        #[cfg(target_arch = "wasm32")]
        {
            let settings = self.chat_app.media_settings();
            let deafened = self
                .active_call
                .as_ref()
                .map(|c| c.local_deafened)
                .unwrap_or(false);
            for ev in &events {
                if let ToApp::AudioFrameReceived {
                    sample_rate_hz,
                    mulaw_bytes,
                    ..
                } = ev
                {
                    crate::web::play_mulaw_audio_frame(
                        &mut self.web_audio_ctx,
                        mulaw_bytes,
                        *sample_rate_hz,
                        settings.output_volume,
                        deafened,
                    );
                }
            }
        }

        let needs_full_refresh = events.iter().any(|ev| {
            !matches!(
                ev,
                ToApp::CallMediaUpdated { .. } | ToApp::AudioFrameReceived { .. }
            )
        });

        if needs_full_refresh {
            self.refresh_snapshot(&events);
            cx.notify();
        } else if self.refresh_live_media_only() {
            cx.notify();
        }
    }

    /// Lightweight hot-path refresh for active calls, mic test, and camera preview.
    /// Avoids locking `LocalStore`, re-decrypting chat history, or cloning unchanged RGB frames.
    fn refresh_live_media_only(&mut self) -> bool {
        let mut changed = false;

        // 1. Active call metadata + changed video textures only
        let prev_call = self.active_call.clone();
        if let Some((snap, local_gen, remote_gens)) = self.chat_app.active_call_light() {
            if prev_call.as_ref() != Some(&snap) {
                changed = true;
            }
            self.active_call = Some(snap);
            if self.call_window.sync_has_active_call(true) {
                changed = true;
            }
            if self.call_window.is_open() {
                // Popped-out window owns GPU video rendering while open; release inline textures.
                if self.call_local_video_image.is_some() || !self.call_remote_video_images.is_empty() {
                    self.clear_call_video_textures();
                    changed = true;
                }
            } else if self.sync_call_video_textures_by_gen(local_gen, &remote_gens) {
                changed = true;
            }
        } else if self.active_call.is_some() {
            self.active_call = None;
            self.clear_call_video_textures();
            self.call_window.sync_has_active_call(false);
            changed = true;
        }

        #[cfg(target_arch = "wasm32")]
        self.call_window.backend_mut().clear_if_closed();

        // 2. Mic test live VU meter (native only)
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (mic_on, mic_level, mic_speaking, mic_status) = self.chat_app.mic_test_status();
            if self.mic_test_active != mic_on
                || (mic_on
                    && (self.mic_test_level != mic_level
                        || self.mic_test_speaking != mic_speaking
                        || self.mic_test_status != mic_status))
            {
                self.mic_test_active = mic_on;
                self.mic_test_level = mic_level;
                self.mic_test_speaking = mic_speaking;
                self.mic_test_status = mic_status;
                changed = true;
            }

            // 3. Settings live camera preview (fetch RGB frame ONLY when frame_gen increments)
            let (cam_on, cam_gen, maybe_cam_frame, cam_status) = self
                .chat_app
                .camera_test_status_if_changed(self.last_camera_gen);
            if self.camera_test_active != cam_on
                || (cam_on && self.camera_test_status != cam_status)
            {
                self.camera_test_active = cam_on;
                self.camera_test_status = cam_status;
                changed = true;
            }
            if cam_on {
                if let Some(frame) = maybe_cam_frame
                    && let Some(img) = video_frame_to_render_image(&frame)
                {
                    if let Some(old) = self.camera_preview_image.replace(img) {
                        self.pending_drop_images.push(old);
                    }
                    self.last_camera_gen = cam_gen;
                    self.last_camera_dims = Some((frame.width, frame.height));
                    changed = true;
                }
            } else if self.camera_preview_image.is_some() || self.last_camera_gen != 0 {
                if let Some(old) = self.camera_preview_image.take() {
                    self.pending_drop_images.push(old);
                }
                self.last_camera_gen = 0;
                self.last_camera_dims = None;
                changed = true;
            }
        }

        changed
    }

    pub fn refresh_snapshot(&mut self, events: &[ToApp]) {
        for ev in events {
            match ev {
                ToApp::IdentitySynced {
                    user_id,
                    device_count,
                } => {
                    self.status_message = format!(
                        "Synced identity {} ({device_count} device(s))",
                        user_id.short()
                    );
                }
                ToApp::DevicePaired {
                    user_id,
                    device_peer_id,
                } => {
                    self.status_message =
                        format!("Paired device {device_peer_id} under {}", user_id.short());
                }
                ToApp::ChannelInvited {
                    channel_name,
                    channel_kind,
                    inviter_user_id,
                    ..
                } => {
                    self.status_message = format!(
                        "Joined {}{channel_name} ({}) — invited by {}",
                        channel_kind.icon(),
                        channel_kind.label(),
                        inviter_user_id.short()
                    );
                }
                ToApp::CallParticipantsUpdated { conversation_id } => {
                    let count = self.chat_app.call_participants_for(conversation_id).len();
                    self.status_message =
                        format!("Call roster updated in {conversation_id} ({count} in call)");
                }
                ToApp::MessageReceived {
                    conversation_id, ..
                } => {
                    self.status_message = format!("New message in {conversation_id}");
                }
                ToApp::HistorySynced {
                    conversation_id,
                    added_blocks,
                } => {
                    self.status_message =
                        format!("Synced {added_blocks} block(s) in {conversation_id}");
                }
                ToApp::Error(err) => {
                    self.status_message = format!("Error: {err}");
                }
                _ => {}
            }
        }

        self.local_user_id = self.chat_app.user_id();
        self.display_name = self.chat_app.current_user().name().to_string();
        self.device_peer_id = self.chat_app.device_peer_id();
        self.linked_devices = self.chat_app.identity_chain().active_devices().len();
        self.connected_peers = self.chat_app.connected_peer_count();
        self.listen_addrs = self.chat_app.listen_addrs();

        self.contacts = self.chat_app.contacts();
        self.contacts
            .sort_by_key(|a| a.nickname.to_lowercase());

        self.channels = self.chat_app.channels_with_info();
        self.channels.sort_by(|a, b| {
            a.kind
                .cmp(&b.kind)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });

        self.online_users.clear();
        self.nicknames = self.chat_app.known_display_names().into_iter().collect();
        self.dm_messages.clear();

        for c in &self.contacts {
            if self.chat_app.is_user_online(&c.user_id) {
                self.online_users.insert(c.user_id.clone());
            }
            self.nicknames.insert(c.user_id.clone(), c.nickname.clone());
            let dm_id = ConversationId::direct(&self.local_user_id, &c.user_id);
            self.dm_messages
                .insert(dm_id.clone(), self.chat_app.messages_for(&dm_id));
        }

        self.channel_members.clear();
        self.channel_messages.clear();
        self.call_participants.clear();
        for ch in &self.channels {
            let cid = &ch.conversation_id;
            let mut members = self.chat_app.channel_participants(cid);
            if !members.contains(&self.local_user_id) {
                members.insert(0, self.local_user_id.clone());
            }
            self.channel_members.insert(cid.clone(), members);
            self.channel_messages
                .insert(cid.clone(), self.chat_app.messages_for(cid));
            if ch.kind.is_call_channel() {
                self.call_participants
                    .insert(cid.clone(), self.chat_app.call_participants_for(cid));
            }
        }

        // Preserve or pick default selections
        if let Some(ref sel) = self.selected_dm_user {
            if !self.contacts.iter().any(|c| &c.user_id == sel) {
                self.selected_dm_user = self.contacts.first().map(|c| c.user_id.clone());
            }
        } else {
            self.selected_dm_user = self.contacts.first().map(|c| c.user_id.clone());
        }

        if let Some(ref sel) = self.selected_channel_id {
            if !self.channels.iter().any(|c| &c.conversation_id == sel) {
                self.selected_channel_id = self.channels.first().map(|c| c.conversation_id.clone());
            }
        } else {
            self.selected_channel_id = self.channels.first().map(|c| c.conversation_id.clone());
        }

        // Active call, media settings, and live video/mic test state
        self.media_settings = self.chat_app.media_settings();
        let _ = self.refresh_live_media_only();
    }

    fn clear_call_video_textures(&mut self) {
        if let Some(old) = self.call_local_video_image.take() {
            self.pending_drop_images.push(old);
        }
        self.last_call_local_gen = 0;
        for (_, old) in self.call_remote_video_images.drain_filter_compat() {
            self.pending_drop_images.push(old);
        }
        self.last_call_remote_gens.clear();
    }

    fn sync_call_video_textures_by_gen(
        &mut self,
        local_gen: u64,
        remote_gens: &BTreeMap<UserId, u64>,
    ) -> bool {
        let mut changed = false;

        // Local preview: fetch & convert ONLY when generation counter changes.
        if local_gen != self.last_call_local_gen {
            self.last_call_local_gen = local_gen;
            if let Some(frame) = self.chat_app.active_call_local_frame() {
                if let Some(img) = video_frame_to_render_image(&frame) {
                    if let Some(old) = self.call_local_video_image.replace(img) {
                        self.pending_drop_images.push(old);
                    }
                    changed = true;
                }
            } else if let Some(old) = self.call_local_video_image.take() {
                self.pending_drop_images.push(old);
                changed = true;
            }
        }

        // Remove stale remote video entries
        let stale_users: Vec<UserId> = self
            .call_remote_video_images
            .keys()
            .filter(|uid| !remote_gens.contains_key(*uid))
            .cloned()
            .collect();
        for uid in stale_users {
            if let Some(old) = self.call_remote_video_images.remove(&uid) {
                self.pending_drop_images.push(old);
            }
            self.last_call_remote_gens.remove(&uid);
            changed = true;
        }

        // Update changed remote video frames
        for (uid, &gen_id) in remote_gens {
            if self.last_call_remote_gens.get(uid).copied() != Some(gen_id) {
                self.last_call_remote_gens.insert(uid.clone(), gen_id);
                if let Some(frame) = self.chat_app.active_call_remote_frame(uid)
                    && let Some(img) = video_frame_to_render_image(&frame)
                {
                    if let Some(old) = self.call_remote_video_images.insert(uid.clone(), img) {
                        self.pending_drop_images.push(old);
                    }
                    changed = true;
                }
            }
        }

        changed
    }

    pub fn flush_dropped_images(&mut self, window: &mut Window) {
        for old in self.pending_drop_images.drain(..) {
            let _ = window.drop_image(old);
        }
    }

    // -----------------------------------------------------------------------
    // Theme Controls
    // -----------------------------------------------------------------------

    pub fn set_theme_mode(&mut self, mode: ThemeMode, cx: &mut Context<Self>) {
        self.theme_config.mode = mode;
        self.apply_and_save_theme(cx);
        self.status_message = format!("Switched to {} theme", mode.label());
    }

    pub fn toggle_theme_mode(&mut self, cx: &mut Context<Self>) {
        let next = self.theme_config.mode.toggle();
        self.set_theme_mode(next, cx);
    }

    pub fn set_accent_preset(&mut self, accent: AccentPreset, cx: &mut Context<Self>) {
        self.theme_config.accent = accent;
        self.apply_and_save_theme(cx);
        self.status_message = format!("Accent color set to {}", accent.label());
    }

    pub fn set_surface_tint(&mut self, surface: SurfaceTint, cx: &mut Context<Self>) {
        self.theme_config.surface = surface;
        self.apply_and_save_theme(cx);
        self.status_message = format!("Surface palette set to {}", surface.label());
    }

    pub fn reset_theme(&mut self, cx: &mut Context<Self>) {
        self.theme_config = ThemeConfig::default();
        self.apply_and_save_theme(cx);
        self.status_message = "Theme reset to default Dark / Ocean / Neutral".to_string();
    }

    fn apply_and_save_theme(&self, cx: &mut Context<Self>) {
        let palette = self.theme_config.palette();
        cx.set_global(palette);
        self.call_window.set_theme(CallWindowTheme::from(palette));
        #[cfg(not(target_arch = "wasm32"))]
        self.theme_config.save(&self.theme_path);
        #[cfg(target_arch = "wasm32")]
        self.theme_config.save_web();
        cx.notify();
    }

    // -----------------------------------------------------------------------
    // Navigation & Modals
    // -----------------------------------------------------------------------

    pub fn select_tab(&mut self, tab: ActiveTab, cx: &mut Context<Self>) {
        self.active_tab = tab;
        cx.notify();
    }

    pub fn close_modal(&mut self, cx: &mut Context<Self>) {
        self.modal = None;
        self._modal_subscriptions.clear();
        cx.notify();
    }

    pub fn open_add_contact_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target_input =
            cx.new(|cx| TextInput::new(cx, "streuen://contact/..., PeerId, Multiaddr, or UserId"));
        let nickname_input = cx.new(|cx| TextInput::new(cx, "Optional nickname (e.g. Alice)"));
        let sub1 = cx.subscribe(&target_input, |this, _, ev: &TextInputEvent, cx| match ev {
            TextInputEvent::Submit(_) => this.submit_add_contact_modal(cx),
            TextInputEvent::Cancel => this.close_modal(cx),
        });
        let sub2 = cx.subscribe(&nickname_input, |this, _, ev: &TextInputEvent, cx| match ev {
            TextInputEvent::Submit(_) => this.submit_add_contact_modal(cx),
            TextInputEvent::Cancel => this.close_modal(cx),
        });
        let focus = target_input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self._modal_subscriptions = vec![sub1, sub2];
        self.modal = Some(ActiveModal::AddContact {
            target_input,
            nickname_input,
        });
        cx.notify();
    }

    pub fn open_create_channel_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name_input =
            cx.new(|cx| TextInput::new(cx, "e.g. engineering, voice-lounge, standup-video"));
        let sub = cx.subscribe(&name_input, |this, _, ev: &TextInputEvent, cx| match ev {
            TextInputEvent::Submit(_) => this.submit_create_channel_modal(cx),
            TextInputEvent::Cancel => this.close_modal(cx),
        });
        let focus = name_input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self._modal_subscriptions = vec![sub];
        self.modal = Some(ActiveModal::CreateChannel {
            name_input,
            kind: ChannelKind::Text,
        });
        cx.notify();
    }

    pub fn open_invite_contact_to_channel_modal(&mut self, cx: &mut Context<Self>) {
        if let Some(contact) = self.selected_contact().cloned() {
            self._modal_subscriptions.clear();
            self.modal = Some(ActiveModal::InviteContactToChannel {
                contact_user_id: contact.user_id,
                contact_nickname: contact.nickname,
            });
            cx.notify();
        }
    }

    pub fn open_invite_dm_to_channel_modal(&mut self, cx: &mut Context<Self>) {
        if let Some(ch) = self.selected_channel().cloned() {
            self._modal_subscriptions.clear();
            self.modal = Some(ActiveModal::InviteDmToChannel {
                channel_id: ch.conversation_id,
                channel_name: ch.name,
                channel_kind: ch.kind,
            });
            cx.notify();
        }
    }

    pub fn open_connect_or_pair_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            TextInput::new(
                cx,
                "streuen://contact/..., streuen://pair/..., Multiaddr, or PeerId",
            )
        });
        let sub = cx.subscribe(&input, |this, _, ev: &TextInputEvent, cx| match ev {
            TextInputEvent::Submit(_) => this.submit_connect_or_pair_modal(cx),
            TextInputEvent::Cancel => this.close_modal(cx),
        });
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self._modal_subscriptions = vec![sub];
        self.modal = Some(ActiveModal::ConnectOrPair { input });
        cx.notify();
    }

    pub fn open_change_display_name_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.display_name.clone();
        let input = cx.new(|cx| TextInput::with_value(cx, "Enter display name", current));
        let sub = cx.subscribe(&input, |this, _, ev: &TextInputEvent, cx| match ev {
            TextInputEvent::Submit(_) => this.submit_change_display_name_modal(cx),
            TextInputEvent::Cancel => this.close_modal(cx),
        });
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self._modal_subscriptions = vec![sub];
        self.modal = Some(ActiveModal::ChangeDisplayName { input });
        cx.notify();
    }

    // -----------------------------------------------------------------------
    // Core ChatApp Commands (Full CLI Parity)
    // -----------------------------------------------------------------------

    pub fn copy_contact_ticket(&mut self, cx: &mut Context<Self>) {
        match self.chat_app.create_contact_ticket() {
            Ok(ticket) => match ticket.encode() {
                Ok(encoded) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(encoded.clone()));
                    self.status_message =
                        format!("Copied Contact Ticket ({} chars) to clipboard", encoded.len());
                }
                Err(e) => self.status_message = format!("Ticket encode failed: {e}"),
            },
            Err(e) => self.status_message = format!("Ticket creation failed: {e}"),
        }
        cx.notify();
    }

    pub fn copy_device_peer_id(&mut self, cx: &mut Context<Self>) {
        let pid = self.chat_app.device_peer_id().to_base58();
        cx.write_to_clipboard(ClipboardItem::new_string(pid.clone()));
        self.status_message = format!("Copied Device PeerId: {pid}");
        cx.notify();
    }

    pub fn copy_user_id(&mut self, cx: &mut Context<Self>) {
        let uid = self.local_user_id.to_string();
        cx.write_to_clipboard(ClipboardItem::new_string(uid.clone()));
        self.status_message = format!("Copied Root UserId: {}", self.local_user_id.short());
        cx.notify();
    }

    pub fn create_and_copy_pairing_ticket(&mut self, cx: &mut Context<Self>) {
        match self.chat_app.create_pairing_ticket() {
            Ok(ticket) => match ticket.encode() {
                Ok(encoded) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(encoded));
                    self.status_message =
                        "Copied Device Pairing Ticket to clipboard (valid 5 min)".to_string();
                }
                Err(e) => self.status_message = format!("Pairing encode failed: {e}"),
            },
            Err(e) => self.status_message = format!("Pairing ticket failed: {e}"),
        }
        cx.notify();
    }

    pub fn submit_connect_or_pair_modal(&mut self, cx: &mut Context<Self>) {
        let raw = match &self.modal {
            Some(ActiveModal::ConnectOrPair { input }) => input.read(cx).text().trim().to_string(),
            _ => return,
        };
        if raw.is_empty() {
            return;
        }
        self.close_modal(cx);
        self.connect_input(&raw, cx);
    }

    pub fn connect_input(&mut self, raw: &str, cx: &mut Context<Self>) {
        let input = raw.trim();
        if input.is_empty() {
            return;
        }
        if let Ok(contact_ticket) = ContactTicket::decode(input) {
            let name = contact_ticket.display_name.clone();
            let uid = contact_ticket.user_id.clone();
            match self.chat_app.add_contact_ticket(contact_ticket) {
                Ok(_) => {
                    self.refresh_snapshot(&[]);
                    self.selected_dm_user = Some(uid);
                    self.active_tab = ActiveTab::DirectMessages;
                    self.status_message = format!("Added & dialing contact @{name}");
                }
                Err(e) => self.status_message = format!("Contact error: {e}"),
            }
        } else if let Ok(pairing_ticket) = PairingTicket::decode(input) {
            self.chat_app.pair_with_ticket(pairing_ticket);
            self.status_message = "Redeeming pairing ticket & syncing account...".to_string();
        } else if let Ok(addr) = Multiaddr::from_str(input) {
            self.chat_app.chat_dispatch(ToChat::DialAddr(addr.clone()));
            self.status_message = format!("Dialing {addr}");
        } else if let Ok(peer_id) = PeerId::from_str(input) {
            self.chat_app.chat_dispatch(ToChat::Connect(peer_id));
            self.status_message = format!("Connecting to {peer_id}");
        } else {
            self.status_message =
                "Invalid input: expected Contact Ticket, Pairing Ticket, Multiaddr, or PeerId"
                    .to_string();
        }
        cx.notify();
    }

    pub fn submit_add_contact_modal(&mut self, cx: &mut Context<Self>) {
        let (target, nickname) = match &self.modal {
            Some(ActiveModal::AddContact {
                target_input,
                nickname_input,
            }) => (
                target_input.read(cx).text().trim().to_string(),
                nickname_input.read(cx).text().trim().to_string(),
            ),
            _ => return,
        };
        if target.is_empty() {
            return;
        }
        self.close_modal(cx);
        self.add_dm_contact(&target, &nickname, cx);
    }

    pub fn add_dm_contact(&mut self, target_trimmed: &str, nick_trimmed: &str, cx: &mut Context<Self>) {
        if let Ok(mut ticket) = ContactTicket::decode(target_trimmed) {
            if !nick_trimmed.is_empty() {
                ticket.display_name = nick_trimmed.to_string();
            }
            let name = ticket.display_name.clone();
            let uid = ticket.user_id.clone();
            match self.chat_app.add_contact_ticket(ticket) {
                Ok(_) => {
                    self.refresh_snapshot(&[]);
                    self.selected_dm_user = Some(uid);
                    self.active_tab = ActiveTab::DirectMessages;
                    self.status_message = format!("Added @{name} to Direct Messages & dialing");
                }
                Err(e) => self.status_message = format!("Add contact failed: {e}"),
            }
        } else if let Ok(addr) = Multiaddr::from_str(target_trimmed) {
            let peer_id = addr.iter().find_map(|p| match p {
                Protocol::P2p(pid) => Some(pid),
                _ => None,
            });
            let uid_str = peer_id
                .map(|p| p.to_base58())
                .unwrap_or_else(|| target_trimmed.to_string());
            match UserId::from_str(&uid_str) {
                Ok(uid) => {
                    let name = if nick_trimmed.is_empty() {
                        uid.short()
                    } else {
                        nick_trimmed.to_string()
                    };
                    match self
                        .chat_app
                        .add_manual_contact(uid.clone(), name.clone(), vec![addr], peer_id)
                    {
                        Ok(_) => {
                            self.refresh_snapshot(&[]);
                            self.selected_dm_user = Some(uid);
                            self.active_tab = ActiveTab::DirectMessages;
                            self.status_message = format!("Added @{name} & dialing address");
                        }
                        Err(e) => self.status_message = format!("Add contact failed: {e}"),
                    }
                }
                Err(e) => self.status_message = format!("Invalid address: {e}"),
            }
        } else if let Ok(peer_id) = PeerId::from_str(target_trimmed) {
            match UserId::from_str(&peer_id.to_base58()) {
                Ok(uid) => {
                    let name = if nick_trimmed.is_empty() {
                        uid.short()
                    } else {
                        nick_trimmed.to_string()
                    };
                    match self
                        .chat_app
                        .add_manual_contact(uid.clone(), name.clone(), Vec::new(), Some(peer_id))
                    {
                        Ok(_) => {
                            self.refresh_snapshot(&[]);
                            self.selected_dm_user = Some(uid);
                            self.active_tab = ActiveTab::DirectMessages;
                            self.status_message = format!("Added @{name} & connecting to peer");
                        }
                        Err(e) => self.status_message = format!("Add contact failed: {e}"),
                    }
                }
                Err(e) => self.status_message = format!("Invalid PeerId: {e}"),
            }
        } else if let Ok(uid) = UserId::from_str(target_trimmed) {
            let name = if nick_trimmed.is_empty() {
                uid.short()
            } else {
                nick_trimmed.to_string()
            };
            match self
                .chat_app
                .add_manual_contact(uid.clone(), name.clone(), Vec::new(), None)
            {
                Ok(_) => {
                    self.refresh_snapshot(&[]);
                    self.selected_dm_user = Some(uid);
                    self.active_tab = ActiveTab::DirectMessages;
                    self.status_message = format!("Added @{name} to Direct Messages");
                }
                Err(e) => self.status_message = format!("Add contact failed: {e}"),
            }
        } else {
            self.status_message = "Could not parse contact identifier".to_string();
        }
        cx.notify();
    }

    pub fn remove_contact(&mut self, user_id: UserId, cx: &mut Context<Self>) {
        match self.chat_app.remove_contact(user_id) {
            Ok(_) => {
                self.refresh_snapshot(&[]);
                self.status_message = "Removed contact from Direct Messages".to_string();
            }
            Err(e) => self.status_message = format!("Remove failed: {e}"),
        }
        cx.notify();
    }

    pub fn submit_create_channel_modal(&mut self, cx: &mut Context<Self>) {
        let (name, kind) = match &self.modal {
            Some(ActiveModal::CreateChannel { name_input, kind }) => {
                (name_input.read(cx).text().trim().to_string(), *kind)
            }
            _ => return,
        };
        if name.is_empty() {
            return;
        }
        self.close_modal(cx);
        match self.chat_app.create_channel_with_kind(name.clone(), kind) {
            Ok((conv_id, _)) => {
                self.refresh_snapshot(&[]);
                self.selected_channel_id = Some(conv_id);
                self.active_tab = ActiveTab::Channels;
                let clean = name.trim().trim_start_matches('#');
                self.status_message = format!(
                    "Created {} channel {}{clean}",
                    kind.label().to_lowercase(),
                    kind.icon()
                );
            }
            Err(e) => self.status_message = format!("Create channel failed: {e}"),
        }
        cx.notify();
    }

    pub fn leave_channel(&mut self, conv_id: ConversationId, cx: &mut Context<Self>) {
        match self.chat_app.leave_channel(conv_id) {
            Ok(_) => {
                self.refresh_snapshot(&[]);
                self.status_message = "Left channel".to_string();
            }
            Err(e) => self.status_message = format!("Leave channel failed: {e}"),
        }
        cx.notify();
    }

    pub fn invite_user_to_channel(
        &mut self,
        conversation_id: ConversationId,
        channel_name: String,
        invitee_user_id: UserId,
        invitee_nickname: String,
        cx: &mut Context<Self>,
    ) {
        let online = self.chat_app.is_user_online(&invitee_user_id);
        match self.chat_app.invite_user_to_channel(
            conversation_id,
            channel_name.clone(),
            invitee_user_id,
        ) {
            Ok(_) => {
                self.refresh_snapshot(&[]);
                let delivery = if online {
                    "invite sent over P2P"
                } else {
                    "recorded in DAG; will sync when online"
                };
                self.status_message =
                    format!("Invited @{invitee_nickname} to #{channel_name} ({delivery})");
            }
            Err(e) => self.status_message = format!("Invite failed: {e}"),
        }
        self.close_modal(cx);
    }

    pub fn submit_change_display_name_modal(&mut self, cx: &mut Context<Self>) {
        let name = match &self.modal {
            Some(ActiveModal::ChangeDisplayName { input }) => {
                input.read(cx).text().trim().to_string()
            }
            _ => return,
        };
        if name.is_empty() {
            return;
        }
        self.close_modal(cx);
        match self.chat_app.set_display_name(name.clone()) {
            Ok(_) => {
                self.refresh_snapshot(&[]);
                self.status_message = format!("Display name updated to \"{name}\"");
            }
            Err(e) => self.status_message = format!("Name update failed: {e}"),
        }
        cx.notify();
    }

    pub fn send_dm_composer(&mut self, cx: &mut Context<Self>) {
        let text = self.dm_composer.update(cx, |inp, cx| inp.take_trimmed(cx));
        if text.is_empty() {
            return;
        }
        if let Some(contact_uid) = self.selected_dm_user.clone() {
            let dm_id = ConversationId::direct(&self.local_user_id, &contact_uid);
            match self
                .chat_app
                .send_text_message(dm_id, text, Some(contact_uid))
            {
                Ok(_) => {
                    self.refresh_snapshot(&[]);
                }
                Err(e) => self.status_message = format!("Send failed: {e}"),
            }
        }
        cx.notify();
    }

    pub fn send_channel_composer(&mut self, cx: &mut Context<Self>) {
        let text = self
            .channel_composer
            .update(cx, |inp, cx| inp.take_trimmed(cx));
        if text.is_empty() {
            return;
        }
        if let Some(cid) = self.selected_channel_id.clone() {
            match self.chat_app.send_text_message(cid, text, None) {
                Ok(_) => {
                    self.refresh_snapshot(&[]);
                }
                Err(e) => self.status_message = format!("Send failed: {e}"),
            }
        }
        cx.notify();
    }

    // -----------------------------------------------------------------------
    // Voice / Video Call & Media Device Actions
    // -----------------------------------------------------------------------

    pub fn join_call(&mut self, conv_id: ConversationId, cx: &mut Context<Self>) {
        match self.chat_app.join_call(conv_id) {
            Ok(snap) => {
                self.refresh_snapshot(&[]);
                self.status_message = format!(
                    "Joined {} call: {} ({})",
                    snap.channel_kind.label().to_lowercase(),
                    snap.channel_name,
                    snap.audio_engine_status
                );
            }
            Err(e) => self.status_message = format!("Join call failed: {e}"),
        }
        cx.notify();
    }

    pub fn drop_call(&mut self, cx: &mut Context<Self>) {
        match self.chat_app.drop_call() {
            Ok(_) => {
                self.call_window.dock();
                self.refresh_snapshot(&[]);
                self.status_message = "Dropped from call".to_string();
            }
            Err(e) => self.status_message = format!("Drop call failed: {e}"),
        }
        cx.notify();
    }

    pub fn is_call_popped_out(&self) -> bool {
        self.call_window.is_open()
    }

    pub fn pop_out_call(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(not(target_arch = "wasm32"))]
        let _ = window;

        let Some((snap, _, _)) = self.chat_app.active_call_light() else {
            self.status_message = "Join a voice or video call first to pop it out".to_string();
            cx.notify();
            return;
        };

        let theme = CallWindowTheme::from(self.palette(cx));
        let config = CallWindowConfig::for_call(&snap, theme, "Dock to App");
        let data_source: Arc<dyn CallDataSource> = Arc::new(self.chat_app.call_read_handle());
        let cmd_tx = self.call_window_cmd_tx.clone();
        let commands: Arc<dyn CallCommandSink> = Arc::new(FnCommandSink::new(move |cmd| {
            let _ = cmd_tx.send(cmd);
        }));

        #[cfg(not(target_arch = "wasm32"))]
        let pop_result = self.call_window.pop_out(cx, config, data_source, commands);
        #[cfg(target_arch = "wasm32")]
        let pop_result = self
            .call_window
            .pop_out((window, cx), config, data_source, commands);

        match pop_result {
            Ok(PopOutOutcome::Opened) => {
                self.clear_call_video_textures();
                self.status_message = "Popped out call into separate window".to_string();
            }
            Ok(PopOutOutcome::FocusedExisting) => {
                self.status_message = "Focused popped-out call window".to_string();
            }
            Err(e) => {
                self.status_message = format!("Failed to pop out call: {e}");
            }
        }
        cx.notify();
    }

    pub fn dock_call_window(&mut self, cx: &mut Context<Self>) {
        if self.call_window.dock() {
            self.status_message = "Docked call back into main window".to_string();
            let _ = self.refresh_live_media_only();
            cx.notify();
        }
    }

    pub fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        match self.chat_app.toggle_mute() {
            Ok(muted) => {
                self.refresh_snapshot(&[]);
                self.status_message = if muted {
                    "Microphone muted".to_string()
                } else {
                    "Microphone unmuted".to_string()
                };
            }
            Err(e) => self.status_message = format!("Mute toggle failed: {e}"),
        }
        cx.notify();
    }

    pub fn toggle_deafen(&mut self, cx: &mut Context<Self>) {
        match self.chat_app.toggle_deafen() {
            Ok(deafened) => {
                self.refresh_snapshot(&[]);
                self.status_message = if deafened {
                    "Audio output deafened".to_string()
                } else {
                    "Audio output enabled".to_string()
                };
            }
            Err(e) => self.status_message = format!("Deafen toggle failed: {e}"),
        }
        cx.notify();
    }

    pub fn toggle_video(&mut self, cx: &mut Context<Self>) {
        match self.chat_app.toggle_video() {
            Ok(enabled) => {
                self.refresh_snapshot(&[]);
                self.status_message = if enabled {
                    "Camera enabled".to_string()
                } else {
                    "Camera disabled".to_string()
                };
            }
            Err(e) => self.status_message = format!("Video toggle failed: {e}"),
        }
        cx.notify();
    }

    pub fn update_media_settings(&mut self, mut settings: MediaSettings, cx: &mut Context<Self>) {
        settings.sanitize();
        match self.chat_app.update_media_settings(settings) {
            Ok(_) => {
                self.refresh_snapshot(&[]);
                self.status_message = "Updated audio/video device settings".to_string();
            }
            Err(e) => self.status_message = format!("Media settings error: {e}"),
        }
        cx.notify();
    }

    pub fn refresh_media_devices(&mut self, cx: &mut Context<Self>) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let inventory = self.chat_app.enumerate_media_devices();
            self.status_message = format!(
                "Found {} mic(s), {} speaker(s), {} camera(s)",
                inventory.audio_inputs.len(),
                inventory.audio_outputs.len(),
                inventory.video_inputs.len()
            );
            self.device_inventory = inventory;
            cx.notify();
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.status_message = "Enumerating browser media devices...".to_string();
            cx.notify();
            cx.spawn(async move |this, cx| {
                let inventory = crate::web::enumerate_browser_devices().await;
                let _ = this.update(cx, |app, cx| {
                    app.status_message = format!(
                        "Found {} mic(s), {} speaker(s), {} camera(s)",
                        inventory.audio_inputs.len(),
                        inventory.audio_outputs.len(),
                        inventory.video_inputs.len()
                    );
                    app.device_inventory = inventory;
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub fn toggle_mic_test(&mut self, cx: &mut Context<Self>) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.chat_app.mic_test_status().0 {
                self.chat_app.stop_mic_test();
                self.refresh_snapshot(&[]);
                self.status_message = "Stopped microphone test".to_string();
            } else {
                self.chat_app.start_mic_test();
                self.refresh_snapshot(&[]);
                self.status_message = self.mic_test_status.clone();
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.status_message = "Local microphone loopback test is native desktop only".to_string();
        }
        cx.notify();
    }

    pub fn test_speaker(&mut self, cx: &mut Context<Self>) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            match self.chat_app.test_speaker() {
                Ok(msg) => self.status_message = msg,
                Err(e) => self.status_message = format!("Speaker test failed: {e}"),
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.status_message = "Speaker test chime is native desktop only".to_string();
        }
        cx.notify();
    }

    pub fn toggle_camera_test(&mut self, cx: &mut Context<Self>) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.chat_app.camera_test_status().0 {
                self.chat_app.stop_camera_test();
                self.refresh_snapshot(&[]);
                self.status_message = "Stopped camera preview".to_string();
            } else {
                self.chat_app.start_camera_test();
                self.refresh_snapshot(&[]);
                self.status_message = self.camera_test_status.clone();
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.status_message = "Standalone camera test preview is native desktop only".to_string();
        }
        cx.notify();
    }

    // -----------------------------------------------------------------------
    // Helpers
    // -----------------------------------------------------------------------

    pub fn selected_contact(&self) -> Option<&ContactRecord> {
        let uid = self.selected_dm_user.as_ref()?;
        self.contacts.iter().find(|c| &c.user_id == uid)
    }

    pub fn selected_channel(&self) -> Option<&ChannelInfo> {
        let cid = self.selected_channel_id.as_ref()?;
        self.channels.iter().find(|c| &c.conversation_id == cid)
    }

    pub fn resolve_name(&self, user_id: &UserId) -> String {
        if user_id == &self.local_user_id {
            "You".to_string()
        } else if let Some(name) = self.nicknames.get(user_id) {
            name.clone()
        } else {
            user_id.short()
        }
    }

    pub fn is_in_selected_call(&self) -> bool {
        match (&self.active_call, &self.selected_channel_id) {
            (Some(call), Some(cid)) => &call.conversation_id == cid,
            _ => false,
        }
    }
}

trait BTreeDrainCompat<K, V> {
    fn drain_filter_compat(&mut self) -> Vec<(K, V)>;
}

impl<K: Ord, V> BTreeDrainCompat<K, V> for BTreeMap<K, V> {
    fn drain_filter_compat(&mut self) -> Vec<(K, V)> {
        std::mem::take(self).into_iter().collect()
    }
}

impl Drop for StreuenApp {
    fn drop(&mut self) {
        self.call_window.dock();
    }
}

impl Focusable for StreuenApp {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}
