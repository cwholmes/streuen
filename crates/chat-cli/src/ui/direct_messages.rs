use std::collections::{HashMap, HashSet};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Direction, Flex, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, List, ListItem, Paragraph, Widget},
};
use streuen_storage::{ChannelInfo, ContactRecord, ConversationId, MessageBlock, UserId};

use crate::event::{AppEvent, EventSender};
use crate::ui::chat_view::render_message_pane;
use crate::ui::input::TextInput;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DmFocus {
    Sidebar,
    Composer,
}

#[derive(Clone, Debug)]
pub enum DmModal {
    AddContact {
        target: TextInput,
        nickname: TextInput,
        /// 0 = target, 1 = nickname
        active_field: usize,
    },
    InviteToChannel {
        contact_user_id: UserId,
        contact_nickname: String,
        selected_channel: usize,
    },
}

pub struct DirectMessages {
    local_user_id: UserId,
    contacts: Vec<ContactRecord>,
    online_users: HashSet<UserId>,
    nicknames: HashMap<UserId, String>,
    channels: Vec<ChannelInfo>,
    channel_members: HashMap<ConversationId, Vec<UserId>>,
    messages_by_conv: HashMap<ConversationId, Vec<MessageBlock>>,
    selected_idx: usize,
    focus: DmFocus,
    composer: TextInput,
    scroll_from_bottom: usize,
    modal: Option<DmModal>,
}

impl DirectMessages {
    pub fn new(local_user_id: UserId) -> Self {
        Self {
            local_user_id,
            contacts: Vec::new(),
            online_users: HashSet::new(),
            nicknames: HashMap::new(),
            channels: Vec::new(),
            channel_members: HashMap::new(),
            messages_by_conv: HashMap::new(),
            selected_idx: 0,
            focus: DmFocus::Sidebar,
            composer: TextInput::new(),
            scroll_from_bottom: 0,
            modal: None,
        }
    }

    pub fn is_capturing_text(&self) -> bool {
        self.focus == DmFocus::Composer || self.modal.is_some()
    }

