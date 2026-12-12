use crossterm::event::{KeyCode, KeyEvent};
use libp2p::{Multiaddr, PeerId};
use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Direction, Flex, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, List, ListItem, Paragraph, Widget, Wrap},
};
use streuen_storage::UserId;

use crate::event::{AppEvent, EventSender};
use crate::ui::input::TextInput;

#[derive(Clone, Debug)]
enum SettingsModal {
    ConnectOrPair(TextInput),
    ChangeDisplayName(TextInput),
}

const ACTION_LABELS: [&str; 5] = [
    "1 · Copy Contact Ticket (streuen://contact/...)",
    "2 · Copy Device PeerId",
    "3 · Generate & Copy Device Pairing Ticket (streuen://pair/...)",
    "4 · Connect / Add Contact Ticket / Redeem Pairing Ticket",
    "5 · Change Display Name",
];

pub struct Settings {
    display_name: String,
    user_id: UserId,
    local_peer_id: PeerId,
    linked_device_count: usize,
    connected_peers: usize,
    listen_addrs: Vec<Multiaddr>,
    selected_action: usize,
    modal: Option<SettingsModal>,
}

impl Settings {
    pub fn new(
        display_name: String,
        user_id: UserId,
        local_peer_id: PeerId,
        linked_device_count: usize,
        connected_peers: usize,
        listen_addrs: Vec<Multiaddr>,
    ) -> Self {
        Self {
            display_name,
            user_id,
            local_peer_id,
            linked_device_count,
            connected_peers,
            listen_addrs,
            selected_action: 0,
            modal: None,
        }
    }

    pub fn update_info(
        &mut self,
        display_name: String,
        user_id: UserId,
        linked_device_count: usize,
        connected_peers: usize,
        listen_addrs: Vec<Multiaddr>,
    ) {
        self.display_name = display_name;
        self.user_id = user_id;
        self.linked_device_count = linked_device_count;
        self.connected_peers = connected_peers;
        self.listen_addrs = listen_addrs;
    }

    pub fn is_capturing_text(&self) -> bool {
        self.modal.is_some()
    }

