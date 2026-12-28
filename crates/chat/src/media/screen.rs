//! Cross-platform screen sharing & optional per-application audio capture abstraction.
//!
//! Dispatches to native platform backends:
//! - **macOS:** ScreenCaptureKit (`macos_screen.rs` / `native/macos_screen.m`)
//! - **Windows:** Windows.Graphics.Capture (D3D11) + WASAPI Process Loopback (`windows_screen.rs`)
//! - **Linux X11:** `x11rb` (XRandR + EWMH + XShm) + PulseAudio/PipeWire-Pulse (`linux_x11.rs` + `linux_audio.rs`)
//! - **Linux Wayland:** `xdg-desktop-portal` (`ashpd`) + PipeWire + Pulse/PipeWire-Pulse (`linux_wayland.rs` + `linux_audio.rs`)

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[cfg(not(target_arch = "wasm32"))]
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
#[cfg(not(target_arch = "wasm32"))]
use streuen_storage::MediaSettings;

#[cfg(not(target_arch = "wasm32"))]
use super::OutboundMediaEvent;
use crate::call::VideoFrame;

/// OS Screen Recording permission state (primarily macOS).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScreenPermissionStatus {
    Authorized,
    Denied,
    NotRequired,
}

/// Errors produced during screen source discovery or live capture startup.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum ScreenCaptureError {
    #[error("{0}")]
    PermissionRequired(String),
    #[error("screen share cancelled")]
    Cancelled,
    #[error("screen sharing unsupported on this platform: {0}")]
    Unsupported(String),
    #[error("screen capture failed: {0}")]
    Backend(String),
}

/// Target descriptor for sharing either a whole monitor or a single application.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScreenShareTargetKind {
    /// Whole physical monitor / display. Application audio is never enabled for monitor shares.
    Display {
        display_id: String,
        width: u32,
        height: u32,
        is_primary: bool,
    },
    /// Single running application (optionally paired with isolated per-application audio).
    Application {
        pid: u32,
        /// Platform identifier (macOS bundle ID, Windows exe path/name, Linux WM_CLASS).
        app_id: Option<String>,
        app_name: String,
        /// Optional primary window handle/ID (HWND on Windows, X11 Window ID on Linux X11).
        window_id: Option<u64>,
        window_title: Option<String>,
    },
    /// Linux Wayland portal monitor selection (user chooses monitor in the compositor dialog).
    PortalMonitor,
    /// Linux Wayland portal application/window selection (user chooses window in the compositor dialog).
    PortalApplication {
        /// Optional PipeWire/PulseAudio application PID selected for per-app audio on Wayland.
        audio_app_pid: Option<u32>,
        audio_app_name: Option<String>,
    },
}

impl ScreenShareTargetKind {
    pub fn is_application(&self) -> bool {
        matches!(self, Self::Application { .. } | Self::PortalApplication { .. })
    }

    pub fn is_monitor(&self) -> bool {
        matches!(self, Self::Display { .. } | Self::PortalMonitor)
    }
}

/// Enumerated monitor or application available to screen share.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenShareSource {
    pub id: String,
    pub label: String,
    pub kind: ScreenShareTargetKind,
    /// Whether isolated per-application audio capture is supported for this source.
    pub supports_audio: bool,
}

/// Active per-application audio stream discovered on the OS (used on Linux Wayland to pair
/// compositor-chosen windows with an application audio stream).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppAudioSource {
    pub pid: u32,
    pub app_name: String,
    pub stream_label: String,
}

/// User-selected configuration to begin a screen share.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenShareConfig {
    pub source_id: String,
    pub target: ScreenShareTargetKind,
    pub label: String,
    /// Only honored when `target.is_application()` is true; forced `false` for whole monitors.
    pub share_audio: bool,
}

impl ScreenShareConfig {
    pub fn from_source(source: &ScreenShareSource, share_audio: bool) -> Self {
        let allow_audio = source.kind.is_application() && source.supports_audio && share_audio;
        Self {
            source_id: source.id.clone(),
            target: source.kind.clone(),
            label: source.label.clone(),
            share_audio: allow_audio,
        }
    }

