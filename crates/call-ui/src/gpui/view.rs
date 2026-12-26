use std::collections::{BTreeMap, HashMap};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use futures::StreamExt;
use futures_channel::mpsc::UnboundedReceiver;
use gpui::{
    App, Context, Div, FocusHandle, Focusable, FontWeight, Hsla, ObjectFit, Render, RenderImage,
    Rgba, SharedString, Stateful, Window, div, img, prelude::*, px,
};
use streuen_chat::ActiveCallSnapshot;
use streuen_storage::UserId;

use crate::{CallCommand, CallCommandSink, CallDataSource, CallWindowTheme, RgbaColor};

use super::{
    CALL_WINDOW_KEY_CONTEXT, CallWindowDock, CallWindowDrop, CallWindowToggleDeafen,
    CallWindowToggleMute, CallWindowToggleVideo, WindowControlMsg,
    video::video_frame_to_render_image,
};

fn hsla(c: RgbaColor) -> Hsla {
    Hsla::from(Rgba {
        r: c.r as f32 / 255.0,
        g: c.g as f32 / 255.0,
        b: c.b as f32 / 255.0,
        a: c.a as f32 / 255.0,
    })
}

/// Native GPUI view for a popped-out voice or video call window.
///
/// Consumes [`CallDataSource`] on a 60 Hz lightweight generation-checked poll loop and emits
/// user interactions back to the host via [`CallCommandSink`].
pub struct GpuiCallWindowView {
    data_source: Arc<dyn CallDataSource>,
    commands: Arc<dyn CallCommandSink>,
    theme: CallWindowTheme,
    dock_button_label: String,
    focus_handle: FocusHandle,
    is_open: Arc<AtomicBool>,
    closed_notified: Arc<AtomicBool>,
    close_removes_os_window: bool,

    local_user_id: UserId,
    active_call: Option<ActiveCallSnapshot>,
    display_names: HashMap<UserId, String>,

    local_video_image: Option<Arc<RenderImage>>,
    last_local_gen: u64,
    remote_video_images: BTreeMap<UserId, Arc<RenderImage>>,
    last_remote_gens: BTreeMap<UserId, u64>,
    pending_drop_images: Vec<Arc<RenderImage>>,
}

