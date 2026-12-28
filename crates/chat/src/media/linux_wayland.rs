//! Linux Wayland screen capture via `xdg-desktop-portal` (`ashpd` ScreenCast) + PipeWire.
//!
//! Wayland security prohibits applications from enumerating other applications' windows directly;
//! instead, `org.freedesktop.portal.ScreenCast` opens the compositor's native Monitor/Window picker
//! and grants a PipeWire remote FD + `node_id`. Video frames are streamed from PipeWire using
//! `gst-launch-1.0 pipewiresrc fd=<fd> path=<node_id>` (inheriting the portal FD cleanly), and
//! optional per-application audio is captured via `linux_audio`.

#![cfg(all(not(target_arch = "wasm32"), target_os = "linux"))]

use std::io::Read;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::Duration;

use ashpd::desktop::{
    PersistMode,
    screencast::{CursorMode, OpenPipeWireRemoteOptions, Screencast, SelectSourcesOptions, SourceType},
};
use streuen_storage::MediaSettings;

use super::linux_audio;
use super::screen::{
    ScreenCaptureError, ScreenShareConfig, ScreenShareSource, ScreenShareTargetKind,
    fit_dimensions,
};
use super::OutboundMediaEvent;
use crate::call::VideoFrame;

pub(super) fn list_wayland_sources() -> Result<Vec<ScreenShareSource>, ScreenCaptureError> {
    let supports_audio = linux_audio::parec_available();
    Ok(vec![
        ScreenShareSource {
            id: "wayland:portal-monitor".to_string(),
            label: "Choose Monitor via Wayland System Picker".to_string(),
            kind: ScreenShareTargetKind::PortalMonitor,
            supports_audio: false,
        },
        ScreenShareSource {
            id: "wayland:portal-application".to_string(),
            label: "Choose Application via Wayland System Picker".to_string(),
            kind: ScreenShareTargetKind::PortalApplication {
                audio_app_pid: None,
                audio_app_name: None,
            },
            supports_audio,
        },
    ])
}