    pub fn effective_share_audio(&self) -> bool {
        self.target.is_application() && self.share_audio
    }
}

/// Compute aspect-ratio-preserving fit dimensions `(dst_w, dst_h)` bounded by `(max_w, max_h)`
/// with zero cropping (even dimensions >= 6 for clean JPEG encoding).
pub fn fit_dimensions(src_w: usize, src_h: usize, max_w: u16, max_h: u16) -> (u16, u16) {
    if src_w == 0 || src_h == 0 {
        return (max_w.max(8), max_h.max(6));
    }
    let mw = max_w.max(8) as f64;
    let mh = max_h.max(6) as f64;
    let sw = src_w as f64;
    let sh = src_h as f64;
    let scale = if sw > mw || sh > mh {
        (mw / sw).min(mh / sh)
    } else {
        1.0
    };
    let mut dst_w = ((sw * scale).round() as usize).clamp(6, max_w.max(6) as usize);
    let mut dst_h = ((sh * scale).round() as usize).clamp(6, max_h.max(6) as usize);
    dst_w &= !1usize;
    dst_h &= !1usize;
    (dst_w.max(6) as u16, dst_h.max(6) as u16)
}

/// Aspect-ratio-preserving bilinear fit scaler from 32-bit BGRA/BGRX (`bytes_per_row` stride)
/// into a tightly packed RGB24 [`VideoFrame`] with zero cropping.
pub fn scale_bgra_fit_to_rgb24(
    src: &[u8],
    src_w: usize,
    src_h: usize,
    bytes_per_row: usize,
    max_w: u16,
    max_h: u16,
) -> Option<VideoFrame> {
    if src_w == 0 || src_h == 0 || bytes_per_row < src_w * 4 {
        return None;
    }
    if src.len() < (src_h - 1) * bytes_per_row + src_w * 4 {
        return None;
    }

    let (dst_w_u16, dst_h_u16) = fit_dimensions(src_w, src_h, max_w, max_h);
    let dst_w = dst_w_u16 as usize;
    let dst_h = dst_h_u16 as usize;
    let mut rgb = vec![0u8; dst_w * dst_h * 3];

    if dst_w == src_w && dst_h == src_h {
        for y in 0..dst_h {
            let row = &src[y * bytes_per_row..y * bytes_per_row + src_w * 4];
            let dst_row = &mut rgb[y * dst_w * 3..(y + 1) * dst_w * 3];
            for x in 0..dst_w {
                let p = &row[x * 4..x * 4 + 4];
                dst_row[x * 3] = p[2];
                dst_row[x * 3 + 1] = p[1];
                dst_row[x * 3 + 2] = p[0];
            }
        }
    } else {
        let scale_x = src_w as f64 / dst_w as f64;
        let scale_y = src_h as f64 / dst_h as f64;
        let max_sx = src_w - 1;
        let max_sy = src_h - 1;

        for dy in 0..dst_h {
            let fy = ((dy as f64 + 0.5) * scale_y - 0.5).max(0.0);
            let sy0 = (fy as usize).min(max_sy);
            let sy1 = (sy0 + 1).min(max_sy);
            let wy = ((fy - sy0 as f64) * 256.0).clamp(0.0, 256.0) as u32;
            let iwy = 256 - wy;

            let row0 = &src[sy0 * bytes_per_row..sy0 * bytes_per_row + src_w * 4];
            let row1 = &src[sy1 * bytes_per_row..sy1 * bytes_per_row + src_w * 4];
            let dst_row = &mut rgb[dy * dst_w * 3..(dy + 1) * dst_w * 3];

            for dx in 0..dst_w {
                let fx = ((dx as f64 + 0.5) * scale_x - 0.5).max(0.0);
                let sx0 = (fx as usize).min(max_sx);
                let sx1 = (sx0 + 1).min(max_sx);
                let wx = ((fx - sx0 as f64) * 256.0).clamp(0.0, 256.0) as u32;
                let iwx = 256 - wx;

                let p00 = &row0[sx0 * 4..sx0 * 4 + 4];
                let p01 = &row0[sx1 * 4..sx1 * 4 + 4];
                let p10 = &row1[sx0 * 4..sx0 * 4 + 4];
                let p11 = &row1[sx1 * 4..sx1 * 4 + 4];

                let w00 = iwx * iwy;
                let w01 = wx * iwy;
                let w10 = iwx * wy;
                let w11 = wx * wy;

                let b = (p00[0] as u32 * w00
                    + p01[0] as u32 * w01
                    + p10[0] as u32 * w10
                    + p11[0] as u32 * w11)
                    >> 16;
                let g = (p00[1] as u32 * w00
                    + p01[1] as u32 * w01
                    + p10[1] as u32 * w10
                    + p11[1] as u32 * w11)
                    >> 16;
                let r = (p00[2] as u32 * w00
                    + p01[2] as u32 * w01
                    + p10[2] as u32 * w10
                    + p11[2] as u32 * w11)
                    >> 16;

                dst_row[dx * 3] = r as u8;
                dst_row[dx * 3 + 1] = g as u8;
                dst_row[dx * 3 + 2] = b as u8;
            }
        }
    }

    Some(VideoFrame {
        width: dst_w_u16,
        height: dst_h_u16,
        rgb,
    })
}

