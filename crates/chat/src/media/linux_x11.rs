//! Pure-Rust Linux X11 screen discovery & capture via `x11rb` (XRandR + EWMH + GetImage).

#![cfg(all(not(target_arch = "wasm32"), target_os = "linux"))]

use std::collections::HashMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

use streuen_storage::MediaSettings;
use x11rb::connection::Connection;
use x11rb::protocol::randr::ConnectionExt as RandrExt;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, ImageFormat, Window};
use x11rb::rust_connection::RustConnection;

use super::linux_audio;
use super::screen::{
    ScreenCaptureError, ScreenShareConfig, ScreenShareSource, ScreenShareTargetKind,
    scale_bgra_fit_to_rgb24,
};
use super::OutboundMediaEvent;

pub(super) fn list_x11_sources() -> Result<Vec<ScreenShareSource>, ScreenCaptureError> {
    let (conn, screen_num) = RustConnection::connect(None)
        .map_err(|e| ScreenCaptureError::Backend(format!("X11 connect failed: {e}")))?;
    let screen = &conn.setup().roots[screen_num];
    let root = screen.root;
    let mut sources = Vec::new();

    // 1. Enumerate monitors via XRandR
    let primary_output = conn
        .randr_get_output_primary(root)
        .ok()
        .and_then(|c| c.reply().ok())
        .map(|r| r.output);

    if let Ok(res_cookie) = conn.randr_get_screen_resources_current(root)
        && let Ok(res) = res_cookie.reply()
    {
        let mut idx = 0usize;
        for &output in &res.outputs {
            let Some(oinfo) = conn
                .randr_get_output_info(output, res.config_timestamp)
                .ok()
                .and_then(|c| c.reply().ok())
            else {
                continue;
            };
            if oinfo.crtc == 0 {
                continue;
            }
            let Some(crtc) = conn
                .randr_get_crtc_info(oinfo.crtc, res.config_timestamp)
                .ok()
                .and_then(|c| c.reply().ok())
            else {
                continue;
            };
            if crtc.width == 0 || crtc.height == 0 {
                continue;
            }
            idx += 1;
            let name = String::from_utf8_lossy(&oinfo.name).trim().to_string();
            let is_primary = primary_output == Some(output) || (primary_output.is_none() && idx == 1);
            let label = if is_primary {
                format!("{name} (Primary, {}x{})", crtc.width, crtc.height)
            } else {
                format!("{name} ({}x{})", crtc.width, crtc.height)
            };
            // Encode exact monitor rect into display_id: "<x>,<y>,<w>,<h>"
            let display_id = format!("{},{},{},{}", crtc.x, crtc.y, crtc.width, crtc.height);
            sources.push(ScreenShareSource {
                id: format!("display:{name}:{display_id}"),
                label,
                kind: ScreenShareTargetKind::Display {
                    display_id,
                    width: u32::from(crtc.width),
                    height: u32::from(crtc.height),
                    is_primary,
                },
                supports_audio: false,
            });
        }
    }

    if sources.is_empty() {
        let w = u32::from(screen.width_in_pixels);
        let h = u32::from(screen.height_in_pixels);
        let display_id = format!("0,0,{w},{h}");
        sources.push(ScreenShareSource {
            id: format!("display:root:{display_id}"),
            label: format!("Primary Display ({w}x{h})"),
            kind: ScreenShareTargetKind::Display {
                display_id,
                width: w,
                height: h,
                is_primary: true,
            },
            supports_audio: false,
        });
    }

    // 2. Enumerate top-level application windows via EWMH `_NET_CLIENT_LIST`
    let supports_audio = linux_audio::parec_available();
    let my_pid = std::process::id();

    let atom = |name: &[u8]| -> Option<u32> {
        conn.intern_atom(false, name)
            .ok()?
            .reply()
            .ok()
            .map(|r| r.atom)
    };

    if let (Some(a_client_list), Some(a_wm_pid), Some(a_net_wm_name), Some(a_utf8)) = (
        atom(b"_NET_CLIENT_LIST"),
        atom(b"_NET_WM_PID"),
        atom(b"_NET_WM_NAME"),
        atom(b"UTF8_STRING"),
    ) && let Some(reply) = conn
        .get_property(false, root, a_client_list, AtomEnum::WINDOW, 0, 1024)
        .ok()
        .and_then(|c| c.reply().ok())
        && let Some(windows) = reply.value32()
    {
        let mut by_pid: HashMap<u32, ScreenShareSource> = HashMap::new();
        for win in windows {
            let Some(geom) = conn
                .get_geometry(win)
                .ok()
                .and_then(|c| c.reply().ok())
            else {
                continue;
            };
            if geom.width < 60 || geom.height < 60 {
                continue;
            }
            let pid = conn
                .get_property(false, win, a_wm_pid, AtomEnum::CARDINAL, 0, 1)
                .ok()
                .and_then(|c| c.reply().ok())
                .and_then(|r| r.value32().and_then(|mut it| it.next()))
                .unwrap_or(0);
            if pid == 0 || pid == my_pid {
                continue;
            }
            let title = read_window_string(&conn, win, a_net_wm_name, a_utf8)
                .or_else(|| read_window_string(&conn, win, AtomEnum::WM_NAME.into(), AtomEnum::STRING.into()))
                .unwrap_or_default();
            let wm_class = read_window_string(&conn, win, AtomEnum::WM_CLASS.into(), AtomEnum::STRING.into())
                .unwrap_or_default();
            let app_name = wm_class
                .split('\0')
                .rfind(|s| !s.is_empty())
                .map(String::from)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    if title.is_empty() {
                        format!("PID {pid}")
                    } else {
                        title.clone()
                    }
                });
            let label = if title.is_empty() || title == app_name {
                app_name.clone()
            } else {
                format!("{app_name} — {title}")
            };

            by_pid.entry(pid).or_insert_with(|| ScreenShareSource {
                id: format!("app:{pid}:{win}"),
                label,
                kind: ScreenShareTargetKind::Application {
                    pid,
                    app_id: (!wm_class.is_empty()).then_some(wm_class),
                    app_name,
                    window_id: Some(u64::from(win)),
                    window_title: (!title.is_empty()).then_some(title),
                },
                supports_audio,
            });
        }
        let mut apps: Vec<ScreenShareSource> = by_pid.into_values().collect();
        apps.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()));
        sources.extend(apps);
    }

    Ok(sources)
}

