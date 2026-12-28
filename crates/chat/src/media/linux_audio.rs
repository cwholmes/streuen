//! Linux per-application audio discovery & isolated capture shared across X11 and Wayland.
//!
//! Uses PulseAudio / PipeWire-Pulse (`pactl` + `parec --monitor-stream=<index>`) with `/proc`
//! process-tree matching so multi-process apps (Chrome, Firefox, Electron) are captured cleanly,
//! and automatically re-attaches when the target application creates a new sink-input stream.

#![cfg(all(not(target_arch = "wasm32"), target_os = "linux"))]

use std::collections::HashSet;
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::Duration;

use streuen_storage::MediaSettings;

use super::screen::AppAudioSource;
use super::{AUDIO_FRAME_DURATION_MS, OutboundMediaEvent, encode_mulaw_f32};

#[derive(Clone, Debug)]
struct SinkInputInfo {
    index: u32,
    pid: u32,
    app_name: String,
    media_name: String,
}

fn query_sink_inputs() -> Vec<SinkInputInfo> {
    // Prefer JSON output (`pactl -f json list sink-inputs`) when supported.
    if let Ok(output) = Command::new("pactl")
        .args(["-f", "json", "list", "sink-inputs"])
        .stderr(Stdio::null())
        .output()
        && output.status.success()
        && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&output.stdout)
        && let Some(arr) = val.as_array()
    {
        let mut out = Vec::new();
        for item in arr {
            let Some(index) = item.get("index").and_then(|v| v.as_u64()) else {
                continue;
            };
            let props = item.get("properties");
            let pid = props
                .and_then(|p| p.get("application.process.id"))
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(0);
            let app_name = props
                .and_then(|p| p.get("application.name"))
                .and_then(|v| v.as_str())
                .unwrap_or("Application")
                .to_string();
            let media_name = props
                .and_then(|p| p.get("media.name"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if pid != 0 {
                out.push(SinkInputInfo {
                    index: index as u32,
                    pid,
                    app_name,
                    media_name,
                });
            }
        }
        return out;
    }

    // Fallback plain-text parser for older PulseAudio versions without `-f json`.
    let Ok(output) = Command::new("pactl")
        .args(["list", "sink-inputs"])
        .stderr(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }

    let text = String::from_utf8_lossy(&output.stdout);
    let mut out = Vec::new();
    let mut cur_index: Option<u32> = None;
    let mut cur_pid = 0u32;
    let mut cur_app = String::new();
    let mut cur_media = String::new();

    let flush = |out: &mut Vec<SinkInputInfo>,
                 idx: Option<u32>,
                 pid: u32,
                 app: &str,
                 media: &str| {
        if let Some(index) = idx
            && pid != 0
        {
            out.push(SinkInputInfo {
                index,
                pid,
                app_name: if app.is_empty() {
                    "Application".to_string()
                } else {
                    app.to_string()
                },
                media_name: media.to_string(),
            });
        }
    };

    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Sink Input #") {
            flush(&mut out, cur_index, cur_pid, &cur_app, &cur_media);
            cur_index = rest.trim().parse::<u32>().ok();
            cur_pid = 0;
            cur_app.clear();
            cur_media.clear();
        } else if let Some(val) = trimmed.strip_prefix("application.process.id = ") {
            cur_pid = val.trim_matches('"').parse::<u32>().unwrap_or(0);
        } else if let Some(val) = trimmed.strip_prefix("application.name = ") {
            cur_app = val.trim_matches('"').to_string();
        } else if let Some(val) = trimmed.strip_prefix("media.name = ") {
            cur_media = val.trim_matches('"').to_string();
        }
    }
    flush(&mut out, cur_index, cur_pid, &cur_app, &cur_media);
    out
}

/// Enumerate active per-application audio streams on Linux (PipeWire-Pulse / PulseAudio).
pub(super) fn list_app_audio_sources() -> Vec<AppAudioSource> {
    let my_pid = std::process::id();
    let mut seen_pids = HashSet::new();
    let mut out = Vec::new();
    for info in query_sink_inputs() {
        if info.pid == my_pid || !seen_pids.insert(info.pid) {
            continue;
        }
        let stream_label = if info.media_name.is_empty() || info.media_name == info.app_name {
            info.app_name.clone()
        } else {
            format!("{} — {}", info.app_name, info.media_name)
        };
        out.push(AppAudioSource {
            pid: info.pid,
            app_name: info.app_name,
            stream_label,
        });
    }
    out.sort_by(|a, b| a.app_name.to_lowercase().cmp(&b.app_name.to_lowercase()));
    out
}