/// Check OS screen-capture permission status (relevant on macOS).
pub fn screen_permission_status() -> ScreenPermissionStatus {
    #[cfg(all(not(target_arch = "wasm32"), target_os = "macos"))]
    {
        super::macos_screen::screen_permission_status()
    }
    #[cfg(not(all(not(target_arch = "wasm32"), target_os = "macos")))]
    {
        ScreenPermissionStatus::NotRequired
    }
}

/// Request OS screen-capture permission if applicable (triggers macOS System Settings prompt).
pub fn request_screen_permission() -> ScreenPermissionStatus {
    #[cfg(all(not(target_arch = "wasm32"), target_os = "macos"))]
    {
        super::macos_screen::request_screen_permission()
    }
    #[cfg(not(all(not(target_arch = "wasm32"), target_os = "macos")))]
    {
        ScreenPermissionStatus::NotRequired
    }
}

/// Enumerate available monitors and applications for screen sharing on this OS.
pub fn enumerate_screen_share_sources() -> Result<Vec<ScreenShareSource>, ScreenCaptureError> {
    #[cfg(all(not(target_arch = "wasm32"), target_os = "macos"))]
    {
        super::macos_screen::list_screen_sources()
    }
    #[cfg(all(not(target_arch = "wasm32"), target_os = "windows"))]
    {
        super::windows_screen::list_screen_sources()
    }
    #[cfg(all(not(target_arch = "wasm32"), target_os = "linux"))]
    {
        super::linux_screen::list_screen_sources()
    }
    #[cfg(not(all(
        not(target_arch = "wasm32"),
        any(target_os = "macos", target_os = "windows", target_os = "linux")
    )))]
    {
        Err(ScreenCaptureError::Unsupported(
            "native screen capture is supported on macOS, Windows, and Linux".to_string(),
        ))
    }
}

/// Enumerate active per-application audio streams on this OS (used on Linux Wayland to pair
/// a portal-chosen window with an application audio stream).
pub fn enumerate_app_audio_sources() -> Vec<AppAudioSource> {
    #[cfg(all(not(target_arch = "wasm32"), target_os = "linux"))]
    {
        super::linux_audio::list_app_audio_sources()
    }
    #[cfg(not(all(not(target_arch = "wasm32"), target_os = "linux")))]
    {
        Vec::new()
    }
}

/// Running native screen-share capture handle (video + optional per-application audio).
/// Dropping this handle cleanly stops all platform streams and background threads.
#[cfg(not(target_arch = "wasm32"))]
pub struct NativeScreenShareHandle {
    stop_flag: Arc<AtomicBool>,
    settings: Arc<Mutex<MediaSettings>>,
    label: String,
    sharing_audio: bool,
    status: String,
}

