use std::sync::Arc;

use gpui::{Context, FontWeight, ObjectFit, RenderImage, div, img, prelude::*, px};
use streuen_call_ui::{format_call_telemetry, format_participant_badges};
use streuen_chat::ActiveCallSnapshot;
use streuen_storage::ChannelInfo;

use crate::app::{ActiveTab, SettingsSection, StreuenApp};
use crate::theme::ThemePalette;
use crate::views::{danger_button, pill_button, secondary_button, vu_meter_bar};

impl StreuenApp {
    pub(super) fn render_call_stage(
        &self,
        ch: &ChannelInfo,
        palette: ThemePalette,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let in_this_call = self.is_in_selected_call();
        let join_id = ch.conversation_id.clone();

        if !in_this_call {
            let callers = self
                .call_participants
                .get(&ch.conversation_id)
                .map(|v| v.as_slice())
                .unwrap_or(&[]);

            let summary = if callers.is_empty() {
                "No one is currently in this call.".to_string()
            } else {
                let names: Vec<String> = callers
                    .iter()
                    .map(|p| self.resolve_name(&p.user_id))
                    .collect();
                format!("● {} in call: {}", callers.len(), names.join(", "))
            };

            return div()
                .mx(px(16.0))
                .mt(px(14.0))
                .p(px(14.0))
                .rounded(px(12.0))
                .bg(palette.surface_bg)
                .border_1()
                .border_color(palette.border)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child(format!(
                                    "{} {} Channel — Ready to Join",
                                    ch.kind.icon(),
                                    ch.kind.label()
                                )),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(if callers.is_empty() {
                                    palette.text_muted
                                } else {
                                    palette.success
                                })
                                .child(summary),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            pill_button(
                                "stage-join-call",
                                "Join Call",
                                palette.success,
                                palette.success_fg,
                                gpui::transparent_black(),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.join_call(join_id.clone(), cx);
                            })),
                        )
                        .child(
                            secondary_button(
                                "stage-device-settings",
                                "Audio/Video Settings",
                                palette,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings_section = SettingsSection::MediaDevices;
                                this.select_tab(ActiveTab::Settings, cx);
                            })),
                        ),
                );
        }

        // Active live call stage
        let Some(ref call) = self.active_call else {
            return div();
        };

        let popped_out = self.is_call_popped_out();
        let video_feeds = if popped_out {
            Vec::new()
        } else {
            self.collect_call_video_feeds(call)
        };

        let mut roster_el = div().flex().flex_col().gap(px(6.0));
        for (p_idx, p) in call.participants.iter().enumerate() {
            let name = self.resolve_name(&p.user_id);
            let is_me = p.user_id == self.local_user_id;
            let badges = format_participant_badges(p);
            let watching = call.watched_screen_shares.contains(&p.user_id);
            let share_label = p.screen_share_label.clone();
            let p_uid = p.user_id.clone();

            roster_el = roster_el.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .px(px(10.0))
                    .py(px(5.0))
                    .rounded(px(6.0))
                    .bg(palette.input_bg)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .min_w_0()
                            .child(
                                div()
                                    .size(px(8.0))
                                    .rounded(px(999.0))
                                    .bg(if p.speaking && !p.muted {
                                        palette.success
                                    } else {
                                        palette.text_muted
                                    }),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if is_me {
                                        palette.success
                                    } else {
                                        palette.text_primary
                                    })
                                    .child(name),
                            )
                            .children(p.screen_sharing.then(|| {
                                let lbl = share_label
                                    .as_deref()
                                    .filter(|s| !s.trim().is_empty())
                                    .unwrap_or("Screen");
                                let aud = if p.screen_share_audio { " 🔊" } else { "" };
                                div()
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded(px(999.0))
                                    .bg(palette.accent_soft)
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(palette.accent)
                                    .truncate()
                                    .child(format!("🖥 Sharing: {lbl}{aud}"))
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .children((p.screen_sharing && !is_me).then(|| {
                                let uid_click = p_uid.clone();
                                pill_button(
                                    ("stage-watch-screen", p_idx),
                                    if watching { "Stop Watching" } else { "Watch Screen" },
                                    if watching {
                                        palette.surface_elevated
                                    } else {
                                        palette.accent
                                    },
                                    if watching {
                                        palette.text_primary
                                    } else {
                                        palette.accent_fg
                                    },
                                    palette.border,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if watching {
                                        this.stop_watching_screen_share(&uid_click, cx);
                                    } else {
                                        this.watch_screen_share(uid_click.clone(), cx);
                                    }
                                }))
                            }))
                            .child(vu_meter_bar(
                                p.audio_level,
                                p.speaking && !p.muted,
                                p.muted,
                                px(64.0),
                                palette,
                            ))
                            .child(div().text_xs().child(badges)),
                    ),
            );
        }

        let popped_out_notice = popped_out.then(|| {
            div()
                .px(px(12.0))
                .py(px(10.0))
                .rounded(px(8.0))
                .bg(palette.accent_soft)
                .border_1()
                .border_color(palette.accent)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text_primary)
                        .child("↗ Call is open in a popped-out window."),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            pill_button(
                                "stage-popout-focus",
                                "Focus Window",
                                palette.accent,
                                palette.accent_fg,
                                gpui::transparent_black(),
                            )
                            .on_click(
                                cx.listener(|this, _, window, cx| this.pop_out_call(window, cx)),
                            ),
                        )
                        .child(
                            secondary_button("stage-popout-dock", "Dock Here", palette)
                                .on_click(cx.listener(|this, _, _, cx| this.dock_call_window(cx))),
                        ),
                )
        });

        // Inline watched screen-share tiles (rendered like camera tiles, with Pop Out & Fullscreen options)
        let screen_grid_el = if popped_out {
            None
        } else {
            self.render_inline_screen_share_tiles(call, palette, cx)
        };

        let video_grid_el = (!video_feeds.is_empty()).then(|| {
            let mut grid = div().flex().flex_row().gap(px(10.0)).flex_wrap();
            for (label, render_img) in video_feeds {
                grid = grid.child(
                    div()
                        .flex_1()
                        .min_w(px(280.0))
                        .rounded(px(10.0))
                        .bg(palette.rail_bg)
                        .border_1()
                        .border_color(palette.border)
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .w_full()
                                .h(px(210.0))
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
                                .px(px(10.0))
                                .py(px(4.0))
                                .bg(palette.surface_elevated)
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.text_primary)
                                .child(format!("📹 {label}")),
                        ),
                );
            }
            grid
        });

        div()
            .mx(px(16.0))
            .mt(px(14.0))
            .p(px(14.0))
            .rounded(px(12.0))
            .bg(palette.surface_bg)
            .border_1()
            .border_color(palette.success)
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .px(px(8.0))
                                    .py(px(2.0))
                                    .rounded(px(999.0))
                                    .bg(palette.success)
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(palette.success_fg)
                                    .child(format!(
                                        "● LIVE {} CALL",
                                        call.channel_kind.label().to_uppercase()
                                    )),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.text_muted)
                                    .child("🔒 PQ-E2EE"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                pill_button(
                                    "stage-mute",
                                    if call.local_muted { "Unmute" } else { "Mute" },
                                    if call.local_muted {
                                        palette.warning
                                    } else {
                                        palette.surface_elevated
                                    },
                                    if call.local_muted {
                                        palette.warning_fg
                                    } else {
                                        palette.text_primary
                                    },
                                    palette.border,
                                )
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_mute(cx))),
                            )
                            .child(
                                pill_button(
                                    "stage-deafen",
                                    if call.local_deafened {
                                        "Undeafen"
                                    } else {
                                        "Deafen"
                                    },
                                    if call.local_deafened {
                                        palette.warning
                                    } else {
                                        palette.surface_elevated
                                    },
                                    if call.local_deafened {
                                        palette.warning_fg
                                    } else {
                                        palette.text_primary
                                    },
                                    palette.border,
                                )
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_deafen(cx))),
                            )
                            .children(call.channel_kind.supports_video().then(|| {
                                pill_button(
                                    "stage-video",
                                    if call.local_video_enabled {
                                        "Cam On"
                                    } else {
                                        "Cam Off"
                                    },
                                    if call.local_video_enabled {
                                        palette.success
                                    } else {
                                        palette.surface_elevated
                                    },
                                    if call.local_video_enabled {
                                        palette.success_fg
                                    } else {
                                        palette.text_primary
                                    },
                                    palette.border,
                                )
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_video(cx)))
                            }))
                            .child(
                                pill_button(
                                    "stage-screen-share",
                                    if call.local_screen_sharing {
                                        "🖥 Stop Share"
                                    } else {
                                        "🖥 Share Screen"
                                    },
                                    if call.local_screen_sharing {
                                        palette.accent
                                    } else {
                                        palette.surface_elevated
                                    },
                                    if call.local_screen_sharing {
                                        palette.accent_fg
                                    } else {
                                        palette.text_primary
                                    },
                                    palette.border,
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
                                pill_button(
                                    "stage-popout",
                                    if popped_out {
                                        "↗ Focus Window"
                                    } else {
                                        "↗ Pop Out"
                                    },
                                    if popped_out {
                                        palette.accent
                                    } else {
                                        palette.surface_elevated
                                    },
                                    if popped_out {
                                        palette.accent_fg
                                    } else {
                                        palette.text_primary
                                    },
                                    palette.border,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.pop_out_call(window, cx)
                                })),
                            )
                            .children(popped_out.then(|| {
                                pill_button(
                                    "stage-dock",
                                    "↙ Dock",
                                    palette.surface_elevated,
                                    palette.text_primary,
                                    palette.border,
                                )
                                .on_click(cx.listener(|this, _, _, cx| this.dock_call_window(cx)))
                            }))
                            .child(
                                danger_button("stage-drop", "Drop", palette)
                                    .on_click(cx.listener(|this, _, _, cx| this.drop_call(cx))),
                            ),
                    ),
            )
            .children(popped_out_notice)
            .children(screen_grid_el)
            .children(video_grid_el)
            .child(roster_el)
            .child(
                div()
                    .text_xs()
                    .text_color(palette.text_muted)
                    .child(format_call_telemetry(call)),
            )
    }

    fn render_inline_screen_share_tiles(
        &self,
        call: &ActiveCallSnapshot,
        palette: ThemePalette,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let mut tiles: Vec<gpui::Div> = Vec::new();

        // 1. Watched remote screen shares
        for (s_idx, uid) in call.watched_screen_shares.iter().enumerate() {
            let participant = call
                .participants
                .iter()
                .find(|p| &p.user_id == uid && p.screen_sharing);
            let name = self.resolve_name(uid);
            let label = participant
                .and_then(|p| p.screen_share_label.as_deref())
                .filter(|s| !s.trim().is_empty())
                .map(|s| format!("{name} — {s}"))
                .unwrap_or_else(|| format!("{name}'s Screen"));
            let has_audio = participant.is_some_and(|p| p.screen_share_audio);
            let audio_muted = call.muted_screen_audio.contains(uid);
            let is_own_window = self.is_screen_share_popped_out(uid);
            let render_img = self.call_video_cache.remote_screen_images.get(uid).cloned();

            let uid_aud = uid.clone();
            let uid_pop = uid.clone();
            let uid_dock = uid.clone();
            let uid_fs = uid.clone();
            let uid_stop = uid.clone();

            let body = if is_own_window {
                div()
                    .w_full()
                    .h(px(140.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.text_secondary)
                            .child("↗ Open in its own screen-share window"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                pill_button(
                                    ("stage-ss-focus", s_idx),
                                    "Focus Window",
                                    palette.accent,
                                    palette.accent_fg,
                                    gpui::transparent_black(),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.pop_out_screen_share(uid_pop.clone(), Some(window), cx);
                                })),
                            )
                            .child(
                                secondary_button(
                                    ("stage-ss-dock", s_idx),
                                    "Dock Here",
                                    palette,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.dock_screen_share_window(&uid_dock, cx);
                                })),
                            ),
                    )
            } else if let Some(img_arc) = render_img {
                div()
                    .w_full()
                    .h(px(260.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        img(img_arc)
                            .w_full()
                            .h_full()
                            .object_fit(ObjectFit::Contain),
                    )
            } else {
                div()
                    .w_full()
                    .h(px(200.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(palette.text_muted)
                    .child("🖥 Waiting for screen share frames...")
            };

            let uid_pop_bar = uid.clone();
            tiles.push(
                div()
                    .flex_1()
                    .min_w(px(360.0))
                    .rounded(px(10.0))
                    .bg(palette.rail_bg)
                    .border_2()
                    .border_color(palette.accent)
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(body)
                    .child(
                        div()
                            .px(px(10.0))
                            .py(px(6.0))
                            .bg(palette.surface_elevated)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .truncate()
                                    .child(format!("🖥 {label}")),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .children(has_audio.then(|| {
                                        pill_button(
                                            ("stage-ss-aud", s_idx),
                                            if audio_muted { "🔇" } else { "🔊" },
                                            if audio_muted {
                                                palette.warning
                                            } else {
                                                palette.surface_bg
                                            },
                                            if audio_muted {
                                                palette.warning_fg
                                            } else {
                                                palette.text_primary
                                            },
                                            palette.border,
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.toggle_screen_share_audio_mute(&uid_aud, cx);
                                        }))
                                    }))
                                    .child(
                                        pill_button(
                                            ("stage-ss-pop", s_idx),
                                            if is_own_window { "↗ Focus" } else { "↗ Window" },
                                            palette.surface_bg,
                                            palette.text_primary,
                                            palette.border,
                                        )
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.pop_out_screen_share(
                                                uid_pop_bar.clone(),
                                                Some(window),
                                                cx,
                                            );
                                        })),
                                    )
                                    .child(
                                        pill_button(
                                            ("stage-ss-fs", s_idx),
                                            "⛶ Fullscreen",
                                            palette.surface_bg,
                                            palette.text_primary,
                                            palette.border,
                                        )
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.enter_fullscreen_screen_share(
                                                uid_fs.clone(),
                                                window,
                                                cx,
                                            );
                                        })),
                                    )
                                    .child(
                                        danger_button(
                                            ("stage-ss-stop", s_idx),
                                            "✕",
                                            palette,
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.stop_watching_screen_share(&uid_stop, cx);
                                        })),
                                    ),
                            ),
                    ),
            );
        }

        // 2. Local user's own active screen-share preview (collapsible)
        if call.local_screen_sharing {
            let lbl = call
                .local_screen_share_label
                .as_deref()
                .unwrap_or("Your Screen");
            let aud_tag = if call.local_screen_share_audio {
                " · 🔊 App Audio"
            } else {
                ""
            };
            let me_uid = self.local_user_id.clone();
            let me_fs = me_uid.clone();
            let me_pop = me_uid.clone();

            let preview_body = if self.show_local_screen_preview {
                if let Some(ref img_arc) = self.call_video_cache.local_screen_image {
                    div()
                        .w_full()
                        .h(px(210.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            img(img_arc.clone())
                                .w_full()
                                .h_full()
                                .object_fit(ObjectFit::Contain),
                        )
                } else {
                    div()
                        .w_full()
                        .h(px(120.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_xs()
                        .text_color(palette.text_muted)
                        .child(call.screen_share_status.clone())
                }
            } else {
                div()
                    .w_full()
                    .py(px(10.0))
                    .px(px(12.0))
                    .text_xs()
                    .text_color(palette.text_muted)
                    .child("Local screen preview hidden (still sharing to watchers).")
            };

            tiles.push(
                div()
                    .flex_1()
                    .min_w(px(320.0))
                    .rounded(px(10.0))
                    .bg(palette.rail_bg)
                    .border_2()
                    .border_color(palette.success)
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(preview_body)
                    .child(
                        div()
                            .px(px(10.0))
                            .py(px(6.0))
                            .bg(palette.surface_elevated)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .truncate()
                                    .child(format!("🖥 You — {lbl}{aud_tag}")),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        pill_button(
                                            "stage-local-ss-toggle-preview",
                                            if self.show_local_screen_preview {
                                                "Hide Preview"
                                            } else {
                                                "Show Preview"
                                            },
                                            palette.surface_bg,
                                            palette.text_primary,
                                            palette.border,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_local_screen_preview =
                                                !this.show_local_screen_preview;
                                            cx.notify();
                                        })),
                                    )
                                    .child(
                                        pill_button(
                                            "stage-local-ss-pop",
                                            "↗ Window",
                                            palette.surface_bg,
                                            palette.text_primary,
                                            palette.border,
                                        )
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.pop_out_screen_share(
                                                me_pop.clone(),
                                                Some(window),
                                                cx,
                                            );
                                        })),
                                    )
                                    .child(
                                        pill_button(
                                            "stage-local-ss-fs",
                                            "⛶ Fullscreen",
                                            palette.surface_bg,
                                            palette.text_primary,
                                            palette.border,
                                        )
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.enter_fullscreen_screen_share(
                                                me_fs.clone(),
                                                window,
                                                cx,
                                            );
                                        })),
                                    )
                                    .child(
                                        danger_button(
                                            "stage-local-ss-stop",
                                            "Stop Sharing",
                                            palette,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.stop_screen_share(cx);
                                        })),
                                    ),
                            ),
                    ),
            );
        }

        if tiles.is_empty() {
            return None;
        }
        let mut grid = div().flex().flex_row().gap(px(10.0)).flex_wrap();
        for tile in tiles {
            grid = grid.child(tile);
        }
        Some(grid)
    }

    fn collect_call_video_feeds(&self, call: &ActiveCallSnapshot) -> Vec<(String, Arc<RenderImage>)> {
        let mut feeds = Vec::new();
        for (uid, img_arc) in &self.call_video_cache.remote_images {
            feeds.push((self.resolve_name(uid), img_arc.clone()));
        }
        if call.channel_kind.supports_video()
            && let Some(ref local_img) = self.call_video_cache.local_image
        {
            feeds.push(("You (Preview)".to_string(), local_img.clone()));
        }
        feeds
    }
}
