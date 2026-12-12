use std::collections::{HashMap, HashSet};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Direction, Flex, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, List, ListItem, Paragraph, Widget},
};
use streuen_storage::{ContactRecord, ConversationId, MessageBlock, UserId};

use crate::event::{AppEvent, EventSender};
use crate::ui::chat_view::{render_message_pane, resolve_name};
use crate::ui::input::TextInput;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelFocus {
    Sidebar,
    Composer,
}

#[derive(Clone, Debug)]
pub enum ChannelModal {
    CreateChannel {
        name: TextInput,
    },
    InviteDmUser {
        channel_id: ConversationId,
        channel_name: String,
        selected_contact: usize,
    },
}

pub struct Channels {
    local_user_id: UserId,
    channels: Vec<(ConversationId, String)>,
    contacts: Vec<ContactRecord>,
    online_users: HashSet<UserId>,
    nicknames: HashMap<UserId, String>,
    members_by_channel: HashMap<ConversationId, Vec<UserId>>,
    messages_by_channel: HashMap<ConversationId, Vec<MessageBlock>>,
    selected_idx: usize,
    focus: ChannelFocus,
    show_members: bool,
    composer: TextInput,
    scroll_from_bottom: usize,
    modal: Option<ChannelModal>,
}

impl Channels {
    pub fn new(local_user_id: UserId) -> Self {
        Self {
            local_user_id,
            channels: Vec::new(),
            contacts: Vec::new(),
            online_users: HashSet::new(),
            nicknames: HashMap::new(),
            members_by_channel: HashMap::new(),
            messages_by_channel: HashMap::new(),
            selected_idx: 0,
            focus: ChannelFocus::Sidebar,
            show_members: true,
            composer: TextInput::new(),
            scroll_from_bottom: 0,
            modal: None,
        }
    }

    pub fn is_capturing_text(&self) -> bool {
        self.focus == ChannelFocus::Composer || self.modal.is_some()
    }

    pub fn mode_label(&self) -> &'static str {
        if self.modal.is_some() {
            "MODAL"
        } else if self.focus == ChannelFocus::Composer {
            "TYPING"
        } else {
            "NORMAL"
        }
    }

    pub fn hint_bar(&self) -> &'static str {
        if let Some(modal) = &self.modal {
            match modal {
                ChannelModal::CreateChannel { .. } => "Enter: Create Channel  Esc: Cancel",
                ChannelModal::InviteDmUser { .. } => {
                    "j/k: Select DM Contact  Enter: Send Invite  Esc: Cancel"
                }
            }
        } else if self.focus == ChannelFocus::Composer {
            "Enter: Send  Esc/Tab: Sidebar  PgUp/PgDn: Scroll  Ctrl+N: New Channel  Ctrl+I: Invite"
        } else {
            "j/k: Select  Enter/Tab: Type  n: New Channel  i: Invite DM User  m: Members  d: Leave"
        }
    }

    pub fn selected_channel(&self) -> Option<&(ConversationId, String)> {
        self.channels.get(self.selected_idx)
    }

    pub fn select_channel_by_id(&mut self, id: &ConversationId) {
        if let Some(pos) = self.channels.iter().position(|(cid, _)| cid == id) {
            self.selected_idx = pos;
            self.scroll_from_bottom = 0;
        }
    }

    pub fn open_create_channel_modal(&mut self) {
        self.modal = Some(ChannelModal::CreateChannel {
            name: TextInput::new(),
        });
    }

    pub fn open_invite_dm_modal(&mut self) {
        if let Some((cid, name)) = self.selected_channel() {
            self.modal = Some(ChannelModal::InviteDmUser {
                channel_id: cid.clone(),
                channel_name: name.clone(),
                selected_contact: 0,
            });
        }
    }

    pub fn refresh(&mut self, chat_app: &streuen_chat::ChatApp) {
        let prev_selected = self.selected_channel().map(|(cid, _)| cid.clone());

        self.local_user_id = chat_app.user_id();
        self.channels = chat_app.channels();
        self.channels
            .sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));

        self.contacts = chat_app.contacts();
        self.contacts
            .sort_by(|a, b| a.nickname.to_lowercase().cmp(&b.nickname.to_lowercase()));

        self.online_users.clear();
        self.nicknames = chat_app.known_display_names().into_iter().collect();
        for c in &self.contacts {
            if chat_app.is_user_online(&c.user_id) {
                self.online_users.insert(c.user_id.clone());
            }
            self.nicknames.insert(c.user_id.clone(), c.nickname.clone());
        }

        self.members_by_channel.clear();
        self.messages_by_channel.clear();
        for (cid, _) in &self.channels {
            let mut participants = chat_app.channel_participants(cid);
            if !participants.contains(&self.local_user_id) {
                participants.insert(0, self.local_user_id.clone());
            }
            self.members_by_channel.insert(cid.clone(), participants);
            self.messages_by_channel
                .insert(cid.clone(), chat_app.messages_for(cid));
        }

        if let Some(prev_cid) = prev_selected {
            if let Some(pos) = self.channels.iter().position(|(cid, _)| cid == &prev_cid) {
                self.selected_idx = pos;
            }
        }
        if self.selected_idx >= self.channels.len() {
            self.selected_idx = self.channels.len().saturating_sub(1);
        }
    }

    fn current_messages(&self) -> &[MessageBlock] {
        if let Some((cid, _)) = self.selected_channel() {
            self.messages_by_channel
                .get(cid)
                .map(|v| v.as_slice())
                .unwrap_or(&[])
        } else {
            &[]
        }
    }

    fn current_members(&self) -> &[UserId] {
        if let Some((cid, _)) = self.selected_channel() {
            self.members_by_channel
                .get(cid)
                .map(|v| v.as_slice())
                .unwrap_or(&[])
        } else {
            &[]
        }
    }
}

