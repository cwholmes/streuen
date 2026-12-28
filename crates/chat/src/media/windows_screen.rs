//! Windows native screen capture (Windows.Graphics.Capture + Direct3D11) and isolated
//! per-application audio capture (WASAPI Process Loopback, Windows 10 20348+ / Windows 11).

#![cfg(all(not(target_arch = "wasm32"), target_os = "windows"))]

use std::collections::HashMap;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

use streuen_storage::MediaSettings;
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem};
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Win32::Foundation::{BOOL, CloseHandle, HMODULE, HWND, LPARAM, RECT, TRUE};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
    ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation,
    IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl,
    IAudioCaptureClient, IAudioClient, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
    VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcessId, INFINITE, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, SetEvent, WaitForSingleObject,
};
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetWindowLongW, GetWindowRect, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, WS_EX_TOOLWINDOW,
};
use windows::core::{HRESULT, Interface, PCWSTR, implement};

use super::screen::{
    ScreenCaptureError, ScreenShareConfig, ScreenShareSource, ScreenShareTargetKind,
    scale_bgra_fit_to_rgb24,
};
use super::{AUDIO_FRAME_DURATION_MS, OutboundMediaEvent, encode_mulaw_f32, resample_mono};

const MONITORINFOF_PRIMARY: u32 = 1;

pub(super) fn list_screen_sources() -> Result<Vec<ScreenShareSource>, ScreenCaptureError> {
    let mut sources = Vec::new();

    // 1. Enumerate monitors (HMONITOR)
    let mut monitors: Vec<(isize, String, u32, u32, bool)> = Vec::new();
    unsafe extern "system" fn enum_monitor_cb(
        hmon: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let list = unsafe { &mut *(lparam.0 as *mut Vec<(isize, String, u32, u32, bool)>) };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(hmon, &mut info.monitorInfo as *mut _ as *mut _) }.as_bool() {
            let r = info.monitorInfo.rcMonitor;
            let w = (r.right - r.left).max(0) as u32;
            let h = (r.bottom - r.top).max(0) as u32;
            let is_primary = (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;
            let raw_name = &info.szDevice;
            let nul = raw_name.iter().position(|&c| c == 0).unwrap_or(raw_name.len());
            let name = OsString::from_wide(&raw_name[..nul])
                .to_string_lossy()
                .trim()
                .to_string();
            list.push((hmon.0 as isize, name, w, h, is_primary));
        }
        TRUE
    }

    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_monitor_cb),
            LPARAM(&mut monitors as *mut _ as isize),
        );
    }

    for (idx, (hmon_raw, _dev_name, width, height, is_primary)) in monitors.into_iter().enumerate() {
        let label = if is_primary {
            format!("Display {} (Primary, {width}x{height})", idx + 1)
        } else {
            format!("Display {} ({width}x{height})", idx + 1)
        };
        sources.push(ScreenShareSource {
            id: format!("display:{hmon_raw}"),
            label,
            kind: ScreenShareTargetKind::Display {
                display_id: hmon_raw.to_string(),
                width,
                height,
                is_primary,
            },
            supports_audio: false,
        });
    }

    // 2. Enumerate visible top-level applications (grouped by PID)
    struct WinEntry {
        hwnd: isize,
        pid: u32,
        title: String,
    }
    let mut windows_found: Vec<WinEntry> = Vec::new();
    let self_pid = unsafe { GetCurrentProcessId() };

    unsafe extern "system" fn enum_window_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let list = unsafe { &mut *(lparam.0 as *mut Vec<WinEntry>) };
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() || unsafe { IsIconic(hwnd) }.as_bool() {
            return TRUE;
        }
        let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
            return TRUE;
        }
        let mut cloaked: u32 = 0;
        if unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut _ as *mut _,
                std::mem::size_of::<u32>() as u32,
            )
        }
        .is_ok()
            && cloaked != 0
        {
            return TRUE;
        }
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err()
            || (rect.right - rect.left) < 60
            || (rect.bottom - rect.top) < 60
        {
            return TRUE;
        }
        let title_len = unsafe { GetWindowTextLengthW(hwnd) };
        if title_len <= 0 {
            return TRUE;
        }
        let mut buf = vec![0u16; title_len as usize + 1];
        let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
        if copied <= 0 {
            return TRUE;
        }
        let title = OsString::from_wide(&buf[..copied as usize])
            .to_string_lossy()
            .trim()
            .to_string();
        if title.is_empty() {
            return TRUE;
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid != 0 {
            list.push(WinEntry {
                hwnd: hwnd.0 as isize,
                pid,
                title,
            });
        }
        TRUE
    }

    unsafe {
        let _ = EnumWindows(
            Some(enum_window_cb),
            LPARAM(&mut windows_found as *mut _ as isize),
        );
    }

    let mut by_pid: HashMap<u32, WinEntry> = HashMap::new();
    for entry in windows_found {
        if entry.pid == self_pid {
            continue;
        }
        by_pid.entry(entry.pid).or_insert(entry);
    }

    let mut apps: Vec<ScreenShareSource> = by_pid
        .into_values()
        .map(|entry| {
            let exe_name = query_process_exe_name(entry.pid).unwrap_or_else(|| entry.title.clone());
            let label = if entry.title == exe_name {
                exe_name.clone()
            } else {
                format!("{exe_name} — {}", entry.title)
            };
            ScreenShareSource {
                id: format!("app:{}:{}", entry.pid, entry.hwnd),
                label,
                kind: ScreenShareTargetKind::Application {
                    pid: entry.pid,
                    app_id: Some(exe_name.clone()),
                    app_name: exe_name,
                    window_id: Some(entry.hwnd as u64),
                    window_title: Some(entry.title),
                },
                supports_audio: true,
            }
        })
        .collect();
    apps.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()));
    sources.extend(apps);
    Ok(sources)
}

