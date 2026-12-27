use std::fmt;

use serde::{Deserialize, Serialize};

use crate::dag::ConversationId;

/// Type of decentralized channel (Text, Voice, or Video).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum ChannelKind {
    #[default]
    Text,
    Voice,
    Video,
}

impl ChannelKind {
    /// Short icon glyph used in UI channel lists.
    pub fn icon(self) -> &'static str {
        match self {
            Self::Text => "#",
            Self::Voice => "🔊",
            Self::Video => "📹",
        }
    }

    /// Human-readable channel type label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Voice => "Voice",
            Self::Video => "Video",
        }
    }

    /// Returns `true` if this channel supports real-time voice calls.
    pub fn supports_audio(self) -> bool {
        matches!(self, Self::Voice | Self::Video)
    }

    /// Returns `true` if this channel supports real-time video calls.
    pub fn supports_video(self) -> bool {
        matches!(self, Self::Video)
    }

    /// Returns `true` if users can join a call in this channel.
    pub fn is_call_channel(self) -> bool {
        self.supports_audio()
    }

    /// Compact optional representation for backward-compatible serialization (`Text` omits field).
    pub fn to_persisted_opt(self) -> Option<Self> {
        match self {
            Self::Text => None,
            other => Some(other),
        }
    }

    /// Cycle forward (`Text -> Voice -> Video -> Text`).
    pub fn next(self) -> Self {
        match self {
            Self::Text => Self::Voice,
            Self::Voice => Self::Video,
            Self::Video => Self::Text,
        }
    }

    /// Cycle backward (`Text -> Video -> Voice -> Text`).
    pub fn prev(self) -> Self {
        match self {
            Self::Text => Self::Video,
            Self::Voice => Self::Text,
            Self::Video => Self::Voice,
        }
    }
}

impl fmt::Display for ChannelKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Summary record for a joined channel including its type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelInfo {
    pub conversation_id: ConversationId,
    pub name: String,
    pub kind: ChannelKind,
}

/// Video capture / transmission resolution presets.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum VideoResolution {
    Low160x120,
    #[default]
    Sd320x240,
    Hd640x360,
    FullHd1280x720,
}

impl VideoResolution {
    pub const ALL: [Self; 4] = [
        Self::Low160x120,
        Self::Sd320x240,
        Self::Hd640x360,
        Self::FullHd1280x720,
    ];

    /// Frame dimensions `(width, height)` in pixels.
    pub fn dimensions(self) -> (u32, u32) {
        match self {
            Self::Low160x120 => (160, 120),
            Self::Sd320x240 => (320, 240),
            Self::Hd640x360 => (640, 360),
            Self::FullHd1280x720 => (1280, 720),
        }
    }

    /// Capture / preview dimensions (`(width, height)` as `u16`) matching the selected preset.
    pub fn preview_dimensions(self) -> (u16, u16) {
        let (w, h) = self.dimensions();
        (w as u16, h as u16)
    }

    /// Human-readable preset label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Low160x120 => "160x120 (Low)",
            Self::Sd320x240 => "320x240 (SD)",
            Self::Hd640x360 => "640x360 (HD)",
            Self::FullHd1280x720 => "1280x720 (720p)",
        }
    }

    /// Cycle to the next resolution preset.
    pub fn next(self) -> Self {
        cycle_slice(&Self::ALL, self, 1, true)
    }

    /// Cycle to the previous resolution preset.
    pub fn prev(self) -> Self {
        cycle_slice(&Self::ALL, self, 1, false)
    }
}

impl fmt::Display for VideoResolution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Supported audio sample rates (Hz) for voice/video calls.
pub const SUPPORTED_SAMPLE_RATES: [u32; 3] = [16_000, 24_000, 48_000];
/// Supported video frame rates (FPS).
pub const SUPPORTED_VIDEO_FPS: [u8; 5] = [5, 10, 15, 24, 30];
/// Supported video bitrate targets (kbps).
pub const SUPPORTED_VIDEO_BITRATES_KBPS: [u32; 5] = [150, 300, 500, 1000, 2000];

const DEFAULT_SAMPLE_RATE_HZ: u32 = 16_000;
const DEFAULT_VIDEO_FPS: u8 = 15;
const DEFAULT_VIDEO_BITRATE_KBPS: u32 = 1000;

fn cycle_slice<T: Copy + PartialEq>(values: &[T], current: T, fallback: usize, forward: bool) -> T {
    let idx = values.iter().position(|&v| v == current).unwrap_or(fallback);
    let next_idx = if forward {
        (idx + 1) % values.len()
    } else {
        (idx + values.len() - 1) % values.len()
    };
    values[next_idx]
}

