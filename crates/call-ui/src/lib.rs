//! Framework-agnostic abstraction for voice/video call windows, paired with optional
//! GPU-accelerated GPUI (`gpui` feature) and browser Yew (`yew` feature on `wasm32`) backends.
//!
//! Frontends across every platform share [`CallWindowBackend`], [`CallWindowController`],
//! [`CallDataSource`], and [`CallCommandSink`]:
//! - `streuen-chat-gui` (native desktop) uses `gpui::GpuiEmbeddedBackend` for a secondary OS window.
//! - `streuen-chat-gui` (`wasm32`) / `streuen-chat-web` (`gpui-ui`) uses `gpui::GpuiOverlayBackend`
//!   for an in-window floating call overlay.
//! - `streuen-chat-cli` (Ratatui TUI) uses `gpui::GpuiStandaloneHost` + `GpuiStandaloneBackend`
//!   to lazily open a native GPUI call window on demand.
//! - `streuen-chat-web` (`yew-ui`) uses `yew::YewCallWindowBackend` + `<YewCallWindow />`.

#[cfg(feature = "gpui")]
pub mod gpui;
#[cfg(all(feature = "yew", target_arch = "wasm32"))]
pub mod yew;

use std::collections::{BTreeMap, HashMap};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use streuen_chat::{ActiveCallSnapshot, CallParticipant, CallReadHandle, VideoFrame};
use streuen_storage::UserId;
use thiserror::Error;

/// Format a concise live telemetry line for an active call (audio engine, TX/RX counters, screen share, relay stats).
pub fn format_call_telemetry(call: &ActiveCallSnapshot) -> String {
    let screen_suffix = if call.tx_screen_frames > 0 || call.rx_screen_frames > 0 {
        format!(
            " · Screen {}/{}",
            call.tx_screen_frames, call.rx_screen_frames
        )
    } else {
        String::new()
    };
    if call.relayed_tx_packets > 0 || call.relayed_rx_packets > 0 {
        format!(
            "Audio: {} · TX/RX Audio {}/{} · Video {}/{}{screen_suffix} · Relay TX/RX {}/{}",
            call.audio_engine_status,
            call.tx_audio_packets,
            call.rx_audio_packets,
            call.tx_video_frames,
            call.rx_video_frames,
            call.relayed_tx_packets,
            call.relayed_rx_packets
        )
    } else {
        format!(
            "Audio: {} · TX/RX Audio {}/{} · Video {}/{}{screen_suffix}",
            call.audio_engine_status,
            call.tx_audio_packets,
            call.rx_audio_packets,
            call.tx_video_frames,
            call.rx_video_frames
        )
    }
}

/// Format compact mute / deafen / video / screen-share status badges for a call participant.
pub fn format_participant_badges(participant: &CallParticipant) -> String {
    let mut badges = String::new();
    if participant.muted {
        badges.push_str("🔇 ");
    }
    if participant.deafened {
        badges.push_str("🔕 ");
    }
    if participant.video_enabled {
        badges.push_str("📹 ");
    }
    if participant.screen_sharing {
        if participant.screen_share_audio {
            badges.push_str("🖥🔊");
        } else {
            badges.push('🖥');
        }
    }
    badges.trim_end().to_string()
}

/// Active call metadata paired with monotonic camera & screen-share frame generation counters.
///
/// UI backends compare generation numbers before calling [`CallDataSource::local_video_frame`],
/// [`CallDataSource::remote_video_frame`], [`CallDataSource::local_screen_frame`], or
/// [`CallDataSource::remote_screen_frame`], avoiding unnecessary RGB buffer clones or
/// GPU texture uploads when frames have not changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallSnapshotWithGenerations {
    pub snapshot: ActiveCallSnapshot,
    pub local_video_gen: u64,
    pub remote_video_gens: BTreeMap<UserId, u64>,
    pub local_screen_gen: u64,
    pub remote_screen_gens: BTreeMap<UserId, u64>,
}

/// Read-only data provider supplying live call state, video/screen frames, and participant names
/// to a popped-out call window or dedicated screen-share window UI.
pub trait CallDataSource: Send + Sync + 'static {
    /// Local user's root `UserId`.
    fn local_user_id(&self) -> UserId;

    /// Lightweight snapshot of the currently active call plus video & screen generation counters.
    /// Returns `None` once the call has ended.
    fn active_call_light(&self) -> Option<CallSnapshotWithGenerations>;

    /// Latest local camera preview frame (call only when `local_video_gen` changes).
    fn local_video_frame(&self) -> Option<VideoFrame>;

    /// Latest remote camera video frame for `user_id` (call only when `remote_video_gens[user_id]` changes).
    fn remote_video_frame(&self, user_id: &UserId) -> Option<VideoFrame>;

    /// Latest local screen-share preview frame (call only when `local_screen_gen` changes).
    fn local_screen_frame(&self) -> Option<VideoFrame>;

    /// Latest remote screen-share frame for `user_id` (call only when `remote_screen_gens[user_id]` changes).
    fn remote_screen_frame(&self, user_id: &UserId) -> Option<VideoFrame>;

    /// Resolve a human-readable display name for `user_id` (e.g., `"You"`, contact nickname, or short ID).
    fn resolve_display_name(&self, user_id: &UserId) -> String;
}

