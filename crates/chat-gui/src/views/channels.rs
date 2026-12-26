use std::collections::HashSet;
use std::sync::Arc;

use gpui::{Context, FontWeight, ObjectFit, RenderImage, div, img, prelude::*, px};
use streuen_chat::ActiveCallSnapshot;
use streuen_storage::{ChannelInfo, UserId};

use crate::app::{ActiveTab, SettingsSection, StreuenApp};
use crate::theme::ThemePalette;
use crate::views::{danger_button, pill_button, primary_button, secondary_button, vu_meter_bar};

impl StreuenApp {
    pub(crate) fn render_channels(
        &self,
        palette: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected_channel = self.selected_channel().cloned();
        let current_messages = selected_channel
            .as_ref()
            .and_then(|ch| self.channel_messages.get(&ch.conversation_id))
            .map(|v| v.as_slice())
            .unwrap_or(&[]);
        let current_members = selected_channel
            .as_ref()
            .and_then(|ch| self.channel_members.get(&ch.conversation_id))
            .map(|v| v.as_slice())
            .unwrap_or(&[]);

        // Left sidebar: Unified Text / Voice / Video channel list
        let active_call_id = self.active_call.as_ref().map(|c| &c.conversation_id);
        let mut channel_list = div()
            .id("channels-list-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(10.0))
            .flex()
            .flex_col()
            .gap(px(4.0));

        if self.channels.is_empty() {
            channel_list = channel_list.child(
                div()
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.text_secondary)
                            .child("No channels yet"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.text_muted)
                            .child("Click + New to create a Text, Voice, or Video channel."),
                    ),
            );
        } else {
            for (idx, ch) in self.channels.iter().enumerate() {
                let is_selected = self.selected_channel_id.as_ref() == Some(&ch.conversation_id);
                let in_call_here = active_call_id == Some(&ch.conversation_id);
                let member_count = self
                    .channel_members
                    .get(&ch.conversation_id)
                    .map(|m| m.len())
                    .unwrap_or(1);
                let callers = self
                    .call_participants
                    .get(&ch.conversation_id)
                    .map(|v| v.len())
                    .unwrap_or(0);
                let cid = ch.conversation_id.clone();

                channel_list = channel_list.child(
                    div()
                        .id(("channel-item", idx))
                        .w_full()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(8.0))
                        .cursor_pointer()
                        .bg(if is_selected {
                            palette.surface_selected
                        } else {
                            gpui::transparent_black()
                        })
                        .hover(move |s| {
                            s.bg(if is_selected {
                                palette.surface_selected
                            } else {
                                palette.surface_hover
                            })
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.selected_channel_id = Some(cid.clone());
                            cx.notify();
                        }))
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
                                        .text_xs()
                                        .text_color(if in_call_here {
                                            palette.success
                                        } else {
                                            palette.text_muted
                                        })
                                        .child(ch.kind.icon()),
                                )
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(if is_selected || in_call_here {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(if in_call_here {
                                            palette.success
                                        } else {
                                            palette.text_primary
                                        })
                                        .truncate()
                                        .child(ch.name.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .flex_shrink_0()
                                .children(in_call_here.then(|| {
                                    div()
                                        .px(px(6.0))
                                        .py(px(1.0))
                                        .rounded(px(999.0))
                                        .bg(palette.success)
                                        .text_xs()
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(palette.success_fg)
                                        .child("LIVE")
                                }))
                                .children((!in_call_here && ch.kind.is_call_channel() && callers > 0).then(
                                    || {
                                        div()
                                            .px(px(6.0))
                                            .py(px(1.0))
                                            .rounded(px(999.0))
                                            .bg(palette.success_soft)
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(palette.success)
                                            .child(format!("●{callers}"))
                                    },
                                ))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(palette.text_muted)
                                        .child(format!("({member_count})")),
                                ),
                        ),
                );
            }
        }

        let sidebar = div()
            .w(px(240.0))
            .h_full()
            .flex_shrink_0()
            .bg(palette.sidebar_bg)
            .border_r_1()
            .border_color(palette.border)
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(14.0))
                    .py(px(12.0))
                    .border_b_1()
                    .border_color(palette.border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child(format!("Channels ({})", self.channels.len())),
                    )
                    .child(
                        primary_button("ch-new-btn", "+ New", palette).on_click(cx.listener(
                            |this, _, window, cx| {
                                this.open_create_channel_modal(window, cx);
                            },
                        )),
                    ),
            )
            .child(channel_list);

        // Center pane header
        let header = match &selected_channel {
            Some(ch) => {
                let leave_id = ch.conversation_id.clone();
                div()
                    .px(px(18.0))
                    .py(px(12.0))
                    .border_b_1()
                    .border_color(palette.border)
                    .bg(palette.surface_bg)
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
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(palette.text_primary)
                                    .truncate()
                                    .child(format!("{}{}", ch.kind.icon(), ch.name)),
                            )
                            .child(
                                div()
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded(px(999.0))
                                    .bg(palette.accent_soft)
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(palette.accent)
                                    .child(ch.kind.label()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.text_muted)
                                    .child(format!(
                                        "{} member(s) · {} block(s)",
                                        current_members.len(),
                                        current_messages.len()
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                secondary_button("ch-invite-btn", "Invite Contact", palette)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_invite_dm_to_channel_modal(cx);
                                    })),
                            )
                            .child(
                                secondary_button(
                                    "ch-toggle-members",
                                    if self.show_channel_members {
                                        "Hide Members"
                                    } else {
                                        "Members"
                                    },
                                    palette,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_channel_members = !this.show_channel_members;
                                    cx.notify();
                                })),
                            )
                            .child(
                                danger_button("ch-leave-btn", "Leave", palette).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.leave_channel(leave_id.clone(), cx);
                                    }),
                                ),
                            ),
                    )
            }
            None => div()
                .px(px(18.0))
                .py(px(12.0))
                .border_b_1()
                .border_color(palette.border)
                .bg(palette.surface_bg)
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_secondary)
                        .child("Channels"),
                ),
        };

        // Call Stage panel for Voice/Video channels
        let call_stage = selected_channel
            .as_ref()
            .filter(|ch| ch.kind.is_call_channel())
            .map(|ch| self.render_call_stage(ch, palette, cx));

        let composer_bar = div()
            .p(px(14.0))
            .border_t_1()
            .border_color(palette.border)
            .bg(palette.surface_bg)
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(div().flex_1().child(self.channel_composer.clone()))
            .child(
                primary_button("ch-send-btn", "Send", palette).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.send_channel_composer(cx);
                    },
                )),
            );

        let center_pane = div()
            .flex_1()
            .h_full()
            .min_w_0()
            .flex()
            .flex_col()
            .child(header)
            .children(call_stage)
            .child(self.render_message_feed(
                "ch-messages-scroll",
                current_messages,
                if selected_channel.is_some() {
                    "No messages yet"
                } else {
                    "Create or select a channel"
                },
                if selected_channel.is_some() {
                    "Send a signed, end-to-end encrypted message or invite a DM contact."
                } else {
                    "Click + New in the sidebar to create a decentralized Text, Voice, or Video channel."
                },
                &self.channel_scroll,
                palette,
            ))
            .children(selected_channel.is_some().then_some(composer_bar));

        // Optional right Members sidebar
        let members_pane = (self.show_channel_members && selected_channel.is_some()).then(|| {
            let active_call_users: HashSet<UserId> = selected_channel
                .as_ref()
                .and_then(|ch| self.call_participants.get(&ch.conversation_id))
                .map(|list| list.iter().map(|p| p.user_id.clone()).collect())
                .unwrap_or_default();

            let mut list = div()
                .id("ch-members-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(px(10.0))
                .flex()
                .flex_col()
                .gap(px(6.0));

            for uid in current_members {
                let is_me = uid == &self.local_user_id;
                let online = is_me || self.online_users.contains(uid);
                let in_call = active_call_users.contains(uid);
                let name = self.resolve_name(uid);

                list = list.child(
                    div()
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .bg(palette.surface_bg)
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_xs()
                                .text_color(if in_call || online {
                                    palette.success
                                } else {
                                    palette.text_muted
                                })
                                .child(if in_call {
                                    "🔊"
                                } else if online {
                                    "●"
                                } else {
                                    "○"
                                }),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(if is_me {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if is_me {
                                    palette.success
                                } else {
                                    palette.text_primary
                                })
                                .truncate()
                                .child(name),
                        ),
                );
            }

            div()
                .w(px(200.0))
                .h_full()
                .flex_shrink_0()
                .bg(palette.sidebar_bg)
                .border_l_1()
                .border_color(palette.border)
                .flex()
                .flex_col()
                .child(
                    div()
                        .px(px(14.0))
                        .py(px(12.0))
                        .border_b_1()
                        .border_color(palette.border)
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_secondary)
                        .child(format!("Members ({})", current_members.len())),
                )
                .child(list)
        });

        div()
            .size_full()
            .flex()
            .flex_row()
            .overflow_hidden()
            .child(sidebar)
            .child(center_pane)
            .children(members_pane)
    }

    fn render_call_stage(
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
                            secondary_button("stage-device-settings", "Audio/Video Settings", palette)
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
                            .on_click(cx.listener(|this, _, window, cx| this.pop_out_call(window, cx))),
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
            // Header row + controls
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
                                        "Cam Off"
                                    } else {
                                        "Cam On"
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
                                .on_click(cx.listener(|this, _, window, cx| this.pop_out_call(window, cx))),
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
            // Popped-out banner (when call is in a separate window)
            .children(popped_out_notice)
            // Video grid (if inline video frames present)
            .children(video_grid_el)
            // Participant roster
            .child(roster_el)
            // Engine telemetry line
            .child(
                div()
                    .text_xs()
                    .text_color(palette.text_muted)
                    .child(if call.relayed_tx_packets > 0 || call.relayed_rx_packets > 0 {
                        format!(
                            "Audio: {} · Stream TX/RX Audio {}/{} · Video {}/{} · Relay TX/RX {}/{}",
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
                            "Audio: {} · Stream TX/RX Audio {}/{} · Video {}/{}",
                            call.audio_engine_status,
                            call.tx_audio_packets,
                            call.rx_audio_packets,
                            call.tx_video_frames,
                            call.rx_video_frames
                        )
                    }),
            )
    }

    fn collect_call_video_feeds(&self, call: &ActiveCallSnapshot) -> Vec<(String, Arc<RenderImage>)> {
        let mut feeds = Vec::new();
        for (uid, img_arc) in &self.call_remote_video_images {
            feeds.push((self.resolve_name(uid), img_arc.clone()));
        }
        if call.channel_kind.supports_video()
            && let Some(ref local_img) = self.call_local_video_image
        {
            feeds.push(("You (Preview)".to_string(), local_img.clone()));
        }
        feeds
    }
}
