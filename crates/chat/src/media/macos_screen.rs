//! Safe Rust FFI bridge to macOS ScreenCaptureKit (`native/macos_screen.m`).

use std::ffi::CStr;
use std::os::raw::c_char;

use super::screen::{
    ScreenCaptureError, ScreenPermissionStatus, ScreenShareSource, ScreenShareTargetKind,
};
use crate::call::VideoFrame;

#[repr(C)]
struct StreuenScreenSession {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn streuen_macos_free_string(ptr: *mut c_char);
    fn streuen_macos_screen_permission_status() -> i32;
    fn streuen_macos_request_screen_permission() -> i32;
    fn streuen_macos_list_screen_sources(err_buf: *mut c_char, err_buf_len: usize) -> *mut c_char;
    fn streuen_macos_screen_start(
        target_kind: i32,
        target_id: u64,
        max_width: u16,
        max_height: u16,
        fps: u8,
        share_audio: i32,
        err_buf: *mut c_char,
        err_buf_len: usize,
    ) -> *mut StreuenScreenSession;
    fn streuen_macos_screen_label(handle: *const StreuenScreenSession) -> *const c_char;
    fn streuen_macos_screen_read_frame(
        handle: *mut StreuenScreenSession,
        max_width: u16,
        max_height: u16,
        last_seq_inout: *mut u64,
        out_width: *mut u16,
        out_height: *mut u16,
        out_buf: *mut u8,
        out_buf_len: usize,
    ) -> i32;
    fn streuen_macos_screen_read_audio(
        handle: *mut StreuenScreenSession,
        out_samples: *mut f32,
        max_samples: usize,
        out_sample_rate: *mut u32,
    ) -> usize;
    fn streuen_macos_screen_check_ended(
        handle: *mut StreuenScreenSession,
        reason_buf: *mut c_char,
        reason_buf_len: usize,
    ) -> i32;
    fn streuen_macos_screen_stop(handle: *mut StreuenScreenSession);
}

pub(super) fn screen_permission_status() -> ScreenPermissionStatus {
    if unsafe { streuen_macos_screen_permission_status() } != 0 {
        ScreenPermissionStatus::Authorized
    } else {
        ScreenPermissionStatus::Denied
    }
}

pub(super) fn request_screen_permission() -> ScreenPermissionStatus {
    if unsafe { streuen_macos_request_screen_permission() } != 0 {
        ScreenPermissionStatus::Authorized
    } else {
        ScreenPermissionStatus::Denied
    }
}

pub(super) fn list_screen_sources() -> Result<Vec<ScreenShareSource>, ScreenCaptureError> {
    if screen_permission_status() != ScreenPermissionStatus::Authorized {
        return Err(ScreenCaptureError::PermissionRequired(
            "Screen Recording permission required — enable Streuen in System Settings -> Privacy & Security -> Screen & System Audio Recording".to_string(),
        ));
    }

    let mut err_buf = [0 as c_char; 512];
    let ptr = unsafe { streuen_macos_list_screen_sources(err_buf.as_mut_ptr(), err_buf.len()) };
    if ptr.is_null() {
        let msg = unsafe { CStr::from_ptr(err_buf.as_ptr()) }
            .to_string_lossy()
            .trim()
            .to_string();
        return Err(ScreenCaptureError::Backend(if msg.is_empty() {
            "unable to enumerate macOS screen sources".to_string()
        } else {
            msg
        }));
    }

    let text = unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned();
    unsafe { streuen_macos_free_string(ptr) };

    let mut sources = Vec::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        match cols.first().copied() {
            Some("DISPLAY") if cols.len() >= 6 => {
                let display_id = cols[1].trim().to_string();
                let width: u32 = cols[2].trim().parse().unwrap_or(0);
                let height: u32 = cols[3].trim().parse().unwrap_or(0);
                let is_primary = cols[4].trim() == "1";
                let label = cols[5].trim().to_string();
                sources.push(ScreenShareSource {
                    id: format!("display:{display_id}"),
                    label,
                    kind: ScreenShareTargetKind::Display {
                        display_id,
                        width,
                        height,
                        is_primary,
                    },
                    supports_audio: false,
                });
            }
            Some("APP") if cols.len() >= 6 => {
                let pid: u32 = cols[1].trim().parse().unwrap_or(0);
                if pid == 0 {
                    continue;
                }
                let bundle = cols[2].trim();
                let app_name = cols[3].trim().to_string();
                let window_title = cols[4].trim();
                let supports_audio = cols[5].trim() == "1";
                let label = if window_title.is_empty() || window_title == app_name {
                    app_name.clone()
                } else {
                    format!("{app_name} — {window_title}")
                };
                sources.push(ScreenShareSource {
                    id: format!("app:{pid}"),
                    label,
                    kind: ScreenShareTargetKind::Application {
                        pid,
                        app_id: (!bundle.is_empty()).then(|| bundle.to_string()),
                        app_name,
                        window_id: None,
                        window_title: (!window_title.is_empty()).then(|| window_title.to_string()),
                    },
                    supports_audio,
                });
            }
            _ => {}
        }
    }

    Ok(sources)
}