impl CallDataSource for CallReadHandle {
    fn local_user_id(&self) -> UserId {
        CallReadHandle::local_user_id(self)
    }

    fn active_call_light(&self) -> Option<CallSnapshotWithGenerations> {
        let light = CallReadHandle::active_call_light(self)?;
        Some(CallSnapshotWithGenerations {
            snapshot: light.snapshot,
            local_video_gen: light.local_video_gen,
            remote_video_gens: light.remote_video_gens,
            local_screen_gen: light.local_screen_gen,
            remote_screen_gens: light.remote_screen_gens,
        })
    }

    fn local_video_frame(&self) -> Option<VideoFrame> {
        CallReadHandle::local_video_frame(self)
    }

    fn remote_video_frame(&self, user_id: &UserId) -> Option<VideoFrame> {
        CallReadHandle::remote_video_frame(self, user_id)
    }

    fn local_screen_frame(&self) -> Option<VideoFrame> {
        CallReadHandle::local_screen_frame(self)
    }

    fn remote_screen_frame(&self, user_id: &UserId) -> Option<VideoFrame> {
        CallReadHandle::remote_screen_frame(self, user_id)
    }

    fn resolve_display_name(&self, user_id: &UserId) -> String {
        CallReadHandle::resolve_display_name(self, user_id)
    }
}

/// Interactive commands triggered from a call window or screen-share window UI back to the host app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallCommand {
    /// Toggle local microphone mute.
    ToggleMute,
    /// Toggle local speaker deafen.
    ToggleDeafen,
    /// Toggle local camera on/off (in video calls).
    ToggleVideo,
    /// Ask the host application to open its Screen Share source picker.
    OpenScreenSharePicker,
    /// Stop the local user's active screen share.
    StopScreenShare,
    /// Start watching a remote participant's screen share.
    WatchScreenShare(UserId),
    /// Stop watching a remote participant's screen share.
    StopWatchingScreenShare(UserId),
    /// Mute or unmute a watched screen share's application audio.
    ToggleScreenAudioMute(UserId),
    /// Pop out a watched screen share into its own dedicated OS window (native GUI).
    PopOutScreenShare(UserId),
    /// A dedicated screen-share pop-out window was closed/docked back into the app.
    ScreenShareWindowClosed(UserId),
    /// Leave/drop the active call completely.
    DropCall,
    /// The popped-out call window was closed/docked by the user (call remains active).
    WindowClosed,
}

/// Sink receiving interactive [`CallCommand`]s emitted by a call window UI.
pub trait CallCommandSink: Send + Sync + 'static {
    fn send(&self, command: CallCommand);
}

/// Convenience [`CallCommandSink`] wrapper around any thread-safe closure.
pub struct FnCommandSink<F>(F);

impl<F> FnCommandSink<F>
where
    F: Fn(CallCommand) + Send + Sync + 'static,
{
    pub fn new(f: F) -> Self {
        Self(f)
    }
}

impl<F> CallCommandSink for FnCommandSink<F>
where
    F: Fn(CallCommand) + Send + Sync + 'static,
{
    fn send(&self, command: CallCommand) {
        (self.0)(command);
    }
}

/// Framework-agnostic 8-bit sRGBA color token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RgbaColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl RgbaColor {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn from_hex(hex: u32) -> Self {
        Self {
            r: ((hex >> 16) & 0xFF) as u8,
            g: ((hex >> 8) & 0xFF) as u8,
            b: (hex & 0xFF) as u8,
            a: 255,
        }
    }

    pub const fn from_hex_alpha(hex: u32, a: u8) -> Self {
        Self {
            r: ((hex >> 16) & 0xFF) as u8,
            g: ((hex >> 8) & 0xFF) as u8,
            b: (hex & 0xFF) as u8,
            a,
        }
    }
}

/// Framework-agnostic semantic color theme for rendering a call window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CallWindowTheme {
    pub window_bg: RgbaColor,
    pub stage_bg: RgbaColor,
    pub surface_bg: RgbaColor,
    pub surface_elevated: RgbaColor,
    pub surface_hover: RgbaColor,
    pub input_bg: RgbaColor,
    pub border: RgbaColor,
    pub text_primary: RgbaColor,
    pub text_secondary: RgbaColor,
    pub text_muted: RgbaColor,
    pub accent: RgbaColor,
    pub accent_fg: RgbaColor,
    pub success: RgbaColor,
    pub success_fg: RgbaColor,
    pub warning: RgbaColor,
    pub warning_fg: RgbaColor,
    pub danger: RgbaColor,
    pub danger_fg: RgbaColor,
}