    pub fn mode_label(&self) -> &'static str {
        if self.modal.is_some() {
            "MODAL"
        } else {
            "NORMAL"
        }
    }

    pub fn hint_bar(&self) -> &'static str {
        if self.modal.is_some() {
            "Enter: Confirm   Esc: Cancel"
        } else {
            "j/k: Select Action   Enter or a/b/c/d/e (c/p/d/n): Run   1-5: Switch Tabs"
        }
    }

    fn run_action(
        &mut self,
        idx: usize,
        event_sender: &mut EventSender,
    ) -> color_eyre::Result<()> {
        match idx {
            0 => event_sender.send(AppEvent::CopyContactTicket),
            1 => event_sender.send(AppEvent::CopyDevicePeerId),
            2 => event_sender.send(AppEvent::CreateAndCopyPairingTicket),
            3 => {
                self.modal = Some(SettingsModal::ConnectOrPair(TextInput::new()));
                Ok(())
            }
            4 => {
                self.modal = Some(SettingsModal::ChangeDisplayName(TextInput::with_value(
                    self.display_name.clone(),
                )));
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

impl Widget for &Settings {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(10), Constraint::Min(8)])
            .split(area);

        let listen_summary = if self.listen_addrs.is_empty() {
            "(initializing...)".to_string()
        } else {
            self.listen_addrs
                .iter()
                .map(|a| a.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        };

        let at_rest_status = if std::env::var("STREUEN_PASSPHRASE")
            .ok()
            .filter(|p| !p.is_empty())
            .is_some()
        {
            "Encrypted (Argon2id + AES-256-GCM)"
        } else {
            "0600 file perms (set STREUEN_PASSPHRASE to encrypt at rest)"
        };

        let info_lines = vec![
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
                Span::raw(self.local_peer_id.to_base58()),
            ]),
            Line::from(vec![
                Span::styled("  E2EE Suite:       ", Style::default().fg(Color::Yellow)),
                Span::styled(
                    "X25519+ML-KEM-1024 · ML-DSA-65+Ed25519 · AES-256-GCM",
                    Style::default().fg(Color::Green),
                ),
            ]),
            Line::from(vec![
                Span::styled("  Storage At Rest:  ", Style::default().fg(Color::Yellow)),
                Span::styled(at_rest_status, Style::default().fg(Color::Cyan)),
            ]),
            Line::from(vec![
                Span::styled("  Linked Devices:   ", Style::default().fg(Color::Yellow)),
                Span::styled(
                    self.linked_device_count.to_string(),
                    Style::default().fg(Color::Green),
                ),
                Span::styled("    Connected Peers: ", Style::default().fg(Color::Yellow)),
                Span::raw(self.connected_peers.to_string()),
            ]),
            Line::from(vec![
                Span::styled("  Listen Addresses: ", Style::default().fg(Color::Yellow)),
                Span::styled(listen_summary, Style::default().fg(Color::Gray)),
            ]),
        ];

        Paragraph::new(info_lines)
            .wrap(Wrap { trim: false })
            .block(
                Block::default()
                    .title(" Identity & Network ")
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(Color::Cyan)),
            )
            .render(chunks[0], buf);

        let items: Vec<ListItem> = ACTION_LABELS
            .iter()
            .enumerate()
            .map(|(i, label)| {
                let selected = i == self.selected_action;
                let prefix = if selected { " > " } else { "   " };
                let style = if selected {
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::Yellow)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::White)
                };
                ListItem::new(format!("{prefix}{label}")).style(style)
            })
            .collect();

        List::new(items)
            .block(
                Block::default()
                    .title(" Actions (j/k + Enter, or c: Contact Ticket, p: Pair, d: Dial, n: Name) ")
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(Color::Yellow)),
            )
            .render(chunks[1], buf);

        if let Some(modal) = &self.modal {
            let [v] = Layout::vertical([Constraint::Length(7)])
                .flex(Flex::Center)
                .areas(area);
            let [popup] = Layout::horizontal([Constraint::Percentage(75)])
                .flex(Flex::Center)
                .areas(v);

            Clear.render(popup, buf);
            match modal {
                SettingsModal::ConnectOrPair(input) => {
                    input.render_box(
                        " Paste Contact Ticket, Pairing Ticket, Multiaddr, or PeerId (Enter) ",
                        "streuen://contact/... or streuen://pair/...",
                        true,
                        popup,
                        buf,
                    );
                }
                SettingsModal::ChangeDisplayName(input) => {
                    input.render_box(
                        " Enter New Display Name (Enter to save, Esc to cancel) ",
                        "e.g. Cody",
                        true,
                        popup,
                        buf,
                    );
                }
            }
        }
    }
}

impl super::Handler for Settings {
    fn handle_key(
        &mut self,
        event_sender: &mut EventSender,
        key_event: KeyEvent,
    ) -> color_eyre::Result<()> {
        if let Some(modal) = self.modal.take() {
            match modal {
                SettingsModal::ConnectOrPair(mut input) => match key_event.code {
                    KeyCode::Esc => return Ok(()),
                    KeyCode::Enter => {
                        let raw = input.take_trimmed();
                        if !raw.is_empty() {
                            event_sender.send(AppEvent::ConnectInput(raw))?;
                        }
                        return Ok(());
                    }
                    _ => {
                        input.handle_key(key_event);
                        self.modal = Some(SettingsModal::ConnectOrPair(input));
                        return Ok(());
                    }
                },
                SettingsModal::ChangeDisplayName(mut input) => match key_event.code {
                    KeyCode::Esc => return Ok(()),
                    KeyCode::Enter => {
                        let name = input.take_trimmed();
                        if !name.is_empty() {
                            event_sender.send(AppEvent::SetDisplayName(name))?;
                        }
                        return Ok(());
                    }
                    _ => {
                        input.handle_key(key_event);
                        self.modal = Some(SettingsModal::ChangeDisplayName(input));
                        return Ok(());
                    }
                },
            }
        }

        match key_event.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.selected_action = self.selected_action.saturating_sub(1);
                Ok(())
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.selected_action + 1 < ACTION_LABELS.len() {
                    self.selected_action += 1;
                }
                Ok(())
            }
            KeyCode::Enter => self.run_action(self.selected_action, event_sender),
            KeyCode::Char('c') => self.run_action(0, event_sender),
            KeyCode::Char('p') => self.run_action(2, event_sender),
            KeyCode::Char('d') => self.run_action(3, event_sender),
            KeyCode::Char('n') => self.run_action(4, event_sender),
            _ => Ok(()),
        }
    }
}