    pub fn mode_label(&self) -> &'static str {
        if self.modal.is_some() {
            "MODAL"
        } else if self.focus == DmFocus::Composer {
            "TYPING"
        } else {
            "NORMAL"
        }
    }

    pub fn hint_bar(&self) -> &'static str {
        if let Some(modal) = &self.modal {
            match modal {
                DmModal::AddContact { .. } => "Tab: Next Field  Enter: Add Contact  Esc: Cancel",
                DmModal::InviteToChannel { .. } => "j/k: Choose Channel  Enter: Send Invite  Esc: Cancel",
            }
        } else if self.focus == DmFocus::Composer {
            "Enter: Send  Esc/Tab: Sidebar  PgUp/PgDn: Scroll  Ctrl+A: Add User  Ctrl+I: Invite"
        } else {
            "j/k: Select  Enter/Tab: Type  a: Add User  i: Invite to Channel  d: Remove  c: Copy Ticket"
        }
    }

    pub fn selected_contact(&self) -> Option<&ContactRecord> {
        self.contacts.get(self.selected_idx)
    }

    pub fn select_contact_by_user_id(&mut self, user_id: &UserId) {
        if let Some(pos) = self.contacts.iter().position(|c| &c.user_id == user_id) {
            self.selected_idx = pos;
            self.scroll_from_bottom = 0;
        }
    }

    pub fn open_add_contact_modal(&mut self) {
        self.modal = Some(DmModal::AddContact {
            target: TextInput::new(),
            nickname: TextInput::new(),
            active_field: 0,
        });
    }

    pub fn open_invite_modal(&mut self) {
        if let Some(contact) = self.contacts.get(self.selected_idx) {
            self.modal = Some(DmModal::InviteToChannel {
                contact_user_id: contact.user_id.clone(),
                contact_nickname: contact.nickname.clone(),
                selected_channel: 0,
            });
        }
    }

    pub fn refresh(&mut self, chat_app: &streuen_chat::ChatApp) {
        let prev_selected_uid = self.selected_contact().map(|c| c.user_id.clone());

        self.local_user_id = chat_app.user_id();
        self.contacts = chat_app.contacts();
        self.contacts
            .sort_by(|a, b| a.nickname.to_lowercase().cmp(&b.nickname.to_lowercase()));

        self.online_users.clear();
        self.nicknames = chat_app.known_display_names().into_iter().collect();
        self.messages_by_conv.clear();

        for contact in &self.contacts {
            if chat_app.is_user_online(&contact.user_id) {
                self.online_users.insert(contact.user_id.clone());
            }
            self.nicknames
                .insert(contact.user_id.clone(), contact.nickname.clone());
            let dm_id = ConversationId::direct(&self.local_user_id, &contact.user_id);
            self.messages_by_conv
                .insert(dm_id.clone(), chat_app.messages_for(&dm_id));
        }

        self.channels = chat_app.channels_with_info();
        self.channels.sort_by(|a, b| {
            a.kind
                .cmp(&b.kind)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        self.channel_members.clear();
        for ch in &self.channels {
            self.channel_members.insert(
                ch.conversation_id.clone(),
                chat_app.channel_participants(&ch.conversation_id),
            );
        }

        if let Some(prev_uid) = prev_selected_uid {
            if let Some(pos) = self.contacts.iter().position(|c| c.user_id == prev_uid) {
                self.selected_idx = pos;
            }
        }
        if self.selected_idx >= self.contacts.len() {
            self.selected_idx = self.contacts.len().saturating_sub(1);
        }
    }

    fn current_messages(&self) -> &[MessageBlock] {
        if let Some(contact) = self.selected_contact() {
            let dm_id = ConversationId::direct(&self.local_user_id, &contact.user_id);
            self.messages_by_conv
                .get(&dm_id)
                .map(|v| v.as_slice())
                .unwrap_or(&[])
        } else {
            &[]
        }
    }
}

impl Widget for &DirectMessages {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(28), Constraint::Percentage(72)])
            .split(area);

        // Left pane: Direct Message contacts
        let sidebar_focused = self.focus == DmFocus::Sidebar && self.modal.is_none();
        let sidebar_border = if sidebar_focused {
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::DarkGray)
        };

        let sidebar_block = Block::default()
            .title(format!(" Direct Messages ({}) [a: Add] ", self.contacts.len()))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(sidebar_border);

        if self.contacts.is_empty() {
            Paragraph::new(vec![
                Line::from(""),
                Line::from(Span::styled(
                    " No contacts yet.",
                    Style::default().fg(Color::DarkGray),
                )),
                Line::from(""),
                Line::from(Span::styled(
                    " Press [a] to add a user",
                    Style::default().fg(Color::Cyan),
                )),
                Line::from(Span::styled(
                    " with a Contact Ticket,",
                    Style::default().fg(Color::DarkGray),
                )),
                Line::from(Span::styled(
                    " PeerId, or Multiaddr.",
                    Style::default().fg(Color::DarkGray),
                )),
            ])
            .block(sidebar_block)
            .render(cols[0], buf);
        } else {
            let items: Vec<ListItem> = self
                .contacts
                .iter()
                .enumerate()
                .map(|(i, contact)| {
                    let selected = i == self.selected_idx;
                    let online = self.online_users.contains(&contact.user_id);
                    let dot = if online { "● " } else { "○ " };
                    let dot_style = if online {
                        Style::default().fg(Color::Green)
                    } else {
                        Style::default().fg(Color::DarkGray)
                    };
                    let name_style = if selected {
                        Style::default()
                            .fg(Color::Black)
                            .bg(Color::Yellow)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(Color::White)
                    };
                    let dm_id = ConversationId::direct(&self.local_user_id, &contact.user_id);
                    let msg_count = self
                        .messages_by_conv
                        .get(&dm_id)
                        .map(|m| m.len())
                        .unwrap_or(0);
                    let badge = if msg_count > 0 {
                        format!(" ({msg_count})")
                    } else {
                        String::new()
                    };
                    ListItem::new(Line::from(vec![
                        Span::styled(dot, dot_style),
                        Span::styled(format!("@{}", contact.nickname), name_style),
                        Span::styled(badge, Style::default().fg(Color::DarkGray)),
                    ]))
                })
                .collect();
            List::new(items).block(sidebar_block).render(cols[0], buf);
        }

        // Right pane: Messages + Composer
        let right = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(4), Constraint::Length(3)])
            .split(cols[1]);

        let messages = self.current_messages();
        let (chat_title, empty_hint) = match self.selected_contact() {
            Some(c) => {
                let status = if self.online_users.contains(&c.user_id) {
                    "● online"
                } else {
                    "○ offline"
                };
                (
                    format!(
                        " @{} ({}) · {} · {} block(s) ",
                        c.nickname,
                        c.user_id.short(),
                        status,
                        messages.len()
                    ),
                    "No messages yet. Press [Enter] or [Tab] to type a signed message!",
                )
            }
            None => (
                " Direct Message ".to_string(),
                "Select or add a contact ([a]) to start messaging.",
            ),
        };

        render_message_pane(
            &chat_title,
            empty_hint,
            messages,
            &self.local_user_id,
            &self.nicknames,
            self.scroll_from_bottom,
            right[0],
            buf,
        );

        let composer_title = if self.focus == DmFocus::Composer {
            " Message [Enter: send | Esc/Tab: sidebar] "
        } else {
            " Message [Enter/Tab to type] "
        };
        self.composer.render_box(
            composer_title,
            "Type a direct message...",
            self.focus == DmFocus::Composer && self.modal.is_none(),
            right[1],
            buf,
        );

        // Render active modal overlay if any
        if let Some(modal) = &self.modal {
            render_dm_modal(modal, &self.channels, &self.channel_members, area, buf);
        }
    }
}