impl Default for CallWindowTheme {
    fn default() -> Self {
        Self::dark_default()
    }
}

impl CallWindowTheme {
    /// Default dark theme matching Streuen's Dark / Ocean / Neutral palette.
    pub const fn dark_default() -> Self {
        Self {
            window_bg: RgbaColor::from_hex(0x111317),
            stage_bg: RgbaColor::from_hex(0x0B0D10),
            surface_bg: RgbaColor::from_hex(0x1B1F27),
            surface_elevated: RgbaColor::from_hex(0x232833),
            surface_hover: RgbaColor::from_hex(0x282E3B),
            input_bg: RgbaColor::from_hex(0x12151B),
            border: RgbaColor::from_hex(0x2A303D),
            text_primary: RgbaColor::from_hex(0xF3F5F8),
            text_secondary: RgbaColor::from_hex(0xB8C0CE),
            text_muted: RgbaColor::from_hex(0x7C8598),
            accent: RgbaColor::from_hex(0x38BDF8),
            accent_fg: RgbaColor::from_hex(0x082F49),
            success: RgbaColor::from_hex(0x22C55E),
            success_fg: RgbaColor::from_hex(0x052E16),
            warning: RgbaColor::from_hex(0xF59E0B),
            warning_fg: RgbaColor::from_hex(0x451A03),
            danger: RgbaColor::from_hex(0xEF4444),
            danger_fg: RgbaColor::from_hex(0xFFFFFF),
        }
    }

    /// Light theme preset matching Streuen's Light / Ocean / Neutral palette.
    pub const fn light_default() -> Self {
        Self {
            window_bg: RgbaColor::from_hex(0xF7F8FA),
            stage_bg: RgbaColor::from_hex(0xECEFF4),
            surface_bg: RgbaColor::from_hex(0xFFFFFF),
            surface_elevated: RgbaColor::from_hex(0xF1F3F7),
            surface_hover: RgbaColor::from_hex(0xE6EAF1),
            input_bg: RgbaColor::from_hex(0xFFFFFF),
            border: RgbaColor::from_hex(0xDCE1EB),
            text_primary: RgbaColor::from_hex(0x111827),
            text_secondary: RgbaColor::from_hex(0x4B5563),
            text_muted: RgbaColor::from_hex(0x6B7280),
            accent: RgbaColor::from_hex(0x0284C7),
            accent_fg: RgbaColor::from_hex(0xFFFFFF),
            success: RgbaColor::from_hex(0x16A34A),
            success_fg: RgbaColor::from_hex(0xFFFFFF),
            warning: RgbaColor::from_hex(0xD97706),
            warning_fg: RgbaColor::from_hex(0xFFFFFF),
            danger: RgbaColor::from_hex(0xDC2626),
            danger_fg: RgbaColor::from_hex(0xFFFFFF),
        }
    }
}

/// Configuration describing how a popped-out call window should be set up.
#[derive(Clone, Debug)]
pub struct CallWindowConfig {
    pub title: String,
    pub initial_width: f32,
    pub initial_height: f32,
    pub min_width: f32,
    pub min_height: f32,
    pub theme: CallWindowTheme,
    /// Label displayed on the dock/return button (e.g., `"Return to Terminal"` or `"Dock to App"`).
    pub dock_button_label: String,
}

impl CallWindowConfig {
    /// Build a sensible default window configuration for an active call.
    pub fn for_call(
        call: &ActiveCallSnapshot,
        theme: CallWindowTheme,
        dock_button_label: impl Into<String>,
    ) -> Self {
        let has_media = call.channel_kind.supports_video()
            || call.local_screen_sharing
            || !call.watched_screen_shares.is_empty()
            || call.participants.iter().any(|p| p.screen_sharing);
        Self {
            title: format!("Streuen Call — {}{}", call.channel_kind.icon(), call.channel_name),
            initial_width: if has_media { 1080.0 } else { 680.0 },
            initial_height: if has_media { 700.0 } else { 460.0 },
            min_width: if has_media { 640.0 } else { 460.0 },
            min_height: if has_media { 460.0 } else { 340.0 },
            theme,
            dock_button_label: dock_button_label.into(),
        }
    }
}