fn read_window_string(
    conn: &RustConnection,
    win: Window,
    prop: u32,
    prop_type: u32,
) -> Option<String> {
    let reply = conn
        .get_property(false, win, prop, prop_type, 0, 256)
        .ok()?
        .reply()
        .ok()?;
    if reply.value.is_empty() {
        return None;
    }
    Some(
        String::from_utf8_lossy(&reply.value)
            .trim_end_matches('\0')
            .trim()
            .to_string(),
    )
}

pub(super) fn start_x11_screen(
    config: &ScreenShareConfig,
    want_audio: bool,
    stop_flag: Arc<AtomicBool>,
    settings: Arc<Mutex<MediaSettings>>,
    on_outbound: Arc<dyn Fn(OutboundMediaEvent) + Send + Sync>,
) -> Result<(String, bool, String), ScreenCaptureError> {
    let (conn, screen_num) = RustConnection::connect(None)
        .map_err(|e| ScreenCaptureError::Backend(format!("X11 connect failed: {e}")))?;
    let root = conn.setup().roots[screen_num].root;

    let (drawable, fixed_rect, audio_pid, audio_app_name) = match &config.target {
        ScreenShareTargetKind::Display { display_id, .. } => {
            let parts: Vec<i32> = display_id
                .split(',')
                .filter_map(|p| p.parse::<i32>().ok())
                .collect();
            if parts.len() != 4 {
                return Err(ScreenCaptureError::Backend(format!(
                    "invalid X11 monitor rect: {display_id}"
                )));
            }
            (
                root,
                Some((parts[0] as i16, parts[1] as i16, parts[2] as u16, parts[3] as u16)),
                None,
                None,
            )
        }
        ScreenShareTargetKind::Application {
            pid,
            app_name,
            window_id,
            ..
        } => {
            let win = window_id
                .ok_or_else(|| ScreenCaptureError::Backend("missing X11 window ID".into()))?
                as Window;
            (win, None, want_audio.then_some(*pid), Some(app_name.clone()))
        }
        _ => {
            return Err(ScreenCaptureError::Unsupported(
                "portal targets are Wayland only".into(),
            ));
        }
    };

    let audio_active = audio_pid.is_some() && linux_audio::parec_available();
    if let Some(pid) = audio_pid
        && audio_active
    {
        linux_audio::spawn_linux_app_audio_capture(
            pid,
            audio_app_name,
            stop_flag.clone(),
            settings.clone(),
            on_outbound.clone(),
        );
    }

    let label = if config.label.trim().is_empty() {
        "X11 Screen".to_string()
    } else {
        config.label.clone()
    };
    let status = if audio_active {
        format!("Sharing {label} (X11 + App Audio)")
    } else {
        format!("Sharing {label} (X11)")
    };

    thread::Builder::new()
        .name("streuen-x11-screen".into())
        .spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                let frame_start = Instant::now();
                let cur = settings.lock().unwrap().clone();
                let (max_w, max_h) = cur.screen_share_resolution.max_dimensions();
                let fps = cur.screen_share_fps.clamp(5, 30) as u64;
                let interval = Duration::from_millis((1000 / fps).max(33));

                let (x, y, w, h) = if let Some(rect) = fixed_rect {
                    rect
                } else {
                    match conn
                        .get_geometry(drawable)
                        .ok()
                        .and_then(|c| c.reply().ok())
                    {
                        Some(g) if g.width > 0 && g.height > 0 => (0, 0, g.width, g.height),
                        _ => {
                            on_outbound(OutboundMediaEvent::ScreenShareEnded {
                                reason: "Shared X11 window was closed".to_string(),
                            });
                            break;
                        }
                    }
                };

                match conn
                    .get_image(ImageFormat::Z_PIXMAP, drawable, x, y, w, h, !0u32)
                    .ok()
                    .and_then(|c| c.reply().ok())
                {
                    Some(img) => {
                        let stride = w as usize * 4;
                        if let Some(vf) = scale_bgra_fit_to_rgb24(
                            &img.data,
                            w as usize,
                            h as usize,
                            stride,
                            max_w,
                            max_h,
                        ) {
                            on_outbound(OutboundMediaEvent::ScreenVideoFrame(vf));
                        }
                    }
                    None if fixed_rect.is_none() => {
                        on_outbound(OutboundMediaEvent::ScreenShareEnded {
                            reason: "Shared X11 window is no longer available".to_string(),
                        });
                        break;
                    }
                    None => {}
                }

                let remaining = interval.saturating_sub(frame_start.elapsed());
                if !remaining.is_zero() {
                    thread::sleep(remaining);
                }
            }
        })
        .map_err(|e| ScreenCaptureError::Backend(format!("failed to spawn X11 thread: {e}")))?;

    Ok((label, audio_active, status))
}
