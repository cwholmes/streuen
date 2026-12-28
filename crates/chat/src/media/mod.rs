//! Audio & video codecs, microphone DSP, adaptive jitter buffer & mixer, and platform I/O.

mod codec;
mod dsp;
#[cfg(all(not(target_arch = "wasm32"), target_os = "linux"))]
mod linux_audio;
#[cfg(all(not(target_arch = "wasm32"), target_os = "linux"))]
mod linux_screen;
#[cfg(all(not(target_arch = "wasm32"), target_os = "linux"))]
mod linux_wayland;
#[cfg(all(not(target_arch = "wasm32"), target_os = "linux"))]
mod linux_x11;
#[cfg(all(not(target_arch = "wasm32"), target_os = "macos"))]
mod macos_av;
#[cfg(all(not(target_arch = "wasm32"), target_os = "macos"))]
mod macos_screen;
mod mixer;
#[cfg(not(target_arch = "wasm32"))]
mod native_audio;
#[cfg(not(target_arch = "wasm32"))]
mod native_call;
#[cfg(not(target_arch = "wasm32"))]
mod native_video;
pub mod screen;
#[cfg(all(target_arch = "wasm32", feature = "web-media"))]
pub mod web;
#[cfg(all(not(target_arch = "wasm32"), target_os = "windows"))]
mod windows_screen;

pub use codec::{
    decode_mulaw_f32, decode_video_frame_jpeg, encode_mulaw_f32, encode_screen_frame_for_wire,
    encode_screen_frame_jpeg, encode_video_frame_for_wire, encode_video_frame_jpeg,
    generate_test_pattern_frame, jpeg_quality_for_bitrate, linear_to_mulaw, mirror_video_frame,
    mulaw_to_linear, pcm_rms_to_level, resample_mono, screen_jpeg_quality_for_bitrate,
};
pub use dsp::{AudioCaptureDsp, ProcessedAudioFrame};
pub use mixer::{
    AudioMixer, AudioTrack, DEFAULT_JITTER_MAX_BUFFER_MS, DEFAULT_JITTER_MAX_DELAY_MS,
    DEFAULT_JITTER_MIN_DELAY_MS, JitterBufferStats,
};
#[cfg(not(target_arch = "wasm32"))]
pub use native_audio::{NativeMicTestHandle, play_speaker_test_tone};
#[cfg(not(target_arch = "wasm32"))]
pub use native_call::NativeCallMediaHandle;
#[cfg(not(target_arch = "wasm32"))]
pub use native_video::NativeCameraTestHandle;
#[cfg(not(target_arch = "wasm32"))]
pub use screen::NativeScreenShareHandle;
pub use screen::{
    AppAudioSource, ScreenCaptureError, ScreenPermissionStatus, ScreenShareConfig,
    ScreenShareSource, ScreenShareTargetKind, enumerate_app_audio_sources,
    enumerate_screen_share_sources, fit_dimensions, request_screen_permission,
    scale_bgra_fit_to_rgb24, screen_permission_status,
};

use serde::{Deserialize, Serialize};

use crate::call::VideoFrame;

/// Duration of each captured/transmitted voice frame in milliseconds (20 ms = 50 pkt/s).
pub const AUDIO_FRAME_DURATION_MS: usize = 20;

/// Identifier for the built-in synthetic test-pattern camera fallback.
pub const VIRTUAL_CAMERA_ID: &str = "virtual:test-pattern";
pub const VIRTUAL_CAMERA_NAME: &str = "Virtual Test Pattern (Color Bars)";

/// Category of an OS audio/video device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediaDeviceKind {
    AudioInput,
    AudioOutput,
    VideoInput,
}

/// Metadata describing an available OS microphone, speaker, or camera.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaDeviceInfo {
    pub id: String,
    pub name: String,
    pub kind: MediaDeviceKind,
    pub is_default: bool,
    pub channels: u16,
    pub supported_sample_rates: Vec<u32>,
}

/// Snapshot of all enumerated audio input, audio output, and video input devices.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInventory {
    pub audio_inputs: Vec<MediaDeviceInfo>,
    pub audio_outputs: Vec<MediaDeviceInfo>,
    pub video_inputs: Vec<MediaDeviceInfo>,
}

/// Outbound media event produced by the capture engine for E2EE transmission.
#[derive(Clone, Debug)]
pub enum OutboundMediaEvent {
    AudioFrame {
        mulaw_bytes: Vec<u8>,
        sample_rate_hz: u32,
        speaking: bool,
        level: u8,
    },
    VoiceState {
        speaking: bool,
        level: u8,
    },
    VideoFrame(VideoFrame),
    ScreenVideoFrame(VideoFrame),
    ScreenAudioFrame {
        mulaw_bytes: Vec<u8>,
        sample_rate_hz: u32,
    },
    ScreenShareEnded {
        reason: String,
    },
}

/// Enumerate available audio input, audio output, and video input devices on this platform.
pub fn enumerate_media_devices() -> DeviceInventory {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut inventory = native_audio::enumerate_native_audio_devices();
        let mut cams = native_video::discover_os_cameras();
        let has_real_cam = !cams.is_empty();
        cams.push(MediaDeviceInfo {
            id: VIRTUAL_CAMERA_ID.into(),
            name: VIRTUAL_CAMERA_NAME.into(),
            kind: MediaDeviceKind::VideoInput,
            is_default: !has_real_cam,
            channels: 0,
            supported_sample_rates: Vec::new(),
        });
        inventory.video_inputs = cams;
        inventory
    }
    #[cfg(target_arch = "wasm32")]
    {
        DeviceInventory {
            audio_inputs: vec![MediaDeviceInfo {
                id: "default".into(),
                name: "Browser Default Microphone".into(),
                kind: MediaDeviceKind::AudioInput,
                is_default: true,
                channels: 1,
                supported_sample_rates: vec![16_000, 24_000, 48_000],
            }],
            audio_outputs: vec![MediaDeviceInfo {
                id: "default".into(),
                name: "Browser Default Speakers".into(),
                kind: MediaDeviceKind::AudioOutput,
                is_default: true,
                channels: 2,
                supported_sample_rates: vec![48_000],
            }],
            video_inputs: vec![MediaDeviceInfo {
                id: VIRTUAL_CAMERA_ID.into(),
                name: VIRTUAL_CAMERA_NAME.into(),
                kind: MediaDeviceKind::VideoInput,
                is_default: true,
                channels: 0,
                supported_sample_rates: Vec::new(),
            }],
        }
    }
}
