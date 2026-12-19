use streuen_chat::{DeviceInventory, MediaDeviceInfo, MediaDeviceKind, VideoFrame};
use streuen_chat::media::decode_mulaw_f32;
use wasm_bindgen::{Clamped, JsCast};
use wasm_bindgen_futures::JsFuture;
use web_sys::{AudioContext, CanvasRenderingContext2d, HtmlCanvasElement, ImageData};

/// Query the browser's `navigator.mediaDevices.enumerateDevices()` for real microphones,
/// speakers, and cameras (gracefully returning defaults if unavailable or permission-gated).
pub async fn enumerate_browser_devices() -> DeviceInventory {
    let mut inv = DeviceInventory::default();
    let Some(window) = web_sys::window() else {
        return inv;
    };
    let Ok(media_devices) = window.navigator().media_devices() else {
        return inv;
    };
    let Ok(promise) = media_devices.enumerate_devices() else {
        return inv;
    };
    let Ok(val) = JsFuture::from(promise).await else {
        return inv;
    };
    let array = js_sys::Array::from(&val);
    for idx in 0..array.length() {
        let item = array.get(idx);
        let Ok(dev) = item.dyn_into::<web_sys::MediaDeviceInfo>() else {
            continue;
        };
        let id = dev.device_id();
        let raw_label = dev.label();
        let kind = match dev.kind() {
            web_sys::MediaDeviceKind::Audioinput => MediaDeviceKind::AudioInput,
            web_sys::MediaDeviceKind::Audiooutput => MediaDeviceKind::AudioOutput,
            web_sys::MediaDeviceKind::Videoinput => MediaDeviceKind::VideoInput,
            _ => continue,
        };
        let label = if raw_label.is_empty() {
            match kind {
                MediaDeviceKind::AudioInput => format!("Microphone {}", inv.audio_inputs.len() + 1),
                MediaDeviceKind::AudioOutput => format!("Speaker {}", inv.audio_outputs.len() + 1),
                MediaDeviceKind::VideoInput => format!("Camera {}", inv.video_inputs.len() + 1),
            }
        } else {
            raw_label
        };
        let is_default = id == "default";
        let info = MediaDeviceInfo {
            id: if id.is_empty() { label.clone() } else { id },
            name: label,
            kind,
            is_default,
            channels: if kind == MediaDeviceKind::AudioInput { 1 } else { 2 },
            supported_sample_rates: vec![16_000, 24_000, 48_000],
        };
        match kind {
            MediaDeviceKind::AudioInput => inv.audio_inputs.push(info),
            MediaDeviceKind::AudioOutput => inv.audio_outputs.push(info),
            MediaDeviceKind::VideoInput => inv.video_inputs.push(info),
        }
    }
    inv
}

/// Play a decrypted G.711 μ-law voice frame through WebAudio `AudioContext`.
pub fn play_mulaw_audio_frame(
    audio_ctx: &mut Option<AudioContext>,
    mulaw_bytes: &[u8],
    sample_rate_hz: u32,
    output_volume: u8,
    deafened: bool,
) {
    if deafened || mulaw_bytes.is_empty() {
        return;
    }
    if audio_ctx.is_none() {
        *audio_ctx = AudioContext::new().ok();
    }
    let Some(ctx) = audio_ctx.as_ref() else {
        return;
    };
    let samples = decode_mulaw_f32(mulaw_bytes);
    if samples.is_empty() {
        return;
    }
    let Ok(buffer) = ctx.create_buffer(1, samples.len() as u32, sample_rate_hz.max(8_000) as f32)
    else {
        return;
    };
    if buffer.copy_to_channel(&samples, 0).is_err() {
        return;
    }
    let Ok(source) = ctx.create_buffer_source() else {
        return;
    };
    source.set_buffer(Some(&buffer));
    if let Ok(gain) = ctx.create_gain() {
        gain.gain().set_value(output_volume as f32 / 100.0);
        let _ = source.connect_with_audio_node(&gain);
        let _ = gain.connect_with_audio_node(&ctx.destination());
    } else {
        let _ = source.connect_with_audio_node(&ctx.destination());
    }
    let _ = source.start();
}

/// Blit an RGB24 `VideoFrame` onto an HTML5 `<canvas>` element.
pub fn render_video_frame_to_canvas(canvas: &HtmlCanvasElement, frame: &VideoFrame) {
    if !frame.is_valid() {
        return;
    }
    canvas.set_width(frame.width as u32);
    canvas.set_height(frame.height as u32);
    let Ok(Some(ctx_val)) = canvas.get_context("2d") else {
        return;
    };
    let Ok(ctx) = ctx_val.dyn_into::<CanvasRenderingContext2d>() else {
        return;
    };
    let pixel_count = (frame.width as usize) * (frame.height as usize);
    let mut rgba = Vec::with_capacity(pixel_count * 4);
    for chunk in frame.rgb.chunks_exact(3) {
        rgba.push(chunk[0]);
        rgba.push(chunk[1]);
        rgba.push(chunk[2]);
        rgba.push(255);
    }
    if let Ok(img) = ImageData::new_with_u8_clamped_array_and_sh(
        Clamped(rgba.as_slice()),
        frame.width as u32,
        frame.height as u32,
    ) {
        let _ = ctx.put_image_data(&img, 0.0, 0.0);
    }
}
