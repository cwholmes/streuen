use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, List, ListItem, Paragraph, Widget},
};
use streuen_chat::MediaDeviceInfo;
use streuen_storage::MediaSettings;

use crate::event::{AppEvent, EventSender};
use crate::ui::widgets::{format_vu_bar, render_rgb_halfblock_frame};

use super::Settings;

/// Typed rows for the Audio & Video Devices settings list (eliminates magic index coupling).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MediaSettingRow {
    InputDevice,
    InputVolume,
    StartMuted,
    NoiseSuppression,
    EchoCancellation,
    AutoGainControl,
    VoiceActivityDetection,
    VadThreshold,
    SampleRate,
    OutputDevice,
    OutputVolume,
    StartDeafened,
    VideoDevice,
    CameraEnabledOnJoin,
    VideoResolution,
    VideoFps,
    VideoMirror,
    VideoBitrate,
}

impl MediaSettingRow {
    pub const ALL: [Self; 18] = [
        Self::InputDevice,
        Self::InputVolume,
        Self::StartMuted,
        Self::NoiseSuppression,
        Self::EchoCancellation,
        Self::AutoGainControl,
        Self::VoiceActivityDetection,
        Self::VadThreshold,
        Self::SampleRate,
        Self::OutputDevice,
        Self::OutputVolume,
        Self::StartDeafened,
        Self::VideoDevice,
        Self::CameraEnabledOnJoin,
        Self::VideoResolution,
        Self::VideoFps,
        Self::VideoMirror,
        Self::VideoBitrate,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::InputDevice => "🎙 Audio Input (Mic)",
            Self::InputVolume => "   Input Volume / Gain",
            Self::StartMuted => "   Start Calls Muted",
            Self::NoiseSuppression => "   Noise Suppression",
            Self::EchoCancellation => "   Echo Cancellation",
            Self::AutoGainControl => "   Auto Gain Control (AGC)",
            Self::VoiceActivityDetection => "   Voice Activity Detection",
            Self::VadThreshold => "   VAD Threshold",
            Self::SampleRate => "   Audio Sample Rate",
            Self::OutputDevice => "🔊 Audio Output (Speakers)",
            Self::OutputVolume => "   Output Volume",
            Self::StartDeafened => "   Start Calls Deafened",
            Self::VideoDevice => "📹 Video Input (Camera)",
            Self::CameraEnabledOnJoin => "   Camera Enabled on Join",
            Self::VideoResolution => "   Video Resolution",
            Self::VideoFps => "   Video Frame Rate",
            Self::VideoMirror => "   Mirror Self-Preview",
            Self::VideoBitrate => "   Video Bitrate Target",
        }
    }

    fn format_value(self, s: &MediaSettings) -> String {
        match self {
            Self::InputDevice => s
                .input_device
                .clone()
                .unwrap_or_else(|| "System Default".to_string()),
            Self::InputVolume => {
                format!("{}%  [{}]", s.input_volume, format_vu_bar(s.input_volume / 2, 10))
            }
            Self::StartMuted => on_off(s.input_muted),
            Self::NoiseSuppression => on_off(s.noise_suppression),
            Self::EchoCancellation => on_off(s.echo_cancellation),
            Self::AutoGainControl => on_off(s.auto_gain_control),
            Self::VoiceActivityDetection => on_off(s.voice_activity_detection),
            Self::VadThreshold => format!("{} dBFS", s.vad_threshold_db),
            Self::SampleRate => {
                format!("{} Hz ({} kHz)", s.sample_rate_hz, s.sample_rate_hz / 1000)
            }
            Self::OutputDevice => s
                .output_device
                .clone()
                .unwrap_or_else(|| "System Default".to_string()),
            Self::OutputVolume => {
                format!("{}%  [{}]", s.output_volume, format_vu_bar(s.output_volume / 2, 10))
            }
            Self::StartDeafened => on_off(s.output_deafened),
            Self::VideoDevice => s
                .video_device
                .clone()
                .unwrap_or_else(|| "System Default / Virtual".to_string()),
            Self::CameraEnabledOnJoin => on_off(s.camera_enabled_on_join),
            Self::VideoResolution => s.video_resolution.label().to_string(),
            Self::VideoFps => format!("{} FPS", s.video_fps),
            Self::VideoMirror => on_off(s.video_mirror),
            Self::VideoBitrate => format!("{} kbps", s.video_bitrate_kbps),
        }
    }
}

