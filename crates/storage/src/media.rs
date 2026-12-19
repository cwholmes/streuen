use std::fmt;

use serde::{Deserialize, Serialize};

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
    pub fn icon(self) -> &'static str {
        match self {
            Self::Text => "#",
            Self::Voice => "🔊",
            Self::Video => "📹",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Voice => "Voice",
            Self::Video => "Video",
        }
    }

    pub fn supports_audio(self) -> bool {
        matches!(self, Self::Voice | Self::Video)
    }

    pub fn supports_video(self) -> bool {
        matches!(self, Self::Video)
    }

    pub fn is_call_channel(self) -> bool {
        self.supports_audio()
    }

    pub fn next(self) -> Self {
        match self {
            Self::Text => Self::Voice,
            Self::Voice => Self::Video,
            Self::Video => Self::Text,
        }
    }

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
    pub conversation_id: crate::dag::ConversationId,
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

    pub fn dimensions(self) -> (u32, u32) {
        match self {
            Self::Low160x120 => (160, 120),
            Self::Sd320x240 => (320, 240),
            Self::Hd640x360 => (640, 360),
            Self::FullHd1280x720 => (1280, 720),
        }
    }

    /// Compact preview grid dimensions used for low-latency P2P RGB video frames.
    pub fn preview_dimensions(self) -> (u16, u16) {
        match self {
            Self::Low160x120 => (24, 18),
            Self::Sd320x240 => (32, 24),
            Self::Hd640x360 => (48, 28),
            Self::FullHd1280x720 => (64, 36),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Low160x120 => "160x120 (Low)",
            Self::Sd320x240 => "320x240 (SD)",
            Self::Hd640x360 => "640x360 (HD)",
            Self::FullHd1280x720 => "1280x720 (720p)",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Low160x120 => Self::Sd320x240,
            Self::Sd320x240 => Self::Hd640x360,
            Self::Hd640x360 => Self::FullHd1280x720,
            Self::FullHd1280x720 => Self::Low160x120,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::Low160x120 => Self::FullHd1280x720,
            Self::Sd320x240 => Self::Low160x120,
            Self::Hd640x360 => Self::Sd320x240,
            Self::FullHd1280x720 => Self::Hd640x360,
        }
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
    /// Voice Activity Detection threshold in dBFS (`-60..=0`, default `-40`).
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
            sample_rate_hz: 16_000,
            video_resolution: VideoResolution::Sd320x240,
            video_fps: 10,
            video_mirror: true,
            video_bitrate_kbps: 500,
        }
    }
}

impl MediaSettings {
    /// Clamp numeric settings to valid bounds.
    pub fn sanitize(&mut self) {
        self.input_volume = self.input_volume.min(200);
        self.output_volume = self.output_volume.min(200);
        self.vad_threshold_db = self.vad_threshold_db.clamp(-60, 0);
        if !SUPPORTED_SAMPLE_RATES.contains(&self.sample_rate_hz) {
            self.sample_rate_hz = 16_000;
        }
        if !SUPPORTED_VIDEO_FPS.contains(&self.video_fps) {
            self.video_fps = 10;
        }
        if !SUPPORTED_VIDEO_BITRATES_KBPS.contains(&self.video_bitrate_kbps) {
            self.video_bitrate_kbps = 500;
        }
    }

    pub fn next_sample_rate(&mut self) {
        let idx = SUPPORTED_SAMPLE_RATES
            .iter()
            .position(|&r| r == self.sample_rate_hz)
            .unwrap_or(0);
        self.sample_rate_hz = SUPPORTED_SAMPLE_RATES[(idx + 1) % SUPPORTED_SAMPLE_RATES.len()];
    }

    pub fn prev_sample_rate(&mut self) {
        let idx = SUPPORTED_SAMPLE_RATES
            .iter()
            .position(|&r| r == self.sample_rate_hz)
            .unwrap_or(0);
        self.sample_rate_hz = SUPPORTED_SAMPLE_RATES
            [(idx + SUPPORTED_SAMPLE_RATES.len() - 1) % SUPPORTED_SAMPLE_RATES.len()];
    }

    pub fn next_video_fps(&mut self) {
        let idx = SUPPORTED_VIDEO_FPS
            .iter()
            .position(|&f| f == self.video_fps)
            .unwrap_or(1);
        self.video_fps = SUPPORTED_VIDEO_FPS[(idx + 1) % SUPPORTED_VIDEO_FPS.len()];
    }

    pub fn prev_video_fps(&mut self) {
        let idx = SUPPORTED_VIDEO_FPS
            .iter()
            .position(|&f| f == self.video_fps)
            .unwrap_or(1);
        self.video_fps =
            SUPPORTED_VIDEO_FPS[(idx + SUPPORTED_VIDEO_FPS.len() - 1) % SUPPORTED_VIDEO_FPS.len()];
    }

    pub fn next_video_bitrate(&mut self) {
        let idx = SUPPORTED_VIDEO_BITRATES_KBPS
            .iter()
            .position(|&b| b == self.video_bitrate_kbps)
            .unwrap_or(2);
        self.video_bitrate_kbps =
            SUPPORTED_VIDEO_BITRATES_KBPS[(idx + 1) % SUPPORTED_VIDEO_BITRATES_KBPS.len()];
    }

    pub fn prev_video_bitrate(&mut self) {
        let idx = SUPPORTED_VIDEO_BITRATES_KBPS
            .iter()
            .position(|&b| b == self.video_bitrate_kbps)
            .unwrap_or(2);
        self.video_bitrate_kbps = SUPPORTED_VIDEO_BITRATES_KBPS
            [(idx + SUPPORTED_VIDEO_BITRATES_KBPS.len() - 1) % SUPPORTED_VIDEO_BITRATES_KBPS.len()];
    }
}
