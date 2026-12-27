mod call_stage;

use std::collections::HashSet;

use gpui::{Context, FontWeight, div, prelude::*, px};
use streuen_storage::UserId;

use crate::app::StreuenApp;
use crate::theme::ThemePalette;
use crate::views::{danger_button, primary_button, secondary_button};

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
                                .children(
                                    (!in_call_here && ch.kind.is_call_channel() && callers > 0)
                                        .then(|| {
                                            div()
                                                .px(px(6.0))
                                                .py(px(1.0))
                                                .rounded(px(999.0))
                                                .bg(palette.success_soft)
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(palette.success)
                                                .child(format!("●{callers}"))
                                        }),
                                )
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
}
