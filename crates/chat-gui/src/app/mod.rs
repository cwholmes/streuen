mod actions;
mod calls;
mod modals;
mod sync;

use std::collections::{HashMap, HashSet};
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;
use std::sync::mpsc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, Context, Entity, FocusHandle, Focusable, KeyBinding, RenderImage, ScrollHandle,
    Subscription, actions, prelude::*,
};
#[cfg(not(target_arch = "wasm32"))]
use streuen_call_ui::gpui::{GpuiEmbeddedBackend, GpuiScreenShareEmbeddedBackend};
#[cfg(target_arch = "wasm32")]
use streuen_call_ui::gpui::GpuiOverlayBackend;
#[cfg(not(target_arch = "wasm32"))]
use streuen_call_ui::ScreenShareWindowController;
use streuen_call_ui::{
    CallCommand, CallWindowController, gpui::GpuiVideoTextureCache,
};
use streuen_chat::{
    ActiveCallSnapshot, AppAudioSource, CallParticipant, ChatApp, DeviceInventory, NetworkAddr,
    ScreenShareSource,
};
#[cfg(not(target_arch = "wasm32"))]
use streuen_storage::FileStorage;
use streuen_storage::{
    ChannelInfo, ChannelKind, ContactRecord, ConversationId, MediaSettings, MessageBlock, PeerId,
    UserId,
};