#[cfg(not(target_arch = "wasm32"))]
impl NativeScreenShareHandle {
    pub fn start<F>(
        config: ScreenShareConfig,
        initial_settings: MediaSettings,
        on_outbound: F,
    ) -> Result<Self, ScreenCaptureError>
    where
        F: Fn(OutboundMediaEvent) + Send + Sync + 'static,
    {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let settings = Arc::new(Mutex::new(initial_settings.clone()));
        let on_outbound: Arc<dyn Fn(OutboundMediaEvent) + Send + Sync> = Arc::new(on_outbound);
        let want_audio = config.effective_share_audio();

        #[cfg(target_os = "macos")]
        let (label, sharing_audio, status) = start_macos_screen(
            &config,
            &initial_settings,
            want_audio,
            stop_flag.clone(),
            settings.clone(),
            on_outbound,
        )?;

        #[cfg(target_os = "windows")]
        let (label, sharing_audio, status) = super::windows_screen::start_windows_screen(
            &config,
            &initial_settings,
            want_audio,
            stop_flag.clone(),
            settings.clone(),
            on_outbound,
        )?;

        #[cfg(target_os = "linux")]
        let (label, sharing_audio, status) = super::linux_screen::start_linux_screen(
            &config,
            &initial_settings,
            want_audio,
            stop_flag.clone(),
            settings.clone(),
            on_outbound,
        )?;

        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        let (label, sharing_audio, status): (String, bool, String) = {
            let _ = (config, initial_settings, want_audio, on_outbound);
            return Err(ScreenCaptureError::Unsupported(
                "screen sharing is supported on macOS, Windows, and Linux".to_string(),
            ));
        };

        Ok(Self {
            stop_flag,
            settings,
            label,
            sharing_audio,
            status,
        })
    }

