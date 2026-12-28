mod call_stage;
mod modals;

use std::collections::{HashMap, HashSet};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, List, ListItem, Paragraph, Widget},
};
use streuen_chat::{ActiveCallSnapshot, AppAudioSource, CallParticipant, ScreenShareSource};
use streuen_storage::{
    ChannelInfo, ChannelKind, ContactRecord, ConversationId, MessageBlock, UserId,
};

use crate::event::{AppEvent, EventSender};
use crate::ui::chat_view::{render_message_pane, resolve_name};
use crate::ui::input::TextInput;
use crate::ui::widgets::PaneFocus;

use self::call_stage::{CallStageContext, render_call_stage_panel};
use self::modals::{ChannelModal, WatchableSharer, render_channel_modal};

pub struct Channels {
    local_user_id: UserId,
    channels: Vec<ChannelInfo>,
    contacts: Vec<ContactRecord>,
    online_users: HashSet<UserId>,
    nicknames: HashMap<UserId, String>,
    members_by_channel: HashMap<ConversationId, Vec<UserId>>,
    messages_by_channel: HashMap<ConversationId, Vec<MessageBlock>>,
    call_participants_by_channel: HashMap<ConversationId, Vec<CallParticipant>>,
    active_call: Option<ActiveCallSnapshot>,
    call_window_open: bool,
    selected_idx: usize,
    focus: PaneFocus,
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
            call_participants_by_channel: HashMap::new(),
            active_call: None,
            call_window_open: false,
            selected_idx: 0,
            focus: PaneFocus::Sidebar,
            show_members: true,
            composer: TextInput::new(),
            scroll_from_bottom: 0,
            modal: None,
        }
    }

    pub fn is_capturing_text(&self) -> bool {
        self.focus == PaneFocus::Composer || self.modal.is_some()
    }

    pub fn mode_label(&self) -> &'static str {
        if self.modal.is_some() {
            "MODAL"
        } else if self.focus == PaneFocus::Composer {
            "TYPING"
        } else {
            "NORMAL"
        }
    }

    pub fn hint_bar(&self) -> &'static str {
        if let Some(modal) = &self.modal {
            match modal {
                ChannelModal::CreateChannel { .. } => {
                    "Tab: Name/Type  ←/→: Text/Voice/Video  Enter: Create  Esc: Cancel"
                }
                ChannelModal::InviteDmUser { .. } => {
                    "j/k: Select DM Contact  Enter: Send Invite  Esc: Cancel"
                }
                ChannelModal::ScreenSharePicker { .. } => {
                    "j/k: Select  Tab: Monitors/Apps  Space: App Audio  Enter: Share  Esc: Cancel"
                }
                ChannelModal::WatchScreenShare { .. } => {
                    "j/k: Select Sharer  Enter: Watch in Call Window  Esc: Cancel"
                }
            }
        } else if self.focus == PaneFocus::Composer {
            "Enter: Send  Esc/Tab: Sidebar  PgUp/PgDn: Scroll  Ctrl+N: New  Ctrl+I: Invite"
        } else if self.active_call.is_some() {
            if self.call_window_open {
                "j/k: Select  s: Share  w: Watch  o: Focus Window  O: Close  u: Mute  f: Deafen  v: Video  x: Drop"
            } else {
                "j/k: Select  s: Share  w: Watch  o: Pop Out  u: Mute  f: Deafen  v: Video  x: Drop  Enter: Chat"
            }
        } else if self
            .selected_channel()
            .map(|c| c.kind.is_call_channel())
            .unwrap_or(false)
        {
            "j/k: Select  c: Join Call  Enter/Tab: Chat  n: New Channel  i: Invite DM User  m: Members  d: Leave"
        } else {
            "j/k: Select  Enter/Tab: Type  n: New Channel  i: Invite DM User  m: Members  d: Leave"
        }
    }

    pub fn selected_channel(&self) -> Option<&ChannelInfo> {
        self.channels.get(self.selected_idx)
    }

    pub fn select_channel_by_id(&mut self, id: &ConversationId) {
        if let Some(pos) = self
            .channels
            .iter()
            .position(|c| &c.conversation_id == id)
        {
            self.selected_idx = pos;
            self.scroll_from_bottom = 0;
        }
    }

    pub fn open_create_channel_modal(&mut self) {
        self.modal = Some(ChannelModal::CreateChannel {
            name: TextInput::new(),
            kind: ChannelKind::Text,
            active_field: 0,
        });
    }

    pub fn open_invite_dm_modal(&mut self) {
        if let Some(ch) = self.selected_channel() {
            self.modal = Some(ChannelModal::InviteDmUser {
                channel_id: ch.conversation_id.clone(),
                channel_name: ch.name.clone(),
                channel_kind: ch.kind,
                selected_contact: 0,
            });
        }
    }

    pub fn open_screen_share_picker(
        &mut self,
        sources: Vec<ScreenShareSource>,
        app_audio_sources: Vec<AppAudioSource>,
        default_audio: bool,
        error: Option<String>,
    ) {
        let default_tab = if sources.iter().any(|s| s.kind.is_monitor()) {
            0
        } else {
            1
        };
        self.modal = Some(ChannelModal::ScreenSharePicker {
            active_tab: default_tab,
            sources,
            app_audio_sources,
            selected_idx: 0,
            share_audio: default_audio,
            selected_audio_app: 0,
            error,
        });
    }

    pub fn update_screen_share_picker_sources(
        &mut self,
        sources: Vec<ScreenShareSource>,
        app_audio_sources: Vec<AppAudioSource>,
        error: Option<String>,
    ) {
        if let Some(ChannelModal::ScreenSharePicker {
            sources: cur_sources,
            app_audio_sources: cur_audio,
            selected_idx,
            selected_audio_app,
            error: cur_err,
            ..
        }) = &mut self.modal
        {
            *cur_sources = sources;
            *cur_audio = app_audio_sources;
            *selected_idx = 0;
            *selected_audio_app = 0;
            *cur_err = error;
        }
    }

    pub fn open_watch_screen_share_picker(&mut self) -> Option<UserId> {
        let call = self.active_call.as_ref()?;
        let sharers: Vec<WatchableSharer> = call
            .participants
            .iter()
            .filter(|p| p.user_id != self.local_user_id && p.screen_sharing)
            .map(|p| WatchableSharer {
                user_id: p.user_id.clone(),
                display_name: resolve_name(&p.user_id, &self.local_user_id, &self.nicknames),
                label: p
                    .screen_share_label
                    .clone()
                    .unwrap_or_else(|| "Screen".to_string()),
                has_audio: p.screen_share_audio,
                watching: call.watched_screen_shares.contains(&p.user_id),
            })
            .collect();
        if sharers.is_empty() {
            return None;
        }
        if sharers.len() == 1 {
            return Some(sharers[0].user_id.clone());
        }
        self.modal = Some(ChannelModal::WatchScreenShare {
            sharers,
            selected_idx: 0,
        });
        None
    }

    pub fn set_call_window_open(&mut self, open: bool) {
        self.call_window_open = open;
    }

    pub fn refresh(&mut self, chat_app: &streuen_chat::ChatApp) {
        let prev_selected = self.selected_channel().map(|c| c.conversation_id.clone());

        self.local_user_id = chat_app.user_id();
        self.channels = chat_app.channels_with_info();
        self.channels.sort_by(|a, b| {
            a.kind
                .cmp(&b.kind)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });

        self.contacts = chat_app.contacts();
        self.contacts
            .sort_by_key(|c| c.nickname.to_lowercase());

        self.online_users.clear();
        self.nicknames = chat_app.known_display_names().into_iter().collect();
        for c in &self.contacts {
            if chat_app.is_user_online(&c.user_id) {
                self.online_users.insert(c.user_id.clone());
            }
            self.nicknames.insert(c.user_id.clone(), c.nickname.clone());
        }

        self.active_call = chat_app.active_call_light().map(|l| l.snapshot);
        self.members_by_channel.clear();
        self.messages_by_channel.clear();
        self.call_participants_by_channel.clear();

        for ch in &self.channels {
            let cid = &ch.conversation_id;
            let mut participants = chat_app.channel_participants(cid);
            if !participants.contains(&self.local_user_id) {
                participants.insert(0, self.local_user_id.clone());
            }
            self.members_by_channel.insert(cid.clone(), participants);
            self.messages_by_channel
                .insert(cid.clone(), chat_app.messages_for(cid));
            if ch.kind.is_call_channel() {
                self.call_participants_by_channel
                    .insert(cid.clone(), chat_app.call_participants_for(cid));
            }
        }

        if let Some(prev_cid) = prev_selected
            && let Some(pos) = self
                .channels
                .iter()
                .position(|c| c.conversation_id == prev_cid)
        {
            self.selected_idx = pos;
        }
        if self.selected_idx >= self.channels.len() {
            self.selected_idx = self.channels.len().saturating_sub(1);
        }
    }

    fn current_messages(&self) -> &[MessageBlock] {
        self.selected_channel()
            .and_then(|ch| self.messages_by_channel.get(&ch.conversation_id))
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    fn current_members(&self) -> &[UserId] {
        self.selected_channel()
            .and_then(|ch| self.members_by_channel.get(&ch.conversation_id))
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    fn is_in_selected_call(&self) -> bool {
        match (&self.active_call, self.selected_channel()) {
            (Some(call), Some(ch)) => call.conversation_id == ch.conversation_id,
            _ => false,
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
                    Constraint::Percentage(24),
                    Constraint::Percentage(54),
                    Constraint::Percentage(22),
                ])
                .split(area)
        } else {
            Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(26), Constraint::Percentage(74)])
                .split(area)
        };

        // Left pane: Unified Text (#), Voice (🔊), and Video (📹) channel list
        let sidebar_focused = self.focus == PaneFocus::Sidebar && self.modal.is_none();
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
                    " Text, Voice, or Video.",
                    Style::default().fg(Color::DarkGray),
                )),
            ])
            .block(sidebar_block)
            .render(cols[0], buf);
        } else {
            let active_call_id = self.active_call.as_ref().map(|c| &c.conversation_id);
            let items: Vec<ListItem> = self
                .channels
                .iter()
                .enumerate()
                .map(|(i, ch)| {
                    let selected = i == self.selected_idx;
                    let member_count = self
                        .members_by_channel
                        .get(&ch.conversation_id)
                        .map(|m| m.len())
                        .unwrap_or(1);
                    let in_call_here = active_call_id == Some(&ch.conversation_id);
                    let callers = self
                        .call_participants_by_channel
                        .get(&ch.conversation_id)
                        .map(|v| v.len())
                        .unwrap_or(0);

                    let name_style = if selected {
                        Style::default()
                            .fg(Color::Black)
                            .bg(Color::Yellow)
                            .add_modifier(Modifier::BOLD)
                    } else if in_call_here {
                        Style::default()
                            .fg(Color::Green)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(Color::White)
                    };

                    let mut spans = vec![
                        Span::styled(format!(" {}{} ", ch.kind.icon(), ch.name), name_style),
                        Span::styled(
                            format!("({member_count})"),
                            Style::default().fg(Color::DarkGray),
                        ),
                    ];
                    if in_call_here {
                        spans.push(Span::raw(" "));
                        spans.push(Span::styled(
                            " LIVE ",
                            Style::default()
                                .fg(Color::Black)
                                .bg(Color::LightGreen)
                                .add_modifier(Modifier::BOLD),
                        ));
                    } else if ch.kind.is_call_channel() && callers > 0 {
                        spans.push(Span::styled(
                            format!(" ●{callers}"),
                            Style::default()
                                .fg(Color::Green)
                                .add_modifier(Modifier::BOLD),
                        ));
                    }
                    ListItem::new(Line::from(spans))
                })
                .collect();
            List::new(items).block(sidebar_block).render(cols[0], buf);
        }

        // Center pane: optional Call Stage (for Voice/Video) + Messages + Composer.
        // Video is never rendered in the terminal window — only in the popped-out call window.
        let selected_call_ch = self
            .selected_channel()
            .filter(|c| c.kind.is_call_channel());
        let in_selected_call = self.is_in_selected_call();

        let call_panel_height = if selected_call_ch.is_some() {
            if in_selected_call {
                let participant_rows = self
                    .active_call
                    .as_ref()
                    .map(|c| c.participants.len() as u16)
                    .unwrap_or(1);
                (7 + participant_rows)
                    .clamp(9, 14)
                    .min(cols[1].height.saturating_sub(5).max(6))
            } else {
                6
            }
        } else {
            0
        };

        let center = if call_panel_height > 0 {
            Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(call_panel_height),
                    Constraint::Min(4),
                    Constraint::Length(3),
                ])
                .split(cols[1])
        } else {
            Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Min(4), Constraint::Length(3)])
                .split(cols[1])
        };

        let (msg_area, composer_area) = if let Some(ch) = selected_call_ch {
            render_call_stage_panel(
                &CallStageContext {
                    channel: ch,
                    active_call: self.active_call.as_ref(),
                    call_window_open: self.call_window_open,
                    call_participants_by_channel: &self.call_participants_by_channel,
                    local_user_id: &self.local_user_id,
                    nicknames: &self.nicknames,
                },
                center[0],
                buf,
            );
            (center[1], center[2])
        } else {
            (center[0], center[1])
        };

        let messages = self.current_messages();
        let members = self.current_members();
        let (chat_title, empty_hint) = match self.selected_channel() {
            Some(ch) => (
                format!(
                    " {}{} [{}] · {} member(s) · {} block(s) [i: Invite] ",
                    ch.kind.icon(),
                    ch.name,
                    ch.kind.label(),
                    members.len(),
                    messages.len()
                ),
                if ch.kind.is_call_channel() {
                    "Press [c] to join the call, [Enter]/[Tab] to chat, or [i] to invite a DM contact."
                } else {
                    "Channel created! Press [Enter]/[Tab] to send a message or [i] to invite a DM contact."
                },
            ),
            None => (
                " Channel ".to_string(),
                "Press [n] to create your first decentralized Text, Voice, or Video channel.",
            ),
        };

        render_message_pane(
            &chat_title,
            empty_hint,
            messages,
            &self.local_user_id,
            &self.nicknames,
            self.scroll_from_bottom,
            msg_area,
            buf,
        );

        let composer_title = if self.focus == PaneFocus::Composer {
            " Message [Enter: send | Esc/Tab: sidebar] "
        } else {
            " Message [Enter/Tab to type] "
        };
        self.composer.render_box(
            composer_title,
            "Type a channel message...",
            self.focus == PaneFocus::Composer && self.modal.is_none(),
            composer_area,
            buf,
        );

        // Optional right pane: Channel Members (with live in-call badges)
        if display_members {
            let active_call_users: HashSet<UserId> = self
                .selected_channel()
                .and_then(|ch| self.call_participants_by_channel.get(&ch.conversation_id))
                .map(|list| list.iter().map(|p| p.user_id.clone()).collect())
                .unwrap_or_default();

            let member_items: Vec<ListItem> = members
                .iter()
                .map(|uid| {
                    let is_me = uid == &self.local_user_id;
                    let online = is_me || self.online_users.contains(uid);
                    let in_call = active_call_users.contains(uid);
                    let dot = if in_call {
                        "🔊 "
                    } else if online {
                        "● "
                    } else {
                        "○ "
                    };
                    let dot_style = if in_call || online {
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

impl super::Handler for Channels {
    fn handle_key(
        &mut self,
        event_sender: &mut EventSender,
        key_event: KeyEvent,
    ) -> color_eyre::Result<()> {
        if let Some(modal) = self.modal.take() {
            self.modal = modals::handle_modal_key(modal, &self.contacts, event_sender, key_event)?;
            return Ok(());
        }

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

        match self.focus {
            PaneFocus::Composer => match key_event.code {
                KeyCode::Esc | KeyCode::Tab => {
                    self.focus = PaneFocus::Sidebar;
                    Ok(())
                }
                KeyCode::Enter => {
                    let text = self.composer.take_trimmed();
                    if !text.is_empty()
                        && let Some(cid) =
                            self.selected_channel().map(|c| c.conversation_id.clone())
                    {
                        self.scroll_from_bottom = 0;
                        event_sender.send(AppEvent::SendMessage {
                            conversation_id: cid,
                            text,
                            recipient_user: None,
                        })?;
                    }
                    Ok(())
                }
                _ => {
                    self.composer.handle_key(key_event);
                    Ok(())
                }
            },
            PaneFocus::Sidebar => match key_event.code {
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
                        self.focus = PaneFocus::Composer;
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
                KeyCode::Char('c') => {
                    if let Some(ch) = self.selected_channel()
                        && ch.kind.is_call_channel()
                    {
                        event_sender.send(AppEvent::JoinCall(ch.conversation_id.clone()))?;
                    }
                    Ok(())
                }
                KeyCode::Char('m') => {
                    self.show_members = !self.show_members;
                    Ok(())
                }
                KeyCode::Char('d') => {
                    if let Some(ch) = self.selected_channel() {
                        event_sender.send(AppEvent::LeaveChannel(ch.conversation_id.clone()))?;
                    }
                    Ok(())
                }
                _ => Ok(()),
            },
        }
    }
}
