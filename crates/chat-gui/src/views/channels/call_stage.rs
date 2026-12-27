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
        for p in &call.participants {
            let name = self.resolve_name(&p.user_id);
            let is_me = p.user_id == self.local_user_id;
            let badges = format_participant_badges(p);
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
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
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
            .children(video_grid_el)
            .child(roster_el)
            .child(
                div()
                    .text_xs()
                    .text_color(palette.text_muted)
                    .child(format_call_telemetry(call)),
            )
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