impl Widget for &Channels {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let display_members = self.show_members && area.width >= 90;
        let cols = if display_members {
            Layout::default()
                .direction(Direction::Horizontal)
                .constraints([
                    Constraint::Percentage(22),
                    Constraint::Percentage(56),
                    Constraint::Percentage(22),
                ])
                .split(area)
        } else {
            Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(25), Constraint::Percentage(75)])
                .split(area)
        };

        // Left pane: Channel list
        let sidebar_focused = self.focus == ChannelFocus::Sidebar && self.modal.is_none();
        let sidebar_border = if sidebar_focused {
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::DarkGray)
        };

        let sidebar_block = Block::default()
            .title(format!(" Channels ({}) [n: New] ", self.channels.len()))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(sidebar_border);

        if self.channels.is_empty() {
            Paragraph::new(vec![
                Line::from(""),
                Line::from(Span::styled(
                    " No channels yet.",
                    Style::default().fg(Color::DarkGray),
                )),
                Line::from(""),
                Line::from(Span::styled(
                    " Press [n] to create",
                    Style::default().fg(Color::Cyan),
                )),
                Line::from(Span::styled(
                    " a new channel.",
                    Style::default().fg(Color::DarkGray),
                )),
            ])
            .block(sidebar_block)
            .render(cols[0], buf);
        } else {
            let items: Vec<ListItem> = self
                .channels
                .iter()
                .enumerate()
                .map(|(i, (cid, name))| {
                    let selected = i == self.selected_idx;
                    let member_count = self
                        .members_by_channel
                        .get(cid)
                        .map(|m| m.len())
                        .unwrap_or(1);
                    let style = if selected {
                        Style::default()
                            .fg(Color::Black)
                            .bg(Color::Yellow)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(Color::White)
                    };
                    ListItem::new(Line::from(vec![
                        Span::styled(format!(" #{name} "), style),
                        Span::styled(
                            format!("({member_count})"),
                            Style::default().fg(Color::DarkGray),
                        ),
                    ]))
                })
                .collect();
            List::new(items).block(sidebar_block).render(cols[0], buf);
        }

        // Center pane: Channel messages + Composer
        let center = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(4), Constraint::Length(3)])
            .split(cols[1]);

        let messages = self.current_messages();
        let members = self.current_members();
        let (chat_title, empty_hint) = match self.selected_channel() {
            Some((_, name)) => (
                format!(
                    " #{name} · {} member(s) · {} block(s) [i: Invite DM User] ",
                    members.len(),
                    messages.len()
                ),
                "Channel created! Press [Enter]/[Tab] to send a message or [i] to invite a DM contact.",
            ),
            None => (
                " Channel ".to_string(),
                "Press [n] to create your first decentralized channel.",
            ),
        };

        render_message_pane(
            &chat_title,
            empty_hint,
            messages,
            &self.local_user_id,
            &self.nicknames,
            self.scroll_from_bottom,
            center[0],
            buf,
        );

        let composer_title = if self.focus == ChannelFocus::Composer {
            " Message [Enter: send | Esc/Tab: sidebar] "
        } else {
            " Message [Enter/Tab to type] "
        };
        self.composer.render_box(
            composer_title,
            "Type a channel message...",
            self.focus == ChannelFocus::Composer && self.modal.is_none(),
            center[1],
            buf,
        );

        // Optional right pane: Channel Members
        if display_members {
            let member_items: Vec<ListItem> = members
                .iter()
                .map(|uid| {
                    let is_me = uid == &self.local_user_id;
                    let online = is_me || self.online_users.contains(uid);
                    let dot = if online { "● " } else { "○ " };
                    let dot_style = if online {
                        Style::default().fg(Color::Green)
                    } else {
                        Style::default().fg(Color::DarkGray)
                    };
                    let name = resolve_name(uid, &self.local_user_id, &self.nicknames);
                    let name_style = if is_me {
                        Style::default()
                            .fg(Color::Green)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(Color::White)
                    };
                    ListItem::new(Line::from(vec![
                        Span::styled(dot, dot_style),
                        Span::styled(name, name_style),
                    ]))
                })
                .collect();

            List::new(member_items)
                .block(
                    Block::default()
                        .title(format!(" Members ({}) ", members.len()))
                        .borders(Borders::ALL)
                        .border_type(BorderType::Rounded)
                        .border_style(Style::default().fg(Color::DarkGray)),
                )
                .render(cols[2], buf);
        }

        // Render active modal overlay if any
        if let Some(modal) = &self.modal {
            render_channel_modal(
                modal,
                &self.contacts,
                &self.online_users,
                &self.members_by_channel,
                area,
                buf,
            );
        }
    }
}