/// Configuration for a dedicated popped-out screen-share OS window targeting one participant.
#[derive(Clone, Debug)]
pub struct ScreenShareWindowConfig {
    pub target_user_id: UserId,
    pub title: String,
    pub initial_width: f32,
    pub initial_height: f32,
    pub min_width: f32,
    pub min_height: f32,
    pub theme: CallWindowTheme,
    pub start_fullscreen: bool,
}

impl ScreenShareWindowConfig {
    pub fn for_sharer(
        target_user_id: UserId,
        sharer_name: &str,
        share_label: Option<&str>,
        theme: CallWindowTheme,
    ) -> Self {
        let suffix = share_label
            .filter(|s| !s.trim().is_empty())
            .map(|s| format!(" — {s}"))
            .unwrap_or_default();
        Self {
            target_user_id,
            title: format!("Streuen Screen Share — {sharer_name}{suffix}"),
            initial_width: 1200.0,
            initial_height: 740.0,
            min_width: 640.0,
            min_height: 400.0,
            theme,
            start_fullscreen: false,
        }
    }
}

/// Backend trait for opening dedicated standalone OS windows for individual screen shares.
pub trait ScreenShareWindowBackend {
    type Context<'a>;

    fn open_screen_share_window(
        &mut self,
        cx: Self::Context<'_>,
        config: ScreenShareWindowConfig,
        data_source: Arc<dyn CallDataSource>,
        commands: Arc<dyn CallCommandSink>,
    ) -> Result<Box<dyn CallWindowHandle>, CallWindowError>;
}

/// Lifecycle coordinator managing 0..N dedicated popped-out screen-share windows keyed by `UserId`.
pub struct ScreenShareWindowController<B: ScreenShareWindowBackend> {
    backend: B,
    windows: HashMap<UserId, Box<dyn CallWindowHandle>>,
}

impl<B: ScreenShareWindowBackend> ScreenShareWindowController<B> {
    pub fn new(backend: B) -> Self {
        Self {
            backend,
            windows: HashMap::new(),
        }
    }

    pub fn is_open(&self, user_id: &UserId) -> bool {
        self.windows.get(user_id).is_some_and(|h| h.is_open())
    }

    pub fn any_open(&self) -> bool {
        self.windows.values().any(|h| h.is_open())
    }

    pub fn pop_out(
        &mut self,
        cx: B::Context<'_>,
        config: ScreenShareWindowConfig,
        data_source: Arc<dyn CallDataSource>,
        commands: Arc<dyn CallCommandSink>,
    ) -> Result<PopOutOutcome, CallWindowError> {
        let target = config.target_user_id.clone();
        if let Some(handle) = self.windows.get(&target) {
            if handle.is_open() {
                handle.set_theme(config.theme);
                handle.focus();
                return Ok(PopOutOutcome::FocusedExisting);
            }
            self.windows.remove(&target);
        }

        if data_source.active_call_light().is_none() {
            return Err(CallWindowError::NoActiveCall);
        }

        let handle = self
            .backend
            .open_screen_share_window(cx, config, data_source, commands)?;
        self.windows.insert(target, handle);
        Ok(PopOutOutcome::Opened)
    }

    pub fn set_theme(&self, theme: CallWindowTheme) {
        for h in self.windows.values() {
            if h.is_open() {
                h.set_theme(theme);
            }
        }
    }

    pub fn dock(&mut self, user_id: &UserId) -> bool {
        if let Some(handle) = self.windows.remove(user_id) {
            let was_open = handle.is_open();
            handle.close();
            was_open
        } else {
            false
        }
    }

    pub fn dock_all(&mut self) -> bool {
        let mut closed_any = false;
        for (_, handle) in self.windows.drain() {
            if handle.is_open() {
                closed_any = true;
            }
            handle.close();
        }
        closed_any
    }

    /// Reconcile open screen-share windows against the active call snapshot, closing windows
    /// whose target stopped sharing or is no longer watched.
    pub fn sync_active_call(&mut self, call: Option<&ActiveCallSnapshot>, local_uid: &UserId) -> bool {
        let Some(call) = call else {
            return self.dock_all();
        };
        let mut changed = false;
        let to_remove: Vec<UserId> = self
            .windows
            .iter()
            .filter_map(|(uid, handle)| {
                if !handle.is_open() {
                    return Some(uid.clone());
                }
                let still_valid = if uid == local_uid {
                    call.local_screen_sharing
                } else {
                    call.watched_screen_shares.contains(uid)
                        && call
                            .participants
                            .iter()
                            .any(|p| &p.user_id == uid && p.screen_sharing)
                };
                (!still_valid).then(|| uid.clone())
            })
            .collect();

        for uid in to_remove {
            if let Some(handle) = self.windows.remove(&uid) {
                handle.close();
                changed = true;
            }
        }
        changed
    }
}