/// Returns `true` if `candidate_pid` is `root_pid` or an ancestor/descendant of `root_pid`.
fn pid_in_same_tree(candidate_pid: u32, root_pid: u32) -> bool {
    if candidate_pid == root_pid {
        return true;
    }
    is_descendant_of(candidate_pid, root_pid) || is_descendant_of(root_pid, candidate_pid)
}

fn is_descendant_of(mut pid: u32, target_ancestor: u32) -> bool {
    for _ in 0..16 {
        let Some(ppid) = read_ppid(pid) else {
            return false;
        };
        if ppid <= 1 {
            return false;
        }
        if ppid == target_ancestor {
            return true;
        }
        pid = ppid;
    }
    false
}

fn read_ppid(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rparen = stat.rfind(')')?;
    let fields: Vec<&str> = stat[rparen + 2..].split_whitespace().collect();
    // fields[0] = state, fields[1] = ppid
    fields.get(1)?.parse::<u32>().ok()
}

fn find_matching_sink_input(target_pid: u32, target_app_name: Option<&str>) -> Option<u32> {
    let inputs = query_sink_inputs();
    if let Some(exact) = inputs.iter().find(|i| i.pid == target_pid) {
        return Some(exact.index);
    }
    if let Some(tree) = inputs
        .iter()
        .find(|i| pid_in_same_tree(i.pid, target_pid))
    {
        return Some(tree.index);
    }
    if let Some(name) = target_app_name {
        let lower = name.to_lowercase();
        if let Some(by_name) = inputs
            .iter()
            .find(|i| i.app_name.to_lowercase().contains(&lower))
        {
            return Some(by_name.index);
        }
    }
    None
}

pub(super) fn parec_available() -> bool {
    Command::new("parec")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Spawn a background thread capturing isolated per-application audio for `target_pid`
/// (re-attaching automatically if the application starts or recreates its audio stream).
pub(super) fn spawn_linux_app_audio_capture(
    target_pid: u32,
    target_app_name: Option<String>,
    stop_flag: Arc<AtomicBool>,
    settings: Arc<Mutex<MediaSettings>>,
    on_outbound: Arc<dyn Fn(OutboundMediaEvent) + Send + Sync>,
) {
    let _ = thread::Builder::new()
        .name("streuen-linux-app-audio".into())
        .spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                let Some(sink_index) =
                    find_matching_sink_input(target_pid, target_app_name.as_deref())
                else {
                    thread::sleep(Duration::from_millis(250));
                    continue;
                };

                let sample_rate = settings.lock().unwrap().sample_rate_hz;
                let frame_samples = ((sample_rate as usize) * AUDIO_FRAME_DURATION_MS) / 1000;
                let frame_bytes = frame_samples * 4;

                let mut child: Child = match Command::new("parec")
                    .args([
                        &format!("--monitor-stream={sink_index}"),
                        "--format=float32le",
                        &format!("--rate={sample_rate}"),
                        "--channels=1",
                        "--latency-msec=20",
                    ])
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                {
                    Ok(c) => c,
                    Err(_) => {
                        thread::sleep(Duration::from_millis(500));
                        continue;
                    }
                };

                if let Some(mut stdout) = child.stdout.take() {
                    let mut raw = vec![0u8; frame_bytes];
                    let mut pcm = vec![0.0f32; frame_samples];
                    while !stop_flag.load(Ordering::Relaxed) {
                        if stdout.read_exact(&mut raw).is_err() {
                            break;
                        }
                        for (dst, chunk) in pcm.iter_mut().zip(raw.chunks_exact(4)) {
                            *dst = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                        }
                        let mulaw = encode_mulaw_f32(&pcm);
                        on_outbound(OutboundMediaEvent::ScreenAudioFrame {
                            mulaw_bytes: mulaw,
                            sample_rate_hz: sample_rate,
                        });
                    }
                }

                let _ = child.kill();
                let _ = child.wait();
                if !stop_flag.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(150));
                }
            }
        });
}
