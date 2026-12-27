use gpui::{Div, FontWeight, ScrollHandle, div, prelude::*, px};
use streuen_storage::{MessageBlock, MessagePayload};

use crate::app::StreuenApp;
use crate::theme::ThemePalette;

impl StreuenApp {
    /// Shared Merkle DAG conversation feed used by both Direct Messages and Channels.
    pub(crate) fn render_message_feed(
        &self,
        id: &'static str,
        messages: &[MessageBlock],
        empty_title: &'static str,
        empty_subtitle: &'static str,
        scroll_handle: &ScrollHandle,
        palette: ThemePalette,
    ) -> impl IntoElement {
        if messages.is_empty() {
            return div()
                .id(id)
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .p(px(24.0))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_secondary)
                        .child(empty_title),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_muted)
                        .child(empty_subtitle),
                );
        }

        let mut list = div()
            .id(id)
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(scroll_handle)
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(10.0));

        for block in messages {
            let author_name = self.resolve_name(&block.author_user_id);
            let is_me = block.author_user_id == self.local_user_id;
            let hash_short = block.id.short();

            let row: Div = match &block.payload {
                MessagePayload::Genesis {
                    title,
                    channel_kind,
                    ..
                } => {
                    let label = title.as_deref().unwrap_or("conversation");
                    let icon = channel_kind
                        .map(|k| k.icon())
                        .or_else(|| block.conversation_id.channel_kind().map(|k| k.icon()))
                        .unwrap_or("#");
                    system_event_row(
                        hash_short,
                        format!("★ {author_name} created {icon}{label}"),
                        palette,
                    )
                }
                MessagePayload::InviteMember {
                    user_id,
                    channel_name,
                    channel_kind,
                } => {
                    let invitee = self.resolve_name(user_id);
                    let icon = channel_kind
                        .map(|k| k.icon())
                        .or_else(|| block.conversation_id.channel_kind().map(|k| k.icon()))
                        .unwrap_or("#");
                    system_event_row(
                        hash_short,
                        format!("+ {author_name} invited {invitee} to {icon}{channel_name}"),
                        palette,
                    )
                }
                MessagePayload::Text { body } => message_bubble_row(
                    hash_short,
                    author_name,
                    body.clone(),
                    false,
                    is_me,
                    palette,
                ),
                MessagePayload::Edit { new_body, .. } => message_bubble_row(
                    hash_short,
                    author_name,
                    new_body.clone(),
                    true,
                    is_me,
                    palette,
                ),
                MessagePayload::Reaction { emoji, .. } => system_event_row(
                    hash_short,
                    format!("{author_name} reacted {emoji}"),
                    palette,
                ),
                MessagePayload::Encrypted { epoch, .. } => system_event_row(
                    hash_short,
                    format!("🔒 {author_name}: encrypted payload (epoch {epoch} — awaiting PQ key)"),
                    palette,
                ),
            };
            list = list.child(row);
        }

        list
    }
}

fn system_event_row(hash_short: String, text: String, palette: ThemePalette) -> Div {
    div()
        .w_full()
        .px(px(12.0))
        .py(px(6.0))
        .rounded(px(6.0))
        .bg(palette.surface_bg)
        .border_1()
        .border_color(palette.border)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .text_xs()
                .text_color(palette.msg_system)
                .child(text),
        )
        .child(
            div()
                .text_xs()
                .text_color(palette.text_muted)
                .child(hash_short),
        )
}

fn message_bubble_row(
    hash_short: String,
    author: String,
    body: String,
    edited: bool,
    is_me: bool,
    palette: ThemePalette,
) -> Div {
    let author_label = if edited {
        format!("{author} (edited)")
    } else {
        author
    };

    div()
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
        .rounded(px(10.0))
        .bg(if is_me {
            palette.accent_soft
        } else {
            palette.surface_bg
        })
        .border_1()
        .border_color(if is_me {
            palette.accent
        } else {
            palette.border
        })
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(if is_me {
                            palette.msg_self_author
                        } else {
                            palette.msg_peer_author
                        })
                        .child(author_label),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_muted)
                        .child(format!("#{hash_short}")),
                ),
        )
        .child(
            div()
                .text_sm()
                .text_color(palette.text_primary)
                .child(body),
        )
}
