mod media;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, List, ListItem, Paragraph, Widget, Wrap},
};
use streuen_chat::{DeviceInventory, NetworkAddr, VideoFrame};
use streuen_storage::{MediaSettings, PeerId, UserId};

use crate::event::{AppEvent, EventSender};
use crate::ui::input::TextInput;
use crate::ui::widgets::centered_modal_rect;

use self::media::MediaSettingRow;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsSection {
    Identity,
    MediaDevices,
}

#[derive(Clone, Debug)]
enum SettingsModal {
    ConnectOrPair(TextInput),
    ChangeDisplayName(TextInput),
}

const IDENTITY_ACTION_LABELS: [&str; 5] = [
    "1 · Copy Contact Ticket (streuen://contact/...)",
    "2 · Copy Device PeerId",
    "3 · Generate & Copy Device Pairing Ticket (streuen://pair/...)",
    "4 · Connect / Add Contact Ticket / Redeem Pairing Ticket",
    "5 · Change Display Name",
];

pub struct SettingsSnapshot {
    pub display_name: String,
    pub user_id: UserId,
    pub linked_devices: usize,
    pub connected_peers: usize,
    pub listen_addrs: Vec<NetworkAddr>,
    pub media_settings: MediaSettings,
    pub mic_test: (bool, u8, bool, String),
    pub camera_test: (bool, Option<VideoFrame>, String),
}

pub struct Settings {
    section: SettingsSection,
    display_name: String,
    user_id: UserId,
    local_peer_id: PeerId,
    storage_status: &'static str,
    linked_device_count: usize,
    connected_peers: usize,
    listen_addrs: Vec<NetworkAddr>,
    selected_action: usize,
    pub(super) selected_media_row: usize,
    pub(super) media_settings: MediaSettings,
    pub(super) device_inventory: DeviceInventory,
    pub(super) mic_test_active: bool,
    pub(super) mic_test_level: u8,
    pub(super) mic_test_speaking: bool,
    pub(super) mic_test_status: String,
    pub(super) camera_test_active: bool,
    pub(super) camera_test_frame: Option<VideoFrame>,
    pub(super) camera_test_status: String,
    modal: Option<SettingsModal>,
}

impl Settings {
    pub fn new(
        snap: SettingsSnapshot,
        local_peer_id: PeerId,
        device_inventory: DeviceInventory,
    ) -> Self {
        let storage_status = if std::env::var("STREUEN_PASSPHRASE")
            .ok()
            .filter(|p| !p.is_empty())
            .is_some()
        {
            "Encrypted (Argon2id + AES-256-GCM)"
        } else {
            "0600 file perms (set STREUEN_PASSPHRASE to encrypt at rest)"
        };

        Self {
            section: SettingsSection::Identity,
            display_name: snap.display_name,
            user_id: snap.user_id,
            local_peer_id,
            storage_status,
            linked_device_count: snap.linked_devices,
            connected_peers: snap.connected_peers,
            listen_addrs: snap.listen_addrs,
            selected_action: 0,
            selected_media_row: 0,
            media_settings: snap.media_settings,
            device_inventory,
            mic_test_active: snap.mic_test.0,
            mic_test_level: snap.mic_test.1,
            mic_test_speaking: snap.mic_test.2,
            mic_test_status: snap.mic_test.3,
            camera_test_active: snap.camera_test.0,
            camera_test_frame: snap.camera_test.1,
            camera_test_status: snap.camera_test.2,
            modal: None,
        }
    }

    pub fn update_info(&mut self, snap: SettingsSnapshot) {
        self.display_name = snap.display_name;
        self.user_id = snap.user_id;
        self.linked_device_count = snap.linked_devices;
        self.connected_peers = snap.connected_peers;
        self.listen_addrs = snap.listen_addrs;
        self.media_settings = snap.media_settings;
        self.mic_test_active = snap.mic_test.0;
        self.mic_test_level = snap.mic_test.1;
        self.mic_test_speaking = snap.mic_test.2;
        self.mic_test_status = snap.mic_test.3;
        self.camera_test_active = snap.camera_test.0;
        self.camera_test_frame = snap.camera_test.1;
        self.camera_test_status = snap.camera_test.2;
    }

