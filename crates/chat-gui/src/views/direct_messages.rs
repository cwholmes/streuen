use gpui::{Context, FontWeight, div, prelude::*, px};
use streuen_storage::ConversationId;

use crate::app::StreuenApp;
use crate::theme::ThemePalette;
use crate::views::{danger_button, primary_button, secondary_button};

impl StreuenApp {
    pub(crate) fn render_direct_messages(
        &self,
        palette: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected_contact = self.selected_contact().cloned();
        let current_messages = selected_contact
            .as_ref()
            .and_then(|c| {
                let dm_id = ConversationId::direct(&self.local_user_id, &c.user_id);
                self.dm_messages.get(&dm_id)
            })
            .map(|v| v.as_slice())
            .unwrap_or(&[]);

        // Left sidebar: Contacts
        let mut contact_list = div()
            .id("dm-contacts-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(10.0))
            .flex()
            .flex_col()
            .gap(px(4.0));

        if self.contacts.is_empty() {
            contact_list = contact_list.child(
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
                            .child("No contacts yet"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.text_muted)
                            .child("Click + Add to connect via Contact Ticket, PeerId, or Multiaddr."),
                    ),
            );
        } else {
            for (idx, contact) in self.contacts.iter().enumerate() {
                let is_selected = self.selected_dm_user.as_ref() == Some(&contact.user_id);
                let is_online = self.online_users.contains(&contact.user_id);
                let dm_id = ConversationId::direct(&self.local_user_id, &contact.user_id);
                let msg_count = self.dm_messages.get(&dm_id).map(|m| m.len()).unwrap_or(0);
                let uid = contact.user_id.clone();

                contact_list = contact_list.child(
                    div()
                        .id(("dm-contact", idx))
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
                            this.selected_dm_user = Some(uid.clone());
                            cx.notify();
                        }))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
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
                                        .flex_shrink_0()
                                        .bg(if is_online {
                                            palette.success
                                        } else {
                                            palette.text_muted
                                        }),
                                )
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(if is_selected {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(palette.text_primary)
                                        .truncate()
                                        .child(format!("@{}", contact.nickname)),
                                ),
                        )
                        .children((msg_count > 0).then(|| {
                            div()
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded(px(999.0))
                                .bg(palette.surface_elevated)
                                .text_xs()
                                .text_color(palette.text_muted)
                                .child(msg_count.to_string())
                        })),
                );
            }
        }

        let sidebar = div()
            .w(px(250.0))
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
                            .child(format!("Direct Messages ({})", self.contacts.len())),
                    )
                    .child(
                        primary_button("dm-add-btn", "+ Add", palette).on_click(cx.listener(
                            |this, _, window, cx| {
                                this.open_add_contact_modal(window, cx);
                            },
                        )),
                    ),
            )
            .child(contact_list)
            .child(
                div()
                    .p(px(10.0))
                    .border_t_1()
                    .border_color(palette.border)
                    .child(
                        secondary_button("dm-copy-ticket", "Copy My Contact Ticket", palette)
                            .w_full()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.copy_contact_ticket(cx);
                            })),
                    ),
            );

        // Right pane: Header + Messages + Composer
        let header = match &selected_contact {
            Some(c) => {
                let online = self.online_users.contains(&c.user_id);
                let remove_uid = c.user_id.clone();
                div()
                    .px(px(18.0))
                    .py(px(12.0))
                    .border_b_1()
                    .border_color(palette.border)
                    .bg(palette.surface_bg)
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
                                    .size(px(9.0))
                                    .rounded(px(999.0))
                                    .bg(if online {
                                        palette.success
                                    } else {
                                        palette.text_muted
                                    }),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(palette.text_primary)
                                    .child(format!("@{}", c.nickname)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.text_muted)
                                    .child(format!(
                                        "{} · {} · {} block(s)",
                                        c.user_id.short(),
                                        if online { "online" } else { "offline" },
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
                                secondary_button("dm-invite-btn", "Invite to Channel", palette)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_invite_contact_to_channel_modal(cx);
                                    })),
                            )
                            .child(
                                danger_button("dm-remove-btn", "Remove", palette).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.remove_contact(remove_uid.clone(), cx);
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
                        .child("Direct Messages"),
                ),
        };

        let composer_bar = div()
            .p(px(14.0))
            .border_t_1()
            .border_color(palette.border)
            .bg(palette.surface_bg)
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(div().flex_1().child(self.dm_composer.clone()))
            .child(
                primary_button("dm-send-btn", "Send", palette).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.send_dm_composer(cx);
                    },
                )),
            );

        let right_pane = div()
            .flex_1()
            .h_full()
            .min_w_0()
            .flex()
            .flex_col()
            .child(header)
            .child(self.render_message_feed(
                "dm-messages-scroll",
                current_messages,
                if selected_contact.is_some() {
                    "No messages yet"
                } else {
                    "Select or add a contact"
                },
                if selected_contact.is_some() {
                    "Type below and press Enter to send a signed, PQ-encrypted direct message."
                } else {
                    "Click + Add in the sidebar to connect with a friend."
                },
                &self.dm_scroll,
                palette,
            ))
            .children(selected_contact.is_some().then_some(composer_bar));

        div()
            .size_full()
            .flex()
            .flex_row()
            .overflow_hidden()
            .child(sidebar)
            .child(right_pane)
    }
}