impl<B: ScreenShareWindowBackend> Drop for ScreenShareWindowController<B> {
    fn drop(&mut self) {
        let _ = self.dock_all();
    }
}

/// Errors returned when setting up or opening a popped-out call window.
#[derive(Debug, Error)]
pub enum CallWindowError {
    #[error("no active call to pop out")]
    NoActiveCall,
    #[error("call window backend is unavailable: {0}")]
    BackendUnavailable(String),
    #[error("failed to open call window: {0}")]
    OpenFailed(String),
}

/// Live control handle to an opened call window returned by a [`CallWindowBackend`].
pub trait CallWindowHandle: Send + Sync {
    /// Returns `true` while the popped-out call window is open.
    fn is_open(&self) -> bool;

    /// Brings the popped-out call window to the foreground.
    fn focus(&self);

    /// Dynamically updates the popped-out call window's visual theme.
    fn set_theme(&self, theme: CallWindowTheme);

    /// Programmatically closes the popped-out call window without dropping the call.
    fn close(&self);
}

/// Core UI-toolkit abstraction for setting up and launching a popped-out voice/video call window.
pub trait CallWindowBackend {
    /// Backend-specific UI context required to open a window (e.g., `&'a mut gpui::App` when
    /// embedded in an existing GPUI application, or `()` for a standalone/remote host).
    type Context<'a>;

    /// Open a new call window bound to `data_source` and `commands`.
    fn open_call_window(
        &mut self,
        cx: Self::Context<'_>,
        config: CallWindowConfig,
        data_source: Arc<dyn CallDataSource>,
        commands: Arc<dyn CallCommandSink>,
    ) -> Result<Box<dyn CallWindowHandle>, CallWindowError>;
}

/// Object-safe backend specialization for standalone hosts whose context is `()` (such as `chat-cli`).
pub trait StandaloneCallWindowBackend: Send {
    fn open_standalone_window(
        &mut self,
        config: CallWindowConfig,
        data_source: Arc<dyn CallDataSource>,
        commands: Arc<dyn CallCommandSink>,
    ) -> Result<Box<dyn CallWindowHandle>, CallWindowError>;
}

impl<B> StandaloneCallWindowBackend for B
where
    B: for<'a> CallWindowBackend<Context<'a> = ()> + Send,
{
    fn open_standalone_window(
        &mut self,
        config: CallWindowConfig,
        data_source: Arc<dyn CallDataSource>,
        commands: Arc<dyn CallCommandSink>,
    ) -> Result<Box<dyn CallWindowHandle>, CallWindowError> {
        self.open_call_window((), config, data_source, commands)
    }
}

/// Wrapper allowing any [`StandaloneCallWindowBackend`] trait object to be managed by [`CallWindowController`].
pub struct BoxedStandaloneBackend(Box<dyn StandaloneCallWindowBackend>);

impl BoxedStandaloneBackend {
    pub fn new(backend: impl StandaloneCallWindowBackend + 'static) -> Self {
        Self(Box::new(backend))
    }
}

impl CallWindowBackend for BoxedStandaloneBackend {
    type Context<'a> = ();

    fn open_call_window(
        &mut self,
        _cx: (),
        config: CallWindowConfig,
        data_source: Arc<dyn CallDataSource>,
        commands: Arc<dyn CallCommandSink>,
    ) -> Result<Box<dyn CallWindowHandle>, CallWindowError> {
        self.0.open_standalone_window(config, data_source, commands)
    }
}

/// Outcome of requesting [`CallWindowController::pop_out`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopOutOutcome {
    /// A brand-new call window was opened.
    Opened,
    /// An existing popped-out call window was already open and has been focused.
    FocusedExisting,
}

/// High-level lifecycle coordinator managing at most one popped-out call window for a client.
pub struct CallWindowController<B: CallWindowBackend> {
    backend: B,
    active_window: Option<Box<dyn CallWindowHandle>>,
}

impl<B: CallWindowBackend> CallWindowController<B> {
    pub fn new(backend: B) -> Self {
        Self {
            backend,
            active_window: None,
        }
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }

    pub fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    /// Returns `true` if a popped-out call window is currently open.
    pub fn is_open(&self) -> bool {
        self.active_window.as_ref().is_some_and(|h| h.is_open())
    }

    /// Pop out the active call to a window, or focus the existing window if already popped out.
    pub fn pop_out(
        &mut self,
        cx: B::Context<'_>,
        config: CallWindowConfig,
        data_source: Arc<dyn CallDataSource>,
        commands: Arc<dyn CallCommandSink>,
    ) -> Result<PopOutOutcome, CallWindowError> {
        if let Some(ref handle) = self.active_window {
            if handle.is_open() {
                handle.set_theme(config.theme);
                handle.focus();
                return Ok(PopOutOutcome::FocusedExisting);
            }
            self.active_window = None;
        }

        if data_source.active_call_light().is_none() {
            return Err(CallWindowError::NoActiveCall);
        }

        let handle = self
            .backend
            .open_call_window(cx, config, data_source, commands)?;
        self.active_window = Some(handle);
        Ok(PopOutOutcome::Opened)
    }

