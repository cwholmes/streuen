use std::collections::{HashMap, HashSet};

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, List, ListItem, Paragraph, Widget},
};
use streuen_storage::{ChannelKind, ContactRecord, ConversationId, UserId};

use crate::event::{AppEvent, EventSender};
use crate::ui::input::TextInput;
use crate::ui::widgets::centered_modal_rect;

#[derive(Clone, Debug)]
pub(super) enum ChannelModal {
    CreateChannel {
        name: TextInput,
        kind: ChannelKind,
        /// 0 = name input, 1 = kind selector
        active_field: usize,
    },
    InviteDmUser {
        channel_id: ConversationId,
        channel_name: String,
        channel_kind: ChannelKind,
        selected_contact: usize,
    },
}

pub(super) fn render_channel_modal(
    modal: &ChannelModal,
    contacts: &[ContactRecord],
    online_users: &HashSet<UserId>,
    members_by_channel: &HashMap<ConversationId, Vec<UserId>>,
    area: Rect,
    buf: &mut Buffer,
) {
    match modal {
        ChannelModal::CreateChannel {
            name,
            kind,
            active_field,
        } => {
            let popup = centered_modal_rect(area, 65, 12);
            Clear.render(popup, buf);
            let outer = Block::default()
                .title(" Create New Channel ")
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(
                    Style::default()
                        .fg(Color::Magenta)
                        .add_modifier(Modifier::BOLD),
                );
            let inner = outer.inner(popup);
            outer.render(popup, buf);

            let rows = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(1),
                    Constraint::Length(3),
                    Constraint::Length(3),
                    Constraint::Length(2),
                ])
                .split(inner);

            Paragraph::new(Line::from(Span::styled(
                "Enter a channel name and select Text, Voice, or Video:",
                Style::default().fg(Color::Gray),
            )))
            .render(rows[0], buf);

            name.render_box(
                " Channel Name ",
                "e.g. engineering, voice-lounge, standup-video",
                *active_field == 0,
                rows[1],
                buf,
            );

            let kind_border = if *active_field == 1 {
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::DarkGray)
            };
            let mut spans = vec![Span::raw(" ")];
            for option in [ChannelKind::Text, ChannelKind::Voice, ChannelKind::Video] {
                let is_sel = *kind == option;
                let style = if is_sel {
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::Cyan)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::Gray)
                };
                spans.push(Span::styled(
                    format!(" {} {} ", option.icon(), option.label()),
                    style,
                ));
                spans.push(Span::raw("   "));
            }
            Paragraph::new(Line::from(spans))
                .block(
                    Block::default()
                        .title(" Channel Type [Tab to focus, ←/→ to change] ")
                        .borders(Borders::ALL)
                        .border_type(BorderType::Rounded)
                        .border_style(kind_border),
                )
                .render(rows[2], buf);

            Paragraph::new(Line::from(Span::styled(
                "[Tab] Switch Field   [←/→] Channel Type   [Enter] Create   [Esc] Cancel",
                Style::default().fg(Color::Yellow),
            )))
            .render(rows[3], buf);
        }
        ChannelModal::InviteDmUser {
            channel_id,
            channel_name,
            channel_kind,
            selected_contact,
        } => {
            let height = (contacts.len() as u16 + 6).clamp(8, 18);
            let popup = centered_modal_rect(area, 65, height);
            Clear.render(popup, buf);
            let outer = Block::default()
                .title(format!(
                    " Invite DM User to {}{channel_name} ({}) ",
                    channel_kind.icon(),
                    channel_kind.label()
                ))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(
                    Style::default()
                        .fg(Color::Magenta)
                        .add_modifier(Modifier::BOLD),
                );
            let inner = outer.inner(popup);
            outer.render(popup, buf);

            if contacts.is_empty() {
                Paragraph::new(vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        "Your Direct Messages list is empty!",
                        Style::default().fg(Color::Yellow),
                    )),
                    Line::from("Switch to [2] Direct Messages and press [a] to add a user first."),
                    Line::from(""),
                    Line::from(Span::styled(
                        "[Esc] Close",
                        Style::default().fg(Color::DarkGray),
                    )),
                ])
                .render(inner, buf);
            } else {
                let rows = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([Constraint::Min(3), Constraint::Length(1)])
                    .split(inner);

                let current_members = members_by_channel.get(channel_id);
                let items: Vec<ListItem> = contacts
                    .iter()
                    .enumerate()
                    .map(|(i, contact)| {
                        let already = current_members
                            .map(|m| m.contains(&contact.user_id))
                            .unwrap_or(false);
                        let is_sel = i == *selected_contact;
                        let online = online_users.contains(&contact.user_id);
                        let dot = if online { "●" } else { "○" };
                        let prefix = if is_sel { "> " } else { "  " };
                        let suffix = if already { " (already member)" } else { "" };
                        let style = if is_sel {
                            Style::default()
                                .fg(Color::Black)
                                .bg(Color::Cyan)
                                .add_modifier(Modifier::BOLD)
                        } else if already {
                            Style::default().fg(Color::DarkGray)
                        } else {
                            Style::default().fg(Color::White)
                        };
                        ListItem::new(format!(
                            "{prefix}{dot} @{} ({}){suffix}",
                            contact.nickname,
                            contact.user_id.short()
                        ))
                        .style(style)
                    })
                    .collect();

                List::new(items).render(rows[0], buf);
                Paragraph::new(Line::from(Span::styled(
                    "[j/k] Select Contact   [Enter] Send Invite   [Esc] Cancel",
                    Style::default().fg(Color::Yellow),
                )))
                .render(rows[1], buf);
            }
        }
    }
}

