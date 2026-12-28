use std::collections::HashMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use futures::StreamExt;
use futures_channel::mpsc::UnboundedReceiver;
use gpui::{App, Context, FocusHandle, Focusable, Render, Window, div, prelude::*};
use streuen_chat::ActiveCallSnapshot;
use streuen_storage::UserId;

use crate::{CallCommand, CallCommandSink, CallDataSource, CallWindowTheme};

use super::chrome::hsla;
use super::video::GpuiVideoTextureCache;
use super::{
    CALL_WINDOW_KEY_CONTEXT, CallWindowDock, CallWindowDrop, CallWindowToggleDeafen,
    CallWindowToggleFullscreen, CallWindowToggleMute, CallWindowToggleVideo, WindowControlMsg,
};

pub(crate) struct GpuiCallWindowInit {
    pub data_source: Arc<dyn CallDataSource>,
    pub commands: Arc<dyn CallCommandSink>,
    pub theme: CallWindowTheme,
    pub dock_button_label: String,
    pub is_open: Arc<AtomicBool>,
    pub control_rx: UnboundedReceiver<WindowControlMsg>,
    pub close_removes_os_window: bool,
}

/// Native & WASM GPUI view for a popped-out voice or video call window.
///
/// Consumes [`CallDataSource`] on a 60 Hz lightweight generation-checked poll loop and emits
/// user interactions back to the host via [`CallCommandSink`].
pub struct GpuiCallWindowView {
    pub(super) data_source: Arc<dyn CallDataSource>,
    pub(super) commands: Arc<dyn CallCommandSink>,
    pub(super) theme: CallWindowTheme,
    pub(super) dock_button_label: String,
    focus_handle: FocusHandle,
    is_open: Arc<AtomicBool>,
    closed_notified: Arc<AtomicBool>,
    close_removes_os_window: bool,

    pub(super) local_user_id: UserId,
    active_call: Option<ActiveCallSnapshot>,
    display_names: HashMap<UserId, String>,
    pub(super) video_textures: GpuiVideoTextureCache,
}

impl GpuiCallWindowView {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>, init: GpuiCallWindowInit) -> Self {
        let GpuiCallWindowInit {
            data_source,
            commands,
            theme,
            dock_button_label,
            is_open,
            mut control_rx,
            close_removes_os_window,
        } = init;

        let local_user_id = data_source.local_user_id();
        let closed_notified = Arc::new(AtomicBool::new(false));

        if close_removes_os_window {
            let close_open = is_open.clone();
            let close_notified = closed_notified.clone();
            let close_cmds = commands.clone();
            window.on_window_should_close(cx, move |_window, _cx| {
                close_open.store(false, Ordering::SeqCst);
                if !close_notified.swap(true, Ordering::SeqCst) {
                    close_cmds.send(CallCommand::WindowClosed);
                }
                true
            });
        }

        let mut view = Self {
            data_source,
            commands,
            theme,
            dock_button_label,
            focus_handle: cx.focus_handle(),
            is_open: is_open.clone(),
            closed_notified: closed_notified.clone(),
            close_removes_os_window,
            local_user_id,
            active_call: None,
            display_names: HashMap::new(),
            video_textures: GpuiVideoTextureCache::new(),
        };

        let _ = view.refresh_from_source();