impl Settings {
    pub(super) fn adjust_media_setting(
        &mut self,
        forward: bool,
        event_sender: &mut EventSender,
    ) -> color_eyre::Result<()> {
        let Some(&row) = MediaSettingRow::ALL.get(self.selected_media_row) else {
            return Ok(());
        };
        let mut s = self.media_settings.clone();
        match row {
            MediaSettingRow::InputDevice => {
                let options = device_cycle_options(&self.device_inventory.audio_inputs);
                s.input_device = cycle_option(&options, s.input_device.as_deref(), forward);
            }
            MediaSettingRow::InputVolume => {
                s.input_volume = if forward {
                    s.input_volume.saturating_add(5).min(200)
                } else {
                    s.input_volume.saturating_sub(5)
                };
            }
            MediaSettingRow::StartMuted => s.input_muted = !s.input_muted,
            MediaSettingRow::NoiseSuppression => s.noise_suppression = !s.noise_suppression,
            MediaSettingRow::EchoCancellation => s.echo_cancellation = !s.echo_cancellation,
            MediaSettingRow::AutoGainControl => s.auto_gain_control = !s.auto_gain_control,
            MediaSettingRow::VoiceActivityDetection => {
                s.voice_activity_detection = !s.voice_activity_detection
            }
            MediaSettingRow::VadThreshold => {
                s.vad_threshold_db = if forward {
                    (s.vad_threshold_db + 2).min(0)
                } else {
                    (s.vad_threshold_db - 2).max(-60)
                };
            }
            MediaSettingRow::SampleRate => {
                if forward {
                    s.next_sample_rate();
                } else {
                    s.prev_sample_rate();
                }
            }
            MediaSettingRow::OutputDevice => {
                let options = device_cycle_options(&self.device_inventory.audio_outputs);
                s.output_device = cycle_option(&options, s.output_device.as_deref(), forward);
            }
            MediaSettingRow::OutputVolume => {
                s.output_volume = if forward {
                    s.output_volume.saturating_add(5).min(200)
                } else {
                    s.output_volume.saturating_sub(5)
                };
            }
            MediaSettingRow::StartDeafened => s.output_deafened = !s.output_deafened,
            MediaSettingRow::VideoDevice => {
                let options = device_cycle_options(&self.device_inventory.video_inputs);
                s.video_device = cycle_option(&options, s.video_device.as_deref(), forward);
            }
            MediaSettingRow::CameraEnabledOnJoin => {
                s.camera_enabled_on_join = !s.camera_enabled_on_join
            }
            MediaSettingRow::VideoResolution => {
                s.video_resolution = if forward {
                    s.video_resolution.next()
                } else {
                    s.video_resolution.prev()
                };
            }
            MediaSettingRow::VideoFps => {
                if forward {
                    s.next_video_fps();
                } else {
                    s.prev_video_fps();
                }
            }
            MediaSettingRow::VideoMirror => s.video_mirror = !s.video_mirror,
            MediaSettingRow::VideoBitrate => {
                if forward {
                    s.next_video_bitrate();
                } else {
                    s.prev_video_bitrate();
                }
            }
        }

        s.sanitize();
        self.media_settings = s.clone();
        event_sender.send(AppEvent::UpdateMediaSettings(s))
    }

    pub(super) fn render_media_section(&self, area: Rect, buf: &mut Buffer) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(7), Constraint::Min(8)])
            .split(area);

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
                Span::styled(
                    format!("[{meter_bar}] {:>3}% ", self.mic_test_level),
                    meter_style,
                ),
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

        let (list_area, preview_area) = if self.camera_test_active && chunks[1].width >= 76 {
            let cols = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(60), Constraint::Percentage(40)])
                .split(chunks[1]);
            (cols[0], Some(cols[1]))
        } else {
            (chunks[1], None)
        };

        let inner_height = list_area.height.saturating_sub(2) as usize;
        let scroll = if inner_height > 0 && self.selected_media_row >= inner_height {
            self.selected_media_row + 1 - inner_height
        } else {
            0
        };

        let items: Vec<ListItem> = MediaSettingRow::ALL
            .iter()
            .copied()
            .enumerate()
            .skip(scroll)
            .map(|(i, row)| {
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
                let label = row.label();
                let val = row.format_value(&self.media_settings);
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
                        MediaSettingRow::ALL.len()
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

fn on_off(val: bool) -> String {
    if val {
        "On".to_string()
    } else {
        "Off".to_string()
    }
}

fn device_cycle_options(devices: &[MediaDeviceInfo]) -> Vec<Option<String>> {
    let mut out = vec![None];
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