fn render_dm_modal(
    modal: &DmModal,
    channels: &[ChannelInfo],
    channel_members: &HashMap<ConversationId, Vec<UserId>>,
    area: Rect,
    buf: &mut Buffer,
) {
    match modal {
        DmModal::AddContact {
            target,
            nickname,
            active_field,
        } => {
            let [v] = Layout::vertical([Constraint::Length(12)])
                .flex(Flex::Center)
                .areas(area);
            let [popup] = Layout::horizontal([Constraint::Percentage(75)])
                .flex(Flex::Center)
                .areas(v);

            Clear.render(popup, buf);
            let outer = Block::default()
                .title(" Add Direct Message User ")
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
                    Constraint::Length(2),
                    Constraint::Length(3),
                    Constraint::Length(3),
                    Constraint::Length(2),
                ])
                .split(inner);

            Paragraph::new(Line::from(Span::styled(
                "Paste a Contact Ticket (streuen://contact/...), PeerId, Multiaddr, or UserId:",
                Style::default().fg(Color::Gray),
            )))
            .render(rows[0], buf);

            target.render_box(
                " Contact Ticket / UserId / PeerId / Multiaddr ",
                "streuen://contact/...",
                *active_field == 0,
                rows[1],
                buf,
            );
            nickname.render_box(
                " Nickname (optional for Contact Tickets) ",
                "e.g. Alice",
                *active_field == 1,
                rows[2],
                buf,
            );
            Paragraph::new(Line::from(Span::styled(
                "[Tab] Switch field   [Enter] Add & Connect   [Esc] Cancel",
                Style::default().fg(Color::Yellow),
            )))
            .render(rows[3], buf);
        }
        DmModal::InviteToChannel {
            contact_user_id,
            contact_nickname,
            selected_channel,
        } => {
            let height = (channels.len() as u16 + 6).clamp(8, 18);
            let [v] = Layout::vertical([Constraint::Length(height)])
                .flex(Flex::Center)
                .areas(area);
            let [popup] = Layout::horizontal([Constraint::Percentage(60)])
                .flex(Flex::Center)
                .areas(v);

            Clear.render(popup, buf);
            let outer = Block::default()
                .title(format!(" Invite @{contact_nickname} to Channel "))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(
                    Style::default()
                        .fg(Color::Magenta)
                        .add_modifier(Modifier::BOLD),
                );
            let inner = outer.inner(popup);
            outer.render(popup, buf);

            if channels.is_empty() {
                Paragraph::new(vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        "No channels yet!",
                        Style::default().fg(Color::Yellow),
                    )),
                    Line::from("Switch to [3] Channels and press [n] to create one."),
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

                let items: Vec<ListItem> = channels
                    .iter()
                    .enumerate()
                    .map(|(i, ch)| {
                        let already = channel_members
                            .get(&ch.conversation_id)
                            .map(|m| m.contains(contact_user_id))
                            .unwrap_or(false);
                        let is_sel = i == *selected_channel;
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
                            "{prefix}{} {} [{}]{suffix}",
                            ch.kind.icon(),
                            ch.name,
                            ch.kind.label()
                        ))
                        .style(style)
                    })
                    .collect();

                List::new(items).render(rows[0], buf);
                Paragraph::new(Line::from(Span::styled(
                    "[j/k] Select   [Enter] Send Invite   [Esc] Cancel",
                    Style::default().fg(Color::Yellow),
                )))
                .render(rows[1], buf);
            }
        }
    }
}

