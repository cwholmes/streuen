use std::collections::{HashMap, VecDeque};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU8, Ordering},
};

use libp2p::PeerId;
use serde::{Deserialize, Serialize};
use streuen_storage::MediaSettings;

use crate::call::VideoFrame;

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

/// Identifier for the built-in synthetic test-pattern camera fallback.
pub const VIRTUAL_CAMERA_ID: &str = "virtual:test-pattern";
pub const VIRTUAL_CAMERA_NAME: &str = "Virtual Test Pattern (Color Bars)";

// ============================================================================
// Pure-Rust G.711 μ-law voice codec & mono linear resampler (Native + WASM)
// ============================================================================

/// Encode a single 16-bit signed linear PCM sample into an 8-bit G.711 μ-law byte.
#[inline]
pub fn linear_to_mulaw(sample: i16) -> u8 {
    const BIAS: i32 = 0x84;
    const CLIP: i32 = 32635;

    let mut pcm = sample as i32;
    let sign = if pcm < 0 {
        pcm = -pcm;
        0x80u8
    } else {
        0x00u8
    };
    if pcm > CLIP {
        pcm = CLIP;
    }
    pcm += BIAS;

    let mut exponent = 7u8;
    let mut exp_mask = 0x4000;
    while exponent > 0 && (pcm & exp_mask) == 0 {
        exponent -= 1;
        exp_mask >>= 1;
    }
    let mantissa = ((pcm >> (exponent + 3)) & 0x0F) as u8;
    !(sign | (exponent << 4) | mantissa)
}

/// Decode an 8-bit G.711 μ-law byte back into a 16-bit signed linear PCM sample.
#[inline]
pub fn mulaw_to_linear(mulaw: u8) -> i16 {
    let val = !mulaw;
    let sign = val & 0x80;
    let exponent = (val >> 4) & 0x07;
    let mantissa = val & 0x0F;
    let mut sample = (((mantissa as i32) << 3) + 0x84) << exponent;
    sample -= 0x84;
    if sign != 0 {
        (-sample) as i16
    } else {
        sample as i16
    }
}

/// Compress a slice of `f32` PCM samples (`-1.0..=1.0`) into G.711 μ-law bytes.
pub fn encode_mulaw_f32(samples: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len());
    for &s in samples {
        let clamped = s.clamp(-1.0, 1.0);
        let pcm = (clamped * 32767.0) as i16;
        out.push(linear_to_mulaw(pcm));
    }
    out
}

/// Decompress G.711 μ-law bytes into `f32` PCM samples (`-1.0..=1.0`).
pub fn decode_mulaw_f32(encoded: &[u8]) -> Vec<f32> {
    let mut out = Vec::with_capacity(encoded.len());
    for &b in encoded {
        out.push(mulaw_to_linear(b) as f32 / 32768.0);
    }
    out
}

/// Linearly resample a mono `f32` audio buffer from `src_rate` Hz to `dst_rate` Hz.
pub fn resample_mono(input: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    if input.is_empty() || src_rate == 0 || dst_rate == 0 {
        return Vec::new();
    }
    if src_rate == dst_rate {
        return input.to_vec();
    }
    let ratio = src_rate as f64 / dst_rate as f64;
    let out_len = ((input.len() as f64) / ratio).round().max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let idx = pos.floor() as usize;
        let frac = (pos - idx as f64) as f32;
        let s0 = input[idx.min(input.len() - 1)];
        let s1 = input[(idx + 1).min(input.len() - 1)];
        out.push(s0 + (s1 - s0) * frac);
    }
    out
}

// ============================================================================
// Audio Capture DSP (Gain, Noise Suppression, AGC, Echo Reduction, VAD)
// ============================================================================

/// Result of processing a captured audio frame through `AudioCaptureDsp`.
#[derive(Clone, Debug)]
pub struct ProcessedAudioFrame {
    /// Whether this frame should be transmitted (respects mute and VAD).
    pub transmit: bool,
    /// Whether voice activity is currently detected.
    pub speaking: bool,
    /// Visual level meter value (`0..=100`).
    pub level: u8,
    /// Processed mono PCM samples (for optional local loopback monitoring).
    pub processed_pcm: Vec<f32>,
    /// μ-law encoded payload ready for E2EE encryption.
    pub mulaw_bytes: Vec<u8>,
}

/// Stateful mono audio processor applied to captured microphone frames.
pub struct AudioCaptureDsp {
    hp_prev_in: f32,
    hp_prev_out: f32,
    agc_gain: f32,
    vad_hangover_frames: u8,
}

impl Default for AudioCaptureDsp {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioCaptureDsp {
    pub fn new() -> Self {
        Self {
            hp_prev_in: 0.0,
            hp_prev_out: 0.0,
            agc_gain: 1.0,
            vad_hangover_frames: 0,
        }
    }

    /// Process a mono frame of `f32` samples using current `MediaSettings`, `muted`,
    /// and recent speaker `playback_rms` (for acoustic echo attenuation).
    pub fn process_frame(
        &mut self,
        input: &[f32],
        settings: &MediaSettings,
        muted: bool,
        playback_rms: f32,
    ) -> ProcessedAudioFrame {
        if muted || input.is_empty() {
            self.vad_hangover_frames = 0;
            return ProcessedAudioFrame {
                transmit: false,
                speaking: false,
                level: 0,
                processed_pcm: Vec::new(),
                mulaw_bytes: Vec::new(),
            };
        }

        let user_gain = settings.input_volume as f32 / 100.0;
        let mut buf = Vec::with_capacity(input.len());

        // 1. User gain + optional 1st-order high-pass filter (~100 Hz) for noise suppression
        for &raw in input {
            let mut s = raw * user_gain;
            if settings.noise_suppression {
                let hp = 0.96 * (self.hp_prev_out + s - self.hp_prev_in);
                self.hp_prev_in = s;
                self.hp_prev_out = hp;
                s = hp;
            }
            buf.push(s);
        }

        // 2. Compute RMS level
        let mut sum_sq = 0.0f32;
        for &s in &buf {
            sum_sq += s * s;
        }
        let mut rms = (sum_sq / buf.len() as f32).sqrt();

        // 3. Acoustic echo reduction: attenuate mic slightly when speaker playback dominates
        if settings.echo_cancellation && playback_rms > 0.02 {
            let attenuation = if rms < playback_rms * 0.55 {
                0.2
            } else {
                0.7
            };
            for s in &mut buf {
                *s *= attenuation;
            }
            rms *= attenuation;
        }

        // 4. Optional Auto Gain Control (AGC)
        if settings.auto_gain_control && rms > 0.002 {
            let target_rms = 0.14f32;
            let desired = (target_rms / rms).clamp(0.4, 3.5);
            self.agc_gain = self.agc_gain * 0.85 + desired * 0.15;
            for s in &mut buf {
                *s = (*s * self.agc_gain).clamp(-1.0, 1.0);
            }
            rms = (rms * self.agc_gain).min(1.0);
        } else {
            self.agc_gain = self.agc_gain * 0.95 + 0.05;
        }

        // 5. Convert RMS to dBFS and 0..=100 visual meter
        let db = if rms > 1e-6 {
            20.0 * rms.log10()
        } else {
            -96.0
        };
        let level = (((db + 60.0) / 60.0).clamp(0.0, 1.0) * 100.0).round() as u8;

        // 6. Voice Activity Detection (with ~320ms hangover = 8 x 40ms frames)
        let threshold = settings.vad_threshold_db as f32;
        let above_gate = db >= threshold;
        if above_gate {
            self.vad_hangover_frames = 8;
        } else if self.vad_hangover_frames > 0 {
            self.vad_hangover_frames -= 1;
        }

        let speaking = above_gate || self.vad_hangover_frames > 0;
        let transmit = if settings.voice_activity_detection {
            speaking
        } else {
            true
        };

        // Soft noise gate when below threshold during noise suppression
        if settings.noise_suppression && !speaking {
            for s in &mut buf {
                *s *= 0.15;
            }
        }

        let mulaw_bytes = if transmit {
            encode_mulaw_f32(&buf)
        } else {
            Vec::new()
        };

        ProcessedAudioFrame {
            transmit,
            speaking,
            level,
            processed_pcm: buf,
            mulaw_bytes,
        }
    }
}

// ============================================================================
// Multi-Participant Audio Playback Mixer (Native + WASM)
// ============================================================================

/// Bounded per-peer jitter queue mixer for real-time speaker playback.
pub struct AudioMixer {
    output_sample_rate: u32,
    queues: HashMap<PeerId, VecDeque<f32>>,
    max_queue_samples: usize,
    last_playback_rms: f32,
}

impl AudioMixer {
    pub fn new(output_sample_rate: u32) -> Self {
        let rate = output_sample_rate.max(8_000);
        Self {
            output_sample_rate: rate,
            queues: HashMap::new(),
            // Keep at most ~350 ms buffered per remote peer to keep call latency tight.
            max_queue_samples: (rate as usize * 35) / 100,
            last_playback_rms: 0.0,
        }
    }

