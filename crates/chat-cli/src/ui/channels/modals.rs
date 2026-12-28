use std::collections::{HashMap, HashSet};

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, List, ListItem, Paragraph, Widget},
};
use streuen_chat::{AppAudioSource, ScreenShareConfig, ScreenShareSource, ScreenShareTargetKind};
use streuen_storage::{ChannelKind, ContactRecord, ConversationId, UserId};

use crate::event::{AppEvent, EventSender};
use crate::ui::input::TextInput;
use crate::ui::widgets::centered_modal_rect;

#[derive(Clone, Debug)]
pub(super) struct WatchableSharer {
    pub user_id: UserId,
    pub display_name: String,
    pub label: String,
    pub has_audio: bool,
    pub watching: bool,
}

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
    ScreenSharePicker {
        /// 0 = Monitors, 1 = Applications
        active_tab: usize,
        sources: Vec<ScreenShareSource>,
        app_audio_sources: Vec<AppAudioSource>,
        selected_idx: usize,
        share_audio: bool,
        selected_audio_app: usize,
        error: Option<String>,
    },
    WatchScreenShare {
        sharers: Vec<WatchableSharer>,
        selected_idx: usize,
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
        ChannelModal::ScreenSharePicker {
            active_tab,
            sources,
            app_audio_sources,
            selected_idx,
            share_audio,
            selected_audio_app,
            error,
        } => {
            let filtered: Vec<&ScreenShareSource> = sources
                .iter()
                .filter(|s| {
                    if *active_tab == 0 {
                        s.kind.is_monitor()
                    } else {
                        s.kind.is_application()
                    }
                })
                .collect();
            let height = (filtered.len() as u16 + 11).clamp(12, 22);
            let popup = centered_modal_rect(area, 76, height);
            Clear.render(popup, buf);
            let outer = Block::default()
                .title(" 🖥 Start Screen Share ")
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                );
            let inner = outer.inner(popup);
            outer.render(popup, buf);

            let rows = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(2),
                    Constraint::Min(4),
                    Constraint::Length(3),
                    Constraint::Length(1),
                ])
                .split(inner);

            let tab_style = |is_sel: bool| {
                if is_sel {
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::Cyan)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::Gray)
                }
            };
            let mon_count = sources.iter().filter(|s| s.kind.is_monitor()).count();
            let app_count = sources.iter().filter(|s| s.kind.is_application()).count();
            Paragraph::new(Line::from(vec![
                Span::styled(format!(" 🖥 Monitors ({mon_count}) "), tab_style(*active_tab == 0)),
                Span::raw("   "),
                Span::styled(format!(" ▣ Applications ({app_count}) "), tab_style(*active_tab == 1)),
                Span::raw("   "),
                Span::styled("[Tab] Switch  [r] Refresh", Style::default().fg(Color::DarkGray)),
            ]))
            .render(rows[0], buf);

            if let Some(err) = error {
                Paragraph::new(vec![
                    Line::from(Span::styled(
                        format!("  ! {err}"),
                        Style::default().fg(Color::Yellow),
                    )),
                    Line::from(Span::styled(
                        "  Press [r] to retry after granting permission.",
                        Style::default().fg(Color::Gray),
                    )),
                ])
                .render(rows[1], buf);
            } else if filtered.is_empty() {
                Paragraph::new(Line::from(Span::styled(
                    if *active_tab == 0 {
                        "  No monitors detected. Press [r] to refresh."
                    } else {
                        "  No shareable applications detected. Press [r] to refresh."
                    },
                    Style::default().fg(Color::DarkGray),
                )))
                .render(rows[1], buf);
            } else {
                let items: Vec<ListItem> = filtered
                    .iter()
                    .enumerate()
                    .map(|(i, src)| {
                        let is_sel = i == *selected_idx;
                        let prefix = if is_sel { "> " } else { "  " };
                        let icon = if src.kind.is_monitor() { "🖥" } else { "▣" };
                        let audio_hint = if src.supports_audio { " (audio capable)" } else { "" };
                        let style = if is_sel {
                            Style::default()
                                .fg(Color::Black)
                                .bg(Color::Cyan)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(Color::White)
                        };
                        ListItem::new(format!("{prefix}{icon} {}{audio_hint}", src.label)).style(style)
                    })
                    .collect();
                List::new(items).render(rows[1], buf);
            }

            // Conditional per-application audio toggle
            let selected_src = filtered.get(*selected_idx).copied();
            let audio_line = if *active_tab == 1 {
                if let Some(src) = selected_src {
                    if !src.supports_audio {
                        Line::from(Span::styled(
                            "  Audio: Per-application audio is unavailable on this OS/session",
                            Style::default().fg(Color::DarkGray),
                        ))
                    } else {
                        let check = if *share_audio { "[x]" } else { "[ ]" };
                        let mut spans = vec![
                            Span::styled(
                                format!("  [Space] Share Application Audio: {check} "),
                                Style::default()
                                    .fg(if *share_audio { Color::LightGreen } else { Color::White })
                                    .add_modifier(Modifier::BOLD),
                            ),
                        ];
                        if matches!(src.kind, ScreenShareTargetKind::PortalApplication { .. })
                            && *share_audio
                        {
                            let app_lbl = app_audio_sources
                                .get(*selected_audio_app)
                                .map(|a| a.stream_label.as_str())
                                .unwrap_or("No active app audio streams");
                            spans.push(Span::styled(
                                format!(" · [←/→] Audio App: {app_lbl}"),
                                Style::default().fg(Color::Cyan),
                            ));
                        }
                        Line::from(spans)
                    }
                } else {
                    Line::from("")
                }
            } else {
                Line::from(Span::styled(
                    "  Application audio sharing is available when sharing a single application.",
                    Style::default().fg(Color::DarkGray),
                ))
            };
            Paragraph::new(audio_line)
                .block(
                    Block::default()
                        .borders(Borders::TOP)
                        .border_style(Style::default().fg(Color::DarkGray)),
                )
                .render(rows[2], buf);

            Paragraph::new(Line::from(Span::styled(
                "[j/k] Select  [Tab] Monitors/Apps  [Space] App Audio  [Enter] Share  [Esc] Cancel",
                Style::default().fg(Color::Yellow),
            )))
            .render(rows[3], buf);
        }
        ChannelModal::WatchScreenShare {
            sharers,
            selected_idx,
        } => {
            let height = (sharers.len() as u16 + 6).clamp(8, 16);
            let popup = centered_modal_rect(area, 68, height);
            Clear.render(popup, buf);
            let outer = Block::default()
                .title(" 🖥 Watch Screen Share (Pops Out Call Window) ")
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
                .constraints([Constraint::Min(3), Constraint::Length(1)])
                .split(inner);

            let items: Vec<ListItem> = sharers
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    let is_sel = i == *selected_idx;
                    let prefix = if is_sel { "> " } else { "  " };
                    let audio = if s.has_audio { " 🔊" } else { "" };
                    let status = if s.watching { " [Watching]" } else { "" };
                    let style = if is_sel {
                        Style::default()
                            .fg(Color::Black)
                            .bg(Color::Magenta)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(Color::White)
                    };
                    ListItem::new(format!(
                        "{prefix}🖥 {} — {}{audio}{status}",
                        s.display_name, s.label
                    ))
                    .style(style)
                })
                .collect();
            List::new(items).render(rows[0], buf);
            Paragraph::new(Line::from(Span::styled(
                "[j/k] Select Sharer   [Enter] Watch in Call Window   [Esc] Cancel",
                Style::default().fg(Color::Yellow),
            )))
            .render(rows[1], buf);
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
        ChannelModal::ScreenSharePicker {
            mut active_tab,
            sources,
            app_audio_sources,
            mut selected_idx,
            mut share_audio,
            mut selected_audio_app,
            error,
        } => {
            let filtered_count = |tab: usize| -> usize {
                sources
                    .iter()
                    .filter(|s| {
                        if tab == 0 {
                            s.kind.is_monitor()
                        } else {
                            s.kind.is_application()
                        }
                    })
                    .count()
            };
            match key_event.code {
                KeyCode::Esc => Ok(None),
                KeyCode::Tab => {
                    active_tab = (active_tab + 1) % 2;
                    selected_idx = 0;
                    Ok(Some(ChannelModal::ScreenSharePicker {
                        active_tab,
                        sources,
                        app_audio_sources,
                        selected_idx,
                        share_audio,
                        selected_audio_app,
                        error,
                    }))
                }
                KeyCode::Char('r') => {
                    event_sender.send(AppEvent::RefreshScreenShareSources)?;
                    Ok(Some(ChannelModal::ScreenSharePicker {
                        active_tab,
                        sources,
                        app_audio_sources,
                        selected_idx,
                        share_audio,
                        selected_audio_app,
                        error,
                    }))
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    selected_idx = selected_idx.saturating_sub(1);
                    Ok(Some(ChannelModal::ScreenSharePicker {
                        active_tab,
                        sources,
                        app_audio_sources,
                        selected_idx,
                        share_audio,
                        selected_audio_app,
                        error,
                    }))
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    let count = filtered_count(active_tab);
                    if selected_idx + 1 < count {
                        selected_idx += 1;
                    }
                    Ok(Some(ChannelModal::ScreenSharePicker {
                        active_tab,
                        sources,
                        app_audio_sources,
                        selected_idx,
                        share_audio,
                        selected_audio_app,
                        error,
                    }))
                }
                KeyCode::Char(' ') if active_tab == 1 => {
                    share_audio = !share_audio;
                    Ok(Some(ChannelModal::ScreenSharePicker {
                        active_tab,
                        sources,
                        app_audio_sources,
                        selected_idx,
                        share_audio,
                        selected_audio_app,
                        error,
                    }))
                }
                KeyCode::Left | KeyCode::Char('h')
                    if active_tab == 1 && share_audio && !app_audio_sources.is_empty() =>
                {
                    selected_audio_app = (selected_audio_app + app_audio_sources.len() - 1)
                        % app_audio_sources.len();
                    Ok(Some(ChannelModal::ScreenSharePicker {
                        active_tab,
                        sources,
                        app_audio_sources,
                        selected_idx,
                        share_audio,
                        selected_audio_app,
                        error,
                    }))
                }
                KeyCode::Right | KeyCode::Char('l')
                    if active_tab == 1 && share_audio && !app_audio_sources.is_empty() =>
                {
                    selected_audio_app = (selected_audio_app + 1) % app_audio_sources.len();
                    Ok(Some(ChannelModal::ScreenSharePicker {
                        active_tab,
                        sources,
                        app_audio_sources,
                        selected_idx,
                        share_audio,
                        selected_audio_app,
                        error,
                    }))
                }
                KeyCode::Enter => {
                    let chosen = sources
                        .iter()
                        .filter(|s| {
                            if active_tab == 0 {
                                s.kind.is_monitor()
                            } else {
                                s.kind.is_application()
                            }
                        })
                        .nth(selected_idx);
                    if let Some(src) = chosen {
                        let mut cfg = ScreenShareConfig::from_source(src, share_audio);
                        if matches!(cfg.target, ScreenShareTargetKind::PortalApplication { .. })
                            && cfg.share_audio
                            && let Some(aud) = app_audio_sources.get(selected_audio_app)
                        {
                            cfg.target = ScreenShareTargetKind::PortalApplication {
                                audio_app_pid: Some(aud.pid),
                                audio_app_name: Some(aud.app_name.clone()),
                            };
                        }
                        event_sender.send(AppEvent::StartScreenShare(cfg))?;
                        return Ok(None);
                    }
                    Ok(Some(ChannelModal::ScreenSharePicker {
                        active_tab,
                        sources,
                        app_audio_sources,
                        selected_idx,
                        share_audio,
                        selected_audio_app,
                        error,
                    }))
                }
                _ => Ok(Some(ChannelModal::ScreenSharePicker {
                    active_tab,
                    sources,
                    app_audio_sources,
                    selected_idx,
                    share_audio,
                    selected_audio_app,
                    error,
                })),
            }
        }
        ChannelModal::WatchScreenShare {
            sharers,
            mut selected_idx,
        } => match key_event.code {
            KeyCode::Esc => Ok(None),
            KeyCode::Up | KeyCode::Char('k') => {
                selected_idx = selected_idx.saturating_sub(1);
                Ok(Some(ChannelModal::WatchScreenShare {
                    sharers,
                    selected_idx,
                }))
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if selected_idx + 1 < sharers.len() {
                    selected_idx += 1;
                }
                Ok(Some(ChannelModal::WatchScreenShare {
                    sharers,
                    selected_idx,
                }))
            }
            KeyCode::Enter => {
                if let Some(s) = sharers.get(selected_idx) {
                    event_sender.send(AppEvent::WatchScreenShare(s.user_id.clone()))?;
                }
                Ok(None)
            }
            _ => Ok(Some(ChannelModal::WatchScreenShare {
                sharers,
                selected_idx,
            })),
        },
    }
}