    pub fn update_device_inventory(&mut self, inventory: DeviceInventory) {
        self.device_inventory = inventory;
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
            match self.section {
                SettingsSection::Identity => {
                    "Tab: Audio/Video Devices   j/k: Select   Enter (or c/p/d/n): Run   1-5: Switch Tabs"
                }
                SettingsSection::MediaDevices => {
                    "Tab: Identity  j/k: Select  ←/→/Enter: Adjust  t: Mic+Loopback  s: Speaker Chime  p: Camera Preview  r: Refresh"
                }
            }
        }
    }

    fn run_identity_action(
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

    fn render_identity_section(&self, area: Rect, buf: &mut Buffer) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(10), Constraint::Min(6)])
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
                Span::styled(self.storage_status, Style::default().fg(Color::Cyan)),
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

        let items: Vec<ListItem> = IDENTITY_ACTION_LABELS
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
                    .title(
                        " Actions (j/k + Enter, or c: Contact Ticket, p: Pair, d: Dial, n: Name) ",
                    )
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(Color::Yellow)),
            )
            .render(chunks[1], buf);
    }
}

impl Widget for &Settings {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let outer = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(3), Constraint::Min(8)])
            .split(area);

        let active_style = Style::default()
            .fg(Color::Black)
            .bg(Color::Cyan)
            .add_modifier(Modifier::BOLD);
        let inactive_style = Style::default().fg(Color::Gray);

        let header = Paragraph::new(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                " Identity & Network ",
                if self.section == SettingsSection::Identity {
                    active_style
                } else {
                    inactive_style
                },
            ),
            Span::styled("  │  ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                " 🎙 Audio & Video Devices ",
                if self.section == SettingsSection::MediaDevices {
                    active_style
                } else {
                    inactive_style
                },
            ),
            Span::styled(
                "   [Tab to switch section]",
                Style::default().fg(Color::DarkGray),
            ),
        ]))
        .block(
            Block::default()
                .title(" Settings ")
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(Color::Cyan)),
        );
        header.render(outer[0], buf);

        match self.section {
            SettingsSection::Identity => self.render_identity_section(outer[1], buf),
            SettingsSection::MediaDevices => self.render_media_section(outer[1], buf),
        }

        if let Some(modal) = &self.modal {
            let popup = centered_modal_rect(area, 75, 7);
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

        if matches!(key_event.code, KeyCode::Tab | KeyCode::BackTab) {
            self.section = match self.section {
                SettingsSection::Identity => SettingsSection::MediaDevices,
                SettingsSection::MediaDevices => SettingsSection::Identity,
            };
            return Ok(());
        }

        match self.section {
            SettingsSection::Identity => match key_event.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    self.selected_action = self.selected_action.saturating_sub(1);
                    Ok(())
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if self.selected_action + 1 < IDENTITY_ACTION_LABELS.len() {
                        self.selected_action += 1;
                    }
                    Ok(())
                }
                KeyCode::Enter => self.run_identity_action(self.selected_action, event_sender),
                KeyCode::Char('c') => self.run_identity_action(0, event_sender),
                KeyCode::Char('p') => self.run_identity_action(2, event_sender),
                KeyCode::Char('d') => self.run_identity_action(3, event_sender),
                KeyCode::Char('n') => self.run_identity_action(4, event_sender),
                KeyCode::Right => {
                    self.section = SettingsSection::MediaDevices;
                    Ok(())
                }
                _ => Ok(()),
            },
            SettingsSection::MediaDevices => match key_event.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    self.selected_media_row = self.selected_media_row.saturating_sub(1);
                    Ok(())
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if self.selected_media_row + 1 < MediaSettingRow::ALL.len() {
                        self.selected_media_row += 1;
                    }
                    Ok(())
                }
                KeyCode::Right
                | KeyCode::Char('l')
                | KeyCode::Char('+')
                | KeyCode::Char('=')
                | KeyCode::Enter
                | KeyCode::Char(' ') => self.adjust_media_setting(true, event_sender),
                KeyCode::Left | KeyCode::Char('h') | KeyCode::Char('-') => {
                    self.adjust_media_setting(false, event_sender)
                }
                KeyCode::Char('r') => event_sender.send(AppEvent::RefreshMediaDevices),
                KeyCode::Char('t') => event_sender.send(AppEvent::ToggleMicTest),
                KeyCode::Char('s') => event_sender.send(AppEvent::TestSpeaker),
                KeyCode::Char('p') => event_sender.send(AppEvent::ToggleCameraTest),
                _ => Ok(()),
            },
        }
    }
}