    /// Focus the popped-out call window if one is open.
    pub fn focus(&self) -> bool {
        if let Some(ref handle) = self.active_window
            && handle.is_open()
        {
            handle.focus();
            return true;
        }
        false
    }

    /// Update the popped-out call window's theme if one is open.
    pub fn set_theme(&self, theme: CallWindowTheme) {
        if let Some(ref handle) = self.active_window
            && handle.is_open()
        {
            handle.set_theme(theme);
        }
    }

    /// Dock/close the popped-out call window if open (returns `true` if a window was closed).
    pub fn dock(&mut self) -> bool {
        if let Some(handle) = self.active_window.take() {
            let was_open = handle.is_open();
            handle.close();
            was_open
        } else {
            false
        }
    }

    /// Reconcile controller state with whether a call is still active, closing any stale window.
    pub fn sync_has_active_call(&mut self, has_active_call: bool) -> bool {
        if !has_active_call {
            return self.dock();
        }
        if let Some(ref handle) = self.active_window
            && !handle.is_open()
        {
            self.active_window = None;
            return true;
        }
        false
    }
}

impl<B: CallWindowBackend> Drop for CallWindowController<B> {
    fn drop(&mut self) {
        let _ = self.dock();
    }
}

/// Unavailable/no-op backend useful when no GUI backend is configured.
#[derive(Default)]
pub struct UnsupportedCallWindowBackend {
    reason: String,
}

impl UnsupportedCallWindowBackend {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }
}

impl CallWindowBackend for UnsupportedCallWindowBackend {
    type Context<'a> = ();

    fn open_call_window(
        &mut self,
        _cx: (),
        _config: CallWindowConfig,
        _data_source: Arc<dyn CallDataSource>,
        _commands: Arc<dyn CallCommandSink>,
    ) -> Result<Box<dyn CallWindowHandle>, CallWindowError> {
        Err(CallWindowError::BackendUnavailable(self.reason.clone()))
    }
}

/// Shared inspection state for [`MockCallWindowBackend`] in unit tests.
#[derive(Default)]
pub struct MockCallWindowState {
    pub open_count: AtomicUsize,
    pub focus_count: AtomicUsize,
    pub close_count: AtomicUsize,
    pub is_open: AtomicBool,
    pub last_config: Mutex<Option<CallWindowConfig>>,
    pub last_theme: Mutex<Option<CallWindowTheme>>,
    pub last_commands: Mutex<Option<Arc<dyn CallCommandSink>>>,
    pub last_data_source: Mutex<Option<Arc<dyn CallDataSource>>>,
}

impl MockCallWindowState {
    /// Simulate a user clicking a control button inside the mocked call window.
    pub fn emit_command(&self, command: CallCommand) {
        if command == CallCommand::WindowClosed {
            self.is_open.store(false, Ordering::SeqCst);
        }
        if let Some(sink) = self.last_commands.lock().unwrap().clone() {
            sink.send(command);
        }
    }
}

/// In-memory [`CallWindowBackend`] implementation for deterministic unit & integration tests.
#[derive(Clone, Default)]
pub struct MockCallWindowBackend {
    pub state: Arc<MockCallWindowState>,
}

impl MockCallWindowBackend {
    pub fn new() -> (Self, Arc<MockCallWindowState>) {
        let state = Arc::new(MockCallWindowState::default());
        (
            Self {
                state: state.clone(),
            },
            state,
        )
    }
}

struct MockCallWindowHandle {
    state: Arc<MockCallWindowState>,
}

impl CallWindowHandle for MockCallWindowHandle {
    fn is_open(&self) -> bool {
        self.state.is_open.load(Ordering::SeqCst)
    }

    fn focus(&self) {
        self.state.focus_count.fetch_add(1, Ordering::SeqCst);
    }

    fn set_theme(&self, theme: CallWindowTheme) {
        *self.state.last_theme.lock().unwrap() = Some(theme);
    }

    fn close(&self) {
        if self.state.is_open.swap(false, Ordering::SeqCst) {
            self.state.close_count.fetch_add(1, Ordering::SeqCst);
        }
    }
}

impl CallWindowBackend for MockCallWindowBackend {
    type Context<'a> = ();

