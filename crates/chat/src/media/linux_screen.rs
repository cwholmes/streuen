//! Linux display server detection (Wayland vs X11) and screen capture dispatcher.

#![cfg(all(not(target_arch = "wasm32"), target_os = "linux"))]

use std::sync::{Arc, Mutex, atomic::AtomicBool};

use streuen_storage::MediaSettings;

use super::screen::{ScreenCaptureError, ScreenShareConfig, ScreenShareSource};
use super::{OutboundMediaEvent, linux_wayland, linux_x11};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LinuxSession {
    Wayland,
    X11,
    Headless,
}

fn detect_linux_session() -> LinuxSession {
    let xdg_type = std::env::var("XDG_SESSION_TYPE")
        .unwrap_or_default()
        .to_lowercase();
    let has_wayland = std::env::var("WAYLAND_DISPLAY")
        .map(|v| !v.is_empty())
        .unwrap_or(false);
    let has_x11 = std::env::var("DISPLAY")
        .map(|v| !v.is_empty())
        .unwrap_or(false);

    if xdg_type == "wayland" || has_wayland {
        LinuxSession::Wayland
    } else if xdg_type == "x11" || has_x11 {
        LinuxSession::X11
    } else {
        LinuxSession::Headless
    }
}

pub(super) fn list_screen_sources() -> Result<Vec<ScreenShareSource>, ScreenCaptureError> {
    match detect_linux_session() {
        LinuxSession::Wayland => linux_wayland::list_wayland_sources(),
        LinuxSession::X11 => linux_x11::list_x11_sources(),
        LinuxSession::Headless => Err(ScreenCaptureError::Unsupported(
            "no active Wayland or X11 display session detected".to_string(),
        )),
    }
}

pub(super) fn start_linux_screen(
    config: &ScreenShareConfig,
    initial_settings: &MediaSettings,
    want_audio: bool,
    stop_flag: Arc<AtomicBool>,
    settings: Arc<Mutex<MediaSettings>>,
    on_outbound: Arc<dyn Fn(OutboundMediaEvent) + Send + Sync>,
) -> Result<(String, bool, String), ScreenCaptureError> {
    match detect_linux_session() {
        LinuxSession::Wayland => linux_wayland::start_wayland_screen(
            config,
            initial_settings,
            want_audio,
            stop_flag,
            settings,
            on_outbound,
        ),
        LinuxSession::X11 => {
            linux_x11::start_x11_screen(config, want_audio, stop_flag, settings, on_outbound)
        }
        LinuxSession::Headless => Err(ScreenCaptureError::Unsupported(
            "no active Wayland or X11 display session detected".to_string(),
        )),
    }
}
