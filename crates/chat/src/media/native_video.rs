//! Native OS camera discovery, video capture loops, and standalone Settings camera preview handle.

#[cfg(not(target_os = "macos"))]
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

use streuen_storage::MediaSettings;

#[cfg(target_os = "macos")]
use super::macos_av;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use super::MediaDeviceKind;
use super::{
    MediaDeviceInfo, OutboundMediaEvent, VIRTUAL_CAMERA_ID, VIRTUAL_CAMERA_NAME,
    generate_test_pattern_frame, mirror_video_frame,
};
use crate::call::VideoFrame;

pub(super) fn discover_os_cameras() -> Vec<MediaDeviceInfo> {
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
            && output.status.success()
            && let Ok(json) = serde_json::from_slice::<serde_json::Value>(&output.stdout)
            && let Some(arr) = json.get("SPCameraDataType").and_then(|v| v.as_array())
        {
            for (idx, item) in arr.iter().enumerate() {
                let name = item
                    .get("_name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Camera")
                    .to_string();
                let uid = item
                    .get("spcamera_unique-id")
                    .and_then(|v| v.as_str())
                    .map(String::from)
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
        cams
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
        cams
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        Vec::new()
    }
}

pub(super) fn wants_virtual_camera(video_device: Option<&str>) -> bool {
    matches!(
        video_device,
        Some(VIRTUAL_CAMERA_ID) | Some(VIRTUAL_CAMERA_NAME)
    )
}

#[cfg(target_os = "macos")]
pub(super) fn run_video_capture_loop_macos(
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
        let frame_start = Instant::now();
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
                let remaining = frame_interval.saturating_sub(frame_start.elapsed());
                if !remaining.is_zero() {
                    thread::sleep(remaining);
                }
                continue;
            }
            if got_real_frame || start_time.elapsed() < Duration::from_millis(2500) {
                thread::sleep(Duration::from_millis(8));
                continue;
            }
        }

        let level = audio_level.load(Ordering::Relaxed);
        let frame = generate_test_pattern_frame(pw, ph, tick, level, cur.video_mirror);
        tick = tick.wrapping_add(1);
        on_outbound(OutboundMediaEvent::VideoFrame(frame));
        let remaining = frame_interval.saturating_sub(frame_start.elapsed());
        if !remaining.is_zero() {
            thread::sleep(remaining);
        }
    }
    drop(cam);
}

#[cfg(not(target_os = "macos"))]
pub(super) fn ffmpeg_available() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(not(target_os = "macos"))]
pub(super) fn run_video_capture_loop_generic(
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
        let frame_start = Instant::now();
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
                let remaining = frame_interval.saturating_sub(frame_start.elapsed());
                if !remaining.is_zero() {
                    thread::sleep(remaining);
                }
                continue;
            } else {
                ffmpeg_failed = true;
            }
        }

        let level = audio_level.load(Ordering::Relaxed);
        let frame = generate_test_pattern_frame(pw, ph, tick, level, cur.video_mirror);
        tick = tick.wrapping_add(1);
        on_outbound(OutboundMediaEvent::VideoFrame(frame));
        let remaining = frame_interval.saturating_sub(frame_start.elapsed());
        if !remaining.is_zero() {
            thread::sleep(remaining);
        }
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

/// Standalone live camera preview test handle for the Settings panel.
pub struct NativeCameraTestHandle {
    stop_flag: Arc<AtomicBool>,
    settings: Arc<Mutex<MediaSettings>>,
    latest_frame: Arc<Mutex<Option<VideoFrame>>>,
    frame_gen: Arc<AtomicU64>,
    status: String,
}

impl NativeCameraTestHandle {
    pub fn start(settings: MediaSettings) -> Self {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let latest_frame = Arc::new(Mutex::new(None));
        let frame_gen = Arc::new(AtomicU64::new(0));
        let wanted_virtual = wants_virtual_camera(settings.video_device.as_deref());

        let (pw, ph) = settings.video_resolution.preview_dimensions();

        #[cfg(target_os = "macos")]
        let (cam_opt, status) = if !wanted_virtual {
            match macos_av::MacosCameraCapture::start(settings.video_device.as_deref(), pw, ph) {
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
        let gen_v = frame_gen.clone();
        let settings_shared = Arc::new(Mutex::new(settings));
        let settings_v = settings_shared.clone();
        let enabled_v = Arc::new(AtomicBool::new(true));
        let level_v = Arc::new(AtomicU8::new(0));
        let outbound = Arc::new(move |ev: OutboundMediaEvent| {
            if let OutboundMediaEvent::VideoFrame(f) = ev {
                *frame_v.lock().unwrap() = Some(f);
                gen_v.fetch_add(1, Ordering::Release);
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
            frame_gen,
            status,
        }
    }

    pub fn update_settings(&self, settings: MediaSettings) {
        *self.settings.lock().unwrap() = settings;
    }

    pub fn latest_frame(&self) -> Option<VideoFrame> {
        self.latest_frame.lock().unwrap().clone()
    }

    /// Returns `(current_gen, Some(frame))` only when a newer frame arrived since `last_gen`.
    pub fn latest_frame_if_changed(&self, last_gen: u64) -> (u64, Option<VideoFrame>) {
        let cur = self.frame_gen.load(Ordering::Acquire);
        if cur == last_gen {
            (cur, None)
        } else {
            (cur, self.latest_frame.lock().unwrap().clone())
        }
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
