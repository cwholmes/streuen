use gpui::{Context, Div, FontWeight, div, prelude::*, px};
use streuen_call_ui::gpui::icons::IconKind;
use streuen_chat::ActiveCallSnapshot;

use crate::app::{ActiveTab, SettingsSection, StreuenApp};
use crate::theme::{ThemeMode, ThemePalette};
use crate::views::{IconButtonStyle, danger_button, icon_button, pill_button, vu_meter_bar};

impl StreuenApp {
    pub(super) fn render_nav_rail(
        &self,
        palette: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let nav_item = |id: &'static str,
                        tab: ActiveTab,
                        icon: &'static str,
                        label: &'static str,
                        badge: Option<String>,
                        cx: &mut Context<Self>| {
            let active = self.active_tab == tab;
            div()
                .id(id)
                .w_full()
                .px(px(12.0))
                .py(px(9.0))
                .rounded(px(8.0))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_between()
                .bg(if active {
                    palette.accent_soft
                } else {
                    gpui::transparent_black()
                })
                .hover(move |s| {
                    s.bg(if active {
                        palette.accent_soft
                    } else {
                        palette.surface_hover
                    })
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_tab(tab, cx);
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(div().text_sm().child(icon))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if active {
                                    palette.accent
                                } else {
                                    palette.text_secondary
                                })
                                .child(label),
                        ),
                )
                .children(badge.map(|b| {
                    div()
                        .px(px(6.0))
                        .py(px(1.0))
                        .rounded(px(999.0))
                        .bg(if active {
                            palette.accent
                        } else {
                            palette.surface_elevated
                        })
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if active {
                            palette.accent_fg
                        } else {
                            palette.text_muted
                        })
                        .child(b)
                }))
        };

        let dm_badge = (!self.contacts.is_empty()).then(|| self.contacts.len().to_string());
        let ch_badge = (!self.channels.is_empty()).then(|| self.channels.len().to_string());
        let theme_icon = match self.theme_config.mode {
            ThemeMode::Dark => "☀ Light Mode",
            ThemeMode::Light => "☾ Dark Mode",
        };

        div()
            .w(px(208.0))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .justify_between()
            .bg(palette.rail_bg)
            .border_r_1()
            .border_color(palette.border)
            .p(px(14.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(18.0))
                    // Brand Header
                    .child(
                        div()
                            .px(px(8.0))
                            .pt(px(4.0))
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .size(px(10.0))
                                            .rounded(px(999.0))
                                            .bg(palette.accent),
                                    )
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(palette.text_primary)
                                            .child("Streuen"),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.text_muted)
                                    .child("Decentralized P2P Chat"),
                            ),
                    )
                    // Primary Navigation
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(nav_item("nav-home", ActiveTab::Home, "⌂", "Home", None, cx))
                            .child(nav_item(
                                "nav-dm",
                                ActiveTab::DirectMessages,
                                "✉",
                                "Messages",
                                dm_badge,
                                cx,
                            ))
                            .child(nav_item(
                                "nav-channels",
                                ActiveTab::Channels,
                                "#",
                                "Channels",
                                ch_badge,
                                cx,
                            ))
                            .child(nav_item(
                                "nav-settings",
                                ActiveTab::Settings,
                                "⚙",
                                "Settings",
                                None,
                                cx,
                            ))
                            .child(nav_item("nav-help", ActiveTab::Help, "?", "Help", None, cx)),
                    ),
            )
            // Bottom Identity & Theme Controls
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .pt(px(12.0))
                    .border_t_1()
                    .border_color(palette.border)
                    .child(
                        div()
                            .id("rail-theme-toggle")
                            .w_full()
                            .px(px(10.0))
                            .py(px(7.0))
                            .rounded(px(8.0))
                            .cursor_pointer()
                            .bg(palette.surface_bg)
                            .border_1()
                            .border_color(palette.border)
                            .hover(move |s| s.bg(palette.surface_hover))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.text_primary)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_theme_mode(cx);
                            }))
                            .child(theme_icon),
                    )
                    .child(
                        div()
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded(px(8.0))
                            .bg(palette.surface_bg)
                            .border_1()
                            .border_color(palette.border)
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(palette.text_primary)
                                            .truncate()
                                            .child(self.display_name.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .child(
                                                div()
                                                    .size(px(7.0))
                                                    .rounded(px(999.0))
                                                    .bg(if self.connected_peers > 0 {
                                                        palette.success
                                                    } else {
                                                        palette.text_muted
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(palette.text_muted)
                                                    .child(format!("{}p", self.connected_peers)),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.text_muted)
                                    .child(self.local_user_id.short()),
                            ),
                    ),
            )
    }

    pub(super) fn render_global_call_bar(
        &self,
        call: &ActiveCallSnapshot,
        palette: ThemePalette,
        cx: &mut Context<Self>,
    ) -> Div {
        let bar_accent = if call.local_muted || call.local_deafened {
            palette.danger
        } else {
            palette.success
        };

        div()
            .w_full()
            .px(px(16.0))
            .py(px(8.0))
            .bg(palette.surface_elevated)
            .border_b_1()
            .border_color(bar_accent)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded(px(999.0))
                            .bg(palette.success)
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(palette.success_fg)
                            .child("● LIVE CALL"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child(format!(
                                "{}{} ({} in call)",
                                call.channel_kind.icon(),
                                call.channel_name,
                                call.participants.len()
                            )),
                    )
                    .child(vu_meter_bar(
                        call.local_audio_level,
                        call.local_speaking && !call.local_muted,
                        call.local_muted,
                        px(72.0),
                        palette,
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        icon_button(
                            "global-call-mute",
                            if call.local_muted {
                                IconKind::MicOff
                            } else {
                                IconKind::Mic
                            },
                            if call.local_muted { "Unmute" } else { "Mute" },
                            if call.local_muted {
                                IconButtonStyle::danger_active(palette)
                            } else {
                                IconButtonStyle::surface(palette.surface_bg, palette)
                            },
                            palette,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_mute(cx))),
                    )
                    .child(
                        icon_button(
                            "global-call-deafen",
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
                                IconButtonStyle::danger_active(palette)
                            } else {
                                IconButtonStyle::surface(palette.surface_bg, palette)
                            },
                            palette,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_deafen(cx))),
                    )
                    .children(call.channel_kind.supports_video().then(|| {
                        icon_button(
                            "global-call-video",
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
                                IconButtonStyle::surface(palette.surface_bg, palette)
                            } else {
                                IconButtonStyle::danger_active(palette)
                            },
                            palette,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_video(cx)))
                    }))
                    .child(
                        icon_button(
                            "global-call-screen-share",
                            IconKind::ScreenShare,
                            if call.local_screen_sharing {
                                "Stop Sharing"
                            } else {
                                "Share Screen"
                            },
                            if call.local_screen_sharing {
                                IconButtonStyle::accent_active(palette)
                            } else {
                                IconButtonStyle::surface(palette.surface_bg, palette)
                            },
                            palette,
                        )
                        .on_click(cx.listener({
                            let sharing = call.local_screen_sharing;
                            move |this, _, _, cx| {
                                if sharing {
                                    this.stop_screen_share(cx);
                                } else {
                                    this.open_screen_share_modal(cx);
                                }
                            }
                        })),
                    )
                    .child(
                        icon_button(
                            "global-call-popout",
                            IconKind::PopOut,
                            if self.is_call_popped_out() {
                                "Focus Window"
                            } else {
                                "Pop Out"
                            },
                            if self.is_call_popped_out() {
                                IconButtonStyle::accent_active(palette)
                            } else {
                                IconButtonStyle::surface(palette.surface_bg, palette)
                            },
                            palette,
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.pop_out_call(window, cx))),
                    )
                    .children(self.is_call_popped_out().then(|| {
                        pill_button(
                            "global-call-dock",
                            "↙ Dock",
                            palette.surface_bg,
                            palette.text_primary,
                            palette.border,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.dock_call_window(cx)))
                    }))
                    .child(
                        danger_button("global-call-drop", "✕ Drop", palette)
                            .on_click(cx.listener(|this, _, _, cx| this.drop_call(cx))),
                    ),
            )
    }

    pub(super) fn render_status_bar(
        &self,
        palette: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .w_full()
            .px(px(16.0))
            .py(px(6.0))
            .bg(palette.rail_bg)
            .border_t_1()
            .border_color(palette.border)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .text_xs()
                    .text_color(palette.text_secondary)
                    .truncate()
                    .child(self.status_message.clone()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .flex_shrink_0()
                    .child(
                        div()
                            .id("status-theme-pill")
                            .cursor_pointer()
                            .text_xs()
                            .text_color(palette.text_muted)
                            .hover(move |s| s.text_color(palette.accent))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings_section = SettingsSection::Appearance;
                                this.select_tab(ActiveTab::Settings, cx);
                            }))
                            .child(format!(
                                "{} · {} · {}",
                                self.theme_config.mode.label(),
                                self.theme_config.accent.label(),
                                self.theme_config.surface.label()
                            )),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.text_muted)
                            .child(format!("{} peer(s)", self.connected_peers)),
                    ),
            )
    }
}