fn render_channel_modal(
    modal: &ChannelModal,
    contacts: &[ContactRecord],
    online_users: &HashSet<UserId>,
    members_by_channel: &HashMap<ConversationId, Vec<UserId>>,
    area: Rect,
    buf: &mut Buffer,
) {
    match modal {
        ChannelModal::CreateChannel { name } => {
            let [v] = Layout::vertical([Constraint::Length(8)])
                .flex(Flex::Center)
                .areas(area);
            let [popup] = Layout::horizontal([Constraint::Percentage(60)])
                .flex(Flex::Center)
                .areas(v);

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
                    Constraint::Length(1),
                ])
                .split(inner);

            Paragraph::new(Line::from(Span::styled(
                "Enter a name for the new decentralized channel:",
                Style::default().fg(Color::Gray),
            )))
            .render(rows[0], buf);

            name.render_box(
                " Channel Name ",
                "e.g. engineering, gaming, random",
                true,
                rows[1],
                buf,
            );

            Paragraph::new(Line::from(Span::styled(
                "[Enter] Create   [Esc] Cancel",
                Style::default().fg(Color::Yellow),
            )))
            .render(rows[2], buf);
        }
        ChannelModal::InviteDmUser {
            channel_id,
            channel_name,
            selected_contact,
        } => {
            let height = (contacts.len() as u16 + 6).clamp(8, 18);
            let [v] = Layout::vertical([Constraint::Length(height)])
                .flex(Flex::Center)
                .areas(area);
            let [popup] = Layout::horizontal([Constraint::Percentage(65)])
                .flex(Flex::Center)
                .areas(v);

            Clear.render(popup, buf);
            let outer = Block::default()
                .title(format!(" Invite DM User to #{channel_name} "))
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

impl super::Handler for Channels {
    fn handle_key(
        &mut self,
        event_sender: &mut EventSender,
        key_event: KeyEvent,
    ) -> color_eyre::Result<()> {
        // 1. Handle modal input first
        if let Some(modal) = self.modal.take() {
            match modal {
                ChannelModal::CreateChannel { mut name } => match key_event.code {
                    KeyCode::Esc => return Ok(()),
                    KeyCode::Enter => {
                        let clean = name.take_trimmed();
                        if !clean.is_empty() {
                            event_sender.send(AppEvent::CreateChannel(clean))?;
                        }
                        return Ok(());
                    }
                    _ => {
                        name.handle_key(key_event);
                        self.modal = Some(ChannelModal::CreateChannel { name });
                        return Ok(());
                    }
                },
                ChannelModal::InviteDmUser {
                    channel_id,
                    channel_name,
                    mut selected_contact,
                } => match key_event.code {
                    KeyCode::Esc => return Ok(()),
                    KeyCode::Up | KeyCode::Char('k') => {
                        selected_contact = selected_contact.saturating_sub(1);
                        self.modal = Some(ChannelModal::InviteDmUser {
                            channel_id,
                            channel_name,
                            selected_contact,
                        });
                        return Ok(());
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if selected_contact + 1 < self.contacts.len() {
                            selected_contact += 1;
                        }
                        self.modal = Some(ChannelModal::InviteDmUser {
                            channel_id,
                            channel_name,
                            selected_contact,
                        });
                        return Ok(());
                    }
                    KeyCode::Enter => {
                        if let Some(contact) = self.contacts.get(selected_contact) {
                            event_sender.send(AppEvent::InviteUserToChannel {
                                conversation_id: channel_id,
                                channel_name,
                                invitee_user_id: contact.user_id.clone(),
                                invitee_nickname: contact.nickname.clone(),
                            })?;
                        }
                        return Ok(());
                    }
                    _ => {
                        self.modal = Some(ChannelModal::InviteDmUser {
                            channel_id,
                            channel_name,
                            selected_contact,
                        });
                        return Ok(());
                    }
                },
            }
        }

        // 2. Ctrl shortcuts work in both Sidebar and Composer focus
        if key_event.modifiers == KeyModifiers::CONTROL {
            match key_event.code {
                KeyCode::Char('n' | 'N') => {
                    self.open_create_channel_modal();
                    return Ok(());
                }
                KeyCode::Char('i' | 'I') => {
                    self.open_invite_dm_modal();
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
            ChannelFocus::Composer => match key_event.code {
                KeyCode::Esc | KeyCode::Tab => {
                    self.focus = ChannelFocus::Sidebar;
                    Ok(())
                }
                KeyCode::Enter => {
                    let text = self.composer.take_trimmed();
                    if !text.is_empty() {
                        if let Some(cid) = self.selected_channel().map(|(cid, _)| cid.clone()) {
                            self.scroll_from_bottom = 0;
                            event_sender.send(AppEvent::SendMessage {
                                conversation_id: cid,
                                text,
                                recipient_user: None,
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
            ChannelFocus::Sidebar => match key_event.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    if self.selected_idx > 0 {
                        self.selected_idx -= 1;
                        self.scroll_from_bottom = 0;
                    }
                    Ok(())
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if self.selected_idx + 1 < self.channels.len() {
                        self.selected_idx += 1;
                        self.scroll_from_bottom = 0;
                    }
                    Ok(())
                }
                KeyCode::Enter | KeyCode::Tab => {
                    if !self.channels.is_empty() {
                        self.focus = ChannelFocus::Composer;
                    } else {
                        self.open_create_channel_modal();
                    }
                    Ok(())
                }
                KeyCode::Char('n') => {
                    self.open_create_channel_modal();
                    Ok(())
                }
                KeyCode::Char('i') => {
                    self.open_invite_dm_modal();
                    Ok(())
                }
                KeyCode::Char('m') => {
                    self.show_members = !self.show_members;
                    Ok(())
                }
                KeyCode::Char('d') => {
                    if let Some((cid, _)) = self.selected_channel() {
                        event_sender.send(AppEvent::LeaveChannel(cid.clone()))?;
                    }
                    Ok(())
                }
                _ => Ok(()),
            },
        }
    }
}
