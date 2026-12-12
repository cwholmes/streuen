use crossterm::event::{KeyCode, KeyEvent};
use libp2p::PeerId;
use ratatui::{
    buffer::Buffer,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph, Widget, Wrap},
};
use streuen_storage::UserId;

use crate::event::{AppEvent, EventSender};

pub struct Home {
    display_name: String,
    user_id: UserId,
    device_peer_id: PeerId,
    linked_devices: usize,
    connected_peers: usize,
    dm_count: usize,
    channel_count: usize,
}

impl Home {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        display_name: String,
        user_id: UserId,
        device_peer_id: PeerId,
        linked_devices: usize,
        connected_peers: usize,
        dm_count: usize,
        channel_count: usize,
    ) -> Self {
        Self {
            display_name,
            user_id,
            device_peer_id,
            linked_devices,
            connected_peers,
            dm_count,
            channel_count,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        display_name: String,
        user_id: UserId,
        linked_devices: usize,
        connected_peers: usize,
        dm_count: usize,
        channel_count: usize,
    ) {
        self.display_name = display_name;
        self.user_id = user_id;
        self.linked_devices = linked_devices;
        self.connected_peers = connected_peers;
        self.dm_count = dm_count;
        self.channel_count = channel_count;
    }
}

impl Widget for &Home {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(6),
                Constraint::Length(9),
                Constraint::Min(6),
            ])
            .split(area);

        // Welcome banner
        let banner = Paragraph::new(vec![
            Line::from(Span::styled(
                "STREUEN — Decentralized Peer-to-Peer Chat",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
            Line::from(Span::styled(
                "Hybrid PQ E2EE (X25519 + ML-KEM-1024 · ML-DSA-65 · AES-256-GCM) · Merkle DAG History",
                Style::default().fg(Color::Gray),
            )),
        ])
        .alignment(Alignment::Center)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(Color::Cyan)),
        );
        banner.render(chunks[0], buf);

        // Node summary
        let summary_lines = vec![
            Line::from(vec![
                Span::styled("  Display Name:     ", Style::default().fg(Color::Yellow)),
                Span::styled(
                    self.display_name.clone(),
                    Style::default()
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled("  Root UserId:      ", Style::default().fg(Color::Yellow)),
                Span::raw(self.user_id.to_string()),
            ]),
            Line::from(vec![
                Span::styled("  Device PeerId:    ", Style::default().fg(Color::Yellow)),
                Span::raw(self.device_peer_id.to_base58()),
            ]),
            Line::from(vec![
                Span::styled("  Linked Devices:   ", Style::default().fg(Color::Yellow)),
                Span::styled(
                    self.linked_devices.to_string(),
                    Style::default().fg(Color::Green),
                ),
                Span::styled("    Connected Peers: ", Style::default().fg(Color::Yellow)),
                Span::styled(
                    self.connected_peers.to_string(),
                    Style::default().fg(if self.connected_peers > 0 {
                        Color::Green
                    } else {
                        Color::DarkGray
                    }),
                ),
            ]),
            Line::from(vec![
                Span::styled("  Direct Messages:  ", Style::default().fg(Color::Yellow)),
                Span::raw(self.dm_count.to_string()),
                Span::styled("    Channels:        ", Style::default().fg(Color::Yellow)),
                Span::raw(self.channel_count.to_string()),
            ]),
        ];
        Paragraph::new(summary_lines)
            .block(
                Block::default()
                    .title(" Your Node ")
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(Color::DarkGray)),
            )
            .render(chunks[1], buf);

        // Quick actions
        let tips = vec![
            Line::from(vec![
                Span::styled(
                    "  [2] ",
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("Open Direct Messages  — press [a] to add a user, [i] to invite them to a channel"),
            ]),
            Line::from(vec![
                Span::styled(
                    "  [3] ",
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("Open Channels         — press [n] to create a channel, [i] to invite a DM contact"),
            ]),
            Line::from(vec![
                Span::styled(
                    "  [c] ",
                    Style::default()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("Copy your Contact Ticket (share with friends so they can add you for DMs)"),
            ]),
            Line::from(vec![
                Span::styled(
                    "  [4] ",
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("Settings              — pair a phone/second device, change name, or dial peers"),
            ]),
            Line::from(vec![
                Span::styled(
                    "  [5] ",
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("Help                  — full keyboard shortcut reference    ([q] or [Ctrl-C] to quit)"),
            ]),
        ];
        Paragraph::new(tips)
            .wrap(Wrap { trim: false })
            .block(
                Block::default()
                    .title(" Quick Start ")
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(Color::DarkGray)),
            )
            .render(chunks[2], buf);
    }
}

impl super::Handler for Home {
    fn handle_key(
        &mut self,
        event_sender: &mut EventSender,
        key_event: KeyEvent,
    ) -> color_eyre::Result<()> {
        match key_event.code {
            KeyCode::Char('c') => event_sender.send(AppEvent::CopyContactTicket),
            KeyCode::Char('q') | KeyCode::Esc => event_sender.send(AppEvent::Quit),
            _ => Ok(()),
        }
    }
}
