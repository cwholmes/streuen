//! Dedicated native GPUI OS window for viewing an individual participant's screen share
//! with full-bleed aspect-fit rendering, stream audio mute, dock, and OS fullscreen support.

#![cfg(not(target_arch = "wasm32"))]

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use futures::StreamExt;
use futures_channel::mpsc::{self, UnboundedReceiver};
use gpui::{
    App, Bounds, Context, FocusHandle, Focusable, FontWeight, KeyBinding, ObjectFit, Render,
    RenderImage, TitlebarOptions, Window, WindowBounds, WindowOptions, actions, div, img,
    prelude::*, px, size,
};
use streuen_storage::UserId;

use super::chrome::{action_pill, hsla};
use super::video::video_frame_to_render_image;
use super::{GpuiCallWindowHandle, WindowControlMsg};
use crate::{
    CallCommand, CallCommandSink, CallDataSource, CallWindowError, CallWindowHandle,
    CallWindowTheme, ScreenShareWindowBackend, ScreenShareWindowConfig,
};

actions!(
    streuen_screen_window,
    [
        ScreenWindowToggleFullscreen,
        ScreenWindowEscape,
        ScreenWindowDock,
        ScreenWindowStopWatching,
    ]
);

pub const SCREEN_WINDOW_KEY_CONTEXT: &str = "StreuenScreenShareWindow";

/// Register keyboard shortcuts scoped to dedicated popped-out screen-share windows.
pub fn bind_screen_window_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(
            "f",
            ScreenWindowToggleFullscreen,
            Some(SCREEN_WINDOW_KEY_CONTEXT),
        ),
        KeyBinding::new(
            "ctrl-shift-f",
            ScreenWindowToggleFullscreen,
            Some(SCREEN_WINDOW_KEY_CONTEXT),
        ),
        KeyBinding::new(
            "cmd-ctrl-f",
            ScreenWindowToggleFullscreen,
            Some(SCREEN_WINDOW_KEY_CONTEXT),
        ),
        KeyBinding::new(
            "escape",
            ScreenWindowEscape,
            Some(SCREEN_WINDOW_KEY_CONTEXT),
        ),
        KeyBinding::new(
            "cmd-w",
            ScreenWindowDock,
            Some(SCREEN_WINDOW_KEY_CONTEXT),
        ),
        KeyBinding::new(
            "ctrl-w",
            ScreenWindowDock,
            Some(SCREEN_WINDOW_KEY_CONTEXT),
        ),
    ]);
}

/// Native GPUI [`ScreenShareWindowBackend`] for apps that already own a running `gpui::Application`
/// (such as desktop `streuen-chat-gui`).
#[derive(Default)]
pub struct GpuiScreenShareEmbeddedBackend;

impl GpuiScreenShareEmbeddedBackend {
    pub fn new() -> Self {
        Self
    }
}

impl ScreenShareWindowBackend for GpuiScreenShareEmbeddedBackend {
    type Context<'a> = &'a mut App;