pub(super) fn handle_modal_key(
    modal: ChannelModal,
    contacts: &[ContactRecord],
    event_sender: &mut EventSender,
    key_event: KeyEvent,
) -> color_eyre::Result<Option<ChannelModal>> {
    match modal {
        ChannelModal::CreateChannel {
            mut name,
            mut kind,
            mut active_field,
        } => match key_event.code {
            KeyCode::Esc => Ok(None),
            KeyCode::Tab | KeyCode::Down | KeyCode::Up => {
                active_field = (active_field + 1) % 2;
                Ok(Some(ChannelModal::CreateChannel {
                    name,
                    kind,
                    active_field,
                }))
            }
            KeyCode::Left | KeyCode::Char('h') if active_field == 1 => {
                kind = kind.prev();
                Ok(Some(ChannelModal::CreateChannel {
                    name,
                    kind,
                    active_field,
                }))
            }
            KeyCode::Right | KeyCode::Char(' ') | KeyCode::Char('l') if active_field == 1 => {
                kind = kind.next();
                Ok(Some(ChannelModal::CreateChannel {
                    name,
                    kind,
                    active_field,
                }))
            }
            KeyCode::Enter => {
                let clean = name.take_trimmed();
                if !clean.is_empty() {
                    event_sender.send(AppEvent::CreateChannel { name: clean, kind })?;
                }
                Ok(None)
            }
            _ => {
                if active_field == 0 {
                    name.handle_key(key_event);
                }
                Ok(Some(ChannelModal::CreateChannel {
                    name,
                    kind,
                    active_field,
                }))
            }
        },
        ChannelModal::InviteDmUser {
            channel_id,
            channel_name,
            channel_kind,
            mut selected_contact,
        } => match key_event.code {
            KeyCode::Esc => Ok(None),
            KeyCode::Up | KeyCode::Char('k') => {
                selected_contact = selected_contact.saturating_sub(1);
                Ok(Some(ChannelModal::InviteDmUser {
                    channel_id,
                    channel_name,
                    channel_kind,
                    selected_contact,
                }))
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if selected_contact + 1 < contacts.len() {
                    selected_contact += 1;
                }
                Ok(Some(ChannelModal::InviteDmUser {
                    channel_id,
                    channel_name,
                    channel_kind,
                    selected_contact,
                }))
            }
            KeyCode::Enter => {
                if let Some(contact) = contacts.get(selected_contact) {
                    event_sender.send(AppEvent::InviteUserToChannel {
                        conversation_id: channel_id,
                        channel_name,
                        invitee_user_id: contact.user_id.clone(),
                        invitee_nickname: contact.nickname.clone(),
                    })?;
                }
                Ok(None)
            }
            _ => Ok(Some(ChannelModal::InviteDmUser {
                channel_id,
                channel_name,
                channel_kind,
                selected_contact,
            })),
        },
    }
}