pub(super) struct MacosScreenCapture {
    ptr: *mut StreuenScreenSession,
    last_seq: u64,
    label: String,
    scratch: Vec<u8>,
}

// Synchronized internally by NSLock inside `StreuenScreenDelegate`.
unsafe impl Send for MacosScreenCapture {}

impl MacosScreenCapture {
    pub(super) fn start(
        target: &ScreenShareTargetKind,
        max_width: u16,
        max_height: u16,
        fps: u8,
        share_audio: bool,
    ) -> Result<Self, ScreenCaptureError> {
        let (target_kind, target_id, allow_audio) = match target {
            ScreenShareTargetKind::Display { display_id, .. } => {
                let id: u64 = display_id
                    .parse()
                    .map_err(|_| ScreenCaptureError::Backend(format!("invalid display id: {display_id}")))?;
                (0i32, id, false)
            }
            ScreenShareTargetKind::Application { pid, .. } => (1i32, u64::from(*pid), share_audio),
            _ => {
                return Err(ScreenCaptureError::Unsupported(
                    "portal screen targets are Linux Wayland only".to_string(),
                ));
            }
        };

        let mut err_buf = [0 as c_char; 512];
        let ptr = unsafe {
            streuen_macos_screen_start(
                target_kind,
                target_id,
                max_width,
                max_height,
                fps,
                if allow_audio { 1 } else { 0 },
                err_buf.as_mut_ptr(),
                err_buf.len(),
            )
        };
        if ptr.is_null() {
            let msg = unsafe { CStr::from_ptr(err_buf.as_ptr()) }
                .to_string_lossy()
                .trim()
                .to_string();
            if msg.contains("permission") || msg.contains("Permission") {
                return Err(ScreenCaptureError::PermissionRequired(msg));
            }
            return Err(ScreenCaptureError::Backend(if msg.is_empty() {
                "unable to start macOS ScreenCaptureKit stream".to_string()
            } else {
                msg
            }));
        }

        let label_ptr = unsafe { streuen_macos_screen_label(ptr) };
        let label = if label_ptr.is_null() {
            "Screen".to_string()
        } else {
            unsafe { CStr::from_ptr(label_ptr) }
                .to_string_lossy()
                .into_owned()
        };

        let initial_cap = (max_width as usize) * (max_height as usize) * 3;
        Ok(Self {
            ptr,
            last_seq: 0,
            label,
            scratch: vec![0u8; initial_cap.max(1280 * 720 * 3)],
        })
    }

    pub(super) fn label(&self) -> &str {
        &self.label
    }

    pub(super) fn read_frame(&mut self, max_width: u16, max_height: u16) -> Option<VideoFrame> {
        let mut w = 0u16;
        let mut h = 0u16;
        let mut res = unsafe {
            streuen_macos_screen_read_frame(
                self.ptr,
                max_width,
                max_height,
                &mut self.last_seq,
                &mut w,
                &mut h,
                self.scratch.as_mut_ptr(),
                self.scratch.len(),
            )
        };
        if res == -1 && w > 0 && h > 0 {
            let need = (w as usize) * (h as usize) * 3;
            self.scratch.resize(need, 0);
            res = unsafe {
                streuen_macos_screen_read_frame(
                    self.ptr,
                    max_width,
                    max_height,
                    &mut self.last_seq,
                    &mut w,
                    &mut h,
                    self.scratch.as_mut_ptr(),
                    self.scratch.len(),
                )
            };
        }
        if res == 1 && w > 0 && h > 0 {
            let need = (w as usize) * (h as usize) * 3;
            Some(VideoFrame {
                width: w,
                height: h,
                rgb: self.scratch[..need].to_vec(),
            })
        } else {
            None
        }
    }

    pub(super) fn drain_audio(&mut self, out: &mut [f32]) -> (usize, u32) {
        let mut sr = 48_000u32;
        let n = unsafe {
            streuen_macos_screen_read_audio(self.ptr, out.as_mut_ptr(), out.len(), &mut sr)
        };
        (n, sr)
    }

    pub(super) fn check_ended(&self) -> Option<String> {
        let mut reason = [0 as c_char; 256];
        let ended = unsafe {
            streuen_macos_screen_check_ended(self.ptr, reason.as_mut_ptr(), reason.len())
        };
        if ended != 0 {
            let msg = unsafe { CStr::from_ptr(reason.as_ptr()) }
                .to_string_lossy()
                .trim()
                .to_string();
            Some(if msg.is_empty() {
                "Screen share stopped".to_string()
            } else {
                msg
            })
        } else {
            None
        }
    }
}

impl Drop for MacosScreenCapture {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { streuen_macos_screen_stop(self.ptr) };
            self.ptr = std::ptr::null_mut();
        }
    }
}