fn query_process_exe_name(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok || len == 0 {
            return None;
        }
        let full = OsString::from_wide(&buf[..len as usize])
            .to_string_lossy()
            .into_owned();
        let stem = std::path::Path::new(&full)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&full)
            .to_string();
        Some(stem)
    }
}

pub(super) fn start_windows_screen(
    config: &ScreenShareConfig,
    initial_settings: &MediaSettings,
    want_audio: bool,
    stop_flag: Arc<AtomicBool>,
    settings: Arc<Mutex<MediaSettings>>,
    on_outbound: Arc<dyn Fn(OutboundMediaEvent) + Send + Sync>,
) -> Result<(String, bool, String), ScreenCaptureError> {
    let target = config.target.clone();
    let label = if config.label.trim().is_empty() {
        "Screen".to_string()
    } else {
        config.label.clone()
    };

    let target_pid_for_audio = match &target {
        ScreenShareTargetKind::Application { pid, .. } if want_audio => Some(*pid),
        _ => None,
    };

    let (init_tx, init_rx) = std::sync::mpsc::channel::<Result<(), ScreenCaptureError>>();
    let stop_v = stop_flag.clone();
    let settings_v = settings.clone();
    let outbound_v = on_outbound.clone();
    let init_settings = initial_settings.clone();

    thread::Builder::new()
        .name("streuen-win-screen".into())
        .spawn(move || {
            run_wgc_capture_thread(
                target,
                init_settings,
                stop_v,
                settings_v,
                outbound_v,
                init_tx,
            );
        })
        .map_err(|e| ScreenCaptureError::Backend(format!("failed to spawn WGC thread: {e}")))?;

    init_rx
        .recv()
        .map_err(|_| ScreenCaptureError::Backend("WGC capture thread terminated early".into()))??;

    let mut audio_active = false;
    let mut audio_note = String::new();
    if let Some(pid) = target_pid_for_audio {
        let stop_a = stop_flag.clone();
        let settings_a = settings.clone();
        let outbound_a = on_outbound.clone();
        let (aud_tx, aud_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let _ = thread::Builder::new()
            .name("streuen-win-app-audio".into())
            .spawn(move || {
                run_wasapi_process_loopback_thread(pid, stop_a, settings_a, outbound_a, aud_tx);
            });
        match aud_rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok(())) => audio_active = true,
            Ok(Err(err)) => {
                tracing::warn!("Windows per-app audio loopback unavailable: {err}");
                audio_note = format!(" (audio fallback: {err})");
            }
            Err(_) => {
                audio_note = " (audio init timed out)".to_string();
            }
        }
    }

    let status = if audio_active {
        format!("Sharing {label} (WGC + WASAPI App Audio)")
    } else {
        format!("Sharing {label} (Windows Graphics Capture){audio_note}")
    };
    Ok((label, audio_active, status))
}