pub(super) fn start_wayland_screen(
    config: &ScreenShareConfig,
    initial_settings: &MediaSettings,
    want_audio: bool,
    stop_flag: Arc<AtomicBool>,
    settings: Arc<Mutex<MediaSettings>>,
    on_outbound: Arc<dyn Fn(OutboundMediaEvent) + Send + Sync>,
) -> Result<(String, bool, String), ScreenCaptureError> {
    let (source_type, audio_pid, audio_app_name, default_label) = match &config.target {
        ScreenShareTargetKind::PortalMonitor => (SourceType::MONITOR, None, None, "Wayland Monitor"),
        ScreenShareTargetKind::PortalApplication {
            audio_app_pid,
            audio_app_name,
        } => (
            SourceType::WINDOW,
            want_audio.then_some(*audio_app_pid).flatten(),
            audio_app_name.clone(),
            "Wayland Application",
        ),
        _ => (SourceType::MONITOR | SourceType::WINDOW, None, None, "Wayland Screen"),
    };

    // Perform `xdg-desktop-portal` ScreenCast handshake on a dedicated thread so it never blocks
    // an outer tokio runtime or GUI thread indefinitely.
    let (init_tx, init_rx) = std::sync::mpsc::channel::<
        Result<(OwnedFd, u32, (u16, u16)), ScreenCaptureError>,
    >();
    let (max_w, max_h) = initial_settings.screen_share_resolution.max_dimensions();
    let fps = initial_settings.screen_share_fps.clamp(5, 30);

    let stop_v = stop_flag.clone();
    let outbound_v = on_outbound.clone();

    thread::Builder::new()
        .name("streuen-wayland-screen".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = init_tx.send(Err(ScreenCaptureError::Backend(format!(
                        "tokio runtime failed: {e}"
                    ))));
                    return;
                }
            };

            let portal_res = rt.block_on(async move {
                let proxy = Screencast::new().await.map_err(|e| {
                    ScreenCaptureError::Backend(format!("xdg-desktop-portal unavailable: {e}"))
                })?;
                let session = proxy
                    .create_session(Default::default())
                    .await
                    .map_err(|e| ScreenCaptureError::Backend(format!("portal create_session failed: {e}")))?;

                proxy
                    .select_sources(
                        &session,
                        SelectSourcesOptions::default()
                            .set_cursor_mode(CursorMode::EMBEDDED)
                            .set_sources(source_type)
                            .set_multiple(false)
                            .set_persist_mode(PersistMode::DoNot),
                    )
                    .await
                    .map_err(|e| ScreenCaptureError::Backend(format!("portal select_sources failed: {e}")))?;

                let response = proxy
                    .start(&session, None, Default::default())
                    .await
                    .map_err(|_| ScreenCaptureError::Cancelled)?
                    .response()
                    .map_err(|_| ScreenCaptureError::Cancelled)?;

                let stream = response
                    .streams()
                    .first()
                    .ok_or(ScreenCaptureError::Cancelled)?;
                let node_id = stream.pipe_wire_node_id();
                let (src_w, src_h) = stream
                    .size()
                    .map(|(w, h)| (w.max(16) as usize, h.max(16) as usize))
                    .unwrap_or((max_w as usize, max_h as usize));
                let target_dims = fit_dimensions(src_w, src_h, max_w, max_h);

                let pw_fd = proxy
                    .open_pipe_wire_remote(&session, OpenPipeWireRemoteOptions::default())
                    .await
                    .map_err(|e| {
                        ScreenCaptureError::Backend(format!("OpenPipeWireRemote failed: {e}"))
                    })?;

                Ok((session, pw_fd, node_id, target_dims))
            });

            let (_portal_session, pw_fd, node_id, (dst_w, dst_h)) = match portal_res {
                Ok(v) => {
                    let dup_fd = match pw_fd.try_clone() {
                        Ok(d) => d,
                        Err(e) => {
                            let _ = init_tx.send(Err(ScreenCaptureError::Backend(format!(
                                "failed to clone PipeWire FD: {e}"
                            ))));
                            return;
                        }
                    };
                    let _ = init_tx.send(Ok((dup_fd, node_id, (dst_w, dst_h))));
                    v
                }
                Err(err) => {
                    let _ = init_tx.send(Err(err));
                    return;
                }
            };

            let raw_fd = pw_fd.as_raw_fd();
            let mut cmd = Command::new("gst-launch-1.0");
            cmd.args([
                "-q",
                "pipewiresrc",
                &format!("fd={raw_fd}"),
                &format!("path={node_id}"),
                "do-timestamp=true",
                "!",
                "videorate",
                "!",
                &format!("video/x-raw,framerate={fps}/1"),
                "!",
                "videoscale",
                "add-borders=false",
                "!",
                "videoconvert",
                "!",
                &format!("video/x-raw,format=RGB,width={dst_w},height={dst_h}"),
                "!",
                "fdsink",
                "fd=1",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

            // Clear FD_CLOEXEC on `raw_fd` in the forked child so `pipewiresrc` inherits the portal FD.
            unsafe {
                cmd.pre_exec(move || {
                    let flags = libc::fcntl(raw_fd, libc::F_GETFD);
                    if flags >= 0 {
                        let _ = libc::fcntl(raw_fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC);
                    }
                    Ok(())
                });
            }

            let mut child: Child = match cmd.spawn() {
                Ok(c) => c,
                Err(e) => {
                    outbound_v(OutboundMediaEvent::ScreenShareEnded {
                        reason: format!(
                            "Wayland PipeWire capture requires gst-launch-1.0 + gstreamer1.0-pipewire ({e})"
                        ),
                    });
                    return;
                }
            };

            let frame_bytes = (dst_w as usize) * (dst_h as usize) * 3;
            if let Some(mut stdout) = child.stdout.take() {
                let mut buf = vec![0u8; frame_bytes];
                while !stop_v.load(Ordering::Relaxed) {
                    if stdout.read_exact(&mut buf).is_err() {
                        if !stop_v.load(Ordering::Relaxed) {
                            outbound_v(OutboundMediaEvent::ScreenShareEnded {
                                reason: "Wayland screen share session ended".to_string(),
                            });
                        }
                        break;
                    }
                    outbound_v(OutboundMediaEvent::ScreenVideoFrame(VideoFrame {
                        width: dst_w,
                        height: dst_h,
                        rgb: buf.clone(),
                    }));
                }
            }

            let _ = child.kill();
            let _ = child.wait();
            drop(_portal_session);
        })
        .map_err(|e| ScreenCaptureError::Backend(format!("failed to spawn Wayland thread: {e}")))?;

    // Wait for user to complete (or cancel) the compositor portal dialog.
    let (_fd_check, _node_id, _dims) = init_rx
        .recv_timeout(Duration::from_secs(120))
        .map_err(|_| ScreenCaptureError::Cancelled)??;

    let audio_active = audio_pid.is_some() && linux_audio::parec_available();
    if let Some(pid) = audio_pid
        && audio_active
    {
        linux_audio::spawn_linux_app_audio_capture(
            pid,
            audio_app_name.clone(),
            stop_flag,
            settings,
            on_outbound,
        );
    }

    let label = if let Some(name) = audio_app_name {
        format!("{default_label} ({name})")
    } else if !config.label.trim().is_empty() && !config.label.contains("System Picker") {
        config.label.clone()
    } else {
        default_label.to_string()
    };

    let status = if audio_active {
        format!("Sharing {label} (Wayland Portal + App Audio)")
    } else {
        format!("Sharing {label} (Wayland Portal / PipeWire)")
    };
    Ok((label, audio_active, status))
}
