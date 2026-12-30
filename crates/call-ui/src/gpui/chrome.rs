//! Shared GPUI chrome primitives (header, footer, action pills, VU meters) for call windows.

use gpui::{Context, Div, FontWeight, Hsla, Pixels, Rgba, SharedString, Stateful, div, prelude::*, px};
use streuen_chat::ActiveCallSnapshot;

use super::icons::{ICON_TOOLTIP_DELAY, IconKind, render_icon, tooltip_view};
use super::view::GpuiCallWindowView;
use crate::{CallCommand, CallWindowTheme, RgbaColor, format_call_telemetry};

pub(super) fn hsla(c: RgbaColor) -> Hsla {
    Hsla::from(Rgba {
        r: c.r as f32 / 255.0,
        g: c.g as f32 / 255.0,
        b: c.b as f32 / 255.0,
        a: c.a as f32 / 255.0,
    })
}

pub(super) fn action_pill(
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

pub(super) fn icon_action_pill(
    id: impl Into<gpui::ElementId>,
    icon: IconKind,
    tooltip: impl Into<SharedString>,
    bg: Hsla,
    fg: Hsla,
    border: Hsla,
    theme: CallWindowTheme,
) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(32.0))
        .rounded(px(8.0))
        .cursor_pointer()
        .bg(bg)
        .border_1()
        .border_color(border)
        .hover(|s| s.opacity(0.9))
        .flex()
        .items_center()
        .justify_center()
        .tooltip_show_delay(ICON_TOOLTIP_DELAY)
        .tooltip(tooltip_view(
            tooltip,
            hsla(theme.surface_elevated),
            hsla(theme.border),
            hsla(theme.text_primary),
        ))
        .child(render_icon(icon, px(16.0), fg))
}

pub(super) fn vu_meter(
    level: u8,
    speaking: bool,
    muted: bool,
    width: Pixels,
    track_bg: Hsla,
    theme: CallWindowTheme,
) -> Div {
    let clamped = level.min(100) as f32 / 100.0;
    let fill = if muted {
        hsla(theme.text_muted)
    } else if speaking {
        hsla(theme.success)
    } else {
        hsla(theme.accent)
    };

    div()
        .w(width)
        .h(px(7.0))
        .rounded(px(999.0))
        .bg(track_bg)
        .border_1()
        .border_color(hsla(theme.border))
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(width * clamped)
                .rounded(px(999.0))
                .bg(fill),
        )
}