fn create_d3d11_and_winrt_device()
-> Result<(ID3D11Device, ID3D11DeviceContext, IDirect3DDevice), ScreenCaptureError> {
    unsafe {
        let mut d3d_device: Option<ID3D11Device> = None;
        let mut d3d_ctx: Option<ID3D11DeviceContext> = None;
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut d3d_device),
            None,
            Some(&mut d3d_ctx),
        )
        .map_err(|e| ScreenCaptureError::Backend(format!("D3D11CreateDevice failed: {e}")))?;

        let d3d_device = d3d_device.ok_or_else(|| {
            ScreenCaptureError::Backend("D3D11CreateDevice returned null device".into())
        })?;
        let d3d_ctx = d3d_ctx.ok_or_else(|| {
            ScreenCaptureError::Backend("D3D11CreateDevice returned null context".into())
        })?;
        let dxgi_device: IDXGIDevice = d3d_device
            .cast()
            .map_err(|e| ScreenCaptureError::Backend(format!("IDXGIDevice cast failed: {e}")))?;
        let inspectable = CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device).map_err(|e| {
            ScreenCaptureError::Backend(format!("CreateDirect3D11DeviceFromDXGIDevice failed: {e}"))
        })?;
        let winrt_device: IDirect3DDevice = inspectable
            .cast()
            .map_err(|e| ScreenCaptureError::Backend(format!("IDirect3DDevice cast failed: {e}")))?;
        Ok((d3d_device, d3d_ctx, winrt_device))
    }
}