    pub fn set_output_sample_rate(&mut self, rate: u32) {
        let rate = rate.max(8_000);
        self.output_sample_rate = rate;
        self.max_queue_samples = (rate as usize * 35) / 100;
    }

    /// Push decoded remote mono samples (at `src_rate` Hz) into that peer's playback queue.
    pub fn push_peer_audio(&mut self, peer: PeerId, samples: &[f32], src_rate: u32) {
        if samples.is_empty() {
            return;
        }
        let resampled = resample_mono(samples, src_rate, self.output_sample_rate);
        let queue = self.queues.entry(peer).or_default();
        queue.extend(resampled);
        while queue.len() > self.max_queue_samples {
            queue.pop_front();
        }
    }

    pub fn remove_peer(&mut self, peer: &PeerId) {
        self.queues.remove(peer);
    }

    pub fn clear(&mut self) {
        self.queues.clear();
        self.last_playback_rms = 0.0;
    }

    pub fn last_playback_rms(&self) -> f32 {
        self.last_playback_rms
    }

    /// Mix `frame_count` mono samples across all active remote peers, applying `output_volume`
    /// and `deafened` state, and write interleaved frames into `out` (`channels` wide).
    pub fn mix_into_interleaved(
        &mut self,
        out: &mut [f32],
        channels: usize,
        output_volume: u8,
        deafened: bool,
    ) {
        let ch = channels.max(1);
        let frames = out.len() / ch;
        if deafened || frames == 0 {
            out.fill(0.0);
            // Still drain queues so audio doesn't pile up stale while deafened.
            for q in self.queues.values_mut() {
                let drain = frames.min(q.len());
                q.drain(..drain);
            }
            self.last_playback_rms = 0.0;
            return;
        }

        let gain = output_volume as f32 / 100.0;
        let mut sum_sq = 0.0f32;

        for f in 0..frames {
            let mut mixed = 0.0f32;
            for q in self.queues.values_mut() {
                if let Some(s) = q.pop_front() {
                    mixed += s;
                }
            }
            // Soft tanh limiter prevents digital clipping when multiple peers speak together.
            let sample = (mixed * gain).tanh();
            sum_sq += sample * sample;
            for c in 0..ch {
                out[f * ch + c] = sample;
            }
        }

        self.queues.retain(|_, q| !q.is_empty());
        self.last_playback_rms = (sum_sq / frames as f32).sqrt();
    }
}

// ============================================================================
// Video Frame Helpers & Synthetic Camera Fallback (Native + WASM)
// ============================================================================

/// Horizontally mirror an RGB24 `VideoFrame` in place.
pub fn mirror_video_frame(frame: &mut VideoFrame) {
    let w = frame.width as usize;
    let h = frame.height as usize;
    if !frame.is_valid() || w <= 1 {
        return;
    }
    for y in 0..h {
        for x in 0..(w / 2) {
            let left = (y * w + x) * 3;
            let right = (y * w + (w - 1 - x)) * 3;
            for c in 0..3 {
                frame.rgb.swap(left + c, right + c);
            }
        }
    }
}

/// Generate a crisp animated SMPTE-inspired RGB24 test pattern frame with an audio-reactive pulse.
pub fn generate_test_pattern_frame(
    width: u16,
    height: u16,
    tick: u64,
    audio_level: u8,
    mirror: bool,
) -> VideoFrame {
    let w = width.max(8) as usize;
    let h = height.max(6) as usize;
    let mut rgb = vec![0u8; w * h * 3];

    const BARS: [(u8, u8, u8); 7] = [
        (210, 210, 210), // Light gray
        (230, 210, 40),  // Yellow
        (40, 210, 220),  // Cyan
        (50, 200, 70),   // Green
        (210, 60, 200),  // Magenta
        (220, 55, 55),   // Red
        (45, 75, 220),   // Blue
    ];

    let scan_x = (tick as usize * 2) % w;
    let meter_rows = ((audio_level as usize * h) / 100).min(h);

    for y in 0..h {
        for x in 0..w {
            let idx = (y * w + x) * 3;
            let (mut r, mut g, mut b) = if y < (h * 3) / 4 {
                let bar = (x * BARS.len()) / w;
                BARS[bar.min(BARS.len() - 1)]
            } else {
                // Bottom gradient strip
                let grad = ((x * 255) / w) as u8;
                (grad / 2, grad, 255u8.saturating_sub(grad / 2))
            };

            // Moving vertical highlight bar so participants clearly see live streaming motion.
            let dist = x.abs_diff(scan_x);
            if dist == 0 {
                r = r.saturating_add(70);
                g = g.saturating_add(70);
                b = b.saturating_add(70);
            } else if dist == 1 {
                r = r.saturating_add(30);
                g = g.saturating_add(30);
                b = b.saturating_add(30);
            }

            // Right-edge audio-reactive VU strip inside the preview frame.
            if x >= w.saturating_sub(2) && (h - 1 - y) < meter_rows {
                r = 40;
                g = 245;
                b = 110;
            }

            rgb[idx] = r;
            rgb[idx + 1] = g;
            rgb[idx + 2] = b;
        }
    }

    let mut frame = VideoFrame {
        width: w as u16,
        height: h as u16,
        rgb,
    };
    if mirror {
        mirror_video_frame(&mut frame);
    }
    frame
}

/// Map a configured video bitrate target (`150..=2000` kbps) to a JPEG encoder quality (`55..=88`).
pub fn jpeg_quality_for_bitrate(bitrate_kbps: u32) -> u8 {
    match bitrate_kbps {
        0..=200 => 55,
        201..=400 => 65,
        401..=750 => 75,
        751..=1500 => 82,
        _ => 88,
    }
}

/// Compress an RGB24 `VideoFrame` into JPEG bytes for low-bandwidth E2EE P2P calls.
pub fn encode_video_frame_jpeg(frame: &VideoFrame, bitrate_kbps: u32) -> Option<Vec<u8>> {
    if !frame.is_valid() {
        return None;
    }
    let quality = jpeg_quality_for_bitrate(bitrate_kbps);
    let mut out = Vec::with_capacity((frame.width as usize * frame.height as usize) / 4);
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
    encoder
        .encode(
            &frame.rgb,
            frame.width as u32,
            frame.height as u32,
            image::ExtendedColorType::Rgb8,
        )
        .ok()?;
    Some(out)
}

/// Decode JPEG bytes back into an RGB24 `VideoFrame`.
pub fn decode_video_frame_jpeg(bytes: &[u8]) -> Option<VideoFrame> {
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg).ok()?;
    let rgb_img = img.to_rgb8();
    let width = u16::try_from(rgb_img.width()).ok()?;
    let height = u16::try_from(rgb_img.height()).ok()?;
    let frame = VideoFrame {
        width,
        height,
        rgb: rgb_img.into_raw(),
    };
    frame.is_valid().then_some(frame)
}