/// Per-device audio and video input/output device preferences and DSP/encoding settings.
///
/// Persisted locally in `LocalNodeState` (each device keeps its own hardware configuration).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MediaSettings {
    /// Selected OS audio input device name/id (`None` = System Default).
    pub input_device: Option<String>,
    /// Selected OS audio output device name/id (`None` = System Default).
    pub output_device: Option<String>,
    /// Selected OS video input device name/id (`None` = System Default / Virtual Camera).
    pub video_device: Option<String>,
    /// Microphone input gain percentage (`0..=200`, `100` = unity gain).
    pub input_volume: u8,
    /// Speaker/headphone output volume percentage (`0..=200`, `100` = unity gain).
    pub output_volume: u8,
    /// Whether the microphone starts muted when joining a call.
    pub input_muted: bool,
    /// Whether audio output starts deafened when joining a call.
    pub output_deafened: bool,
    /// Whether the camera starts enabled when joining a video channel.
    pub camera_enabled_on_join: bool,
    /// Enable high-pass + noise-floor suppression on microphone input.
    pub noise_suppression: bool,
    /// Enable acoustic echo reduction when speaker playback is active.
    pub echo_cancellation: bool,
    /// Enable automatic gain control on microphone input.
    pub auto_gain_control: bool,
    /// Transmit voice packets only when input level exceeds `vad_threshold_db`.
    pub voice_activity_detection: bool,
    /// Voice Activity Detection threshold in dBFS (`-60..=0`, default `-45`).
    pub vad_threshold_db: i8,
    /// Voice capture/playback sample rate in Hz (`16000`, `24000`, or `48000`).
    pub sample_rate_hz: u32,
    /// Video capture resolution preset.
    pub video_resolution: VideoResolution,
    /// Video capture frame rate (`5`, `10`, `15`, `24`, or `30` FPS).
    pub video_fps: u8,
    /// Horizontally mirror the local camera self-preview.
    pub video_mirror: bool,
    /// Target video bitrate in kbps (`150`..=`2000`).
    pub video_bitrate_kbps: u32,
}

impl Default for MediaSettings {
    fn default() -> Self {
        Self {
            input_device: None,
            output_device: None,
            video_device: None,
            input_volume: 100,
            output_volume: 100,
            input_muted: false,
            output_deafened: false,
            camera_enabled_on_join: true,
            noise_suppression: true,
            echo_cancellation: true,
            auto_gain_control: true,
            voice_activity_detection: true,
            vad_threshold_db: -45,
            sample_rate_hz: DEFAULT_SAMPLE_RATE_HZ,
            video_resolution: VideoResolution::Hd640x360,
            video_fps: DEFAULT_VIDEO_FPS,
            video_mirror: true,
            video_bitrate_kbps: DEFAULT_VIDEO_BITRATE_KBPS,
        }
    }
}

impl MediaSettings {
    /// Clamp numeric settings to valid bounds and reset unsupported discrete rates to defaults.
    pub fn sanitize(&mut self) {
        self.input_volume = self.input_volume.min(200);
        self.output_volume = self.output_volume.min(200);
        self.vad_threshold_db = self.vad_threshold_db.clamp(-60, 0);
        if !SUPPORTED_SAMPLE_RATES.contains(&self.sample_rate_hz) {
            self.sample_rate_hz = DEFAULT_SAMPLE_RATE_HZ;
        }
        if !SUPPORTED_VIDEO_FPS.contains(&self.video_fps) {
            self.video_fps = DEFAULT_VIDEO_FPS;
        }
        if !SUPPORTED_VIDEO_BITRATES_KBPS.contains(&self.video_bitrate_kbps) {
            self.video_bitrate_kbps = DEFAULT_VIDEO_BITRATE_KBPS;
        }
    }

    pub fn next_sample_rate(&mut self) {
        self.sample_rate_hz = cycle_slice(&SUPPORTED_SAMPLE_RATES, self.sample_rate_hz, 0, true);
    }

    pub fn prev_sample_rate(&mut self) {
        self.sample_rate_hz = cycle_slice(&SUPPORTED_SAMPLE_RATES, self.sample_rate_hz, 0, false);
    }

    pub fn next_video_fps(&mut self) {
        self.video_fps = cycle_slice(&SUPPORTED_VIDEO_FPS, self.video_fps, 2, true);
    }

    pub fn prev_video_fps(&mut self) {
        self.video_fps = cycle_slice(&SUPPORTED_VIDEO_FPS, self.video_fps, 2, false);
    }

    pub fn next_video_bitrate(&mut self) {
        self.video_bitrate_kbps =
            cycle_slice(&SUPPORTED_VIDEO_BITRATES_KBPS, self.video_bitrate_kbps, 3, true);
    }

    pub fn prev_video_bitrate(&mut self) {
        self.video_bitrate_kbps =
            cycle_slice(&SUPPORTED_VIDEO_BITRATES_KBPS, self.video_bitrate_kbps, 3, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_settings_sanitize_and_cycle_helpers() {
        let mut settings = MediaSettings {
            input_volume: 250,
            output_volume: 220,
            vad_threshold_db: -90,
            sample_rate_hz: 9999,
            video_fps: 99,
            video_bitrate_kbps: 1234,
            ..Default::default()
        };
        settings.sanitize();
        assert_eq!(settings.input_volume, 200);
        assert_eq!(settings.output_volume, 200);
        assert_eq!(settings.vad_threshold_db, -60);
        assert_eq!(settings.sample_rate_hz, 16_000);
        assert_eq!(settings.video_fps, 15);
        assert_eq!(settings.video_bitrate_kbps, 1000);

        settings.next_sample_rate();
        assert_eq!(settings.sample_rate_hz, 24_000);
        settings.prev_sample_rate();
        assert_eq!(settings.sample_rate_hz, 16_000);

        settings.next_video_fps();
        assert_eq!(settings.video_fps, 24);
        settings.prev_video_fps();
        assert_eq!(settings.video_fps, 15);

        settings.next_video_bitrate();
        assert_eq!(settings.video_bitrate_kbps, 2000);
        settings.prev_video_bitrate();
        assert_eq!(settings.video_bitrate_kbps, 1000);
    }
}