fn run_wgc_capture_thread(
    target: ScreenShareTargetKind,
    _initial_settings: MediaSettings,
    stop_flag: Arc<AtomicBool>,
    settings: Arc<Mutex<MediaSettings>>,
    on_outbound: Arc<dyn Fn(OutboundMediaEvent) + Send + Sync>,
    init_tx: std::sync::mpsc::Sender<Result<(), ScreenCaptureError>>,
) {
    let ro_inited = unsafe { RoInitialize(RO_INIT_MULTITHREADED).is_ok() };

    let setup = (|| -> Result<
        (
            ID3D11Device,
            ID3D11DeviceContext,
            GraphicsCaptureItem,
            Direct3D11CaptureFramePool,
            windows::Graphics::Capture::GraphicsCaptureSession,
            Arc<AtomicBool>,
        ),
        ScreenCaptureError,
    > {
        let (d3d_device, d3d_ctx, winrt_device) = create_d3d11_and_winrt_device()?;
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            .map_err(|e| {
                ScreenCaptureError::Backend(format!(
                    "Windows.Graphics.Capture unavailable: {e}"
                ))
            })?;

        let item: GraphicsCaptureItem = match &target {
            ScreenShareTargetKind::Display { display_id, .. } => {
                let raw: isize = display_id.parse().map_err(|_| {
                    ScreenCaptureError::Backend(format!("invalid HMONITOR id: {display_id}"))
                })?;
                unsafe { interop.CreateForMonitor(HMONITOR(raw as *mut _)) }.map_err(|e| {
                    ScreenCaptureError::Backend(format!("CreateForMonitor failed: {e}"))
                })?
            }
            ScreenShareTargetKind::Application { window_id, .. } => {
                let raw = window_id.ok_or_else(|| {
                    ScreenCaptureError::Backend("missing HWND for application target".into())
                })? as isize;
                unsafe { interop.CreateForWindow(HWND(raw as *mut _)) }.map_err(|e| {
                    ScreenCaptureError::Backend(format!("CreateForWindow failed: {e}"))
                })?
            }
            _ => {
                return Err(ScreenCaptureError::Unsupported(
                    "portal targets are Linux Wayland only".into(),
                ));
            }
        };

        let closed_flag = Arc::new(AtomicBool::new(false));
        let closed_cb = closed_flag.clone();
        let _ = item.Closed(&windows::Foundation::TypedEventHandler::new(
            move |_, _| {
                closed_cb.store(true, Ordering::Relaxed);
                Ok(())
            },
        ));

        let size = item
            .Size()
            .map_err(|e| ScreenCaptureError::Backend(format!("GraphicsCaptureItem::Size failed: {e}")))?;
        let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &winrt_device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            size,
        )
        .map_err(|e| ScreenCaptureError::Backend(format!("CreateFreeThreaded failed: {e}")))?;

        let session = frame_pool
            .CreateCaptureSession(&item)
            .map_err(|e| ScreenCaptureError::Backend(format!("CreateCaptureSession failed: {e}")))?;
        session
            .StartCapture()
            .map_err(|e| ScreenCaptureError::Backend(format!("StartCapture failed: {e}")))?;

        Ok((d3d_device, d3d_ctx, item, frame_pool, session, closed_flag))
    })();

    let (d3d_device, d3d_ctx, _item, frame_pool, session, closed_flag) = match setup {
        Ok(v) => {
            let _ = init_tx.send(Ok(()));
            v
        }
        Err(err) => {
            let _ = init_tx.send(Err(err));
            if ro_inited {
                unsafe { RoUninitialize() };
            }
            return;
        }
    };

    let mut staging: Option<(ID3D11Texture2D, u32, u32)> = None;
    let mut last_emit = Instant::now() - Duration::from_secs(1);

    while !stop_flag.load(Ordering::Relaxed) {
        if closed_flag.load(Ordering::Relaxed) {
            on_outbound(OutboundMediaEvent::ScreenShareEnded {
                reason: "Shared window or display was closed".to_string(),
            });
            break;
        }

        let cur = settings.lock().unwrap().clone();
        let (max_w, max_h) = cur.screen_share_resolution.max_dimensions();
        let fps = cur.screen_share_fps.clamp(5, 30) as u64;
        let interval = Duration::from_millis((1000 / fps).max(33));

        if let Ok(frame) = frame_pool.TryGetNextFrame() {
            if last_emit.elapsed() >= interval
                && let Ok(surface) = frame.Surface()
                && let Ok(access) = surface.cast::<IDirect3DDxgiInterfaceAccess>()
                && let Ok(src_tex) = unsafe { access.GetInterface::<ID3D11Texture2D>() }
            {
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                unsafe { src_tex.GetDesc(&mut desc) };
                let sw = desc.Width;
                let sh = desc.Height;
                if sw > 0 && sh > 0 {
                    let needs_new = staging
                        .as_ref()
                        .map(|(_, w, h)| *w != sw || *h != sh)
                        .unwrap_or(true);
                    if needs_new {
                        let mut sdesc = desc;
                        sdesc.Usage = D3D11_USAGE_STAGING;
                        sdesc.BindFlags = 0;
                        sdesc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                        sdesc.MiscFlags = 0;
                        let mut tex_out = None;
                        if unsafe { d3d_device.CreateTexture2D(&sdesc, None, Some(&mut tex_out)) }
                            .is_ok()
                            && let Some(tex) = tex_out
                        {
                            staging = Some((tex, sw, sh));
                        }
                    }

                    if let Some((ref st_tex, _, _)) = staging {
                        unsafe { d3d_ctx.CopyResource(st_tex, &src_tex) };
                        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                        if unsafe { d3d_ctx.Map(st_tex, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }
                            .is_ok()
                        {
                            let stride = mapped.RowPitch as usize;
                            let total = stride * sh as usize;
                            let slice = unsafe {
                                std::slice::from_raw_parts(mapped.pData as *const u8, total)
                            };
                            if let Some(vf) = scale_bgra_fit_to_rgb24(
                                slice,
                                sw as usize,
                                sh as usize,
                                stride,
                                max_w,
                                max_h,
                            ) {
                                on_outbound(OutboundMediaEvent::ScreenVideoFrame(vf));
                                last_emit = Instant::now();
                            }
                            unsafe { d3d_ctx.Unmap(st_tex, 0) };
                        }
                    }
                }
            }
            let _ = frame.Close();
        } else {
            thread::sleep(Duration::from_millis(8));
        }
    }

    let _ = session.Close();
    let _ = frame_pool.Close();
    if ro_inited {
        unsafe { RoUninitialize() };
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct ActivationHandler {
    event: windows::Win32::Foundation::HANDLE,
    result: Mutex<Option<Result<IAudioClient, String>>>,
}

impl IActivateAudioInterfaceCompletionHandler_Impl for ActivationHandler_Impl {
    fn ActivateCompleted(
        &self,
        activateoperation: windows::core::Ref<'_, IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        let outcome = (|| -> Result<IAudioClient, String> {
            let op = activateoperation
                .as_ref()
                .ok_or_else(|| "null activation operation".to_string())?;
            let mut hr = HRESULT(0);
            let mut iface = None;
            unsafe { op.GetActivateResult(&mut hr, &mut iface) }
                .map_err(|e| format!("GetActivateResult failed: {e}"))?;
            hr.ok()
                .map_err(|e| format!("process loopback activation failed (requires Win10 20348+ / Win11): {e}"))?;
            let unk = iface.ok_or_else(|| "null activated audio interface".to_string())?;
            unk.cast::<IAudioClient>()
                .map_err(|e| format!("IAudioClient cast failed: {e}"))
        })();
        *self.result.lock().unwrap() = Some(outcome);
        unsafe {
            let _ = SetEvent(self.event);
        }
        Ok(())
    }
}

