use crate::call::{EncryptedMediaKind, VideoFrame};

/// Encode a single 16-bit signed linear PCM sample into an 8-bit G.711 μ-law byte.
#[inline]
pub fn linear_to_mulaw(sample: i16) -> u8 {
    const BIAS: i32 = 0x84;
    const CLIP: i32 = 32635;

    let mut pcm = sample as i32;
    let sign = if pcm < 0 {
        pcm = -pcm;
        0x80u8
    } else {
        0x00u8
    };
    if pcm > CLIP {
        pcm = CLIP;
    }
    pcm += BIAS;

    let mut exponent = 7u8;
    let mut exp_mask = 0x4000;
    while exponent > 0 && (pcm & exp_mask) == 0 {
        exponent -= 1;
        exp_mask >>= 1;
    }
    let mantissa = ((pcm >> (exponent + 3)) & 0x0F) as u8;
    !(sign | (exponent << 4) | mantissa)
}

/// Decode an 8-bit G.711 μ-law byte back into a 16-bit signed linear PCM sample.
#[inline]
pub fn mulaw_to_linear(mulaw: u8) -> i16 {
    let val = !mulaw;
    let sign = val & 0x80;
    let exponent = (val >> 4) & 0x07;
    let mantissa = val & 0x0F;
    let mut sample = (((mantissa as i32) << 3) + 0x84) << exponent;
    sample -= 0x84;
    if sign != 0 {
        (-sample) as i16
    } else {
        sample as i16
    }
}

/// Compress a slice of `f32` PCM samples (`-1.0..=1.0`) into G.711 μ-law bytes.
pub fn encode_mulaw_f32(samples: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len());
    for &s in samples {
        let clamped = s.clamp(-1.0, 1.0);
        let pcm = (clamped * 32767.0) as i16;
        out.push(linear_to_mulaw(pcm));
    }
    out
}

/// Decompress G.711 μ-law bytes into `f32` PCM samples (`-1.0..=1.0`).
pub fn decode_mulaw_f32(encoded: &[u8]) -> Vec<f32> {
    let mut out = Vec::with_capacity(encoded.len());
    for &b in encoded {
        out.push(mulaw_to_linear(b) as f32 / 32768.0);
    }
    out
}

/// Compute `(dbfs, level_0_to_100)` from a mono `f32` PCM buffer.
pub fn pcm_rms_to_level(pcm: &[f32]) -> (f32, u8) {
    let rms = if pcm.is_empty() {
        0.0f32
    } else {
        (pcm.iter().map(|s| s * s).sum::<f32>() / pcm.len() as f32).sqrt()
    };
    rms_to_dbfs_and_level(rms)
}

/// Convert an RMS amplitude (`0.0..=1.0`) into `(dbfs, level_0_to_100)`.
#[inline]
pub(crate) fn rms_to_dbfs_and_level(rms: f32) -> (f32, u8) {
    let db = if rms > 1e-6 {
        20.0 * rms.log10()
    } else {
        -96.0
    };
    let level = (((db + 60.0) / 60.0).clamp(0.0, 1.0) * 100.0).round() as u8;
    (db, level)
}

/// Linearly resample a mono `f32` audio buffer from `src_rate` Hz to `dst_rate` Hz.
pub fn resample_mono(input: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    if input.is_empty() || src_rate == 0 || dst_rate == 0 {
        return Vec::new();
    }
    if src_rate == dst_rate {
        return input.to_vec();
    }
    let ratio = src_rate as f64 / dst_rate as f64;
    let out_len = ((input.len() as f64) / ratio).round().max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let idx = pos.floor() as usize;
        let frac = (pos - idx as f64) as f32;
        let s0 = input[idx.min(input.len() - 1)];
        let s1 = input[(idx + 1).min(input.len() - 1)];
        out.push(s0 + (s1 - s0) * frac);
    }
    out
}

/// Horizontally mirror an RGB24 `VideoFrame` in place.
pub fn mirror_video_frame(frame: &mut VideoFrame) {
    let w = frame.width as usize;
    let h = frame.height as usize;
    if !frame.is_valid() || w <= 1 {
        return;
    }
    for y in 0..h {
        for x in 0..(w / 2) {
            let left = (y * w + x) * 3;
            let right = (y * w + (w - 1 - x)) * 3;
            for c in 0..3 {
                frame.rgb.swap(left + c, right + c);
            }
        }
    }
}

