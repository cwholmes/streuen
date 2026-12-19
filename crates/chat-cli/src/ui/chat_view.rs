use std::collections::HashMap;

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph, Widget, Wrap},
};
use streuen_storage::{MessageBlock, MessagePayload, UserId};

/// Render a scrollable, formatted conversation message history pane.
#[allow(clippy::too_many_arguments)]
pub fn render_message_pane(
    title: &str,
    empty_hint: &str,
    messages: &[MessageBlock],
    local_user_id: &UserId,
    nicknames: &HashMap<UserId, String>,
    scroll_from_bottom: usize,
    area: Rect,
    buf: &mut Buffer,
) {
    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Cyan));

    let inner = block.inner(area);
    block.render(area, buf);

    if messages.is_empty() {
        let hint = Paragraph::new(Line::from(Span::styled(
            empty_hint,
            Style::default()
                .fg(Color::DarkGray)
                .add_modifier(Modifier::ITALIC),
        )))
        .wrap(Wrap { trim: false });
        hint.render(inner, buf);
        return;
    }

    let mut lines: Vec<Line> = Vec::with_capacity(messages.len());
    for block in messages {
        let hash_badge = Span::styled(
            format!("[{}] ", block.id.short()),
            Style::default().fg(Color::DarkGray),
        );
        let author_name = resolve_name(&block.author_user_id, local_user_id, nicknames);

        match &block.payload {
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
                lines.push(Line::from(vec![
                    hash_badge,
                    Span::styled(
                        format!("★ {author_name} created {icon}{label}"),
                        Style::default()
                            .fg(Color::Yellow)
                            .add_modifier(Modifier::ITALIC),
                    ),
                ]));
            }
            MessagePayload::InviteMember {
                user_id,
                channel_name,
                channel_kind,
            } => {
                let invitee = resolve_name(user_id, local_user_id, nicknames);
                let icon = channel_kind
                    .map(|k| k.icon())
                    .or_else(|| block.conversation_id.channel_kind().map(|k| k.icon()))
                    .unwrap_or("#");
                lines.push(Line::from(vec![
                    hash_badge,
                    Span::styled(
                        format!("+ {author_name} invited {invitee} to {icon}{channel_name}"),
                        Style::default()
                            .fg(Color::LightYellow)
                            .add_modifier(Modifier::ITALIC),
                    ),
                ]));
            }
            MessagePayload::Text { body } => {
                let name_style = if &block.author_user_id == local_user_id {
                    Style::default()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD)
                };
                lines.push(Line::from(vec![
                    hash_badge,
                    Span::styled(format!("{author_name}: "), name_style),
                    Span::styled(body.clone(), Style::default().fg(Color::White)),
                ]));
            }
            MessagePayload::Edit { new_body, .. } => {
                let name_style = if &block.author_user_id == local_user_id {
                    Style::default()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD)
                };
                lines.push(Line::from(vec![
                    hash_badge,
                    Span::styled(format!("{author_name} (edited): "), name_style),
                    Span::styled(new_body.clone(), Style::default().fg(Color::White)),
                ]));
            }
            MessagePayload::Reaction { emoji, .. } => {
                lines.push(Line::from(vec![
                    hash_badge,
                    Span::styled(
                        format!("{author_name} reacted {emoji}"),
                        Style::default().fg(Color::Magenta),
                    ),
                ]));
            }
            MessagePayload::Encrypted { epoch, .. } => {
                lines.push(Line::from(vec![
                    hash_badge,
                    Span::styled(
                        format!("🔒 {author_name}: <encrypted epoch {epoch} — awaiting PQ key>"),
                        Style::default()
                            .fg(Color::Magenta)
                            .add_modifier(Modifier::ITALIC),
                    ),
                ]));
            }
        }
    }

    let visible_height = inner.height as usize;
    let total_lines = lines.len();
    let max_scroll = total_lines.saturating_sub(visible_height);
    let offset = max_scroll.saturating_sub(scroll_from_bottom.min(max_scroll));

    Paragraph::new(lines)
        .wrap(Wrap { trim: false })
        .scroll((offset as u16, 0))
        .render(inner, buf);
}

pub fn resolve_name(
    user_id: &UserId,
    local_user_id: &UserId,
    nicknames: &HashMap<UserId, String>,
) -> String {
    if user_id == local_user_id {
        "You".to_string()
    } else if let Some(name) = nicknames.get(user_id) {
        name.clone()
    } else {
        user_id.short()
    }
}