#[cfg(not(target_arch = "wasm32"))]
use crate::config::{ProjectConfig, theme_config_path};
use crate::text_input::{TextInput, TextInputEvent};
use crate::theme::{ThemeConfig, ThemePalette};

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
        ToggleScreenShare,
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
        KeyBinding::new("ctrl-shift-s", ToggleScreenShare, Some(APP_KEY_CONTEXT)),
        KeyBinding::new("cmd-shift-s", ToggleScreenShare, Some(APP_KEY_CONTEXT)),
        KeyBinding::new("ctrl-o", PopOutActiveCall, Some(APP_KEY_CONTEXT)),
        KeyBinding::new("cmd-shift-o", PopOutActiveCall, Some(APP_KEY_CONTEXT)),
        KeyBinding::new("ctrl-shift-o", DockActiveCallWindow, Some(APP_KEY_CONTEXT)),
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
    StartScreenShare {
        /// 0 = Applications, 1 = Monitors
        active_tab: usize,
        sources: Vec<ScreenShareSource>,
        app_audio_sources: Vec<AppAudioSource>,
        selected_source_id: Option<String>,
        share_audio: bool,
        selected_audio_app_pid: Option<u32>,
        permission_denied: bool,
        error: Option<String>,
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
    pub(crate) storage_status: &'static str,

    // Navigation & UI toggles
    pub(crate) active_tab: ActiveTab,
    pub(crate) settings_section: SettingsSection,
    pub(crate) show_channel_members: bool,
    pub(crate) show_channel_menu: bool,
    pub(crate) modal: Option<ActiveModal>,
    pub(crate) status_message: String,

    // Cached snapshot synced from ChatApp
    pub(crate) local_user_id: UserId,
    pub(crate) display_name: String,
    pub(crate) device_peer_id: PeerId,
    pub(crate) linked_devices: usize,
    pub(crate) connected_peers: usize,
    pub(crate) listen_addrs: Vec<NetworkAddr>,

    pub(crate) contacts: Vec<ContactRecord>,
    pub(crate) channels: Vec<ChannelInfo>,
    pub(crate) online_users: HashSet<UserId>,
    pub(crate) nicknames: HashMap<UserId, String>,
    pub(crate) dm_messages: HashMap<ConversationId, Vec<MessageBlock>>,
    pub(crate) channel_messages: HashMap<ConversationId, Vec<MessageBlock>>,
    pub(crate) channel_members: HashMap<ConversationId, Vec<UserId>>,
    pub(crate) call_participants: HashMap<ConversationId, Vec<CallParticipant>>,
    pub(crate) active_call: Option<ActiveCallSnapshot>,

    // Popped-out call window controller & dedicated per-sharer screen-share window controller
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) call_window: CallWindowController<GpuiEmbeddedBackend>,
    #[cfg(target_arch = "wasm32")]
    pub(crate) call_window: CallWindowController<GpuiOverlayBackend>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) screen_share_windows: ScreenShareWindowController<GpuiScreenShareEmbeddedBackend>,
    pub(crate) call_window_cmd_tx: mpsc::Sender<CallCommand>,
    pub(crate) call_window_cmd_rx: mpsc::Receiver<CallCommand>,
    /// When set, renders this user's screen share in full-viewport theater + OS fullscreen mode.
    pub(crate) fullscreen_screen_share: Option<UserId>,
    /// Tracks whether we toggled OS fullscreen on entering inline fullscreen so Exit restores it.
    pub(crate) fullscreen_entered_os: bool,
    /// Whether to show our own local screen-share preview tile inline while sharing.
    pub(crate) show_local_screen_preview: bool,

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

    // Cached GPU textures for live video frames (tracked via cheap generation counters)
    pub(crate) camera_preview_image: Option<std::sync::Arc<RenderImage>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) last_camera_gen: u64,
    pub(crate) last_camera_dims: Option<(u16, u16)>,
    pub(crate) call_video_cache: GpuiVideoTextureCache,
    pub(crate) pending_drop_images: Vec<std::sync::Arc<RenderImage>>,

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

        // Dispatch default bootstrap peers & listeners for the configured network backend.
        chat_app.start_default_networking();

        let theme_path = theme_config_path(project_config);
        let theme_config = ThemeConfig::load_or_default(&theme_path);
        let storage_status = if std::env::var("STREUEN_PASSPHRASE")
            .ok()
            .filter(|p| !p.is_empty())
            .is_some()
        {
            "Encrypted (Argon2id + AES-256-GCM)"
        } else {
            "Local 0600 file (set STREUEN_PASSPHRASE to encrypt)"
        };

        let app = Self::from_chat_app(
            chat_app,
            theme_config,
            storage_status,
            "Ready — decentralized P2P node listening",
            "Stopped",
            cx,
            tokio_rt,
            theme_path,
        );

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
        let chat_app = ChatApp::new("Me".to_string())
            .expect("Failed to initialize Streuen P2P chat app in WebAssembly");
        let theme_config = ThemeConfig::load_or_default_web();

        let app = Self::from_chat_app(
            chat_app,
            theme_config,
            "In-memory browser session (ephemeral)",
            "Ready — GPUI WebAssembly P2P node active",
            "Available on native desktop",
            cx,
        );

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

    #[allow(clippy::too_many_arguments)]
    fn from_chat_app(
        mut chat_app: ChatApp,
        theme_config: ThemeConfig,
        storage_status: &'static str,
        initial_status: &str,
        initial_test_status: &str,
        cx: &mut Context<Self>,
        #[cfg(not(target_arch = "wasm32"))] tokio_rt: Arc<tokio::runtime::Runtime>,
        #[cfg(not(target_arch = "wasm32"))] theme_path: PathBuf,
    ) -> Self {
        // Seed #general on a fresh account so Channels is immediately usable (matches chat-cli).
        if chat_app.channels().is_empty() && chat_app.contacts().is_empty() {
            let _ = chat_app.create_channel("general".to_string());
        }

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
            #[cfg(not(target_arch = "wasm32"))]
            _tokio_rt: tokio_rt,
            chat_app,
            focus_handle: cx.focus_handle(),
            theme_config,
            #[cfg(not(target_arch = "wasm32"))]
            theme_path,
            storage_status,
            active_tab: ActiveTab::Home,
            settings_section: SettingsSection::Appearance,
            show_channel_members: true,
            show_channel_menu: false,
            modal: None,
            status_message: initial_status.to_string(),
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
            #[cfg(not(target_arch = "wasm32"))]
            call_window: CallWindowController::new(GpuiEmbeddedBackend::new()),
            #[cfg(target_arch = "wasm32")]
            call_window: CallWindowController::new(GpuiOverlayBackend::new()),
            #[cfg(not(target_arch = "wasm32"))]
            screen_share_windows: ScreenShareWindowController::new(
                GpuiScreenShareEmbeddedBackend::new(),
            ),
            call_window_cmd_tx,
            call_window_cmd_rx,
            fullscreen_screen_share: None,
            fullscreen_entered_os: false,
            show_local_screen_preview: true,
            #[cfg(target_arch = "wasm32")]
            web_audio_ctx: None,
            #[cfg(target_arch = "wasm32")]
            web_video_tick: 0,
            selected_dm_user: None,
            selected_channel_id: None,
            media_settings,
            device_inventory,
            mic_test_active: false,
            mic_test_level: 0,
            mic_test_speaking: false,
            mic_test_status: initial_test_status.to_string(),
            camera_test_active: false,
            camera_test_status: initial_test_status.to_string(),
            camera_preview_image: None,
            #[cfg(not(target_arch = "wasm32"))]
            last_camera_gen: 0,
            last_camera_dims: None,
            call_video_cache: GpuiVideoTextureCache::new(),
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
        app
    }

    pub fn palette(&self, cx: &App) -> ThemePalette {
        *cx.global::<ThemePalette>()
    }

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

impl Drop for StreuenApp {
    fn drop(&mut self) {
        self.call_window.dock();
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.screen_share_windows.dock_all();
        }
    }
}

impl Focusable for StreuenApp {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}