    fn open_screen_share_window(
        &mut self,
        cx: &mut App,
        config: ScreenShareWindowConfig,
        data_source: Arc<dyn CallDataSource>,
        commands: Arc<dyn CallCommandSink>,
    ) -> Result<Box<dyn CallWindowHandle>, CallWindowError> {
        let is_open = Arc::new(AtomicBool::new(true));
        let (control_tx, control_rx) = mpsc::unbounded();

        let bounds = Bounds::centered(
            None,
            size(px(config.initial_width), px(config.initial_height)),
            cx,
        );
        let min_size = size(px(config.min_width), px(config.min_height));
        let title = config.title.clone();
        let is_open_err = is_open.clone();
        let start_fullscreen = config.start_fullscreen;
        let init = ScreenShareWindowInit {
            target_user_id: config.target_user_id,
            data_source,
            commands,
            theme: config.theme,
            is_open: is_open.clone(),
            control_rx,
        };

        let open_task = cx.open_window(
            WindowOptions {
                window_bounds: Some(if start_fullscreen {
                    WindowBounds::Fullscreen(bounds)
                } else {
                    WindowBounds::Windowed(bounds)
                }),
                window_min_size: Some(min_size),
                titlebar: Some(TitlebarOptions {
                    title: Some(title.into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
                let entity = cx.new(|cx| GpuiScreenShareWindowView::new(window, cx, init));
                let focus = entity.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
                entity
            },
        );

        cx.spawn(async move |cx| match open_task.await {
            Ok(_) => {
                cx.update(|cx| cx.activate(true));
            }
            Err(err) => {
                is_open_err.store(false, Ordering::SeqCst);
                tracing::error!("Failed to open screen share window: {err}");
            }
        })
        .detach();

        Ok(Box::new(GpuiCallWindowHandle {
            is_open,
            control_tx,
        }))
    }
}

struct ScreenShareWindowInit {
    target_user_id: UserId,
    data_source: Arc<dyn CallDataSource>,
    commands: Arc<dyn CallCommandSink>,
    theme: CallWindowTheme,
    is_open: Arc<AtomicBool>,
    control_rx: UnboundedReceiver<WindowControlMsg>,
}

/// Dedicated GPUI view displaying a single participant's screen share with fullscreen & audio controls.
pub struct GpuiScreenShareWindowView {
    target_user_id: UserId,
    local_user_id: UserId,
    data_source: Arc<dyn CallDataSource>,
    commands: Arc<dyn CallCommandSink>,
    theme: CallWindowTheme,
    focus_handle: FocusHandle,
    is_open: Arc<AtomicBool>,
    closed_notified: Arc<AtomicBool>,

    sharer_name: String,
    share_label: Option<String>,
    has_audio: bool,
    audio_muted: bool,
    last_gen: u64,
    current_image: Option<Arc<RenderImage>>,
    pending_drops: Vec<Arc<RenderImage>>,
}

impl GpuiScreenShareWindowView {
    fn new(window: &mut Window, cx: &mut Context<Self>, init: ScreenShareWindowInit) -> Self {
        let ScreenShareWindowInit {
            target_user_id,
            data_source,
            commands,
            theme,
            is_open,
            mut control_rx,
        } = init;

        let local_user_id = data_source.local_user_id();
        let sharer_name = data_source.resolve_display_name(&target_user_id);
        let closed_notified = Arc::new(AtomicBool::new(false));

        let close_open = is_open.clone();
        let close_notified = closed_notified.clone();
        let close_cmds = commands.clone();
        let close_uid = target_user_id.clone();
        window.on_window_should_close(cx, move |_window, _cx| {
            close_open.store(false, Ordering::SeqCst);
            if !close_notified.swap(true, Ordering::SeqCst) {
                close_cmds.send(CallCommand::ScreenShareWindowClosed(close_uid.clone()));
            }
            true
        });

        let mut view = Self {
            target_user_id,
            local_user_id,
            data_source,
            commands,
            theme,
            focus_handle: cx.focus_handle(),
            is_open: is_open.clone(),
            closed_notified: closed_notified.clone(),
            sharer_name,
            share_label: None,
            has_audio: false,
            audio_muted: false,
            last_gen: 0,
            current_image: None,
            pending_drops: Vec::new(),
        };

        let _ = view.refresh_from_source();

        let ctrl_open = is_open.clone();
        let ctrl_notified = closed_notified.clone();
        cx.spawn_in(window, async move |this, cx| {
            while let Some(msg) = control_rx.next().await {
                let keep_going = this.update_in(cx, |view, window, cx| match msg {
                    WindowControlMsg::Focus => {
                        window.activate_window();
                        cx.activate(true);
                        true
                    }
                    WindowControlMsg::SetTheme(theme) => {
                        view.theme = theme;
                        cx.notify();
                        true
                    }
                    WindowControlMsg::Close => {
                        ctrl_open.store(false, Ordering::SeqCst);
                        ctrl_notified.store(true, Ordering::SeqCst);
                        window.remove_window();
                        false
                    }
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();

        let poll_open = is_open;
        let poll_notified = closed_notified;
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let keep_going = this.update_in(cx, |view, window, cx| {
                    if !poll_open.load(Ordering::SeqCst) {
                        return false;
                    }
                    match view.refresh_from_source() {
                        RefreshState::Ended => {
                            poll_open.store(false, Ordering::SeqCst);
                            if !poll_notified.swap(true, Ordering::SeqCst) {
                                view.commands.send(CallCommand::ScreenShareWindowClosed(
                                    view.target_user_id.clone(),
                                ));
                            }
                            window.remove_window();
                            false
                        }
                        RefreshState::Changed => {
                            cx.notify();
                            true
                        }
                        RefreshState::Unchanged => true,
                    }
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();

        view
    }

    fn is_local_preview(&self) -> bool {
        self.target_user_id == self.local_user_id
    }

    fn refresh_from_source(&mut self) -> RefreshState {
        let Some(light) = self.data_source.active_call_light() else {
            if let Some(old) = self.current_image.take() {
                self.pending_drops.push(old);
            }
            return RefreshState::Ended;
        };

        let call = &light.snapshot;
        let mut changed = false;

        if self.is_local_preview() {
            if !call.local_screen_sharing {
                return RefreshState::Ended;
            }
            if self.share_label != call.local_screen_share_label {
                self.share_label = call.local_screen_share_label.clone();
                changed = true;
            }
            if self.has_audio != call.local_screen_share_audio {
                self.has_audio = call.local_screen_share_audio;
                changed = true;
            }
            if light.local_screen_gen != self.last_gen {
                self.last_gen = light.local_screen_gen;
                if let Some(frame) = self.data_source.local_screen_frame()
                    && let Some(img_arc) = video_frame_to_render_image(&frame)
                {
                    if let Some(old) = self.current_image.replace(img_arc) {
                        self.pending_drops.push(old);
                    }
                    changed = true;
                }
            }
        } else {
            let participant = call
                .participants
                .iter()
                .find(|p| p.user_id == self.target_user_id && p.screen_sharing);
            let Some(participant) = participant else {
                return RefreshState::Ended;
            };
            if !call.watched_screen_shares.contains(&self.target_user_id) {
                return RefreshState::Ended;
            }
            if self.share_label != participant.screen_share_label {
                self.share_label = participant.screen_share_label.clone();
                changed = true;
            }
            if self.has_audio != participant.screen_share_audio {
                self.has_audio = participant.screen_share_audio;
                changed = true;
            }
            let muted = call.muted_screen_audio.contains(&self.target_user_id);
            if self.audio_muted != muted {
                self.audio_muted = muted;
                changed = true;
            }
            let cur_gen = light
                .remote_screen_gens
                .get(&self.target_user_id)
                .copied()
                .unwrap_or(0);
            if cur_gen != self.last_gen {
                self.last_gen = cur_gen;
                if let Some(frame) = self.data_source.remote_screen_frame(&self.target_user_id)
                    && let Some(img_arc) = video_frame_to_render_image(&frame)
                {
                    if let Some(old) = self.current_image.replace(img_arc) {
                        self.pending_drops.push(old);
                    }
                    changed = true;
                }
            }
        }

        if changed {
            RefreshState::Changed
        } else {
            RefreshState::Unchanged
        }
    }

    fn dock(&mut self, window: &mut Window) {
        self.is_open.store(false, Ordering::SeqCst);
        if !self.closed_notified.swap(true, Ordering::SeqCst) {
            self.commands
                .send(CallCommand::ScreenShareWindowClosed(self.target_user_id.clone()));
        }
        window.remove_window();
    }

    fn stop_watching(&mut self, window: &mut Window) {
        if self.is_local_preview() {
            self.commands.send(CallCommand::StopScreenShare);
        } else {
            self.commands
                .send(CallCommand::StopWatchingScreenShare(self.target_user_id.clone()));
        }
        self.dock(window);
    }
}

impl Drop for GpuiScreenShareWindowView {
    fn drop(&mut self) {
        self.is_open.store(false, Ordering::SeqCst);
        if !self.closed_notified.swap(true, Ordering::SeqCst) {
            self.commands
                .send(CallCommand::ScreenShareWindowClosed(self.target_user_id.clone()));
        }
    }
}

impl Focusable for GpuiScreenShareWindowView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

enum RefreshState {
    Ended,
    Changed,
    Unchanged,
}

impl Render for GpuiScreenShareWindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for old in self.pending_drops.drain(..) {
            let _ = window.drop_image(old);
        }

        let theme = self.theme;
        let is_fullscreen = window.is_fullscreen();
        let stage_bg = hsla(theme.stage_bg);
        let surface_bg = hsla(theme.surface_bg);
        let surface_elevated = hsla(theme.surface_elevated);
        let border = hsla(theme.border);
        let text_primary = hsla(theme.text_primary);
        let text_muted = hsla(theme.text_muted);
        let accent = hsla(theme.accent);
        let accent_fg = hsla(theme.accent_fg);
        let warning = hsla(theme.warning);
        let warning_fg = hsla(theme.warning_fg);
        let danger = hsla(theme.danger);
        let danger_fg = hsla(theme.danger_fg);

        let title = match &self.share_label {
            Some(lbl) if !lbl.trim().is_empty() => format!("🖥 {} — {lbl}", self.sharer_name),
            _ => format!("🖥 {}'s Screen", self.sharer_name),
        };
        let is_local = self.is_local_preview();
        let target_uid = self.target_user_id.clone();

        let top_bar = div()
            .w_full()
            .px(px(14.0))
            .py(px(if is_fullscreen { 6.0 } else { 10.0 }))
            .bg(surface_bg)
            .border_b_1()
            .border_color(border)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .min_w_0()
                    .child(
                        div()
                            .px(px(7.0))
                            .py(px(2.0))
                            .rounded(px(999.0))
                            .bg(accent)
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(accent_fg)
                            .child("● LIVE SCREEN"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text_primary)
                            .truncate()
                            .child(title),
                    )
                    .children((self.has_audio && !is_local).then(|| {
                        div()
                            .text_xs()
                            .text_color(if self.audio_muted { warning } else { text_muted })
                            .child(if self.audio_muted {
                                "🔇 Audio Muted"
                            } else {
                                "🔊 App Audio"
                            })
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .children((self.has_audio && !is_local).then(|| {
                        let uid = target_uid.clone();
                        action_pill(
                            "screen-win-audio-mute",
                            if self.audio_muted {
                                "🔇 Unmute Audio"
                            } else {
                                "🔊 Mute Audio"
                            },
                            if self.audio_muted {
                                warning
                            } else {
                                surface_elevated
                            },
                            if self.audio_muted {
                                warning_fg
                            } else {
                                text_primary
                            },
                            border,
                        )
                        .on_click(cx.listener(move |this, _, _, _| {
                            this.commands
                                .send(CallCommand::ToggleScreenAudioMute(uid.clone()));
                        }))
                    }))
                    .child(
                        action_pill(
                            "screen-win-fullscreen",
                            if is_fullscreen {
                                "↙ Exit Fullscreen"
                            } else {
                                "⛶ Fullscreen"
                            },
                            if is_fullscreen {
                                accent
                            } else {
                                surface_elevated
                            },
                            if is_fullscreen {
                                accent_fg
                            } else {
                                text_primary
                            },
                            border,
                        )
                        .on_click(cx.listener(|_, _, window, _| {
                            window.toggle_fullscreen();
                        })),
                    )
                    .child(
                        action_pill(
                            "screen-win-dock",
                            "↙ Dock to App",
                            surface_elevated,
                            text_primary,
                            border,
                        )
                        .on_click(cx.listener(|this, _, window, _| {
                            this.dock(window);
                        })),
                    )
                    .child(
                        action_pill(
                            "screen-win-stop",
                            if is_local {
                                "✕ Stop Sharing"
                            } else {
                                "✕ Stop Watching"
                            },
                            danger,
                            danger_fg,
                            gpui::transparent_black(),
                        )
                        .on_click(cx.listener(|this, _, window, _| {
                            this.stop_watching(window);
                        })),
                    ),
            );

        let canvas = if let Some(ref render_img) = self.current_image {
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .bg(stage_bg)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    img(render_img.clone())
                        .w_full()
                        .h_full()
                        .object_fit(ObjectFit::Contain),
                )
        } else {
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .bg(stage_bg)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(text_primary)
                        .child("🖥 Waiting for screen share frames..."),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(text_muted)
                        .child("Press f for Fullscreen · Esc to exit fullscreen or dock"),
                )
        };

        div()
            .id("streuen-screen-share-window-root")
            .key_context(SCREEN_WINDOW_KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|_, _: &ScreenWindowToggleFullscreen, window, _| {
                window.toggle_fullscreen();
            }))
            .on_action(cx.listener(|this, _: &ScreenWindowEscape, window, _| {
                if window.is_fullscreen() {
                    window.toggle_fullscreen();
                } else {
                    this.dock(window);
                }
            }))
            .on_action(cx.listener(|this, _: &ScreenWindowDock, window, _| {
                this.dock(window);
            }))
            .on_action(cx.listener(|this, _: &ScreenWindowStopWatching, window, _| {
                this.stop_watching(window);
            }))
            .size_full()
            .bg(stage_bg)
            .text_color(text_primary)
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(top_bar)
            .child(canvas)
    }
}