/// Generate a crisp animated SMPTE-inspired RGB24 test pattern frame with an audio-reactive pulse.
pub fn generate_test_pattern_frame(
    width: u16,
    height: u16,
    tick: u64,
    audio_level: u8,
    mirror: bool,
) -> VideoFrame {
    let w = width.max(8) as usize;
    let h = height.max(6) as usize;
    let mut rgb = vec![0u8; w * h * 3];

    const BARS: [(u8, u8, u8); 7] = [
        (210, 210, 210), // Light gray
        (230, 210, 40),  // Yellow
        (40, 210, 220),  // Cyan
        (50, 200, 70),   // Green
        (210, 60, 200),  // Magenta
        (220, 55, 55),   // Red
        (45, 75, 220),   // Blue
    ];

    let scan_x = (tick as usize * 2) % w;
    let meter_rows = ((audio_level as usize * h) / 100).min(h);

    for y in 0..h {
        for x in 0..w {
            let idx = (y * w + x) * 3;
            let (mut r, mut g, mut b) = if y < (h * 3) / 4 {
                let bar = (x * BARS.len()) / w;
                BARS[bar.min(BARS.len() - 1)]
            } else {
                let grad = ((x * 255) / w) as u8;
                (grad / 2, grad, 255u8.saturating_sub(grad / 2))
            };

            let dist = x.abs_diff(scan_x);
            if dist == 0 {
                r = r.saturating_add(70);
                g = g.saturating_add(70);
                b = b.saturating_add(70);
            } else if dist == 1 {
                r = r.saturating_add(30);
                g = g.saturating_add(30);
                b = b.saturating_add(30);
            }

            if x >= w.saturating_sub(2) && (h - 1 - y) < meter_rows {
                r = 40;
                g = 245;
                b = 110;
            }

            rgb[idx] = r;
            rgb[idx + 1] = g;
            rgb[idx + 2] = b;
        }
    }

    let mut frame = VideoFrame {
        width: w as u16,
        height: h as u16,
        rgb,
    };
    if mirror {
        mirror_video_frame(&mut frame);
    }
    frame
}

/// Map a configured video bitrate target (`150..=2000` kbps) to a JPEG encoder quality (`55..=88`).
pub fn jpeg_quality_for_bitrate(bitrate_kbps: u32) -> u8 {
    match bitrate_kbps {
        0..=200 => 55,
        201..=400 => 65,
        401..=750 => 75,
        751..=1500 => 82,
        _ => 88,
    }
}

/// Compress an RGB24 `VideoFrame` into JPEG bytes for low-bandwidth E2EE P2P calls.
pub fn encode_video_frame_jpeg(frame: &VideoFrame, bitrate_kbps: u32) -> Option<Vec<u8>> {
    if !frame.is_valid() {
        return None;
    }
    let quality = jpeg_quality_for_bitrate(bitrate_kbps);
    let mut out = Vec::with_capacity((frame.width as usize * frame.height as usize) / 4);
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
    encoder
        .encode(
            &frame.rgb,
            frame.width as u32,
            frame.height as u32,
            image::ExtendedColorType::Rgb8,
        )
        .ok()?;
    Some(out)
}

/// Encode `frame` as JPEG at `bitrate_kbps`, falling back to raw RGB24 if JPEG encoding fails.
pub fn encode_video_frame_for_wire(
    frame: VideoFrame,
    bitrate_kbps: u32,
) -> (EncryptedMediaKind, Vec<u8>) {
    let width = frame.width;
    let height = frame.height;
    match encode_video_frame_jpeg(&frame, bitrate_kbps) {
        Some(jpeg) => (EncryptedMediaKind::VideoJpeg { width, height }, jpeg),
        None => (EncryptedMediaKind::VideoRgb { width, height }, frame.rgb),
    }
}

/// Map a configured screen-share bitrate target (`500..=4000` kbps) to a higher JPEG quality
/// (`78..=90`) so UI text and code remain sharp.
pub fn screen_jpeg_quality_for_bitrate(bitrate_kbps: u32) -> u8 {
    match bitrate_kbps {
        0..=600 => 78,
        601..=1200 => 84,
        1201..=2500 => 87,
        _ => 90,
    }
}

/// Compress an RGB24 screen-share `VideoFrame` into JPEG bytes tuned for UI text legibility.
pub fn encode_screen_frame_jpeg(frame: &VideoFrame, bitrate_kbps: u32) -> Option<Vec<u8>> {
    if !frame.is_valid() {
        return None;
    }
    let quality = screen_jpeg_quality_for_bitrate(bitrate_kbps);
    let mut out = Vec::with_capacity((frame.width as usize * frame.height as usize) / 4);
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
    encoder
        .encode(
            &frame.rgb,
            frame.width as u32,
            frame.height as u32,
            image::ExtendedColorType::Rgb8,
        )
        .ok()?;
    Some(out)
}

/// Encode a screen-share `frame` as JPEG at `bitrate_kbps`, falling back to raw RGB24 if JPEG fails.
pub fn encode_screen_frame_for_wire(
    frame: VideoFrame,
    bitrate_kbps: u32,
) -> (EncryptedMediaKind, Vec<u8>) {
    let width = frame.width;
    let height = frame.height;
    match encode_screen_frame_jpeg(&frame, bitrate_kbps) {
        Some(jpeg) => (EncryptedMediaKind::ScreenVideoJpeg { width, height }, jpeg),
        None => (EncryptedMediaKind::ScreenVideoRgb { width, height }, frame.rgb),
    }
}

/// Decode JPEG bytes back into an RGB24 `VideoFrame`.
pub fn decode_video_frame_jpeg(bytes: &[u8]) -> Option<VideoFrame> {
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg).ok()?;
    let rgb_img = img.to_rgb8();
    let width = u16::try_from(rgb_img.width()).ok()?;
    let height = u16::try_from(rgb_img.height()).ok()?;
    let frame = VideoFrame {
        width,
        height,
        rgb: rgb_img.into_raw(),
    };
    frame.is_valid().then_some(frame)
}