impl GpuiCallWindowView {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        data_source: Arc<dyn CallDataSource>,
        commands: Arc<dyn CallCommandSink>,
        theme: CallWindowTheme,
        dock_button_label: String,
        is_open: Arc<AtomicBool>,
        mut control_rx: UnboundedReceiver<WindowControlMsg>,
        close_removes_os_window: bool,
    ) -> Self {
        let local_user_id = data_source.local_user_id();
        let closed_notified = Arc::new(AtomicBool::new(false));

        // Notify the host cleanly if the user closes an OS-level popped-out window via its titlebar.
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
            local_video_image: None,
            last_local_gen: 0,
            remote_video_images: BTreeMap::new(),
            last_remote_gens: BTreeMap::new(),
            pending_drop_images: Vec::new(),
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
                match keep_going {
                    Ok(true) => {}
                    _ => break,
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
                match keep_going {
                    Ok(true) => {}
                    _ => break,
                }
            }
        })
        .detach();

        view
    }

    fn refresh_from_source(&mut self) -> RefreshResult {
        let Some(light) = self.data_source.active_call_light() else {
            self.active_call = None;
            self.clear_video_textures();
            return RefreshResult::CallEnded;
        };

        let mut changed = self.active_call.as_ref() != Some(&light.snapshot);

        // Cache resolved display names when participants change or new users appear.
        for p in &light.snapshot.participants {
            if !self.display_names.contains_key(&p.user_id) {
                let name = self.data_source.resolve_display_name(&p.user_id);
                self.display_names.insert(p.user_id.clone(), name);
                changed = true;
            }
        }
        for uid in light.remote_video_gens.keys() {
            if !self.display_names.contains_key(uid) {
                let name = self.data_source.resolve_display_name(uid);
                self.display_names.insert(uid.clone(), name);
                changed = true;
            }
        }

        self.active_call = Some(light.snapshot);

        if self.sync_video_textures_by_gen(light.local_video_gen, &light.remote_video_gens) {
            changed = true;
        }

        if changed {
            RefreshResult::Changed
        } else {
            RefreshResult::Unchanged
        }
    }

    fn sync_video_textures_by_gen(
        &mut self,
        local_gen: u64,
        remote_gens: &BTreeMap<UserId, u64>,
    ) -> bool {
        let mut changed = false;

        if local_gen != self.last_local_gen {
            self.last_local_gen = local_gen;
            if let Some(frame) = self.data_source.local_video_frame() {
                if let Some(img_arc) = video_frame_to_render_image(&frame) {
                    if let Some(old) = self.local_video_image.replace(img_arc) {
                        self.pending_drop_images.push(old);
                    }
                    changed = true;
                }
            } else if let Some(old) = self.local_video_image.take() {
                self.pending_drop_images.push(old);
                changed = true;
            }
        }

        let stale: Vec<UserId> = self
            .remote_video_images
            .keys()
            .filter(|uid| !remote_gens.contains_key(*uid))
            .cloned()
            .collect();
        for uid in stale {
            if let Some(old) = self.remote_video_images.remove(&uid) {
                self.pending_drop_images.push(old);
            }
            self.last_remote_gens.remove(&uid);
            changed = true;
        }

        for (uid, &gen_id) in remote_gens {
            if self.last_remote_gens.get(uid).copied() != Some(gen_id) {
                self.last_remote_gens.insert(uid.clone(), gen_id);
                if let Some(frame) = self.data_source.remote_video_frame(uid)
                    && let Some(img_arc) = video_frame_to_render_image(&frame)
                {
                    if let Some(old) = self.remote_video_images.insert(uid.clone(), img_arc) {
                        self.pending_drop_images.push(old);
                    }
                    changed = true;
                }
            }
        }

        changed
    }

    fn clear_video_textures(&mut self) {
        if let Some(old) = self.local_video_image.take() {
            self.pending_drop_images.push(old);
        }
        self.last_local_gen = 0;
        for (_, old) in std::mem::take(&mut self.remote_video_images) {
            self.pending_drop_images.push(old);
        }
        self.last_remote_gens.clear();
    }

    fn resolve_name(&self, user_id: &UserId) -> String {
        if user_id == &self.local_user_id {
            "You".to_string()
        } else if let Some(name) = self.display_names.get(user_id) {
            name.clone()
        } else {
            user_id.short()
        }
    }

    fn dock_window(&mut self, window: &mut Window) {
        self.is_open.store(false, Ordering::SeqCst);
        if !self.closed_notified.swap(true, Ordering::SeqCst) {
            self.commands.send(CallCommand::WindowClosed);
        }
        if self.close_removes_os_window {
            window.remove_window();
        }
    }

    fn drop_call(&mut self, window: &mut Window) {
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
        for old in self.pending_drop_images.drain(..) {
            let _ = window.drop_image(old);
        }

        let theme = self.theme;
        let window_bg = hsla(theme.window_bg);
        let stage_bg = hsla(theme.stage_bg);
        let surface_bg = hsla(theme.surface_bg);
        let surface_elevated = hsla(theme.surface_elevated);
        let input_bg = hsla(theme.input_bg);
        let border = hsla(theme.border);
        let text_primary = hsla(theme.text_primary);
        let text_secondary = hsla(theme.text_secondary);
        let text_muted = hsla(theme.text_muted);
        let accent = hsla(theme.accent);
        let success = hsla(theme.success);
        let success_fg = hsla(theme.success_fg);
        let warning = hsla(theme.warning);
        let warning_fg = hsla(theme.warning_fg);
        let danger = hsla(theme.danger);
        let danger_fg = hsla(theme.danger_fg);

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

        let is_video = call.channel_kind.supports_video();

        // Top Header Bar
        let header = div()
            .w_full()
            .px(px(18.0))
            .py(px(12.0))
            .bg(surface_bg)
            .border_b_1()
            .border_color(border)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .min_w_0()
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(999.0))
                            .bg(success)
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(success_fg)
                            .child(format!(
                                "● LIVE {} CALL",
                                call.channel_kind.label().to_uppercase()
                            )),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .text_color(text_primary)
                            .truncate()
                            .child(format!(
                                "{}{} ({} in call)",
                                call.channel_kind.icon(),
                                call.channel_name,
                                call.participants.len()
                            )),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(text_muted)
                            .child("🔒 PQ-E2EE"),
                    ),
            )
            .child(
                action_pill(
                    "call-win-header-dock",
                    format!("↙ {}", self.dock_button_label),
                    surface_elevated,
                    text_primary,
                    border,
                )
                .on_click(cx.listener(|this, _, window, _| {
                    this.dock_window(window);
                })),
            );

        // Center Stage: Video Grid + Roster for Video calls, or Avatar Cards for Voice calls
        let center_stage = if is_video {
            let mut feeds: Vec<(String, bool, bool, Arc<RenderImage>)> = Vec::new();
            for (uid, img_arc) in &self.remote_video_images {
                let participant = call.participants.iter().find(|p| &p.user_id == uid);
                let speaking = participant.map(|p| p.speaking && !p.muted).unwrap_or(false);
                let muted = participant.map(|p| p.muted).unwrap_or(false);
                feeds.push((self.resolve_name(uid), speaking, muted, img_arc.clone()));
            }
            if let Some(ref local_img) = self.local_video_image {
                feeds.push((
                    "You (Preview)".to_string(),
                    call.local_speaking && !call.local_muted,
                    call.local_muted,
                    local_img.clone(),
                ));
            }

            let video_area = if feeds.is_empty() {
                div()
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .rounded(px(12.0))
                    .bg(stage_bg)
                    .border_1()
                    .border_color(border)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(10.0))
                    .p(px(24.0))
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text_primary)
                            .child(if call.local_video_enabled {
                                "📹 Starting video stream..."
                            } else {
                                "📹 Camera is turned off"
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(text_muted)
                            .child(if call.local_video_enabled {
                                call.video_engine_status.clone()
                            } else {
                                "Enable your camera or wait for another participant to share video."
                                    .to_string()
                            }),
                    )
                    .children((!call.local_video_enabled).then(|| {
                        action_pill(
                            "call-win-enable-cam-empty",
                            "📹 Turn Camera On",
                            success,
                            success_fg,
                            gpui::transparent_black(),
                        )
                        .on_click(cx.listener(|this, _, _, _| {
                            this.commands.send(CallCommand::ToggleVideo);
                        }))
                    }))
            } else {
                let mut grid = div()
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(12.0));

                for (label, speaking, muted, render_img) in feeds {
                    grid = grid.child(
                        div()
                            .flex_1()
                            .min_w(px(300.0))
                            .min_h(px(220.0))
                            .rounded(px(12.0))
                            .bg(stage_bg)
                            .border_2()
                            .border_color(if speaking { success } else { border })
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        img(render_img)
                                            .w_full()
                                            .h_full()
                                            .object_fit(ObjectFit::Contain),
                                    ),
                            )
                            .child(
                                div()
                                    .px(px(12.0))
                                    .py(px(6.0))
                                    .bg(surface_elevated)
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .size(px(8.0))
                                                    .rounded(px(999.0))
                                                    .bg(if speaking {
                                                        success
                                                    } else {
                                                        text_muted
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(text_primary)
                                                    .child(format!("📹 {label}")),
                                            ),
                                    )
                                    .children(muted.then(|| {
                                        div()
                                            .text_xs()
                                            .text_color(warning)
                                            .child("🔇 Muted")
                                    })),
                            ),
                    );
                }
                grid
            };

            // Side participant roster for video calls
            let roster_sidebar = div()
                .w(px(230.0))
                .h_full()
                .flex_shrink_0()
                .rounded(px(12.0))
                .bg(surface_bg)
                .border_1()
                .border_color(border)
                .p(px(12.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(text_secondary)
                        .child(format!("Participants ({})", call.participants.len())),
                )
                .child(self.render_participant_rows(&call, theme));

            div()
                .id("call-win-video-stage")
                .flex_1()
                .min_h_0()
                .w_full()
                .p(px(16.0))
                .flex()
                .flex_row()
                .gap(px(14.0))
                .overflow_hidden()
                .child(video_area)
                .child(roster_sidebar)
        } else {
            // Voice-only Stage: Large participant cards with speaking rings & VU meters
            let mut cards = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_center()
                .gap(px(14.0))
                .w_full();

            for p in &call.participants {
                let name = self.resolve_name(&p.user_id);
                let is_me = p.user_id == self.local_user_id;
                let speaking = p.speaking && !p.muted;
                let initial = name
                    .chars()
                    .next()
                    .unwrap_or('?')
                    .to_uppercase()
                    .to_string();

                let mut status_text = if p.muted {
                    "Muted".to_string()
                } else if speaking {
                    "Speaking".to_string()
                } else {
                    "Listening".to_string()
                };
                if p.deafened {
                    status_text.push_str(" · Deafened");
                }

                cards = cards.child(
                    div()
                        .w(px(200.0))
                        .p(px(16.0))
                        .rounded(px(14.0))
                        .bg(surface_bg)
                        .border_2()
                        .border_color(if speaking { success } else { border })
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            div()
                                .size(px(56.0))
                                .rounded(px(999.0))
                                .bg(if speaking {
                                    success
                                } else if is_me {
                                    accent
                                } else {
                                    surface_elevated
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_lg()
                                .font_weight(FontWeight::BOLD)
                                .text_color(if speaking {
                                    success_fg
                                } else if is_me {
                                    hsla(theme.accent_fg)
                                } else {
                                    text_primary
                                })
                                .child(initial),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(text_primary)
                                .truncate()
                                .child(name),
                        )
                        .child(vu_meter(
                            p.audio_level,
                            speaking,
                            p.muted,
                            px(120.0),
                            input_bg,
                            border,
                            success,
                            accent,
                            text_muted,
                        ))
                        .child(
                            div()
                                .text_xs()
                                .text_color(if p.muted || p.deafened {
                                    warning
                                } else if speaking {
                                    success
                                } else {
                                    text_muted
                                })
                                .child(status_text),
                        ),
                );
            }

            div()
                .id("call-win-voice-stage")
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scroll()
                .p(px(24.0))
                .bg(stage_bg)
                .flex()
                .items_center()
                .justify_center()
                .child(cards)
        };

        // Bottom Controls & Telemetry Footer
        let telemetry = if call.relayed_tx_packets > 0 || call.relayed_rx_packets > 0 {
            format!(
                "Audio: {} · TX/RX Audio {}/{} · Video {}/{} · Relay TX/RX {}/{}",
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
                "Audio: {} · TX/RX Audio {}/{} · Video {}/{}",
                call.audio_engine_status,
                call.tx_audio_packets,
                call.rx_audio_packets,
                call.tx_video_frames,
                call.rx_video_frames
            )
        };

        let footer = div()
            .w_full()
            .px(px(18.0))
            .py(px(12.0))
            .bg(surface_bg)
            .border_t_1()
            .border_color(border)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(text_muted)
                                    .child("Mic"),
                            )
                            .child(vu_meter(
                                call.local_audio_level,
                                call.local_speaking && !call.local_muted,
                                call.local_muted,
                                px(84.0),
                                input_bg,
                                border,
                                success,
                                accent,
                                text_muted,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                action_pill(
                                    "call-win-mute",
                                    if call.local_muted {
                                        "🔇 Unmute"
                                    } else {
                                        "🎙 Mute"
                                    },
                                    if call.local_muted {
                                        warning
                                    } else {
                                        surface_elevated
                                    },
                                    if call.local_muted {
                                        warning_fg
                                    } else {
                                        text_primary
                                    },
                                    border,
                                )
                                .on_click(cx.listener(|this, _, _, _| {
                                    this.commands.send(CallCommand::ToggleMute);
                                })),
                            )
                            .child(
                                action_pill(
                                    "call-win-deafen",
                                    if call.local_deafened {
                                        "🔕 Undeafen"
                                    } else {
                                        "🔊 Deafen"
                                    },
                                    if call.local_deafened {
                                        warning
                                    } else {
                                        surface_elevated
                                    },
                                    if call.local_deafened {
                                        warning_fg
                                    } else {
                                        text_primary
                                    },
                                    border,
                                )
                                .on_click(cx.listener(|this, _, _, _| {
                                    this.commands.send(CallCommand::ToggleDeafen);
                                })),
                            )
                            .children(is_video.then(|| {
                                action_pill(
                                    "call-win-video",
                                    if call.local_video_enabled {
                                        "📹 Cam On"
                                    } else {
                                        "📹 Cam Off"
                                    },
                                    if call.local_video_enabled {
                                        success
                                    } else {
                                        surface_elevated
                                    },
                                    if call.local_video_enabled {
                                        success_fg
                                    } else {
                                        text_primary
                                    },
                                    border,
                                )
                                .on_click(cx.listener(|this, _, _, _| {
                                    this.commands.send(CallCommand::ToggleVideo);
                                }))
                            }))
                            .child(
                                action_pill(
                                    "call-win-drop",
                                    "✕ Drop Call",
                                    danger,
                                    danger_fg,
                                    gpui::transparent_black(),
                                )
                                .on_click(cx.listener(|this, _, window, _| {
                                    this.drop_call(window);
                                })),
                            ),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_xs()
                            .text_color(text_muted)
                            .truncate()
                            .child(telemetry),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(text_muted)
                            .flex_shrink_0()
                            .child("u: Mute · f: Deafen · v: Cam · Cmd/Ctrl+W: Dock · Ctrl+X: Drop"),
                    ),
            );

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
                    .map(|c| c.channel_kind.supports_video())
                    .unwrap_or(false)
                {
                    this.commands.send(CallCommand::ToggleVideo);
                }
            }))
            .on_action(cx.listener(|this, _: &CallWindowDrop, window, _| {
                this.drop_call(window);
            }))
            .on_action(cx.listener(|this, _: &CallWindowDock, window, _| {
                this.dock_window(window);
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

impl GpuiCallWindowView {
    fn render_participant_rows(
        &self,
        call: &ActiveCallSnapshot,
        theme: CallWindowTheme,
    ) -> Stateful<Div> {
        let input_bg = hsla(theme.input_bg);
        let border = hsla(theme.border);
        let text_primary = hsla(theme.text_primary);
        let text_muted = hsla(theme.text_muted);
        let accent = hsla(theme.accent);
        let success = hsla(theme.success);

        let mut list = div()
            .id("call-win-roster-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(6.0));

        for p in &call.participants {
            let name = self.resolve_name(&p.user_id);
            let is_me = p.user_id == self.local_user_id;
            let speaking = p.speaking && !p.muted;
            let mut badges = String::new();
            if p.muted {
                badges.push_str("🔇 ");
            }
            if p.deafened {
                badges.push_str("🔕 ");
            }
            if p.video_enabled {
                badges.push('📹');
            }

            list = list.child(
                div()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(8.0))
                    .bg(input_bg)
                    .border_1()
                    .border_color(if speaking { success } else { border })
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .size(px(7.0))
                                            .rounded(px(999.0))
                                            .bg(if speaking { success } else { text_muted }),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(if is_me { success } else { text_primary })
                                            .truncate()
                                            .child(name),
                                    ),
                            )
                            .child(div().text_xs().child(badges)),
                    )
                    .child(vu_meter(
                        p.audio_level,
                        speaking,
                        p.muted,
                        px(180.0),
                        hsla(theme.stage_bg),
                        border,
                        success,
                        accent,
                        text_muted,
                    )),
            );
        }

        list
    }
}

fn action_pill(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    bg: Hsla,
    fg: Hsla,
    border: Hsla,
) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(12.0))
        .py(px(7.0))
        .rounded(px(8.0))
        .cursor_pointer()
        .bg(bg)
        .border_1()
        .border_color(border)
        .hover(|s| s.opacity(0.9))
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .flex()
        .items_center()
        .justify_center()
        .child(label.into())
}

#[allow(clippy::too_many_arguments)]
fn vu_meter(
    level: u8,
    speaking: bool,
    muted: bool,
    width: gpui::Pixels,
    bg: Hsla,
    border: Hsla,
    success: Hsla,
    accent: Hsla,
    muted_color: Hsla,
) -> Div {
    let clamped = level.min(100) as f32 / 100.0;
    let fill = if muted {
        muted_color
    } else if speaking {
        success
    } else {
        accent
    };

    div()
        .w(width)
        .h(px(7.0))
        .rounded(px(999.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(width * clamped)
                .rounded(px(999.0))
                .bg(fill),
        )
}