        // Listen for host control messages (focus, live theme changes, programmatic close).
        let ctrl_open = is_open.clone();
        let ctrl_notified = closed_notified.clone();
        cx.spawn_in(window, async move |this, cx| {
            while let Some(msg) = control_rx.next().await {
                let keep_going = this.update_in(cx, |view, window, cx| match msg {
                    WindowControlMsg::Focus => {
                        if view.close_removes_os_window {
                            window.activate_window();
                            cx.activate(true);
                        } else {
                            let focus = view.focus_handle.clone();
                            window.focus(&focus, cx);
                        }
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
                        if view.close_removes_os_window {
                            window.remove_window();
                        }
                        false
                    }
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();

        // 60 Hz lightweight generation-checked poll loop for call roster, VU meters, and video frames.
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
                        RefreshResult::CallEnded => {
                            poll_open.store(false, Ordering::SeqCst);
                            if !poll_notified.swap(true, Ordering::SeqCst) {
                                view.commands.send(CallCommand::WindowClosed);
                            }
                            if view.close_removes_os_window {
                                window.remove_window();
                            }
                            false
                        }
                        RefreshResult::Changed => {
                            cx.notify();
                            true
                        }
                        RefreshResult::Unchanged => true,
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

    fn refresh_from_source(&mut self) -> RefreshResult {
        let Some(light) = self.data_source.active_call_light() else {
            self.active_call = None;
            self.video_textures.clear();
            return RefreshResult::CallEnded;
        };

        let mut changed = self.active_call.as_ref() != Some(&light.snapshot);

        for p in &light.snapshot.participants {
            if !self.display_names.contains_key(&p.user_id) {
                let name = self.data_source.resolve_display_name(&p.user_id);
                self.display_names.insert(p.user_id.clone(), name);
                changed = true;
            }
        }
        for uid in light
            .remote_video_gens
            .keys()
            .chain(light.remote_screen_gens.keys())
        {
            if !self.display_names.contains_key(uid) {
                let name = self.data_source.resolve_display_name(uid);
                self.display_names.insert(uid.clone(), name);
                changed = true;
            }
        }

        self.active_call = Some(light.snapshot);

        let ds = &self.data_source;
        if self.video_textures.sync(
            light.local_video_gen,
            &light.remote_video_gens,
            || ds.local_video_frame(),
            |uid| ds.remote_video_frame(uid),
        ) {
            changed = true;
        }
        if self.video_textures.sync_screens(
            light.local_screen_gen,
            &light.remote_screen_gens,
            || ds.local_screen_frame(),
            |uid| ds.remote_screen_frame(uid),
        ) {
            changed = true;
        }

        if changed {
            RefreshResult::Changed
        } else {
            RefreshResult::Unchanged
        }
    }

    pub(super) fn resolve_name(&self, user_id: &UserId) -> String {
        if user_id == &self.local_user_id {
            "You".to_string()
        } else if let Some(name) = self.display_names.get(user_id) {
            name.clone()
        } else {
            user_id.short()
        }
    }

    pub(super) fn dock_window(&mut self, window: &mut Window) {
        self.is_open.store(false, Ordering::SeqCst);
        if !self.closed_notified.swap(true, Ordering::SeqCst) {
            self.commands.send(CallCommand::WindowClosed);
        }
        if self.close_removes_os_window {
            window.remove_window();
        }
    }

    pub(super) fn drop_call(&mut self, window: &mut Window) {
        self.commands.send(CallCommand::DropCall);
        self.is_open.store(false, Ordering::SeqCst);
        self.closed_notified.store(true, Ordering::SeqCst);
        if self.close_removes_os_window {
            window.remove_window();
        }
    }
}

impl Drop for GpuiCallWindowView {
    fn drop(&mut self) {
        self.is_open.store(false, Ordering::SeqCst);
        if !self.closed_notified.swap(true, Ordering::SeqCst) {
            self.commands.send(CallCommand::WindowClosed);
        }
    }
}

impl Focusable for GpuiCallWindowView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

enum RefreshResult {
    CallEnded,
    Changed,
    Unchanged,
}

impl Render for GpuiCallWindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.video_textures.flush_drops(window);

        let theme = self.theme;
        let window_bg = hsla(theme.window_bg);
        let text_primary = hsla(theme.text_primary);
        let text_secondary = hsla(theme.text_secondary);

        let Some(call) = self.active_call.clone() else {
            return div()
                .id("call-window-empty")
                .size_full()
                .bg(window_bg)
                .text_color(text_secondary)
                .flex()
                .items_center()
                .justify_center()
                .child("Call ended");
        };

        let header = self.render_header(&call, window.is_fullscreen(), theme, cx);
        let has_screen_activity = call.local_screen_sharing
            || !call.watched_screen_shares.is_empty()
            || call.participants.iter().any(|p| p.screen_sharing);
        let center_stage = if call.channel_kind.supports_video() || has_screen_activity {
            self.render_video_stage(&call, theme, cx)
        } else {
            self.render_voice_stage(&call, theme)
        };
        let footer = self.render_footer(&call, theme, cx);

        div()
            .id("streuen-call-window-root")
            .key_context(CALL_WINDOW_KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &CallWindowToggleMute, _, _| {
                this.commands.send(CallCommand::ToggleMute);
            }))
            .on_action(cx.listener(|this, _: &CallWindowToggleDeafen, _, _| {
                this.commands.send(CallCommand::ToggleDeafen);
            }))
            .on_action(cx.listener(|this, _: &CallWindowToggleVideo, _, _| {
                if this
                    .active_call
                    .as_ref()
                    .is_some_and(|c| c.channel_kind.supports_video())
                {
                    this.commands.send(CallCommand::ToggleVideo);
                }
            }))
            .on_action(cx.listener(|_, _: &CallWindowToggleFullscreen, window, _| {
                window.toggle_fullscreen();
            }))
            .on_action(cx.listener(|this, _: &CallWindowDrop, window, _| {
                this.drop_call(window);
            }))
            .on_action(cx.listener(|this, _: &CallWindowDock, window, _| {
                if window.is_fullscreen() {
                    window.toggle_fullscreen();
                } else {
                    this.dock_window(window);
                }
            }))
            .size_full()
            .bg(window_bg)
            .text_color(text_primary)
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(header)
            .child(center_stage)
            .child(footer)
    }
}
