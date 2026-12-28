//! Video tile grid, voice avatar stage, and participant roster rendering for [`GpuiCallWindowView`].

use std::sync::Arc;

use gpui::{Context, Div, FontWeight, ObjectFit, RenderImage, Stateful, div, img, prelude::*, px};
use streuen_chat::ActiveCallSnapshot;

use super::chrome::{action_pill, hsla, vu_meter};
use super::view::GpuiCallWindowView;
use crate::{CallCommand, CallWindowTheme, format_participant_badges};

impl GpuiCallWindowView {
    pub(super) fn render_video_stage(
        &self,
        call: &ActiveCallSnapshot,
        theme: CallWindowTheme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let stage_bg = hsla(theme.stage_bg);
        let surface_bg = hsla(theme.surface_bg);
        let surface_elevated = hsla(theme.surface_elevated);
        let border = hsla(theme.border);
        let text_primary = hsla(theme.text_primary);
        let text_secondary = hsla(theme.text_secondary);
        let text_muted = hsla(theme.text_muted);
        let accent = hsla(theme.accent);
        let accent_fg = hsla(theme.accent_fg);
        let success = hsla(theme.success);
        let success_fg = hsla(theme.success_fg);
        let warning = hsla(theme.warning);
        let warning_fg = hsla(theme.warning_fg);
        let danger = hsla(theme.danger);
        let danger_fg = hsla(theme.danger_fg);

        // 1. Collect watched remote screen shares (and local screen share preview)
        let mut screen_tiles: Vec<gpui::Div> = Vec::new();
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
            let render_img = self.video_textures.remote_screen_images.get(uid).cloned();
            let uid_audio = uid.clone();
            let uid_pop = uid.clone();
            let uid_stop = uid.clone();

            let screen_body = if let Some(img_arc) = render_img {
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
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
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(text_muted)
                    .child("🖥 Connecting to screen share...")
            };

            screen_tiles.push(
                div()
                    .flex_1()
                    .min_w(px(420.0))
                    .min_h(px(280.0))
                    .rounded(px(12.0))
                    .bg(stage_bg)
                    .border_2()
                    .border_color(accent)
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(screen_body)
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
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(text_primary)
                                            .truncate()
                                            .child(format!("🖥 {label}")),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .children(has_audio.then(|| {
                                        action_pill(
                                            ("call-win-screen-audio", s_idx),
                                            if audio_muted { "🔇" } else { "🔊" },
                                            if audio_muted { warning } else { surface_bg },
                                            if audio_muted { warning_fg } else { text_primary },
                                            border,
                                        )
                                        .on_click(cx.listener(move |this, _, _, _| {
                                            this.commands.send(CallCommand::ToggleScreenAudioMute(
                                                uid_audio.clone(),
                                            ));
                                        }))
                                    }))
                                    .child(
                                        action_pill(
                                            ("call-win-screen-pop", s_idx),
                                            "↗",
                                            surface_bg,
                                            text_primary,
                                            border,
                                        )
                                        .on_click(cx.listener(move |this, _, _, _| {
                                            this.commands.send(CallCommand::PopOutScreenShare(
                                                uid_pop.clone(),
                                            ));
                                        })),
                                    )
                                    .child(
                                        action_pill(
                                            ("call-win-screen-stop", s_idx),
                                            "✕",
                                            danger,
                                            danger_fg,
                                            gpui::transparent_black(),
                                        )
                                        .on_click(cx.listener(move |this, _, _, _| {
                                            this.commands.send(
                                                CallCommand::StopWatchingScreenShare(
                                                    uid_stop.clone(),
                                                ),
                                            );
                                        })),
                                    ),
                            ),
                    ),
            );
        }

        if call.local_screen_sharing
            && let Some(ref local_screen_img) = self.video_textures.local_screen_image
        {
            let lbl = call
                .local_screen_share_label
                .as_deref()
                .unwrap_or("Your Screen");
            screen_tiles.push(
                div()
                    .flex_1()
                    .min_w(px(360.0))
                    .min_h(px(240.0))
                    .rounded(px(12.0))
                    .bg(stage_bg)
                    .border_2()
                    .border_color(success)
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
                                img(local_screen_img.clone())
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
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(text_primary)
                                    .truncate()
                                    .child(format!(
                                        "🖥 You — {lbl}{}",
                                        if call.local_screen_share_audio {
                                            " (🔊 App Audio)"
                                        } else {
                                            ""
                                        }
                                    )),
                            )
                            .child(
                                action_pill(
                                    "call-win-stop-local-screen",
                                    "Stop Sharing",
                                    danger,
                                    danger_fg,
                                    gpui::transparent_black(),
                                )
                                .on_click(cx.listener(|this, _, _, _| {
                                    this.commands.send(CallCommand::StopScreenShare);
                                })),
                            ),
                    ),
            );
        }

        // 2. Collect camera video feeds
        let mut feeds: Vec<(String, bool, bool, Arc<RenderImage>)> = Vec::new();
        for (uid, img_arc) in &self.video_textures.remote_images {
            let participant = call.participants.iter().find(|p| &p.user_id == uid);
            let speaking = participant.is_some_and(|p| p.speaking && !p.muted);
            let muted = participant.is_some_and(|p| p.muted);
            feeds.push((self.resolve_name(uid), speaking, muted, img_arc.clone()));
        }
        if let Some(ref local_img) = self.video_textures.local_image {
            feeds.push((
                "You (Preview)".to_string(),
                call.local_speaking && !call.local_muted,
                call.local_muted,
                local_img.clone(),
            ));
        }

        let active_remote_sharers: Vec<_> = call
            .participants
            .iter()
            .filter(|p| p.user_id != self.local_user_id && p.screen_sharing)
            .collect();

        let video_area = if screen_tiles.is_empty() && feeds.is_empty() {
            let mut empty = div()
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
                        .child(if !active_remote_sharers.is_empty() {
                            "🖥 Screen share active — click Watch to view"
                        } else if call.channel_kind.supports_video() && call.local_video_enabled {
                            "📹 Starting video stream..."
                        } else if call.channel_kind.supports_video() {
                            "📹 Camera is turned off"
                        } else {
                            "🖥 Screen Share Ready"
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(text_muted)
                        .child(if !active_remote_sharers.is_empty() {
                            "Select a screen share below or in the participant sidebar to watch."
                                .to_string()
                        } else if call.channel_kind.supports_video() && call.local_video_enabled {
                            call.video_engine_status.clone()
                        } else {
                            "Share your screen or wait for a participant to share video or screen."
                                .to_string()
                        }),
                );

            if !active_remote_sharers.is_empty() {
                let mut btns = div().flex().flex_row().flex_wrap().gap(px(8.0));
                for (sh_idx, sharer) in active_remote_sharers.iter().enumerate() {
                    let uid = sharer.user_id.clone();
                    let name = self.resolve_name(&uid);
                    let lbl = sharer
                        .screen_share_label
                        .as_deref()
                        .map(|s| format!("🖥 Watch {name} — {s}"))
                        .unwrap_or_else(|| format!("🖥 Watch {name}"));
                    btns = btns.child(
                        action_pill(
                            ("call-win-watch-empty", sh_idx),
                            lbl,
                            accent,
                            accent_fg,
                            gpui::transparent_black(),
                        )
                        .on_click(cx.listener(move |this, _, _, _| {
                            this.commands.send(CallCommand::WatchScreenShare(uid.clone()));
                        })),
                    );
                }
                empty = empty.child(btns);
            } else if call.channel_kind.supports_video() && !call.local_video_enabled {
                empty = empty.child(
                    action_pill(
                        "call-win-enable-cam-empty",
                        "📹 Turn Camera On",
                        success,
                        success_fg,
                        gpui::transparent_black(),
                    )
                    .on_click(cx.listener(|this, _, _, _| {
                        this.commands.send(CallCommand::ToggleVideo);
                    })),
                );
            }
            empty
        } else {
            let mut stage_col = div()
                .flex_1()
                .h_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(12.0));

            if !screen_tiles.is_empty() {
                let mut screen_row = div()
                    .flex_1()
                    .min_h(px(240.0))
                    .w_full()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(12.0));
                for tile in screen_tiles {
                    screen_row = screen_row.child(tile);
                }
                stage_col = stage_col.child(screen_row);
            }

            if !feeds.is_empty() {
                let compact_cams = !call.watched_screen_shares.is_empty() || call.local_screen_sharing;
                let mut grid = div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(12.0));
                if !compact_cams {
                    grid = grid.flex_1().h_full();
                }

                for (label, speaking, muted, render_img) in feeds {
                    let mut tile = div()
                        .flex_1()
                        .min_w(px(if compact_cams { 200.0 } else { 300.0 }))
                        .min_h(px(if compact_cams { 140.0 } else { 220.0 }))
                        .rounded(px(12.0))
                        .bg(stage_bg)
                        .border_2()
                        .border_color(if speaking { success } else { border })
                        .overflow_hidden()
                        .flex()
                        .flex_col();
                    if compact_cams {
                        tile = tile.max_h(px(180.0));
                    }
                    grid = grid.child(
                        tile.child(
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
                                                .bg(if speaking { success } else { text_muted }),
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
                                    div().text_xs().text_color(warning).child("🔇 Muted")
                                })),
                        ),
                    );
                }
                stage_col = stage_col.child(grid);
            }
            stage_col
        };

        let roster_sidebar = div()
            .w(px(250.0))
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
            .child(self.render_participant_rows(call, theme, cx));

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
    }

    pub(super) fn render_voice_stage(
        &self,
        call: &ActiveCallSnapshot,
        theme: CallWindowTheme,
    ) -> Stateful<Div> {
        let surface_bg = hsla(theme.surface_bg);
        let surface_elevated = hsla(theme.surface_elevated);
        let input_bg = hsla(theme.input_bg);
        let border = hsla(theme.border);
        let text_primary = hsla(theme.text_primary);
        let text_muted = hsla(theme.text_muted);
        let accent = hsla(theme.accent);
        let success = hsla(theme.success);
        let success_fg = hsla(theme.success_fg);
        let warning = hsla(theme.warning);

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
                        theme,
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
            .bg(hsla(theme.stage_bg))
            .flex()
            .items_center()
            .justify_center()
            .child(cards)
    }

    fn render_participant_rows(
        &self,
        call: &ActiveCallSnapshot,
        theme: CallWindowTheme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let input_bg = hsla(theme.input_bg);
        let stage_bg = hsla(theme.stage_bg);
        let surface_elevated = hsla(theme.surface_elevated);
        let border = hsla(theme.border);
        let text_primary = hsla(theme.text_primary);
        let text_muted = hsla(theme.text_muted);
        let accent = hsla(theme.accent);
        let accent_fg = hsla(theme.accent_fg);
        let success = hsla(theme.success);

        let mut list = div()
            .id("call-win-roster-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(6.0));

        for (p_idx, p) in call.participants.iter().enumerate() {
            let name = self.resolve_name(&p.user_id);
            let is_me = p.user_id == self.local_user_id;
            let speaking = p.speaking && !p.muted;
            let badges = format_participant_badges(p);
            let watching = call.watched_screen_shares.contains(&p.user_id);
            let share_label = p.screen_share_label.clone();
            let uid_for_btn = p.user_id.clone();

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
                        stage_bg,
                        theme,
                    ))
                    .children((p.screen_sharing && !is_me).then(|| {
                        let lbl = share_label
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .map(|s| format!("🖥 {s}"))
                            .unwrap_or_else(|| "🖥 Sharing screen".to_string());
                        div()
                            .pt(px(2.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(accent)
                                    .truncate()
                                    .child(lbl),
                            )
                            .child(
                                action_pill(
                                    ("call-win-roster-watch", p_idx),
                                    if watching { "Viewing" } else { "Watch" },
                                    if watching {
                                        surface_elevated
                                    } else {
                                        accent
                                    },
                                    if watching {
                                        text_primary
                                    } else {
                                        accent_fg
                                    },
                                    border,
                                )
                                .on_click(cx.listener(move |this, _, _, _| {
                                    if watching {
                                        this.commands.send(CallCommand::StopWatchingScreenShare(
                                            uid_for_btn.clone(),
                                        ));
                                    } else {
                                        this.commands.send(CallCommand::WatchScreenShare(
                                            uid_for_btn.clone(),
                                        ));
                                    }
                                })),
                            )
                    })),
            );
        }

        list
    }
}