impl super::Handler for DirectMessages {
    fn handle_key(
        &mut self,
        event_sender: &mut EventSender,
        key_event: KeyEvent,
    ) -> color_eyre::Result<()> {
        // 1. Handle modal input first
        if let Some(modal) = self.modal.take() {
            match modal {
                DmModal::AddContact {
                    mut target,
                    mut nickname,
                    mut active_field,
                } => match key_event.code {
                    KeyCode::Esc => return Ok(()),
                    KeyCode::Tab | KeyCode::Down | KeyCode::Up => {
                        active_field = (active_field + 1) % 2;
                        self.modal = Some(DmModal::AddContact {
                            target,
                            nickname,
                            active_field,
                        });
                        return Ok(());
                    }
                    KeyCode::Enter => {
                        let t = target.take_trimmed();
                        let n = nickname.take_trimmed();
                        if !t.is_empty() {
                            event_sender.send(AppEvent::AddDmContact {
                                target: t,
                                nickname: n,
                            })?;
                        }
                        return Ok(());
                    }
                    _ => {
                        if active_field == 0 {
                            target.handle_key(key_event);
                        } else {
                            nickname.handle_key(key_event);
                        }
                        self.modal = Some(DmModal::AddContact {
                            target,
                            nickname,
                            active_field,
                        });
                        return Ok(());
                    }
                },
                DmModal::InviteToChannel {
                    contact_user_id,
                    contact_nickname,
                    mut selected_channel,
                } => match key_event.code {
                    KeyCode::Esc => return Ok(()),
                    KeyCode::Up | KeyCode::Char('k') => {
                        selected_channel = selected_channel.saturating_sub(1);
                        self.modal = Some(DmModal::InviteToChannel {
                            contact_user_id,
                            contact_nickname,
                            selected_channel,
                        });
                        return Ok(());
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if selected_channel + 1 < self.channels.len() {
                            selected_channel += 1;
                        }
                        self.modal = Some(DmModal::InviteToChannel {
                            contact_user_id,
                            contact_nickname,
                            selected_channel,
                        });
                        return Ok(());
                    }
                    KeyCode::Enter => {
                        if let Some(ch) = self.channels.get(selected_channel) {
                            event_sender.send(AppEvent::InviteUserToChannel {
                                conversation_id: ch.conversation_id.clone(),
                                channel_name: ch.name.clone(),
                                invitee_user_id: contact_user_id,
                                invitee_nickname: contact_nickname,
                            })?;
                        }
                        return Ok(());
                    }
                    _ => {
                        self.modal = Some(DmModal::InviteToChannel {
                            contact_user_id,
                            contact_nickname,
                            selected_channel,
                        });
                        return Ok(());
                    }
                },
            }
        }

        // 2. Ctrl shortcuts work in both Sidebar and Composer focus
        if key_event.modifiers == KeyModifiers::CONTROL {
            match key_event.code {
                KeyCode::Char('a' | 'A') => {
                    self.open_add_contact_modal();
                    return Ok(());
                }
                KeyCode::Char('i' | 'I') => {
                    self.open_invite_modal();
                    return Ok(());
                }
                _ => {}
            }
        }

        // 3. Scrolling works in both modes
        match key_event.code {
            KeyCode::PageUp => {
                self.scroll_from_bottom = self.scroll_from_bottom.saturating_add(5);
                return Ok(());
            }
            KeyCode::PageDown => {
                self.scroll_from_bottom = self.scroll_from_bottom.saturating_sub(5);
                return Ok(());
            }
            _ => {}
        }

        // 4. Focus-specific handling
        match self.focus {
            DmFocus::Composer => match key_event.code {
                KeyCode::Esc | KeyCode::Tab => {
                    self.focus = DmFocus::Sidebar;
                    Ok(())
                }
                KeyCode::Enter => {
                    let text = self.composer.take_trimmed();
                    if !text.is_empty() {
                        if let Some(contact_uid) =
                            self.selected_contact().map(|c| c.user_id.clone())
                        {
                            let dm_id =
                                ConversationId::direct(&self.local_user_id, &contact_uid);
                            self.scroll_from_bottom = 0;
                            event_sender.send(AppEvent::SendMessage {
                                conversation_id: dm_id,
                                text,
                                recipient_user: Some(contact_uid),
                            })?;
                        }
                    }
                    Ok(())
                }
                _ => {
                    self.composer.handle_key(key_event);
                    Ok(())
                }
            },
            DmFocus::Sidebar => match key_event.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    if self.selected_idx > 0 {
                        self.selected_idx -= 1;
                        self.scroll_from_bottom = 0;
                    }
                    Ok(())
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if self.selected_idx + 1 < self.contacts.len() {
                        self.selected_idx += 1;
                        self.scroll_from_bottom = 0;
                    }
                    Ok(())
                }
                KeyCode::Enter | KeyCode::Tab => {
                    if !self.contacts.is_empty() {
                        self.focus = DmFocus::Composer;
                    } else {
                        self.open_add_contact_modal();
                    }
                    Ok(())
                }
                KeyCode::Char('a') => {
                    self.open_add_contact_modal();
                    Ok(())
                }
                KeyCode::Char('i') => {
                    self.open_invite_modal();
                    Ok(())
                }
                KeyCode::Char('c') => event_sender.send(AppEvent::CopyContactTicket),
                KeyCode::Char('d') => {
                    if let Some(contact) = self.selected_contact() {
                        event_sender.send(AppEvent::RemoveContact(contact.user_id.clone()))?;
                    }
                    Ok(())
                }
                _ => Ok(()),
            },
        }
    }
}
