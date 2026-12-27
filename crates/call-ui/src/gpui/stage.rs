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
        let success = hsla(theme.success);
        let success_fg = hsla(theme.success_fg);
        let warning = hsla(theme.warning);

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
            grid
        };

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
            .child(self.render_participant_rows(call, theme));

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
    ) -> Stateful<Div> {
        let input_bg = hsla(theme.input_bg);
        let stage_bg = hsla(theme.stage_bg);
        let border = hsla(theme.border);
        let text_primary = hsla(theme.text_primary);
        let text_muted = hsla(theme.text_muted);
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
            let badges = format_participant_badges(p);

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
                    )),
            );
        }

        list
    }
}