fn run_wasapi_process_loopback_thread(
    pid: u32,
    stop_flag: Arc<AtomicBool>,
    settings: Arc<Mutex<MediaSettings>>,
    on_outbound: Arc<dyn Fn(OutboundMediaEvent) + Send + Sync>,
    init_tx: std::sync::mpsc::Sender<Result<(), String>>,
) {
    let com_ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };

    let setup = (|| -> Result<(IAudioClient, IAudioCaptureClient, u32, u16), String> {
        let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: windows::Win32::Media::Audio::AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: pid,
                    ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
                },
            },
        };

        let mut pv = PROPVARIANT::default();
        unsafe {
            // VT_BLOB = 65
            let raw = &mut *pv.Anonymous.Anonymous;
            raw.vt = windows::Win32::System::Variant::VT_BLOB;
            raw.Anonymous.blob.cbSize = std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32;
            raw.Anonymous.blob.pBlobData = &mut params as *mut _ as *mut u8;
        }

        let event = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }
            .map_err(|e| format!("CreateEventW failed: {e}"))?;
        let handler_impl = ActivationHandler {
            event,
            result: Mutex::new(None),
        };
        let handler: IActivateAudioInterfaceCompletionHandler = handler_impl.into();

        let _op = unsafe {
            ActivateAudioInterfaceAsync(
                VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
                &IAudioClient::IID,
                Some(&pv),
                &handler,
            )
        }
        .map_err(|e| format!("ActivateAudioInterfaceAsync failed: {e}"))?;

        unsafe {
            WaitForSingleObject(event, INFINITE);
            let _ = CloseHandle(event);
        }

        // Prevent PROPVARIANT drop from freeing our stack-allocated params pointer.
        std::mem::forget(pv);

        let handler_ref = unsafe {
            windows::core::AsImpl::<ActivationHandler>::as_impl(&handler)
        };
        let audio_client = handler_ref
            .result
            .lock()
            .unwrap()
            .take()
            .ok_or_else(|| "audio loopback handler produced no result".to_string())??;

        let capture_rate = 48_000u32;
        let channels = 2u16;
        let wfx = WAVEFORMATEX {
            wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
            nChannels: channels,
            nSamplesPerSec: capture_rate,
            nAvgBytesPerSec: capture_rate * u32::from(channels) * 4,
            nBlockAlign: channels * 4,
            wBitsPerSample: 32,
            cbSize: 0,
        };

        unsafe {
            audio_client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_LOOPBACK,
                    200_000, // 20 ms in 100 ns units
                    0,
                    &wfx,
                    None,
                )
                .map_err(|e| format!("IAudioClient::Initialize failed: {e}"))?;
            let capture_client: IAudioCaptureClient = audio_client
                .GetService()
                .map_err(|e| format!("GetService(IAudioCaptureClient) failed: {e}"))?;
            audio_client
                .Start()
                .map_err(|e| format!("IAudioClient::Start failed: {e}"))?;
            Ok((audio_client, capture_client, capture_rate, channels))
        }
    })();

    let (audio_client, capture_client, capture_rate, channels) = match setup {
        Ok(v) => {
            let _ = init_tx.send(Ok(()));
            v
        }
        Err(err) => {
            let _ = init_tx.send(Err(err));
            if com_ok {
                unsafe { CoUninitialize() };
            }
            return;
        }
    };

    let mut accum: Vec<f32> = Vec::with_capacity(2048);
    let ch = usize::from(channels).max(1);

    while !stop_flag.load(Ordering::Relaxed) {
        let mut packet_frames = unsafe { capture_client.GetNextPacketSize().unwrap_or(0) };
        if packet_frames == 0 {
            thread::sleep(Duration::from_millis(6));
            continue;
        }

        while packet_frames > 0 && !stop_flag.load(Ordering::Relaxed) {
            let mut data_ptr = std::ptr::null_mut();
            let mut num_frames = 0u32;
            let mut flags = 0u32;
            if unsafe {
                capture_client.GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
            }
            .is_err()
            {
                break;
            }
            if !data_ptr.is_null() && num_frames > 0 {
                let sample_count = num_frames as usize * ch;
                let floats = unsafe { std::slice::from_raw_parts(data_ptr as *const f32, sample_count) };
                let mut mono = Vec::with_capacity(num_frames as usize);
                let is_silent = (flags & 0x2) != 0; // AUDCLNT_BUFFERFLAGS_SILENT
                if is_silent {
                    mono.resize(num_frames as usize, 0.0);
                } else {
                    for frame in floats.chunks_exact(ch) {
                        let sum: f32 = frame.iter().copied().sum();
                        mono.push(sum / ch as f32);
                    }
                }
                let target_rate = settings.lock().unwrap().sample_rate_hz;
                let resampled = resample_mono(&mono, capture_rate, target_rate);
                accum.extend_from_slice(&resampled);
                let frame_samples = ((target_rate as usize) * AUDIO_FRAME_DURATION_MS) / 1000;
                while accum.len() >= frame_samples {
                    let chunk: Vec<f32> = accum.drain(..frame_samples).collect();
                    let mulaw = encode_mulaw_f32(&chunk);
                    on_outbound(OutboundMediaEvent::ScreenAudioFrame {
                        mulaw_bytes: mulaw,
                        sample_rate_hz: target_rate,
                    });
                }
            }
            let _ = unsafe { capture_client.ReleaseBuffer(num_frames) };
            packet_frames = unsafe { capture_client.GetNextPacketSize().unwrap_or(0) };
        }
    }

    let _ = unsafe { audio_client.Stop() };
    if com_ok {
        unsafe { CoUninitialize() };
    }
}
