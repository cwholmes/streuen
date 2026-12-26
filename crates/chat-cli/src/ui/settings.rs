use crossterm::event::{KeyCode, KeyEvent};
use libp2p::{Multiaddr, PeerId};
use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Direction, Flex, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, List, ListItem, Paragraph, Widget, Wrap},
};
use streuen_chat::{DeviceInventory, VideoFrame};
use streuen_storage::{MediaSettings, UserId};

use crate::event::{AppEvent, EventSender};
use crate::ui::channels::format_vu_bar;
use crate::ui::input::TextInput;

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

const MEDIA_SETTING_COUNT: usize = 18;

pub struct Settings {
    section: SettingsSection,
    display_name: String,
    user_id: UserId,
    local_peer_id: PeerId,
    linked_device_count: usize,
    connected_peers: usize,
    listen_addrs: Vec<Multiaddr>,
    selected_action: usize,
    selected_media_row: usize,
    media_settings: MediaSettings,
    device_inventory: DeviceInventory,
    mic_test_active: bool,
    mic_test_level: u8,
    mic_test_speaking: bool,
    mic_test_status: String,
    camera_test_active: bool,
    camera_test_frame: Option<VideoFrame>,
    camera_test_status: String,
    modal: Option<SettingsModal>,
}

impl Settings {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        display_name: String,
        user_id: UserId,
        local_peer_id: PeerId,
        linked_device_count: usize,
        connected_peers: usize,
        listen_addrs: Vec<Multiaddr>,
        media_settings: MediaSettings,
        device_inventory: DeviceInventory,
    ) -> Self {
        Self {
            section: SettingsSection::Identity,
            display_name,
            user_id,
            local_peer_id,
            linked_device_count,
            connected_peers,
            listen_addrs,
            selected_action: 0,
            selected_media_row: 0,
            media_settings,
            device_inventory,
            mic_test_active: false,
            mic_test_level: 0,
            mic_test_speaking: false,
            mic_test_status: "Mic test stopped".to_string(),
            camera_test_active: false,
            camera_test_frame: None,
            camera_test_status: "Camera preview stopped".to_string(),
            modal: None,
        }
    }

    pub fn section(&self) -> SettingsSection {
        self.section
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_info(
        &mut self,
        display_name: String,
        user_id: UserId,
        linked_device_count: usize,
        connected_peers: usize,
        listen_addrs: Vec<Multiaddr>,
        media_settings: MediaSettings,
        mic_test: (bool, u8, bool, String),
        camera_test: (bool, Option<VideoFrame>, String),
    ) {
        self.display_name = display_name;
        self.user_id = user_id;
        self.linked_device_count = linked_device_count;
        self.connected_peers = connected_peers;
        self.listen_addrs = listen_addrs;
        self.media_settings = media_settings;
        self.mic_test_active = mic_test.0;
        self.mic_test_level = mic_test.1;
        self.mic_test_speaking = mic_test.2;
        self.mic_test_status = mic_test.3;
        self.camera_test_active = camera_test.0;
        self.camera_test_frame = camera_test.1;
        self.camera_test_status = camera_test.2;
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

    fn adjust_media_setting(
        &mut self,
        forward: bool,
        event_sender: &mut EventSender,
    ) -> color_eyre::Result<()> {
        let mut s = self.media_settings.clone();
        match self.selected_media_row {
            0 => {
                // Audio Input Device
                let options = device_cycle_options(&self.device_inventory.audio_inputs);
                s.input_device = cycle_option(&options, s.input_device.as_deref(), forward);
            }
            1 => {
                // Input Volume (0..=200, step 5)
                if forward {
                    s.input_volume = s.input_volume.saturating_add(5).min(200);
                } else {
                    s.input_volume = s.input_volume.saturating_sub(5);
                }
            }
            2 => s.input_muted = !s.input_muted,
            3 => s.noise_suppression = !s.noise_suppression,
            4 => s.echo_cancellation = !s.echo_cancellation,
            5 => s.auto_gain_control = !s.auto_gain_control,
            6 => s.voice_activity_detection = !s.voice_activity_detection,
            7 => {
                // VAD Threshold (-60..=0 dB, step 2)
                if forward {
                    s.vad_threshold_db = (s.vad_threshold_db + 2).min(0);
                } else {
                    s.vad_threshold_db = (s.vad_threshold_db - 2).max(-60);
                }
            }
            8 => {
                if forward {
                    s.next_sample_rate();
                } else {
                    s.prev_sample_rate();
                }
            }
            9 => {
                // Audio Output Device
                let options = device_cycle_options(&self.device_inventory.audio_outputs);
                s.output_device = cycle_option(&options, s.output_device.as_deref(), forward);
            }
            10 => {
                // Output Volume (0..=200, step 5)
                if forward {
                    s.output_volume = s.output_volume.saturating_add(5).min(200);
                } else {
                    s.output_volume = s.output_volume.saturating_sub(5);
                }
            }
            11 => s.output_deafened = !s.output_deafened,
            12 => {
                // Video Input Device
                let options = device_cycle_options(&self.device_inventory.video_inputs);
                s.video_device = cycle_option(&options, s.video_device.as_deref(), forward);
            }
            13 => s.camera_enabled_on_join = !s.camera_enabled_on_join,
            14 => {
                s.video_resolution = if forward {
                    s.video_resolution.next()
                } else {
                    s.video_resolution.prev()
                };
            }
            15 => {
                if forward {
                    s.next_video_fps();
                } else {
                    s.prev_video_fps();
                }
            }
            16 => s.video_mirror = !s.video_mirror,
            17 => {
                if forward {
                    s.next_video_bitrate();
                } else {
                    s.prev_video_bitrate();
                }
            }
            _ => return Ok(()),
        }

        s.sanitize();
        self.media_settings = s.clone();
        event_sender.send(AppEvent::UpdateMediaSettings(s))
    }

    fn media_rows(&self) -> Vec<(&'static str, String)> {
        let s = &self.media_settings;
        vec![
            (
                "🎙 Audio Input (Mic)",
                s.input_device
                    .clone()
                    .unwrap_or_else(|| "System Default".to_string()),
            ),
            (
                "   Input Volume / Gain",
                format!("{}%  [{}]", s.input_volume, format_vu_bar(s.input_volume / 2, 10)),
            ),
            ("   Start Calls Muted", on_off(s.input_muted)),
            ("   Noise Suppression", on_off(s.noise_suppression)),
            ("   Echo Cancellation", on_off(s.echo_cancellation)),
            ("   Auto Gain Control (AGC)", on_off(s.auto_gain_control)),
            ("   Voice Activity Detection", on_off(s.voice_activity_detection)),
            (
                "   VAD Threshold",
                format!("{} dBFS", s.vad_threshold_db),
            ),
            (
                "   Audio Sample Rate",
                format!("{} Hz ({} kHz)", s.sample_rate_hz, s.sample_rate_hz / 1000),
            ),
            (
                "🔊 Audio Output (Speakers)",
                s.output_device
                    .clone()
                    .unwrap_or_else(|| "System Default".to_string()),
            ),
            (
                "   Output Volume",
                format!(
                    "{}%  [{}]",
                    s.output_volume,
                    format_vu_bar(s.output_volume / 2, 10)
                ),
            ),
            ("   Start Calls Deafened", on_off(s.output_deafened)),
            (
                "📹 Video Input (Camera)",
                s.video_device
                    .clone()
                    .unwrap_or_else(|| "System Default / Virtual".to_string()),
            ),
            (
                "   Camera Enabled on Join",
                on_off(s.camera_enabled_on_join),
            ),
            (
                "   Video Resolution",
                s.video_resolution.label().to_string(),
            ),
            ("   Video Frame Rate", format!("{} FPS", s.video_fps)),
            ("   Mirror Self-Preview", on_off(s.video_mirror)),
            (
                "   Video Bitrate Target",
                format!("{} kbps", s.video_bitrate_kbps),
            ),
        ]
    }
}

fn on_off(val: bool) -> String {
    if val { "On".to_string() } else { "Off".to_string() }
}

fn device_cycle_options(devices: &[streuen_chat::MediaDeviceInfo]) -> Vec<Option<String>> {
    let mut out = vec![None]; // System Default
    for d in devices {
        if !out.iter().any(|o| o.as_deref() == Some(d.name.as_str())) {
            out.push(Some(d.name.clone()));
        }
    }
    out
}

fn cycle_option(
    options: &[Option<String>],
    current: Option<&str>,
    forward: bool,
) -> Option<String> {
    if options.is_empty() {
        return None;
    }
    let idx = options
        .iter()
        .position(|o| o.as_deref() == current)
        .unwrap_or(0);
    let next = if forward {
        (idx + 1) % options.len()
    } else {
        (idx + options.len() - 1) % options.len()
    };
    options[next].clone()
}

impl Widget for &Settings {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let outer = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(3), Constraint::Min(8)])
            .split(area);

        // Sub-navigation bar inside Settings: Identity & Network | Audio & Video Devices
        let id_style = if self.section == SettingsSection::Identity {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Gray)
        };
        let media_style = if self.section == SettingsSection::MediaDevices {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Gray)
        };
        let header = Paragraph::new(Line::from(vec![
            Span::raw(" "),
            Span::styled(" Identity & Network ", id_style),
            Span::styled("  │  ", Style::default().fg(Color::DarkGray)),
            Span::styled(" 🎙 Audio & Video Devices ", media_style),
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

impl Settings {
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

    fn render_media_section(&self, area: Rect, buf: &mut Buffer) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(7), Constraint::Min(8)])
            .split(area);

        // Top summary & live Mic Test VU meter + Speaker & Camera Test actions
        let meter_bar = format_vu_bar(self.mic_test_level, 20);
        let meter_style = if !self.mic_test_active {
            Style::default().fg(Color::DarkGray)
        } else if self.mic_test_speaking {
            Style::default()
                .fg(Color::LightGreen)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Cyan)
        };

        let summary_lines = vec![
            Line::from(vec![
                Span::styled("  Detected OS Devices: ", Style::default().fg(Color::Yellow)),
                Span::styled(
                    format!(
                        "{} mic(s) · {} speaker(s) · {} camera(s)",
                        self.device_inventory.audio_inputs.len(),
                        self.device_inventory.audio_outputs.len(),
                        self.device_inventory.video_inputs.len()
                    ),
                    Style::default().fg(Color::White),
                ),
                Span::styled("   [r: Refresh]", Style::default().fg(Color::Cyan)),
            ]),
            Line::from(vec![
                Span::styled("  Mic + Loopback [t]:  ", Style::default().fg(Color::Yellow)),
                Span::styled(format!("[{meter_bar}] {:>3}% ", self.mic_test_level), meter_style),
                Span::styled(
                    self.mic_test_status.clone(),
                    Style::default().fg(Color::Gray),
                ),
            ]),
            Line::from(vec![
                Span::styled("  Output & Camera:     ", Style::default().fg(Color::Yellow)),
                Span::styled(
                    " [s] Play Speaker Test Chime ",
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(
                    if self.camera_test_active {
                        " [p] Stop Camera Preview "
                    } else {
                        " [p] Live Camera Preview "
                    },
                    if self.camera_test_active {
                        Style::default()
                            .fg(Color::Black)
                            .bg(Color::LightGreen)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default()
                            .fg(Color::Black)
                            .bg(Color::Magenta)
                            .add_modifier(Modifier::BOLD)
                    },
                ),
                Span::raw("  "),
                Span::styled(
                    self.camera_test_status.clone(),
                    Style::default().fg(Color::Gray),
                ),
            ]),
            Line::from(vec![
                Span::styled("  Call Media Security: ", Style::default().fg(Color::Yellow)),
                Span::styled(
                    "AES-256-GCM + HKDF-SHA512 per-packet keys (X25519+ML-KEM-1024 channel key)",
                    Style::default().fg(Color::Green),
                ),
            ]),
        ];

        Paragraph::new(summary_lines)
            .block(
                Block::default()
                    .title(" Hardware Overview & Live Device Tests ")
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(Color::Cyan)),
            )
            .render(chunks[0], buf);

        // Split bottom area when live Camera Preview is active so the webcam renders side-by-side!
        let (list_area, preview_area) = if self.camera_test_active && chunks[1].width >= 76 {
            let cols = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(60), Constraint::Percentage(40)])
                .split(chunks[1]);
            (cols[0], Some(cols[1]))
        } else {
            (chunks[1], None)
        };

        // Interactive scrollable settings list
        let rows = self.media_rows();
        let inner_height = list_area.height.saturating_sub(2) as usize;
        let scroll = if inner_height > 0 && self.selected_media_row >= inner_height {
            self.selected_media_row + 1 - inner_height
        } else {
            0
        };

        let items: Vec<ListItem> = rows
            .into_iter()
            .enumerate()
            .skip(scroll)
            .map(|(i, (label, val))| {
                let selected = i == self.selected_media_row;
                let prefix = if selected { " > " } else { "   " };
                let style = if selected {
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::Yellow)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::White)
                };
                let val_style = if selected {
                    style
                } else {
                    Style::default().fg(Color::Cyan)
                };
                ListItem::new(Line::from(vec![
                    Span::styled(format!("{prefix}{label:<30} "), style),
                    Span::styled(format!("◀ {val} ▶"), val_style),
                ]))
            })
            .collect();

        List::new(items)
            .block(
                Block::default()
                    .title(format!(
                        " Input / Output Device Settings ({}/{}) [j/k: Select · ←/→/Enter: Change] ",
                        self.selected_media_row + 1,
                        MEDIA_SETTING_COUNT
                    ))
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(Color::Yellow)),
            )
            .render(list_area, buf);

        if let Some(p_area) = preview_area {
            let block = Block::default()
                .title(format!(" 📹 {} ", self.camera_test_status))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(Color::Magenta));
            let inner = block.inner(p_area);
            block.render(p_area, buf);
            if let Some(ref frame) = self.camera_test_frame {
                render_rgb_halfblock_frame(frame, inner, buf);
            } else {
                Paragraph::new(Line::from(Span::styled(
                    " Starting camera stream...",
                    Style::default().fg(Color::DarkGray),
                )))
                .render(inner, buf);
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

        // Tab toggles between Identity & Network and Audio & Video Devices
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
                    if self.selected_media_row + 1 < MEDIA_SETTING_COUNT {
                        self.selected_media_row += 1;
                    }
                    Ok(())
                }
                KeyCode::Right | KeyCode::Char('l') | KeyCode::Char('+') | KeyCode::Char('=')
                | KeyCode::Enter | KeyCode::Char(' ') => {
                    self.adjust_media_setting(true, event_sender)
                }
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

fn render_rgb_halfblock_frame(frame: &VideoFrame, area: Rect, buf: &mut Buffer) {
    if !frame.is_valid() || area.width == 0 || area.height == 0 {
        return;
    }
    let cols = area.width as usize;
    let rows = area.height as usize;
    let fw = frame.width as usize;
    let fh = frame.height as usize;

    for row in 0..rows {
        let y_top = ((row * 2) * fh) / (rows * 2).max(1);
        let y_bot = ((row * 2 + 1) * fh) / (rows * 2).max(1);
        for col in 0..cols {
            let x = (col * fw) / cols.max(1);
            let (tr, tg, tb) = frame.pixel(x as u16, y_top as u16);
            let (br, bg, bb) = frame.pixel(x as u16, y_bot as u16);
            if let Some(cell) = buf.cell_mut((area.x + col as u16, area.y + row as u16)) {
                cell.set_symbol("▀")
                    .set_fg(Color::Rgb(tr, tg, tb))
                    .set_bg(Color::Rgb(br, bg, bb));
            }
        }
    }
}