impl GpuiCallWindowView {
    pub(super) fn render_header(
        &self,
        call: &ActiveCallSnapshot,
        is_fullscreen: bool,
        theme: CallWindowTheme,
        cx: &mut Context<Self>,
    ) -> Div {
        div()
            .w_full()
            .px(px(18.0))
            .py(px(12.0))
            .bg(hsla(theme.surface_bg))
            .border_b_1()
            .border_color(hsla(theme.border))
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
                            .bg(hsla(theme.success))
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(hsla(theme.success_fg))
                            .child(format!(
                                "● LIVE {} CALL",
                                call.channel_kind.label().to_uppercase()
                            )),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .text_color(hsla(theme.text_primary))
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
                            .text_color(hsla(theme.text_muted))
                            .child("🔒 PQ-E2EE"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        action_pill(
                            "call-win-header-fullscreen",
                            if is_fullscreen {
                                "↙ Exit Fullscreen"
                            } else {
                                "⛶ Fullscreen"
                            },
                            hsla(theme.surface_elevated),
                            hsla(theme.text_primary),
                            hsla(theme.border),
                        )
                        .on_click(cx.listener(|_, _, window, _| {
                            window.toggle_fullscreen();
                        })),
                    )
                    .child(
                        action_pill(
                            "call-win-header-dock",
                            format!("↙ {}", self.dock_button_label),
                            hsla(theme.surface_elevated),
                            hsla(theme.text_primary),
                            hsla(theme.border),
                        )
                        .on_click(cx.listener(|this, _, window, _| {
                            this.dock_window(window);
                        })),
                    ),
            )
    }

    pub(super) fn render_footer(
        &self,
        call: &ActiveCallSnapshot,
        theme: CallWindowTheme,
        cx: &mut Context<Self>,
    ) -> Div {
        let is_video = call.channel_kind.supports_video();
        let border = hsla(theme.border);
        let surface_elevated = hsla(theme.surface_elevated);
        let text_primary = hsla(theme.text_primary);
        let text_muted = hsla(theme.text_muted);
        let danger = hsla(theme.danger);
        let danger_soft = Hsla { a: 0.18, ..danger };

        div()
            .w_full()
            .px(px(18.0))
            .py(px(12.0))
            .bg(hsla(theme.surface_bg))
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
                            .child(div().text_xs().text_color(text_muted).child("Mic"))
                            .child(vu_meter(
                                call.local_audio_level,
                                call.local_speaking && !call.local_muted,
                                call.local_muted,
                                px(84.0),
                                hsla(theme.input_bg),
                                theme,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                icon_action_pill(
                                    "call-win-mute",
                                    if call.local_muted {
                                        IconKind::MicOff
                                    } else {
                                        IconKind::Mic
                                    },
                                    if call.local_muted { "Unmute" } else { "Mute" },
                                    if call.local_muted {
                                        danger_soft
                                    } else {
                                        surface_elevated
                                    },
                                    if call.local_muted {
                                        danger
                                    } else {
                                        text_primary
                                    },
                                    if call.local_muted { danger } else { border },
                                    theme,
                                )
                                .on_click(cx.listener(|this, _, _, _| {
                                    this.commands.send(CallCommand::ToggleMute);
                                })),
                            )
                            .child(
                                icon_action_pill(
                                    "call-win-deafen",
                                    if call.local_deafened {
                                        IconKind::HeadphonesOff
                                    } else {
                                        IconKind::Headphones
                                    },
                                    if call.local_deafened {
                                        "Undeafen"
                                    } else {
                                        "Deafen"
                                    },
                                    if call.local_deafened {
                                        danger_soft
                                    } else {
                                        surface_elevated
                                    },
                                    if call.local_deafened {
                                        danger
                                    } else {
                                        text_primary
                                    },
                                    if call.local_deafened { danger } else { border },
                                    theme,
                                )
                                .on_click(cx.listener(|this, _, _, _| {
                                    this.commands.send(CallCommand::ToggleDeafen);
                                })),
                            )
                            .children(is_video.then(|| {
                                icon_action_pill(
                                    "call-win-video",
                                    if call.local_video_enabled {
                                        IconKind::Video
                                    } else {
                                        IconKind::VideoOff
                                    },
                                    if call.local_video_enabled {
                                        "Turn Camera Off"
                                    } else {
                                        "Turn Camera On"
                                    },
                                    if call.local_video_enabled {
                                        surface_elevated
                                    } else {
                                        danger_soft
                                    },
                                    if call.local_video_enabled {
                                        text_primary
                                    } else {
                                        danger
                                    },
                                    if call.local_video_enabled {
                                        border
                                    } else {
                                        danger
                                    },
                                    theme,
                                )
                                .on_click(cx.listener(|this, _, _, _| {
                                    this.commands.send(CallCommand::ToggleVideo);
                                }))
                            }))
                            .child(
                                icon_action_pill(
                                    "call-win-screen-share",
                                    IconKind::ScreenShare,
                                    if call.local_screen_sharing {
                                        "Stop Sharing"
                                    } else {
                                        "Share Screen"
                                    },
                                    if call.local_screen_sharing {
                                        hsla(theme.accent)
                                    } else {
                                        surface_elevated
                                    },
                                    if call.local_screen_sharing {
                                        hsla(theme.accent_fg)
                                    } else {
                                        text_primary
                                    },
                                    if call.local_screen_sharing {
                                        hsla(theme.accent)
                                    } else {
                                        border
                                    },
                                    theme,
                                )
                                .on_click(cx.listener({
                                    let sharing = call.local_screen_sharing;
                                    move |this, _, _, _| {
                                        if sharing {
                                            this.commands.send(CallCommand::StopScreenShare);
                                        } else {
                                            this.commands.send(CallCommand::OpenScreenSharePicker);
                                        }
                                    }
                                })),
                            )
                            .child(
                                action_pill(
                                    "call-win-drop",
                                    "✕ Drop Call",
                                    hsla(theme.danger),
                                    hsla(theme.danger_fg),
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
                            .child(format_call_telemetry(call)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(text_muted)
                            .flex_shrink_0()
                            .child(
                                "u: Mute · f: Deafen · v: Cam · Cmd/Ctrl+W: Dock · Ctrl+X: Drop",
                            ),
                    ),
            )
    }
}