// ============================================================================
// Device Enumeration (Native cpal + OS Camera Discovery, WASM default)
// ============================================================================

/// Enumerate available audio input, audio output, and video input devices on this platform.
pub fn enumerate_media_devices() -> DeviceInventory {
    #[cfg(not(target_arch = "wasm32"))]
    {
        native_impl::enumerate_native_devices()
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

/// Outbound media event produced by the capture engine for E2EE transmission over libp2p.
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
}

// ============================================================================
// macOS Native AVFoundation FFI Bridge (compiled via build.rs)
// ============================================================================

#[cfg(all(not(target_arch = "wasm32"), target_os = "macos"))]
mod macos_av {
    use std::ffi::{CStr, CString};
    use std::os::raw::c_char;

    use super::{MediaDeviceInfo, MediaDeviceKind, VideoFrame};

    #[repr(C)]
    struct StreuenCameraSession {
        _private: [u8; 0],
    }

    unsafe extern "C" {
        fn streuen_macos_request_audio_permission(timeout_ms: i32) -> i32;
        fn streuen_macos_list_cameras() -> *mut c_char;
        fn streuen_macos_free_string(ptr: *mut c_char);
        fn streuen_macos_camera_start(
            desired_name_or_id: *const c_char,
            width: u16,
            height: u16,
            err_buf: *mut c_char,
            err_buf_len: usize,
        ) -> *mut StreuenCameraSession;
        fn streuen_macos_camera_device_name(handle: *const StreuenCameraSession) -> *const c_char;
        fn streuen_macos_camera_read_frame(
            handle: *mut StreuenCameraSession,
            width: u16,
            height: u16,
            last_seq_inout: *mut u64,
            out_buf: *mut u8,
            out_buf_len: usize,
        ) -> i32;
        fn streuen_macos_camera_stop(handle: *mut StreuenCameraSession);
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum PermissionState {
        NotDetermined,
        Authorized,
        Denied,
        Restricted,
    }

    fn decode_perm(code: i32) -> PermissionState {
        match code {
            1 => PermissionState::Authorized,
            2 => PermissionState::Denied,
            3 => PermissionState::Restricted,
            _ => PermissionState::NotDetermined,
        }
    }

    pub fn request_audio_permission(timeout_ms: i32) -> PermissionState {
        decode_perm(unsafe { streuen_macos_request_audio_permission(timeout_ms) })
    }

    pub fn list_cameras() -> Vec<MediaDeviceInfo> {
        let ptr = unsafe { streuen_macos_list_cameras() };
        if ptr.is_null() {
            return Vec::new();
        }
        let text = unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned();
        unsafe { streuen_macos_free_string(ptr) };

        let mut cams = Vec::new();
        for (idx, line) in text.lines().enumerate() {
            let mut parts = line.splitn(2, '\t');
            let uid = parts.next().unwrap_or("").trim();
            let name = parts.next().unwrap_or(uid).trim();
            if name.is_empty() {
                continue;
            }
            cams.push(MediaDeviceInfo {
                id: if uid.is_empty() {
                    format!("avfoundation:{idx}")
                } else {
                    uid.to_string()
                },
                name: name.to_string(),
                kind: MediaDeviceKind::VideoInput,
                is_default: idx == 0,
                channels: 0,
                supported_sample_rates: Vec::new(),
            });
        }
        cams
    }

    pub struct MacosCameraCapture {
        ptr: *mut StreuenCameraSession,
        last_seq: u64,
        device_name: String,
    }

    // All access to `StreuenCameraSession` is synchronized internally via `NSLock`.
    unsafe impl Send for MacosCameraCapture {}

    impl MacosCameraCapture {
        pub fn start(
            desired_name_or_id: Option<&str>,
            width: u16,
            height: u16,
        ) -> Result<Self, String> {
            let c_desired = desired_name_or_id.and_then(|s| CString::new(s).ok());
            let desired_ptr = c_desired
                .as_ref()
                .map(|c| c.as_ptr())
                .unwrap_or(std::ptr::null());
            let mut err_buf = [0 as c_char; 256];
            let ptr = unsafe {
                streuen_macos_camera_start(
                    desired_ptr,
                    width.max(8),
                    height.max(6),
                    err_buf.as_mut_ptr(),
                    err_buf.len(),
                )
            };
            if ptr.is_null() {
                let err_msg = unsafe { CStr::from_ptr(err_buf.as_ptr()) }
                    .to_string_lossy()
                    .trim()
                    .to_string();
                return Err(if err_msg.is_empty() {
                    "unable to open macOS camera".to_string()
                } else {
                    err_msg
                });
            }
            let name_ptr = unsafe { streuen_macos_camera_device_name(ptr) };
            let device_name = if name_ptr.is_null() {
                "Camera".to_string()
            } else {
                unsafe { CStr::from_ptr(name_ptr) }
                    .to_string_lossy()
                    .into_owned()
            };
            Ok(Self {
                ptr,
                last_seq: 0,
                device_name,
            })
        }

        pub fn device_name(&self) -> &str {
            &self.device_name
        }

        pub fn read_frame(&mut self, width: u16, height: u16) -> Option<VideoFrame> {
            let w = width.max(8);
            let h = height.max(6);
            let len = (w as usize) * (h as usize) * 3;
            let mut rgb = vec![0u8; len];
            let copied = unsafe {
                streuen_macos_camera_read_frame(
                    self.ptr,
                    w,
                    h,
                    &mut self.last_seq,
                    rgb.as_mut_ptr(),
                    rgb.len(),
                )
            };
            if copied != 0 {
                Some(VideoFrame {
                    width: w,
                    height: h,
                    rgb,
                })
            } else {
                None
            }
        }
    }

    impl Drop for MacosCameraCapture {
        fn drop(&mut self) {
            if !self.ptr.is_null() {
                unsafe { streuen_macos_camera_stop(self.ptr) };
                self.ptr = std::ptr::null_mut();
            }
        }
    }
}

// ============================================================================
// Native Audio (cpal 0.18) & Video Capture Engine
// ============================================================================

#[cfg(not(target_arch = "wasm32"))]
mod native_impl {
    #[cfg(not(target_os = "macos"))]
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::thread;
    use std::time::{Duration, Instant};

    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig};

    use super::*;

    pub fn enumerate_native_devices() -> DeviceInventory {
        let mut inventory = DeviceInventory::default();
        let host = cpal::default_host();

        let default_in_name = host.default_input_device().map(|d| d.to_string());
        let default_out_name = host.default_output_device().map(|d| d.to_string());

        if let Ok(inputs) = host.input_devices() {
            for dev in inputs {
                let name = dev.to_string();
                let id = dev.id().map(|i| i.to_string()).unwrap_or_else(|_| name.clone());
                let is_default = default_in_name.as_deref() == Some(name.as_str());
                let (channels, rates) = inspect_input_caps(&dev);
                inventory.audio_inputs.push(MediaDeviceInfo {
                    id,
                    name,
                    kind: MediaDeviceKind::AudioInput,
                    is_default,
                    channels,
                    supported_sample_rates: rates,
                });
            }
        }

        if let Ok(outputs) = host.output_devices() {
            for dev in outputs {
                let name = dev.to_string();
                let id = dev.id().map(|i| i.to_string()).unwrap_or_else(|_| name.clone());
                let is_default = default_out_name.as_deref() == Some(name.as_str());
                let (channels, rates) = inspect_output_caps(&dev);
                inventory.audio_outputs.push(MediaDeviceInfo {
                    id,
                    name,
                    kind: MediaDeviceKind::AudioOutput,
                    is_default,
                    channels,
                    supported_sample_rates: rates,
                });
            }
        }

        // Enumerate physical cameras + built-in virtual fallback camera.
        let mut cams = discover_os_cameras();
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

    fn inspect_input_caps(dev: &cpal::Device) -> (u16, Vec<u32>) {
        let mut channels = 1u16;
        let mut rates = Vec::new();
        if let Ok(cfg) = dev.default_input_config() {
            channels = cfg.channels();
            rates.push(cfg.sample_rate());
        }
        if let Ok(configs) = dev.supported_input_configs() {
            for range in configs {
                for &r in &[16_000u32, 24_000, 44_100, 48_000] {
                    if r >= range.min_sample_rate()
                        && r <= range.max_sample_rate()
                        && !rates.contains(&r)
                    {
                        rates.push(r);
                    }
                }
            }
        }
        rates.sort_unstable();
        (channels, rates)
    }

    fn inspect_output_caps(dev: &cpal::Device) -> (u16, Vec<u32>) {
        let mut channels = 2u16;
        let mut rates = Vec::new();
        if let Ok(cfg) = dev.default_output_config() {
            channels = cfg.channels();
            rates.push(cfg.sample_rate());
        }
        if let Ok(configs) = dev.supported_output_configs() {
            for range in configs {
                for &r in &[16_000u32, 24_000, 44_100, 48_000] {
                    if r >= range.min_sample_rate()
                        && r <= range.max_sample_rate()
                        && !rates.contains(&r)
                    {
                        rates.push(r);
                    }
                }
            }
        }
        rates.sort_unstable();
        (channels, rates)
    }

    fn discover_os_cameras() -> Vec<MediaDeviceInfo> {
        #[cfg(target_os = "macos")]
        {
            let av_cams = macos_av::list_cameras();
            if !av_cams.is_empty() {
                return av_cams;
            }
            // Fallback to system_profiler if AVFoundation returned empty (e.g., restricted sandbox).
            let mut cams = Vec::new();
            if let Ok(output) = Command::new("/usr/sbin/system_profiler")
                .args(["SPCameraDataType", "-json"])
                .stderr(Stdio::null())
                .output()
            {
                if output.status.success() {
                    if let Ok(json) = serde_json::from_slice::<serde_json::Value>(&output.stdout) {
                        if let Some(arr) = json.get("SPCameraDataType").and_then(|v| v.as_array()) {
                            for (idx, item) in arr.iter().enumerate() {
                                let name = item
                                    .get("_name")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("Camera")
                                    .to_string();
                                let uid = item
                                    .get("spcamera_unique-id")
                                    .and_then(|v| v.as_str())
                                    .map(|s| s.to_string())
                                    .unwrap_or_else(|| format!("avfoundation:{idx}"));
                                cams.push(MediaDeviceInfo {
                                    id: uid,
                                    name,
                                    kind: MediaDeviceKind::VideoInput,
                                    is_default: idx == 0,
                                    channels: 0,
                                    supported_sample_rates: Vec::new(),
                                });
                            }
                        }
                    }
                }
            }
            return cams;
        }

        #[cfg(target_os = "linux")]
        {
            let mut cams = Vec::new();
            if let Ok(entries) = std::fs::read_dir("/sys/class/video4linux") {
                let mut names: Vec<(String, String)> = Vec::new();
                for entry in entries.flatten() {
                    let dev_id = entry.file_name().to_string_lossy().to_string();
                    let name_path = entry.path().join("name");
                    let name = std::fs::read_to_string(name_path)
                        .map(|s| s.trim().to_string())
                        .unwrap_or_else(|_| format!("/dev/{dev_id}"));
                    names.push((format!("/dev/{dev_id}"), name));
                }
                names.sort_by(|a, b| a.0.cmp(&b.0));
                for (idx, (id, name)) in names.into_iter().enumerate() {
                    cams.push(MediaDeviceInfo {
                        id,
                        name,
                        kind: MediaDeviceKind::VideoInput,
                        is_default: idx == 0,
                        channels: 0,
                        supported_sample_rates: Vec::new(),
                    });
                }
            }
            return cams;
        }

        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            Vec::new()
        }
    }

    fn select_input_device(host: &cpal::Host, desired: Option<&str>) -> Option<cpal::Device> {
        if let Some(target) = desired {
            if let Ok(inputs) = host.input_devices() {
                for dev in inputs {
                    let name = dev.to_string();
                    let id = dev.id().map(|i| i.to_string()).unwrap_or_default();
                    if name == target || id == target {
                        return Some(dev);
                    }
                }
            }
        }
        host.default_input_device()
    }

    fn select_output_device(host: &cpal::Host, desired: Option<&str>) -> Option<cpal::Device> {
        if let Some(target) = desired {
            if let Ok(outputs) = host.output_devices() {
                for dev in outputs {
                    let name = dev.to_string();
                    let id = dev.id().map(|i| i.to_string()).unwrap_or_default();
                    if name == target || id == target {
                        return Some(dev);
                    }
                }
            }
        }
        host.default_output_device()
    }

    fn build_typed_input_stream<T, F>(
        device: &cpal::Device,
        config: StreamConfig,
        channels: usize,
        sample_rate: u32,
        mut on_mono_samples: F,
    ) -> Result<Stream, String>
    where
        T: SizedSample,
        f32: FromSample<T>,
        F: FnMut(&[f32], u32) + Send + 'static,
    {
        let ch = channels.max(1);
        let err_fn = |err| tracing::warn!("cpal input stream error: {err}");
        let stream = device
            .build_input_stream(
                config,
                move |data: &[T], _| {
                    let frames = data.len() / ch;
                    let mut mono = Vec::with_capacity(frames);
                    for f in 0..frames {
                        let mut sum = 0.0f32;
                        for c in 0..ch {
                            sum += f32::from_sample(data[f * ch + c]);
                        }
                        mono.push(sum / ch as f32);
                    }
                    on_mono_samples(&mono, sample_rate);
                },
                err_fn,
                None,
            )
            .map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        Ok(stream)
    }

    fn build_input_f32_stream<F>(
        device: &cpal::Device,
        on_mono_samples: F,
    ) -> Result<(Stream, u32), String>
    where
        F: FnMut(&[f32], u32) + Send + 'static,
    {
        let supported = device
            .default_input_config()
            .map_err(|e| format!("no default input config: {e}"))?;
        let channels = supported.channels() as usize;
        let sample_rate = supported.sample_rate();
        let format = supported.sample_format();
        let config: StreamConfig = supported.into();

        let stream = match format {
            SampleFormat::F32 => {
                build_typed_input_stream::<f32, _>(device, config, channels, sample_rate, on_mono_samples)?
            }
            SampleFormat::F64 => {
                build_typed_input_stream::<f64, _>(device, config, channels, sample_rate, on_mono_samples)?
            }
            SampleFormat::I16 => {
                build_typed_input_stream::<i16, _>(device, config, channels, sample_rate, on_mono_samples)?
            }
            SampleFormat::I32 => {
                build_typed_input_stream::<i32, _>(device, config, channels, sample_rate, on_mono_samples)?
            }
            SampleFormat::I8 => {
                build_typed_input_stream::<i8, _>(device, config, channels, sample_rate, on_mono_samples)?
            }
            SampleFormat::I24 => build_typed_input_stream::<cpal::I24, _>(
                device,
                config,
                channels,
                sample_rate,
                on_mono_samples,
            )?,
            SampleFormat::I64 => {
                build_typed_input_stream::<i64, _>(device, config, channels, sample_rate, on_mono_samples)?
            }
            SampleFormat::U16 => {
                build_typed_input_stream::<u16, _>(device, config, channels, sample_rate, on_mono_samples)?
            }
            SampleFormat::U32 => {
                build_typed_input_stream::<u32, _>(device, config, channels, sample_rate, on_mono_samples)?
            }
            SampleFormat::U8 => {
                build_typed_input_stream::<u8, _>(device, config, channels, sample_rate, on_mono_samples)?
            }
            SampleFormat::U24 => build_typed_input_stream::<cpal::U24, _>(
                device,
                config,
                channels,
                sample_rate,
                on_mono_samples,
            )?,
            SampleFormat::U64 => {
                build_typed_input_stream::<u64, _>(device, config, channels, sample_rate, on_mono_samples)?
            }
            other => return Err(format!("unsupported input sample format: {other:?}")),
        };
        Ok((stream, sample_rate))
    }

    fn build_typed_output_stream<T, F>(
        device: &cpal::Device,
        config: StreamConfig,
        mut fill_f32: F,
    ) -> Result<Stream, String>
    where
        T: SizedSample + FromSample<f32>,
        F: FnMut(&mut [f32]) + Send + 'static,
    {
        let err_fn = |err| tracing::warn!("cpal output stream error: {err}");
        let stream = device
            .build_output_stream(
                config,
                move |data: &mut [T], _| {
                    let mut scratch = vec![0.0f32; data.len()];
                    fill_f32(&mut scratch);
                    for (dst, &src) in data.iter_mut().zip(scratch.iter()) {
                        *dst = T::from_sample(src.clamp(-1.0, 1.0));
                    }
                },
                err_fn,
                None,
            )
            .map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        Ok(stream)
    }

    fn build_output_f32_stream_with_fn<F>(
        device: &cpal::Device,
        fill_f32: F,
    ) -> Result<(Stream, u32, usize), String>
    where
        F: FnMut(&mut [f32], usize, u32) + Send + 'static,
    {
        let supported = device
            .default_output_config()
            .map_err(|e| format!("no default output config: {e}"))?;
        let channels = supported.channels() as usize;
        let sample_rate = supported.sample_rate();
        let format = supported.sample_format();
        let config: StreamConfig = supported.into();

        let mut fill_cb = fill_f32;
        let fill_wrapper = move |buf: &mut [f32]| fill_cb(buf, channels, sample_rate);

        let stream = match format {
            SampleFormat::F32 => {
                let err_fn = |err| tracing::warn!("cpal output stream error: {err}");
                let mut cb = fill_wrapper;
                let s = device
                    .build_output_stream(config, move |data: &mut [f32], _| cb(data), err_fn, None)
                    .map_err(|e| e.to_string())?;
                s.play().map_err(|e| e.to_string())?;
                s
            }
            SampleFormat::F64 => build_typed_output_stream::<f64, _>(device, config, fill_wrapper)?,
            SampleFormat::I16 => build_typed_output_stream::<i16, _>(device, config, fill_wrapper)?,
            SampleFormat::I32 => build_typed_output_stream::<i32, _>(device, config, fill_wrapper)?,
            SampleFormat::I8 => build_typed_output_stream::<i8, _>(device, config, fill_wrapper)?,
            SampleFormat::I24 => {
                build_typed_output_stream::<cpal::I24, _>(device, config, fill_wrapper)?
            }
            SampleFormat::I64 => build_typed_output_stream::<i64, _>(device, config, fill_wrapper)?,
            SampleFormat::U16 => build_typed_output_stream::<u16, _>(device, config, fill_wrapper)?,
            SampleFormat::U32 => build_typed_output_stream::<u32, _>(device, config, fill_wrapper)?,
            SampleFormat::U8 => build_typed_output_stream::<u8, _>(device, config, fill_wrapper)?,
            SampleFormat::U24 => {
                build_typed_output_stream::<cpal::U24, _>(device, config, fill_wrapper)?
            }
            SampleFormat::U64 => build_typed_output_stream::<u64, _>(device, config, fill_wrapper)?,
            other => return Err(format!("unsupported output sample format: {other:?}")),
        };

        Ok((stream, sample_rate, channels))
    }

    fn build_output_f32_stream(
        device: &cpal::Device,
        mixer: Arc<Mutex<AudioMixer>>,
        settings: Arc<Mutex<MediaSettings>>,
        deafened: Arc<AtomicBool>,
    ) -> Result<(Stream, u32), String> {
        let supported_rate = device
            .default_output_config()
            .map(|c| c.sample_rate())
            .unwrap_or(48_000);
        mixer.lock().unwrap().set_output_sample_rate(supported_rate);

        let (stream, sample_rate, _) =
            build_output_f32_stream_with_fn(device, move |data, channels, _rate| {
                let vol = settings.lock().unwrap().output_volume;
                let deaf = deafened.load(Ordering::Relaxed);
                mixer
                    .lock()
                    .unwrap()
                    .mix_into_interleaved(data, channels, vol, deaf);
            })?;
        Ok((stream, sample_rate))
    }

    fn request_os_mic_permission_if_needed() -> Option<String> {
        #[cfg(target_os = "macos")]
        {
            match macos_av::request_audio_permission(1500) {
                macos_av::PermissionState::Denied | macos_av::PermissionState::Restricted => {
                    return Some(
                        "Mic denied (grant Terminal access in System Settings > Privacy > Microphone)"
                            .to_string(),
                    );
                }
                _ => {}
            }
        }
        None
    }

    /// Play a brief 2-note stereo chime through the configured Audio Output Device to verify playback.
    pub fn play_speaker_test_tone(settings: &MediaSettings) -> Result<String, String> {
        let host = cpal::default_host();
        let dev = select_output_device(&host, settings.output_device.as_deref())
            .ok_or_else(|| "No audio output device found".to_string())?;
        let dev_name = dev.to_string();
        let gain = if settings.output_deafened {
            0.0f32
        } else {
            (settings.output_volume as f32 / 100.0) * 0.25
        };
        let desired_name = settings.output_device.clone();

        thread::Builder::new()
            .name("streuen-speaker-test".into())
            .spawn(move || {
                let host = cpal::default_host();
                let Some(dev) = select_output_device(&host, desired_name.as_deref()) else {
                    return;
                };
                let sample_idx = Arc::new(Mutex::new(0usize));
                let idx_cb = sample_idx.clone();
                let Ok((_stream, _rate, _ch)) =
                    build_output_f32_stream_with_fn(&dev, move |data, channels, rate| {
                        let ch = channels.max(1);
                        let frames = data.len() / ch;
                        let total_samples = (rate as usize * 45) / 100; // 450 ms
                        let half = total_samples / 2;
                        let mut pos = idx_cb.lock().unwrap();
                        for f in 0..frames {
                            let s = if *pos < total_samples {
                                let freq = if *pos < half { 523.25f32 } else { 659.25f32 }; // C5 -> E5
                                let t = *pos as f32 / rate as f32;
                                let local_pos = if *pos < half { *pos } else { *pos - half };
                                let seg_len = half.max(1) as f32;
                                let env = ((local_pos as f32 / (seg_len * 0.12)).min(1.0))
                                    * (((seg_len - local_pos as f32) / (seg_len * 0.25))
                                        .clamp(0.0, 1.0));
                                (2.0 * std::f32::consts::PI * freq * t).sin() * gain * env
                            } else {
                                0.0
                            };
                            *pos = pos.saturating_add(1);
                            for c in 0..ch {
                                data[f * ch + c] = s;
                            }
                        }
                    })
                else {
                    return;
                };
                thread::sleep(Duration::from_millis(520));
            })
            .map_err(|e| e.to_string())?;

        Ok(format!(
            "Playing test chime on {dev_name} (vol {}%)",
            settings.output_volume
        ))
    }

    /// Running native call audio + video capture/playback handle.
    /// Dropping this struct cleanly tears down all OS streams and capture threads.
    pub struct NativeCallMediaHandle {
        stop_flag: Arc<AtomicBool>,
        muted: Arc<AtomicBool>,
        deafened: Arc<AtomicBool>,
        video_enabled: Arc<AtomicBool>,
        audio_level: Arc<AtomicU8>,
        settings: Arc<Mutex<MediaSettings>>,
        mixer: Arc<Mutex<AudioMixer>>,
        _input_stream: Option<Stream>,
        _output_stream: Option<Stream>,
        audio_status: String,
        video_status: String,
    }

    impl NativeCallMediaHandle {
        pub fn start<F>(
            initial_settings: MediaSettings,
            initial_muted: bool,
            initial_deafened: bool,
            video_channel: bool,
            initial_video_enabled: bool,
            mixer: Arc<Mutex<AudioMixer>>,
            on_outbound: F,
        ) -> Self
        where
            F: Fn(OutboundMediaEvent) + Send + Sync + 'static,
        {
            let stop_flag = Arc::new(AtomicBool::new(false));
            let muted = Arc::new(AtomicBool::new(initial_muted));
            let deafened = Arc::new(AtomicBool::new(initial_deafened));
            let video_enabled = Arc::new(AtomicBool::new(video_channel && initial_video_enabled));
            let audio_level = Arc::new(AtomicU8::new(0));
            let settings = Arc::new(Mutex::new(initial_settings.clone()));
            let on_outbound = Arc::new(on_outbound);

            let host = cpal::default_host();

            // 1. Open speaker output stream
            let (output_stream, out_label) = match select_output_device(
                &host,
                initial_settings.output_device.as_deref(),
            ) {
                Some(dev) => {
                    let dev_name = dev.to_string();
                    match build_output_f32_stream(
                        &dev,
                        mixer.clone(),
                        settings.clone(),
                        deafened.clone(),
                    ) {
                        Ok((stream, rate)) => (Some(stream), format!("Out: {dev_name} ({rate}Hz)")),
                        Err(err) => {
                            tracing::warn!("Audio output init fallback: {err}");
                            (None, format!("Out: unavailable ({err})"))
                        }
                    }
                }
                None => (None, "Out: Virtual".to_string()),
            };

            // 2. Open microphone capture stream (requesting OS mic permission on macOS first)
            let mic_perm_err = request_os_mic_permission_if_needed();
            let (input_stream, in_label) = if let Some(perm_msg) = mic_perm_err {
                tracing::warn!("{perm_msg}");
                (None, perm_msg)
            } else {
                match select_input_device(&host, initial_settings.input_device.as_deref()) {
                    Some(dev) => {
                        let dev_name = dev.to_string();
                        let dsp = Arc::new(Mutex::new(AudioCaptureDsp::new()));
                        let accum = Arc::new(Mutex::new(Vec::<f32>::new()));
                        let settings_cb = settings.clone();
                        let muted_cb = muted.clone();
                        let level_cb = audio_level.clone();
                        let mixer_cb = mixer.clone();
                        let outbound_cb = on_outbound.clone();
                        let stop_cb = stop_flag.clone();
                        let last_state_emit = Arc::new(Mutex::new(Instant::now()));
                        let prev_speaking = Arc::new(AtomicBool::new(false));

                        match build_input_f32_stream(&dev, move |mono, hw_rate| {
                            if stop_cb.load(Ordering::Relaxed) {
                                return;
                            }
                            let cur_settings = settings_cb.lock().unwrap().clone();
                            let target_rate = cur_settings.sample_rate_hz;
                            let resampled = resample_mono(mono, hw_rate, target_rate);
                            // 40 ms voice frames (25 pkt/s) keep P2P request/response overhead low.
                            let frame_samples = ((target_rate as usize) * 40) / 1000;

                            let mut buf = accum.lock().unwrap();
                            buf.extend_from_slice(&resampled);

                            while buf.len() >= frame_samples {
                                let chunk: Vec<f32> = buf.drain(..frame_samples).collect();
                                let is_muted = muted_cb.load(Ordering::Relaxed);
                                let playback_rms = mixer_cb.lock().unwrap().last_playback_rms();
                                let processed = dsp.lock().unwrap().process_frame(
                                    &chunk,
                                    &cur_settings,
                                    is_muted,
                                    playback_rms,
                                );
                                level_cb.store(processed.level, Ordering::Relaxed);

                                let was_speaking =
                                    prev_speaking.swap(processed.speaking, Ordering::Relaxed);

                                if processed.transmit && !processed.mulaw_bytes.is_empty() {
                                    outbound_cb(OutboundMediaEvent::AudioFrame {
                                        mulaw_bytes: processed.mulaw_bytes,
                                        sample_rate_hz: target_rate,
                                        speaking: processed.speaking,
                                        level: processed.level,
                                    });
                                    *last_state_emit.lock().unwrap() = Instant::now();
                                } else {
                                    let mut last = last_state_emit.lock().unwrap();
                                    if was_speaking != processed.speaking
                                        || last.elapsed() >= Duration::from_millis(250)
                                    {
                                        *last = Instant::now();
                                        outbound_cb(OutboundMediaEvent::VoiceState {
                                            speaking: processed.speaking,
                                            level: processed.level,
                                        });
                                    }
                                }
                            }
                        }) {
                            Ok((stream, hw_rate)) => {
                                (Some(stream), format!("In: {dev_name} ({hw_rate}Hz)"))
                            }
                            Err(err) => {
                                tracing::warn!("Audio input init fallback: {err}");
                                (None, format!("In: unavailable ({err})"))
                            }
                        }
                    }
                    None => (None, "In: Virtual".to_string()),
                }
            };

            let audio_status = format!("{in_label} · {out_label}");

            // 3. Video capture loop (only active for Video channels)
            let video_status = if video_channel {
                let stop_v = stop_flag.clone();
                let enabled_v = video_enabled.clone();
                let settings_v = settings.clone();
                let level_v = audio_level.clone();
                let outbound_v = on_outbound.clone();
                let status_shared = Arc::new(Mutex::new("Initializing camera...".to_string()));
                let status_thread = status_shared.clone();

                let wanted_virtual = matches!(
                    initial_settings.video_device.as_deref(),
                    Some(VIRTUAL_CAMERA_ID) | Some(VIRTUAL_CAMERA_NAME)
                );

                // Attempt to initialize native macOS AVFoundation camera synchronously so we
                // report the exact real camera name (or permission error) immediately in UI status.
                #[cfg(target_os = "macos")]
                let initial_macos_cam = if !wanted_virtual {
                    let (pw, ph) = initial_settings.video_resolution.preview_dimensions();
                    match macos_av::MacosCameraCapture::start(
                        initial_settings.video_device.as_deref(),
                        pw,
                        ph,
                    ) {
                        Ok(cam) => {
                            let label = format!("Camera: {} (live AVFoundation)", cam.device_name());
                            *status_shared.lock().unwrap() = label;
                            Some(cam)
                        }
                        Err(err) => {
                            tracing::warn!("macOS camera init fallback to test pattern: {err}");
                            *status_shared.lock().unwrap() =
                                format!("Camera: Test Pattern ({err})");
                            None
                        }
                    }
                } else {
                    *status_shared.lock().unwrap() =
                        "Camera: Virtual Test Pattern (selected)".to_string();
                    None
                };

                #[cfg(not(target_os = "macos"))]
                let use_ffmpeg_cam = {
                    let use_ff = !wanted_virtual && ffmpeg_available();
                    *status_shared.lock().unwrap() = if use_ff {
                        format!(
                            "Camera: {} (live)",
                            initial_settings
                                .video_device
                                .as_deref()
                                .unwrap_or("Default")
                        )
                    } else {
                        "Camera: Live Test Pattern (RGB24)".to_string()
                    };
                    use_ff
                };

                let status_str = status_shared.lock().unwrap().clone();

                thread::Builder::new()
                    .name("streuen-video-capture".into())
                    .spawn(move || {
                        let _ = status_thread;
                        #[cfg(target_os = "macos")]
                        run_video_capture_loop_macos(
                            stop_v,
                            enabled_v,
                            settings_v,
                            level_v,
                            outbound_v,
                            initial_macos_cam,
                        );
                        #[cfg(not(target_os = "macos"))]
                        run_video_capture_loop_generic(
                            stop_v,
                            enabled_v,
                            settings_v,
                            level_v,
                            outbound_v,
                            use_ffmpeg_cam,
                        );
                    })
                    .ok();

                status_str
            } else {
                "Voice only".to_string()
            };

            Self {
                stop_flag,
                muted,
                deafened,
                video_enabled,
                audio_level,
                settings,
                mixer,
                _input_stream: input_stream,
                _output_stream: output_stream,
                audio_status,
                video_status,
            }
        }

        pub fn set_muted(&self, val: bool) {
            self.muted.store(val, Ordering::Relaxed);
            if val {
                self.audio_level.store(0, Ordering::Relaxed);
            }
        }

        pub fn set_deafened(&self, val: bool) {
            self.deafened.store(val, Ordering::Relaxed);
        }

        pub fn set_video_enabled(&self, val: bool) {
            self.video_enabled.store(val, Ordering::Relaxed);
        }

        pub fn update_settings(&self, new_settings: MediaSettings) {
            *self.settings.lock().unwrap() = new_settings;
        }

        pub fn audio_status(&self) -> &str {
            &self.audio_status
        }

        pub fn video_status(&self) -> &str {
            &self.video_status
        }

        pub fn stop(&self) {
            self.stop_flag.store(true, Ordering::Relaxed);
            self.mixer.lock().unwrap().clear();
        }
    }

    impl Drop for NativeCallMediaHandle {
        fn drop(&mut self) {
            self.stop();
        }
    }

    #[cfg(target_os = "macos")]
    fn run_video_capture_loop_macos(
        stop: Arc<AtomicBool>,
        enabled: Arc<AtomicBool>,
        settings: Arc<Mutex<MediaSettings>>,
        audio_level: Arc<AtomicU8>,
        on_outbound: Arc<dyn Fn(OutboundMediaEvent) + Send + Sync>,
        mut cam: Option<macos_av::MacosCameraCapture>,
    ) {
        let mut tick = 0u64;
        let mut got_real_frame = false;
        let start_time = Instant::now();

        while !stop.load(Ordering::Relaxed) {
            let cur = settings.lock().unwrap().clone();
            let fps = cur.video_fps.clamp(2, 30) as u64;
            let frame_interval = Duration::from_millis((1000 / fps).max(33));

            if !enabled.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(80));
                continue;
            }

            let (pw, ph) = cur.video_resolution.preview_dimensions();

            if let Some(ref mut capture) = cam {
                if let Some(mut frame) = capture.read_frame(pw, ph) {
                    got_real_frame = true;
                    if cur.video_mirror {
                        mirror_video_frame(&mut frame);
                    }
                    on_outbound(OutboundMediaEvent::VideoFrame(frame));
                    thread::sleep(frame_interval);
                    continue;
                }
                // Give real hardware up to 2.5s to warm up before emitting test pattern fallback.
                if got_real_frame || start_time.elapsed() < Duration::from_millis(2500) {
                    thread::sleep(Duration::from_millis(33));
                    continue;
                }
            }

            let level = audio_level.load(Ordering::Relaxed);
            let frame = generate_test_pattern_frame(pw, ph, tick, level, cur.video_mirror);
            tick = tick.wrapping_add(1);
            on_outbound(OutboundMediaEvent::VideoFrame(frame));
            thread::sleep(frame_interval);
        }
        drop(cam);
    }

    #[cfg(not(target_os = "macos"))]
    fn ffmpeg_available() -> bool {
        Command::new("ffmpeg")
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    #[cfg(not(target_os = "macos"))]
    fn run_video_capture_loop_generic(
        stop: Arc<AtomicBool>,
        enabled: Arc<AtomicBool>,
        settings: Arc<Mutex<MediaSettings>>,
        audio_level: Arc<AtomicU8>,
        on_outbound: Arc<dyn Fn(OutboundMediaEvent) + Send + Sync>,
        try_ffmpeg: bool,
    ) {
        let mut tick = 0u64;
        let mut ffmpeg_failed = !try_ffmpeg;

        while !stop.load(Ordering::Relaxed) {
            let cur = settings.lock().unwrap().clone();
            let fps = cur.video_fps.clamp(2, 30) as u64;
            let frame_interval = Duration::from_millis((1000 / fps).max(33));

            if !enabled.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(80));
                continue;
            }

            let (pw, ph) = cur.video_resolution.preview_dimensions();

            if !ffmpeg_failed {
                if let Some(frame) = capture_single_ffmpeg_frame(pw, ph, cur.video_mirror) {
                    on_outbound(OutboundMediaEvent::VideoFrame(frame));
                    thread::sleep(frame_interval);
                    continue;
                } else {
                    ffmpeg_failed = true;
                }
            }

            let level = audio_level.load(Ordering::Relaxed);
            let frame = generate_test_pattern_frame(pw, ph, tick, level, cur.video_mirror);
            tick = tick.wrapping_add(1);
            on_outbound(OutboundMediaEvent::VideoFrame(frame));
            thread::sleep(frame_interval);
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn capture_single_ffmpeg_frame(width: u16, height: u16, mirror: bool) -> Option<VideoFrame> {
        #[cfg(target_os = "linux")]
        let input_args = ["-f", "v4l2", "-i", "/dev/video0"];
        #[cfg(not(target_os = "linux"))]
        let input_args: [&str; 0] = [];

        if input_args.is_empty() {
            return None;
        }

        let mut cmd = Command::new("ffmpeg");
        cmd.args(["-loglevel", "error"])
            .args(input_args)
            .args([
                "-vframes",
                "1",
                "-vf",
                &format!("scale={width}:{height}"),
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgb24",
                "-",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let mut child = cmd.spawn().ok()?;
        let expected = (width as usize) * (height as usize) * 3;
        let mut rgb = Vec::with_capacity(expected);
        child.stdout.take()?.read_to_end(&mut rgb).ok()?;
        let status = child.wait().ok()?;
        if !status.success() || rgb.len() != expected {
            return None;
        }
        let mut frame = VideoFrame { width, height, rgb };
        if mirror {
            mirror_video_frame(&mut frame);
        }
        Some(frame)
    }

    /// Standalone microphone + speaker loopback test handle for the Settings panel.
    pub struct NativeMicTestHandle {
        stop_flag: Arc<AtomicBool>,
        level: Arc<AtomicU8>,
        speaking: Arc<AtomicBool>,
        _input_stream: Option<Stream>,
        _output_stream: Option<Stream>,
        status: String,
    }

    impl NativeMicTestHandle {
        pub fn start(settings: MediaSettings) -> Self {
            let stop_flag = Arc::new(AtomicBool::new(false));
            let level = Arc::new(AtomicU8::new(0));
            let speaking = Arc::new(AtomicBool::new(false));

            if let Some(perm_msg) = request_os_mic_permission_if_needed() {
                return Self {
                    stop_flag,
                    level,
                    speaking,
                    _input_stream: None,
                    _output_stream: None,
                    status: perm_msg,
                };
            }

            let host = cpal::default_host();
            let loopback_peer = libp2p::identity::Keypair::generate_ed25519()
                .public()
                .to_peer_id();
            let mixer = Arc::new(Mutex::new(AudioMixer::new(48_000)));
            let settings_arc = Arc::new(Mutex::new(settings.clone()));
            let deafened = Arc::new(AtomicBool::new(settings.output_deafened));

            // Optional speaker loopback so the user hears their own mic through selected output device.
            let (output_stream, out_note) =
                match select_output_device(&host, settings.output_device.as_deref()) {
                    Some(dev) => {
                        let name = dev.to_string();
                        match build_output_f32_stream(
                            &dev,
                            mixer.clone(),
                            settings_arc.clone(),
                            deafened,
                        ) {
                            Ok((s, _)) => (Some(s), format!(" → {name}")),
                            Err(_) => (None, String::new()),
                        }
                    }
                    None => (None, String::new()),
                };

            let (input_stream, status) = match select_input_device(
                &host,
                settings.input_device.as_deref(),
            ) {
                Some(dev) => {
                    let dev_name = dev.to_string();
                    let dsp = Arc::new(Mutex::new(AudioCaptureDsp::new()));
                    let level_cb = level.clone();
                    let speaking_cb = speaking.clone();
                    let stop_cb = stop_flag.clone();
                    let settings_cb = settings.clone();
                    let mixer_cb = mixer.clone();
                    match build_input_f32_stream(&dev, move |mono, hw_rate| {
                        if stop_cb.load(Ordering::Relaxed) {
                            return;
                        }
                        let resampled = resample_mono(mono, hw_rate, settings_cb.sample_rate_hz);
                        let res = dsp
                            .lock()
                            .unwrap()
                            .process_frame(&resampled, &settings_cb, false, 0.0);
                        level_cb.store(res.level, Ordering::Relaxed);
                        speaking_cb.store(res.speaking, Ordering::Relaxed);
                        if !res.processed_pcm.is_empty() {
                            mixer_cb.lock().unwrap().push_peer_audio(
                                loopback_peer,
                                &res.processed_pcm,
                                settings_cb.sample_rate_hz,
                            );
                        }
                    }) {
                        Ok((s, rate)) => (
                            Some(s),
                            format!("Live Mic Test: {dev_name} ({rate}Hz){out_note}"),
                        ),
                        Err(e) => (None, format!("Mic test unavailable: {e}")),
                    }
                }
                None => (None, "No audio input device found".to_string()),
            };

            Self {
                stop_flag,
                level,
                speaking,
                _input_stream: input_stream,
                _output_stream: output_stream,
                status,
            }
        }

        pub fn level(&self) -> u8 {
            self.level.load(Ordering::Relaxed)
        }

        pub fn speaking(&self) -> bool {
            self.speaking.load(Ordering::Relaxed)
        }

        pub fn status(&self) -> &str {
            &self.status
        }
    }

    impl Drop for NativeMicTestHandle {
        fn drop(&mut self) {
            self.stop_flag.store(true, Ordering::Relaxed);
        }
    }

    /// Standalone live camera preview test handle for the Settings panel.
    pub struct NativeCameraTestHandle {
        stop_flag: Arc<AtomicBool>,
        settings: Arc<Mutex<MediaSettings>>,
        latest_frame: Arc<Mutex<Option<VideoFrame>>>,
        status: String,
    }

    impl NativeCameraTestHandle {
        pub fn start(settings: MediaSettings) -> Self {
            let stop_flag = Arc::new(AtomicBool::new(false));
            let latest_frame = Arc::new(Mutex::new(None));
            let wanted_virtual = matches!(
                settings.video_device.as_deref(),
                Some(VIRTUAL_CAMERA_ID) | Some(VIRTUAL_CAMERA_NAME)
            );

            let (pw, ph) = settings.video_resolution.preview_dimensions();

            #[cfg(target_os = "macos")]
            let (cam_opt, status) = if !wanted_virtual {
                match macos_av::MacosCameraCapture::start(settings.video_device.as_deref(), pw, ph)
                {
                    Ok(cam) => {
                        let label = format!("Previewing: {} (live AVFoundation)", cam.device_name());
                        (Some(cam), label)
                    }
                    Err(err) => (None, format!("Previewing Test Pattern ({err})")),
                }
            } else {
                (None, "Previewing: Virtual Test Pattern".to_string())
            };

            #[cfg(not(target_os = "macos"))]
            let status = if wanted_virtual {
                "Previewing: Virtual Test Pattern".to_string()
            } else {
                "Previewing: Camera / Test Pattern".to_string()
            };

            let stop_v = stop_flag.clone();
            let frame_v = latest_frame.clone();
            let settings_shared = Arc::new(Mutex::new(settings));
            let settings_v = settings_shared.clone();
            let enabled_v = Arc::new(AtomicBool::new(true));
            let level_v = Arc::new(AtomicU8::new(0));
            let outbound = Arc::new(move |ev: OutboundMediaEvent| {
                if let OutboundMediaEvent::VideoFrame(f) = ev {
                    *frame_v.lock().unwrap() = Some(f);
                }
            });

            thread::Builder::new()
                .name("streuen-camera-preview".into())
                .spawn(move || {
                    #[cfg(target_os = "macos")]
                    run_video_capture_loop_macos(
                        stop_v,
                        enabled_v,
                        settings_v,
                        level_v,
                        outbound,
                        cam_opt,
                    );
                    #[cfg(not(target_os = "macos"))]
                    run_video_capture_loop_generic(
                        stop_v,
                        enabled_v,
                        settings_v,
                        level_v,
                        outbound,
                        !wanted_virtual && ffmpeg_available(),
                    );
                })
                .ok();

            Self {
                stop_flag,
                settings: settings_shared,
                latest_frame,
                status,
            }
        }

        pub fn update_settings(&self, settings: MediaSettings) {
            *self.settings.lock().unwrap() = settings;
        }

        pub fn latest_frame(&self) -> Option<VideoFrame> {
            self.latest_frame.lock().unwrap().clone()
        }

        pub fn status(&self) -> &str {
            &self.status
        }
    }

    impl Drop for NativeCameraTestHandle {
        fn drop(&mut self) {
            self.stop_flag.store(true, Ordering::Relaxed);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use native_impl::{
    NativeCallMediaHandle, NativeCameraTestHandle, NativeMicTestHandle, play_speaker_test_tone,
};