    fn open_call_window(
        &mut self,
        _cx: (),
        config: CallWindowConfig,
        data_source: Arc<dyn CallDataSource>,
        commands: Arc<dyn CallCommandSink>,
    ) -> Result<Box<dyn CallWindowHandle>, CallWindowError> {
        self.state.open_count.fetch_add(1, Ordering::SeqCst);
        self.state.is_open.store(true, Ordering::SeqCst);
        *self.state.last_theme.lock().unwrap() = Some(config.theme);
        *self.state.last_config.lock().unwrap() = Some(config);
        *self.state.last_data_source.lock().unwrap() = Some(data_source);
        *self.state.last_commands.lock().unwrap() = Some(commands);
        Ok(Box::new(MockCallWindowHandle {
            state: self.state.clone(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use streuen_chat::{
        ChatApp, MediaStreamSinks, NetworkBackend, NetworkConfig, NetworkError, NetworkHandle,
        StartedNetwork, TransportCommand,
    };
    use streuen_storage::{ChannelKind, MemoryStorage};

    struct NoopNetworkHandle;
    impl NetworkHandle for NoopNetworkHandle {
        fn send(&self, _command: TransportCommand) {}
    }

    struct NoopNetworkBackend;
    impl NetworkBackend for NoopNetworkBackend {
        fn name(&self) -> &'static str {
            "noop-test"
        }

        fn start(
            self: Box<Self>,
            _config: NetworkConfig,
            _media_sinks: MediaStreamSinks,
        ) -> Result<StartedNetwork, NetworkError> {
            let (_tx, rx) = futures_channel::mpsc::unbounded();
            Ok(StartedNetwork {
                handle: Arc::new(NoopNetworkHandle),
                events: rx,
            })
        }
    }

    #[tokio::test]
    async fn controller_pop_out_focus_theme_commands_and_auto_dock() {
        let mut chat = ChatApp::with_storage_and_backend(
            "Cody".into(),
            "Test".into(),
            Box::new(MemoryStorage::new()),
            Box::new(NoopNetworkBackend),
        )
        .unwrap();
        let (video_id, _) = chat
            .create_channel_with_kind("standup".into(), ChannelKind::Video)
            .unwrap();

        let (backend, mock_state) = MockCallWindowBackend::new();
        let mut controller = CallWindowController::new(backend);
        let received = Arc::new(Mutex::new(Vec::new()));
        let received_cb = received.clone();
        let sink: Arc<dyn CallCommandSink> = Arc::new(FnCommandSink::new(move |cmd| {
            received_cb.lock().unwrap().push(cmd);
        }));

        // 1. Popping out without an active call fails cleanly.
        let reader: Arc<dyn CallDataSource> = Arc::new(chat.call_read_handle());
        let empty_cfg = CallWindowConfig {
            title: "Test".into(),
            initial_width: 800.0,
            initial_height: 600.0,
            min_width: 400.0,
            min_height: 300.0,
            theme: CallWindowTheme::dark_default(),
            dock_button_label: "Dock".into(),
        };
        assert!(matches!(
            controller.pop_out((), empty_cfg, reader, sink.clone()),
            Err(CallWindowError::NoActiveCall)
        ));
        assert!(!controller.is_open());

        // 2. Join video call, push a video frame, then pop out.
        let snap = chat.join_call(video_id).unwrap();
        let frame = streuen_chat::media::generate_test_pattern_frame(32, 24, 1, 50, false);
        chat.push_external_video_frame(frame.clone());

        let reader: Arc<dyn CallDataSource> = Arc::new(chat.call_read_handle());
        let cfg =
            CallWindowConfig::for_call(&snap, CallWindowTheme::dark_default(), "Dock to App");
        assert_eq!(
            controller
                .pop_out((), cfg.clone(), reader.clone(), sink.clone())
                .unwrap(),
            PopOutOutcome::Opened
        );
        assert!(controller.is_open());
        assert_eq!(mock_state.open_count.load(Ordering::SeqCst), 1);

        let ds = mock_state.last_data_source.lock().unwrap().clone().unwrap();
        let light = ds.active_call_light().unwrap();
        assert_eq!(light.snapshot.channel_name, "standup");
        assert!(light.local_video_gen > 0);
        assert_eq!(ds.local_video_frame(), Some(frame));
        assert_eq!(ds.resolve_display_name(&ds.local_user_id()), "You");

        // 3. Popping out again focuses the existing window instead of opening a duplicate.
        assert_eq!(
            controller.pop_out((), cfg, reader, sink).unwrap(),
            PopOutOutcome::FocusedExisting
        );
        assert_eq!(mock_state.open_count.load(Ordering::SeqCst), 1);
        assert_eq!(mock_state.focus_count.load(Ordering::SeqCst), 1);

        // 4. Theme updates propagate live to the window handle.
        controller.set_theme(CallWindowTheme::light_default());
        assert_eq!(
            *mock_state.last_theme.lock().unwrap(),
            Some(CallWindowTheme::light_default())
        );

        // 5. Commands emitted from the call window reach the host command sink.
        mock_state.emit_command(CallCommand::ToggleMute);
        mock_state.emit_command(CallCommand::ToggleVideo);
        assert_eq!(
            *received.lock().unwrap(),
            vec![CallCommand::ToggleMute, CallCommand::ToggleVideo]
        );

        // 6. Syncing when call ends automatically closes the popped-out window.
        chat.drop_call().unwrap();
        assert!(controller.sync_has_active_call(false));
        assert!(!controller.is_open());
        assert_eq!(mock_state.close_count.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn screen_share_window_controller_lifecycle_and_auto_close() {
        struct MockScreenBackend {
            open_count: Arc<AtomicUsize>,
            close_count: Arc<AtomicUsize>,
            focus_count: Arc<AtomicUsize>,
        }
        struct MockScreenHandle {
            open: Arc<AtomicBool>,
            close_count: Arc<AtomicUsize>,
            focus_count: Arc<AtomicUsize>,
        }
        impl CallWindowHandle for MockScreenHandle {
            fn is_open(&self) -> bool {
                self.open.load(Ordering::SeqCst)
            }
            fn focus(&self) {
                self.focus_count.fetch_add(1, Ordering::SeqCst);
            }
            fn set_theme(&self, _theme: CallWindowTheme) {}
            fn close(&self) {
                if self.open.swap(false, Ordering::SeqCst) {
                    self.close_count.fetch_add(1, Ordering::SeqCst);
                }
            }
        }
        impl ScreenShareWindowBackend for MockScreenBackend {
            type Context<'a> = ();
            fn open_screen_share_window(
                &mut self,
                _cx: (),
                _config: ScreenShareWindowConfig,
                _data_source: Arc<dyn CallDataSource>,
                _commands: Arc<dyn CallCommandSink>,
            ) -> Result<Box<dyn CallWindowHandle>, CallWindowError> {
                self.open_count.fetch_add(1, Ordering::SeqCst);
                Ok(Box::new(MockScreenHandle {
                    open: Arc::new(AtomicBool::new(true)),
                    close_count: self.close_count.clone(),
                    focus_count: self.focus_count.clone(),
                }))
            }
        }

        let mut chat = ChatApp::with_storage_and_backend(
            "Cody".into(),
            "Test".into(),
            Box::new(MemoryStorage::new()),
            Box::new(NoopNetworkBackend),
        )
        .unwrap();
        let (voice_id, _) = chat
            .create_channel_with_kind("lounge".into(), ChannelKind::Voice)
            .unwrap();
        chat.join_call(voice_id).unwrap();
        chat.start_external_screen_share("Display 1".into(), false)
            .unwrap();
        let screen_frame = streuen_chat::media::generate_test_pattern_frame(64, 36, 1, 10, false);
        chat.push_external_screen_frame(screen_frame.clone());

        let me = chat.user_id();
        let open_count = Arc::new(AtomicUsize::new(0));
        let close_count = Arc::new(AtomicUsize::new(0));
        let focus_count = Arc::new(AtomicUsize::new(0));
        let mut ctrl = ScreenShareWindowController::new(MockScreenBackend {
            open_count: open_count.clone(),
            close_count: close_count.clone(),
            focus_count: focus_count.clone(),
        });

        let ds: Arc<dyn CallDataSource> = Arc::new(chat.call_read_handle());
        assert_eq!(ds.local_screen_frame(), Some(screen_frame));

        let sink: Arc<dyn CallCommandSink> = Arc::new(FnCommandSink::new(|_| {}));
        let cfg = ScreenShareWindowConfig::for_sharer(
            me.clone(),
            "You",
            Some("Display 1"),
            CallWindowTheme::dark_default(),
        );
        assert_eq!(
            ctrl.pop_out((), cfg.clone(), ds.clone(), sink.clone())
                .unwrap(),
            PopOutOutcome::Opened
        );
        assert!(ctrl.is_open(&me));
        assert_eq!(open_count.load(Ordering::SeqCst), 1);

        // Popping out the same user focuses existing window.
        assert_eq!(
            ctrl.pop_out((), cfg, ds, sink).unwrap(),
            PopOutOutcome::FocusedExisting
        );
        assert_eq!(open_count.load(Ordering::SeqCst), 1);
        assert_eq!(focus_count.load(Ordering::SeqCst), 1);

        // Stopping screen share causes sync_active_call to auto-close the dedicated window.
        chat.stop_screen_share().unwrap();
        let snap = chat.active_call().unwrap();
        assert!(ctrl.sync_active_call(Some(&snap), &me));
        assert!(!ctrl.is_open(&me));
        assert_eq!(close_count.load(Ordering::SeqCst), 1);
    }
}
