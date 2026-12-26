use std::collections::{HashMap, HashSet};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Direction, Flex, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, List, ListItem, Paragraph, Widget},
};
use streuen_chat::{ActiveCallSnapshot, CallParticipant};
use streuen_storage::{ChannelInfo, ChannelKind, ContactRecord, ConversationId, MessageBlock, UserId};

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
            call_participants_by_channel: HashMap::new(),
            active_call: None,
            call_window_open: false,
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
                ChannelModal::CreateChannel { .. } => {
                    "Tab: Name/Type  ←/→: Text/Voice/Video  Enter: Create  Esc: Cancel"
                }
                ChannelModal::InviteDmUser { .. } => {
                    "j/k: Select DM Contact  Enter: Send Invite  Esc: Cancel"
                }
            }
        } else if self.focus == ChannelFocus::Composer {
            "Enter: Send  Esc/Tab: Sidebar  PgUp/PgDn: Scroll  Ctrl+N: New  Ctrl+I: Invite"
        } else if self.active_call.is_some() {
            if self.call_window_open {
                "j/k: Select  o: Focus Call Window  O: Close Window  u: Mute  f: Deafen  v: Video  x: Drop  Enter: Chat"
            } else {
                "j/k: Select  o: Pop Out Call  x: Drop Call  u: Mute  f: Deafen  v: Video  n: New  i: Invite  Enter: Chat"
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

    pub fn set_call_window_open(&mut self, open: bool) {
        self.call_window_open = open;
    }

    pub fn refresh(&mut self, chat_app: &streuen_chat::ChatApp) {
        let prev_selected = self
            .selected_channel()
            .map(|c| c.conversation_id.clone());

        self.local_user_id = chat_app.user_id();
        self.channels = chat_app.channels_with_info();
        self.channels.sort_by(|a, b| {
            a.kind
                .cmp(&b.kind)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });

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

        self.active_call = chat_app.active_call_light().map(|(s, _, _)| s);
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

        if let Some(prev_cid) = prev_selected {
            if let Some(pos) = self
                .channels
                .iter()
                .position(|c| c.conversation_id == prev_cid)
            {
                self.selected_idx = pos;
            }
        }
        if self.selected_idx >= self.channels.len() {
            self.selected_idx = self.channels.len().saturating_sub(1);
        }
    }

    fn current_messages(&self) -> &[MessageBlock] {
        if let Some(ch) = self.selected_channel() {
            self.messages_by_channel
                .get(&ch.conversation_id)
                .map(|v| v.as_slice())
                .unwrap_or(&[])
        } else {
            &[]
        }
    }

    fn current_members(&self) -> &[UserId] {
        if let Some(ch) = self.selected_channel() {
            self.members_by_channel
                .get(&ch.conversation_id)
                .map(|v| v.as_slice())
                .unwrap_or(&[])
        } else {
            &[]
        }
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
                    " Text, Voice, or Video.",
                    Style::default().fg(Color::DarkGray),
                )),
            ])
            .block(sidebar_block)
            .render(cols[0], buf);
        } else {
            let active_call_id = self
                .active_call
                .as_ref()
                .map(|c| &c.conversation_id);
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
        let selected_is_call = self
            .selected_channel()
            .map(|c| c.kind.is_call_channel())
            .unwrap_or(false);
        let in_selected_call = self.is_in_selected_call();

        let call_panel_height = if selected_is_call {
            if in_selected_call {
                let participant_rows = self
                    .active_call
                    .as_ref()
                    .map(|c| c.participants.len() as u16)
                    .unwrap_or(1);
                let desired = 7 + participant_rows;
                desired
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

        let (msg_area, composer_area) = if call_panel_height > 0 {
            render_call_stage_panel(
                self.selected_channel(),
                self.active_call.as_ref(),
                self.call_window_open,
                &self.call_participants_by_channel,
                &self.local_user_id,
                &self.nicknames,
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

        let composer_title = if self.focus == ChannelFocus::Composer {
            " Message [Enter: send | Esc/Tab: sidebar] "
        } else {
            " Message [Enter/Tab to type] "
        };
        self.composer.render_box(
            composer_title,
            "Type a channel message...",
            self.focus == ChannelFocus::Composer && self.modal.is_none(),
            composer_area,
            buf,
        );

        // Optional right pane: Channel Members (with live in-call badges!)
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

/// Render the Voice/Video Call Stage panel (text controls & roster only; video is shown only
/// once the call is popped out to a dedicated window).
#[allow(clippy::too_many_arguments)]
fn render_call_stage_panel(
    selected_channel: Option<&ChannelInfo>,
    active_call: Option<&ActiveCallSnapshot>,
    call_window_open: bool,
    call_participants_by_channel: &HashMap<ConversationId, Vec<CallParticipant>>,
    local_user_id: &UserId,
    nicknames: &HashMap<UserId, String>,
    area: Rect,
    buf: &mut Buffer,
) {
    let selected_is_call = selected_channel
        .map(|c| c.kind.is_call_channel())
        .unwrap_or(false);

    // Compact persistent bar if user is in a call while viewing a Text channel
    if !selected_is_call {
        if let Some(call) = active_call {
            let mute_badge = if call.local_muted { "🔇 Muted" } else { "🎙 Live" };
            let deaf_badge = if call.local_deafened { " 🔕 Deaf" } else { "" };
            let vid_badge = if call.channel_kind.supports_video() {
                if call.local_video_enabled {
                    " 📹 Cam On"
                } else {
                    " 📹 Cam Off"
                }
            } else {
                ""
            };
            let line = Line::from(vec![
                Span::styled(
                    format!(" {} In Call: {} ", call.channel_kind.icon(), call.channel_name),
                    Style::default()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!(
                        "({} in call) · {mute_badge}{deaf_badge}{vid_badge} · ",
                        call.participants.len()
                    ),
                    Style::default().fg(Color::White),
                ),
                Span::styled(
                    "[x] Drop  [u] Mute  [f] Deafen",
                    Style::default().fg(Color::Yellow),
                ),
            ]);
            Paragraph::new(line)
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_type(BorderType::Rounded)
                        .border_style(Style::default().fg(Color::Green)),
                )
                .render(area, buf);
        }
        return;
    }

    let Some(ch) = selected_channel else {
        return;
    };

    let in_this_call = active_call
        .map(|c| c.conversation_id == ch.conversation_id)
        .unwrap_or(false);

    let border_color = if in_this_call {
        Color::LightGreen
    } else {
        Color::Cyan
    };
    let border_type = if in_this_call {
        BorderType::Double
    } else {
        BorderType::Rounded
    };

    let title_line = if in_this_call {
        Line::from(vec![
            Span::raw(" "),
            Span::styled(
                format!(" ● LIVE {} CALL — CONNECTED ", ch.kind.label().to_uppercase()),
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::LightGreen)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("  {}{} · 🔒 PQ-E2EE ", ch.kind.icon(), ch.name),
                Style::default()
                    .fg(Color::LightGreen)
                    .add_modifier(Modifier::BOLD),
            ),
        ])
    } else {
        Line::from(Span::styled(
            format!(
                " {} {} Channel — Ready [c: Join Call] ",
                ch.kind.icon(),
                ch.kind.label()
            ),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ))
    };

    let outer = Block::default()
        .title(title_line)
        .borders(Borders::ALL)
        .border_type(border_type)
        .border_style(
            Style::default()
                .fg(border_color)
                .add_modifier(Modifier::BOLD),
        );
    let inner = outer.inner(area);
    outer.render(area, buf);

    if in_this_call {
        let Some(call) = active_call else {
            return;
        };

        render_call_info_and_roster(
            call,
            call_window_open,
            local_user_id,
            nicknames,
            inner,
            buf,
        );
    } else {
        let callers = call_participants_by_channel
            .get(&ch.conversation_id)
            .map(|v| v.as_slice())
            .unwrap_or(&[]);
        let mut lines = Vec::new();
        if callers.is_empty() {
            lines.push(Line::from(Span::styled(
                "  No one is currently in this call.",
                Style::default().fg(Color::DarkGray),
            )));
        } else {
            let names: Vec<String> = callers
                .iter()
                .map(|p| resolve_name(&p.user_id, local_user_id, nicknames))
                .collect();
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  ● {} in call: ", callers.len()),
                    Style::default()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(names.join(", "), Style::default().fg(Color::White)),
            ]));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(vec![
            Span::styled(
                "  [c] Join Call",
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("   "),
            Span::styled("[i] Invite DM User", Style::default().fg(Color::Yellow)),
            Span::raw("   "),
            Span::styled(
                "[4] Audio/Video Settings",
                Style::default().fg(Color::Cyan),
            ),
        ]));
        Paragraph::new(lines).render(inner, buf);
    }
}

fn render_call_info_and_roster(
    call: &ActiveCallSnapshot,
    call_window_open: bool,
    local_user_id: &UserId,
    nicknames: &HashMap<UserId, String>,
    area: Rect,
    buf: &mut Buffer,
) {
    let mut lines = Vec::new();

    // Controls line
    let mut ctrl_spans = vec![
        Span::styled(
            " [x] Drop ",
            Style::default()
                .fg(Color::White)
                .bg(Color::Red)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(
            if call.local_muted {
                " [u] Unmute 🔇 "
            } else {
                " [u] Mute 🎙 "
            },
            if call.local_muted {
                Style::default().fg(Color::Black).bg(Color::Yellow)
            } else {
                Style::default().fg(Color::Black).bg(Color::Cyan)
            },
        ),
        Span::raw(" "),
        Span::styled(
            if call.local_deafened {
                " [f] Undeaf 🔕 "
            } else {
                " [f] Deafen 🔊 "
            },
            if call.local_deafened {
                Style::default().fg(Color::Black).bg(Color::Yellow)
            } else {
                Style::default().fg(Color::White).bg(Color::DarkGray)
            },
        ),
    ];
    if call.channel_kind.supports_video() {
        ctrl_spans.push(Span::raw(" "));
        ctrl_spans.push(Span::styled(
            if call.local_video_enabled {
                " [v] Cam Off 📹 "
            } else {
                " [v] Cam On 📹 "
            },
            if call.local_video_enabled {
                Style::default().fg(Color::Black).bg(Color::Green)
            } else {
                Style::default().fg(Color::White).bg(Color::DarkGray)
            },
        ));
    }
    ctrl_spans.push(Span::raw(" "));
    ctrl_spans.push(Span::styled(
        if call_window_open {
            " [o] Focus Window ↗ "
        } else {
            " [o] Pop Out ↗ "
        },
        if call_window_open {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Magenta)
                .add_modifier(Modifier::BOLD)
        },
    ));
    if call_window_open {
        ctrl_spans.push(Span::raw(" "));
        ctrl_spans.push(Span::styled(
            " [O] Close Window ",
            Style::default().fg(Color::White).bg(Color::DarkGray),
        ));
    }
    lines.push(Line::from(ctrl_spans));

    // Engine & packet telemetry
    lines.push(Line::from(vec![
        Span::styled("  Audio:   ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            call.audio_engine_status.clone(),
            Style::default().fg(Color::Gray),
        ),
    ]));
    if call.channel_kind.supports_video() {
        let video_hint = if call_window_open {
            format!("{} · Video open in popped-out window", call.video_engine_status)
        } else {
            format!(
                "{} · Video shown only when popped out (press [o] or Ctrl+O)",
                call.video_engine_status
            )
        };
        lines.push(Line::from(vec![
            Span::styled("  Video:   ", Style::default().fg(Color::DarkGray)),
            Span::styled(video_hint, Style::default().fg(Color::Magenta)),
        ]));
    }
    let relay_suffix = if call.relayed_tx_packets > 0 || call.relayed_rx_packets > 0 {
        format!(
            " · Relay {}/{}",
            call.relayed_tx_packets, call.relayed_rx_packets
        )
    } else {
        String::new()
    };
    lines.push(Line::from(vec![
        Span::styled("  Stream:  ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            format!(
                "TX/RX Audio {}/{} · Video {}/{}{relay_suffix}",
                call.tx_audio_packets,
                call.rx_audio_packets,
                call.tx_video_frames,
                call.rx_video_frames
            ),
            Style::default().fg(Color::Cyan),
        ),
    ]));

    // Live participant roster with VU level meters
    for p in &call.participants {
        let name = resolve_name(&p.user_id, local_user_id, nicknames);
        let meter = format_vu_bar(p.audio_level, 8);
        let dot_style = if p.speaking && !p.muted {
            Style::default()
                .fg(Color::LightGreen)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        let mut badges = String::new();
        if p.muted {
            badges.push_str(" 🔇");
        }
        if p.deafened {
            badges.push_str(" 🔕");
        }
        if p.video_enabled {
            badges.push_str(" 📹");
        }
        lines.push(Line::from(vec![
            Span::styled("  ● ", dot_style),
            Span::styled(
                format!("{name:<12} "),
                Style::default()
                    .fg(if &p.user_id == local_user_id {
                        Color::Green
                    } else {
                        Color::White
                    })
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!("[{meter}]"), dot_style),
            Span::styled(badges, Style::default().fg(Color::Yellow)),
        ]));
    }

    Paragraph::new(lines).render(area, buf);
}

pub fn format_vu_bar(level: u8, width: usize) -> String {
    let filled = ((level as usize * width) + 50) / 100;
    let filled = filled.min(width);
    let empty = width.saturating_sub(filled);
    format!("{}{}", "█".repeat(filled), "░".repeat(empty))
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
        ChannelModal::CreateChannel {
            name,
            kind,
            active_field,
        } => {
            let [v] = Layout::vertical([Constraint::Length(12)])
                .flex(Flex::Center)
                .areas(area);
            let [popup] = Layout::horizontal([Constraint::Percentage(65)])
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

            // Channel Type Selector box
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
            let [v] = Layout::vertical([Constraint::Length(height)])
                .flex(Flex::Center)
                .areas(area);
            let [popup] = Layout::horizontal([Constraint::Percentage(65)])
                .flex(Flex::Center)
                .areas(v);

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

impl super::Handler for Channels {
    fn handle_key(
        &mut self,
        event_sender: &mut EventSender,
        key_event: KeyEvent,
    ) -> color_eyre::Result<()> {
        // 1. Handle modal input first
        if let Some(modal) = self.modal.take() {
            match modal {
                ChannelModal::CreateChannel {
                    mut name,
                    mut kind,
                    mut active_field,
                } => match key_event.code {
                    KeyCode::Esc => return Ok(()),
                    KeyCode::Tab | KeyCode::Down | KeyCode::Up => {
                        active_field = (active_field + 1) % 2;
                        self.modal = Some(ChannelModal::CreateChannel {
                            name,
                            kind,
                            active_field,
                        });
                        return Ok(());
                    }
                    KeyCode::Left if active_field == 1 => {
                        kind = kind.prev();
                        self.modal = Some(ChannelModal::CreateChannel {
                            name,
                            kind,
                            active_field,
                        });
                        return Ok(());
                    }
                    KeyCode::Right | KeyCode::Char(' ') if active_field == 1 => {
                        kind = kind.next();
                        self.modal = Some(ChannelModal::CreateChannel {
                            name,
                            kind,
                            active_field,
                        });
                        return Ok(());
                    }
                    KeyCode::Char('h') if active_field == 1 => {
                        kind = kind.prev();
                        self.modal = Some(ChannelModal::CreateChannel {
                            name,
                            kind,
                            active_field,
                        });
                        return Ok(());
                    }
                    KeyCode::Char('l') if active_field == 1 => {
                        kind = kind.next();
                        self.modal = Some(ChannelModal::CreateChannel {
                            name,
                            kind,
                            active_field,
                        });
                        return Ok(());
                    }
                    KeyCode::Enter => {
                        let clean = name.take_trimmed();
                        if !clean.is_empty() {
                            event_sender.send(AppEvent::CreateChannel { name: clean, kind })?;
                        }
                        return Ok(());
                    }
                    _ => {
                        if active_field == 0 {
                            name.handle_key(key_event);
                        }
                        self.modal = Some(ChannelModal::CreateChannel {
                            name,
                            kind,
                            active_field,
                        });
                        return Ok(());
                    }
                },
                ChannelModal::InviteDmUser {
                    channel_id,
                    channel_name,
                    channel_kind,
                    mut selected_contact,
                } => match key_event.code {
                    KeyCode::Esc => return Ok(()),
                    KeyCode::Up | KeyCode::Char('k') => {
                        selected_contact = selected_contact.saturating_sub(1);
                        self.modal = Some(ChannelModal::InviteDmUser {
                            channel_id,
                            channel_name,
                            channel_kind,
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
                            channel_kind,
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
                            channel_kind,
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
                        if let Some(cid) =
                            self.selected_channel().map(|c| c.conversation_id.clone())
                        {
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
                KeyCode::Char('c') => {
                    if let Some(ch) = self.selected_channel() {
                        if ch.kind.is_call_channel() {
                            event_sender.send(AppEvent::JoinCall(ch.conversation_id.clone()))?;
                        }
                    }
                    Ok(())
                }
                KeyCode::Char('x') => {
                    if self.active_call.is_some() {
                        event_sender.send(AppEvent::DropCall)?;
                    }
                    Ok(())
                }
                KeyCode::Char('u') => {
                    if self.active_call.is_some() {
                        event_sender.send(AppEvent::ToggleMute)?;
                    }
                    Ok(())
                }
                KeyCode::Char('f') => {
                    if self.active_call.is_some() {
                        event_sender.send(AppEvent::ToggleDeafen)?;
                    }
                    Ok(())
                }
                KeyCode::Char('v') => {
                    if self
                        .active_call
                        .as_ref()
                        .map(|c| c.channel_kind.supports_video())
                        .unwrap_or(false)
                    {
                        event_sender.send(AppEvent::ToggleVideo)?;
                    }
                    Ok(())
                }
                KeyCode::Char('o') => {
                    if self.active_call.is_some() {
                        event_sender.send(AppEvent::PopOutCall)?;
                    }
                    Ok(())
                }
                KeyCode::Char('O') => {
                    if self.call_window_open {
                        event_sender.send(AppEvent::DockCallWindow)?;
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
