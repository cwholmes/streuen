//! macOS AVFoundation camera discovery, live RGB24 capture, and microphone permission FFI bridge.
//!
//! Compiled from `crates/chat/native/macos_av.m` via `crates/chat/build.rs`.

use std::ffi::{CStr, CString};
use std::os::raw::c_char;

use super::{MediaDeviceInfo, MediaDeviceKind};
use crate::call::VideoFrame;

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
pub(super) enum PermissionState {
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

pub(super) fn request_audio_permission(timeout_ms: i32) -> PermissionState {
    decode_perm(unsafe { streuen_macos_request_audio_permission(timeout_ms) })
}

pub(super) fn list_cameras() -> Vec<MediaDeviceInfo> {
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

pub(super) struct MacosCameraCapture {
    ptr: *mut StreuenCameraSession,
    last_seq: u64,
    device_name: String,
}

// All access to `StreuenCameraSession` is synchronized internally via `NSLock`.
unsafe impl Send for MacosCameraCapture {}

impl MacosCameraCapture {
    pub(super) fn start(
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

    pub(super) fn device_name(&self) -> &str {
        &self.device_name
    }

    pub(super) fn read_frame(&mut self, width: u16, height: u16) -> Option<VideoFrame> {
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