    pub fn update_settings(&self, new_settings: MediaSettings) {
        *self.settings.lock().unwrap() = new_settings;
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn sharing_audio(&self) -> bool {
        self.sharing_audio
    }

    pub fn status(&self) -> &str {
        &self.status
    }

    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::Relaxed);
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for NativeScreenShareHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(all(not(target_arch = "wasm32"), target_os = "macos"))]
fn start_macos_screen(
    config: &ScreenShareConfig,
    initial_settings: &MediaSettings,
    want_audio: bool,
    stop_flag: Arc<AtomicBool>,
    settings: Arc<Mutex<MediaSettings>>,
    on_outbound: Arc<dyn Fn(OutboundMediaEvent) + Send + Sync>,
) -> Result<(String, bool, String), ScreenCaptureError> {
    use std::thread;
    use std::time::{Duration, Instant};

    use super::{AUDIO_FRAME_DURATION_MS, encode_mulaw_f32, resample_mono};

    let (max_w, max_h) = initial_settings.screen_share_resolution.max_dimensions();
    let fps = initial_settings.screen_share_fps.clamp(5, 30);

    let mut capture = super::macos_screen::MacosScreenCapture::start(
        &config.target,
        max_w,
        max_h,
        fps,
        want_audio,
    )?;

    let label = if !config.label.trim().is_empty() {
        config.label.clone()
    } else {
        capture.label().to_string()
    };
    let status = if want_audio {
        format!("Sharing {label} (ScreenCaptureKit + App Audio)")
    } else {
        format!("Sharing {label} (ScreenCaptureKit)")
    };

    thread::Builder::new()
        .name("streuen-screen-capture".into())
        .spawn(move || {
            let mut audio_scratch = vec![0.0f32; 4096];
            let mut audio_accum: Vec<f32> = Vec::with_capacity(2048);
            let mut last_video_poll = Instant::now() - Duration::from_secs(1);

            while !stop_flag.load(Ordering::Relaxed) {
                if let Some(reason) = capture.check_ended() {
                    on_outbound(OutboundMediaEvent::ScreenShareEnded { reason });
                    break;
                }

                let cur = settings.lock().unwrap().clone();
                let (mw, mh) = cur.screen_share_resolution.max_dimensions();
                let cur_fps = cur.screen_share_fps.clamp(5, 30) as u64;
                let frame_interval = Duration::from_millis((1000 / cur_fps).max(33));

                if last_video_poll.elapsed() >= frame_interval {
                    if let Some(frame) = capture.read_frame(mw, mh) {
                        on_outbound(OutboundMediaEvent::ScreenVideoFrame(frame));
                    }
                    last_video_poll = Instant::now();
                }

                if want_audio {
                    let (n, src_rate) = capture.drain_audio(&mut audio_scratch);
                    if n > 0 {
                        let target_rate = cur.sample_rate_hz;
                        let resampled = resample_mono(&audio_scratch[..n], src_rate, target_rate);
                        audio_accum.extend_from_slice(&resampled);
                        let frame_samples = ((target_rate as usize) * AUDIO_FRAME_DURATION_MS) / 1000;
                        while audio_accum.len() >= frame_samples {
                            let chunk: Vec<f32> = audio_accum.drain(..frame_samples).collect();
                            let mulaw = encode_mulaw_f32(&chunk);
                            on_outbound(OutboundMediaEvent::ScreenAudioFrame {
                                mulaw_bytes: mulaw,
                                sample_rate_hz: target_rate,
                            });
                        }
                    }
                }

                thread::sleep(Duration::from_millis(if want_audio { 8 } else { 15 }));
            }
            drop(capture);
        })
        .map_err(|e| ScreenCaptureError::Backend(format!("failed to spawn capture thread: {e}")))?;

    Ok((label, want_audio, status))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_dimensions_preserves_aspect_without_cropping() {
        assert_eq!(fit_dimensions(2560, 1440, 1280, 720), (1280, 720));
        assert_eq!(fit_dimensions(3440, 1440, 1280, 720), (1280, 536));
        assert_eq!(fit_dimensions(1080, 1920, 1280, 720), (404, 720));
        assert_eq!(fit_dimensions(800, 600, 1280, 720), (800, 600));
    }

    #[test]
    fn scale_bgra_fit_to_rgb24_converts_and_downscales_cleanly() {
        // 16x12 solid red in BGRA (B=10, G=20, R=230, A=255) with extra stride padding.
        let src_w = 16;
        let src_h = 12;
        let stride = src_w * 4 + 8;
        let mut bgra = vec![0u8; src_h * stride];
        for y in 0..src_h {
            for x in 0..src_w {
                let off = y * stride + x * 4;
                bgra[off] = 10;
                bgra[off + 1] = 20;
                bgra[off + 2] = 230;
                bgra[off + 3] = 255;
            }
        }
        let frame = scale_bgra_fit_to_rgb24(&bgra, src_w, src_h, stride, 16, 12).unwrap();
        assert_eq!((frame.width, frame.height), (16, 12));
        assert!(frame.is_valid());
        assert_eq!(frame.pixel(5, 5), (230, 20, 10));

        let scaled = scale_bgra_fit_to_rgb24(&bgra, src_w, src_h, stride, 8, 8).unwrap();
        assert_eq!((scaled.width, scaled.height), (8, 6));
        assert!(scaled.is_valid());
        assert_eq!(scaled.pixel(3, 3), (230, 20, 10));
    }

    #[test]
    fn screen_share_config_never_enables_audio_for_monitors() {
        let mon = ScreenShareSource {
            id: "display:1".into(),
            label: "Display 1".into(),
            kind: ScreenShareTargetKind::Display {
                display_id: "1".into(),
                width: 1920,
                height: 1080,
                is_primary: true,
            },
            supports_audio: false,
        };
        let cfg = ScreenShareConfig::from_source(&mon, true);
        assert!(!cfg.effective_share_audio());

        let app = ScreenShareSource {
            id: "app:42".into(),
            label: "Firefox".into(),
            kind: ScreenShareTargetKind::Application {
                pid: 42,
                app_id: Some("org.mozilla.firefox".into()),
                app_name: "Firefox".into(),
                window_id: None,
                window_title: None,
            },
            supports_audio: true,
        };
        assert!(ScreenShareConfig::from_source(&app, true).effective_share_audio());
        assert!(!ScreenShareConfig::from_source(&app, false).effective_share_audio());
    }
}
