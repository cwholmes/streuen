//! Native audio device enumeration, `cpal` 0.18 stream builders, speaker test chime, and mic test handle.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU8, Ordering},
};
use std::thread;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig};
use streuen_storage::{MediaSettings, PeerId};

#[cfg(target_os = "macos")]
use super::macos_av;
use super::{
    AudioCaptureDsp, AudioMixer, DeviceInventory, MediaDeviceInfo, MediaDeviceKind, resample_mono,
};

pub(super) fn device_name(dev: &cpal::Device) -> String {
    dev.description()
        .map(|d| d.name().to_string())
        .unwrap_or_else(|_| "Audio Device".to_string())
}

pub(super) fn enumerate_native_audio_devices() -> DeviceInventory {
    let mut inventory = DeviceInventory::default();
    let host = cpal::default_host();

    let default_in_name = host.default_input_device().map(|d| device_name(&d));
    let default_out_name = host.default_output_device().map(|d| device_name(&d));

    if let Ok(inputs) = host.input_devices() {
        for dev in inputs {
            let name = device_name(&dev);
            let id = dev
                .id()
                .map(|i| i.to_string())
                .unwrap_or_else(|_| name.clone());
            let is_default = default_in_name.as_deref() == Some(name.as_str());
            let (channels, rates) = inspect_input_caps(&dev);
            inventory.audio_inputs.push(MediaDeviceInfo {
                id,
                name,
                kind: MediaDeviceKind::AudioInput,
                is_default,
                channels,
                supported_sample_rates: rates,
            });
        }
    }

    if let Ok(outputs) = host.output_devices() {
        for dev in outputs {
            let name = device_name(&dev);
            let id = dev
                .id()
                .map(|i| i.to_string())
                .unwrap_or_else(|_| name.clone());
            let is_default = default_out_name.as_deref() == Some(name.as_str());
            let (channels, rates) = inspect_output_caps(&dev);
            inventory.audio_outputs.push(MediaDeviceInfo {
                id,
                name,
                kind: MediaDeviceKind::AudioOutput,
                is_default,
                channels,
                supported_sample_rates: rates,
            });
        }
    }

    inventory
}

fn inspect_input_caps(dev: &cpal::Device) -> (u16, Vec<u32>) {
    let mut channels = 1u16;
    let mut rates = Vec::new();
    if let Ok(cfg) = dev.default_input_config() {
        channels = cfg.channels();
        rates.push(cfg.sample_rate());
    }
    if let Ok(configs) = dev.supported_input_configs() {
        for range in configs {
            for &r in &[16_000u32, 24_000, 44_100, 48_000] {
                if r >= range.min_sample_rate()
                    && r <= range.max_sample_rate()
                    && !rates.contains(&r)
                {
                    rates.push(r);
                }
            }
        }
    }
    rates.sort_unstable();
    (channels, rates)
}

fn inspect_output_caps(dev: &cpal::Device) -> (u16, Vec<u32>) {
    let mut channels = 2u16;
    let mut rates = Vec::new();
    if let Ok(cfg) = dev.default_output_config() {
        channels = cfg.channels();
        rates.push(cfg.sample_rate());
    }
    if let Ok(configs) = dev.supported_output_configs() {
        for range in configs {
            for &r in &[16_000u32, 24_000, 44_100, 48_000] {
                if r >= range.min_sample_rate()
                    && r <= range.max_sample_rate()
                    && !rates.contains(&r)
                {
                    rates.push(r);
                }
            }
        }
    }
    rates.sort_unstable();
    (channels, rates)
}

pub(super) fn select_input_device(host: &cpal::Host, desired: Option<&str>) -> Option<cpal::Device> {
    if let Some(target) = desired
        && let Ok(inputs) = host.input_devices()
    {
        for dev in inputs {
            let name = device_name(&dev);
            let id = dev.id().map(|i| i.to_string()).unwrap_or_default();
            if name == target || id == target {
                return Some(dev);
            }
        }
    }
    host.default_input_device()
}

pub(super) fn select_output_device(
    host: &cpal::Host,
    desired: Option<&str>,
) -> Option<cpal::Device> {
    if let Some(target) = desired
        && let Ok(outputs) = host.output_devices()
    {
        for dev in outputs {
            let name = device_name(&dev);
            let id = dev.id().map(|i| i.to_string()).unwrap_or_default();
            if name == target || id == target {
                return Some(dev);
            }
        }
    }
    host.default_output_device()
}

fn build_typed_input_stream<T, F>(
    device: &cpal::Device,
    config: StreamConfig,
    channels: usize,
    sample_rate: u32,
    mut on_mono_samples: F,
) -> Result<Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
    F: FnMut(&[f32], u32) + Send + 'static,
{
    let ch = channels.max(1);
    let err_fn = |err| tracing::warn!("cpal input stream error: {err}");
    // Pre-allocated scratch buffer avoids heap allocations on the real-time audio callback thread.
    let mut mono = Vec::with_capacity(2048);
    let stream = device
        .build_input_stream(
            config,
            move |data: &[T], _| {
                let frames = data.len() / ch;
                mono.clear();
                for f in 0..frames {
                    let mut sum = 0.0f32;
                    for c in 0..ch {
                        sum += f32::from_sample(data[f * ch + c]);
                    }
                    mono.push(sum / ch as f32);
                }
                on_mono_samples(&mono, sample_rate);
            },
            err_fn,
            None,
        )
        .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

pub(super) fn build_input_f32_stream<F>(
    device: &cpal::Device,
    on_mono_samples: F,
) -> Result<(Stream, u32), String>
where
    F: FnMut(&[f32], u32) + Send + 'static,
{
    let supported = device
        .default_input_config()
        .map_err(|e| format!("no default input config: {e}"))?;
    let channels = supported.channels() as usize;
    let sample_rate = supported.sample_rate();
    let format = supported.sample_format();
    let config: StreamConfig = supported.into();

    let stream = match format {
        SampleFormat::F32 => {
            build_typed_input_stream::<f32, _>(device, config, channels, sample_rate, on_mono_samples)?
        }
        SampleFormat::F64 => {
            build_typed_input_stream::<f64, _>(device, config, channels, sample_rate, on_mono_samples)?
        }
        SampleFormat::I16 => {
            build_typed_input_stream::<i16, _>(device, config, channels, sample_rate, on_mono_samples)?
        }
        SampleFormat::I32 => {
            build_typed_input_stream::<i32, _>(device, config, channels, sample_rate, on_mono_samples)?
        }
        SampleFormat::I8 => {
            build_typed_input_stream::<i8, _>(device, config, channels, sample_rate, on_mono_samples)?
        }
        SampleFormat::I24 => build_typed_input_stream::<cpal::I24, _>(
            device,
            config,
            channels,
            sample_rate,
            on_mono_samples,
        )?,
        SampleFormat::I64 => {
            build_typed_input_stream::<i64, _>(device, config, channels, sample_rate, on_mono_samples)?
        }
        SampleFormat::U16 => {
            build_typed_input_stream::<u16, _>(device, config, channels, sample_rate, on_mono_samples)?
        }
        SampleFormat::U32 => {
            build_typed_input_stream::<u32, _>(device, config, channels, sample_rate, on_mono_samples)?
        }
        SampleFormat::U8 => {
            build_typed_input_stream::<u8, _>(device, config, channels, sample_rate, on_mono_samples)?
        }
        SampleFormat::U24 => build_typed_input_stream::<cpal::U24, _>(
            device,
            config,
            channels,
            sample_rate,
            on_mono_samples,
        )?,
        SampleFormat::U64 => {
            build_typed_input_stream::<u64, _>(device, config, channels, sample_rate, on_mono_samples)?
        }
        other => return Err(format!("unsupported input sample format: {other:?}")),
    };
    Ok((stream, sample_rate))
}

fn build_typed_output_stream<T, F>(
    device: &cpal::Device,
    config: StreamConfig,
    mut fill_f32: F,
) -> Result<Stream, String>
where
    T: SizedSample + FromSample<f32>,
    F: FnMut(&mut [f32]) + Send + 'static,
{
    let err_fn = |err| tracing::warn!("cpal output stream error: {err}");
    // Pre-allocated scratch buffer avoids heap allocations on the real-time audio callback thread.
    let mut scratch = Vec::with_capacity(4096);
    let stream = device
        .build_output_stream(
            config,
            move |data: &mut [T], _| {
                scratch.resize(data.len(), 0.0f32);
                fill_f32(&mut scratch[..data.len()]);
                for (dst, &src) in data.iter_mut().zip(scratch.iter()) {
                    *dst = T::from_sample(src.clamp(-1.0, 1.0));
                }
            },
            err_fn,
            None,
        )
        .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

fn build_output_f32_stream_with_fn<F>(
    device: &cpal::Device,
    fill_f32: F,
) -> Result<(Stream, u32, usize), String>
where
    F: FnMut(&mut [f32], usize, u32) + Send + 'static,
{
    let supported = device
        .default_output_config()
        .map_err(|e| format!("no default output config: {e}"))?;
    let channels = supported.channels() as usize;
    let sample_rate = supported.sample_rate();
    let format = supported.sample_format();
    let config: StreamConfig = supported.into();

    let mut fill_cb = fill_f32;
    let fill_wrapper = move |buf: &mut [f32]| fill_cb(buf, channels, sample_rate);

    let stream = match format {
        SampleFormat::F32 => {
            let err_fn = |err| tracing::warn!("cpal output stream error: {err}");
            let mut cb = fill_wrapper;
            let s = device
                .build_output_stream(config, move |data: &mut [f32], _| cb(data), err_fn, None)
                .map_err(|e| e.to_string())?;
            s.play().map_err(|e| e.to_string())?;
            s
        }
        SampleFormat::F64 => build_typed_output_stream::<f64, _>(device, config, fill_wrapper)?,
        SampleFormat::I16 => build_typed_output_stream::<i16, _>(device, config, fill_wrapper)?,
        SampleFormat::I32 => build_typed_output_stream::<i32, _>(device, config, fill_wrapper)?,
        SampleFormat::I8 => build_typed_output_stream::<i8, _>(device, config, fill_wrapper)?,
        SampleFormat::I24 => {
            build_typed_output_stream::<cpal::I24, _>(device, config, fill_wrapper)?
        }
        SampleFormat::I64 => build_typed_output_stream::<i64, _>(device, config, fill_wrapper)?,
        SampleFormat::U16 => build_typed_output_stream::<u16, _>(device, config, fill_wrapper)?,
        SampleFormat::U32 => build_typed_output_stream::<u32, _>(device, config, fill_wrapper)?,
        SampleFormat::U8 => build_typed_output_stream::<u8, _>(device, config, fill_wrapper)?,
        SampleFormat::U24 => {
            build_typed_output_stream::<cpal::U24, _>(device, config, fill_wrapper)?
        }
        SampleFormat::U64 => build_typed_output_stream::<u64, _>(device, config, fill_wrapper)?,
        other => return Err(format!("unsupported output sample format: {other:?}")),
    };

    Ok((stream, sample_rate, channels))
}

pub(super) fn build_output_f32_stream(
    device: &cpal::Device,
    mixer: Arc<Mutex<AudioMixer>>,
    settings: Arc<Mutex<MediaSettings>>,
    deafened: Arc<AtomicBool>,
) -> Result<(Stream, u32), String> {
    let supported_rate = device
        .default_output_config()
        .map(|c| c.sample_rate())
        .unwrap_or(48_000);
    mixer.lock().unwrap().set_output_sample_rate(supported_rate);

    let (stream, sample_rate, _) =
        build_output_f32_stream_with_fn(device, move |data, channels, _rate| {
            let vol = settings.lock().unwrap().output_volume;
            let deaf = deafened.load(Ordering::Relaxed);
            mixer
                .lock()
                .unwrap()
                .mix_into_interleaved(data, channels, vol, deaf);
        })?;
    Ok((stream, sample_rate))
}

pub(super) fn request_os_mic_permission_if_needed() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        match macos_av::request_audio_permission(1500) {
            macos_av::PermissionState::Denied | macos_av::PermissionState::Restricted => {
                return Some(
                    "Mic denied (grant Terminal access in System Settings > Privacy > Microphone)"
                        .to_string(),
                );
            }
            _ => {}
        }
    }
    None
}

/// Play a brief 2-note stereo chime through the configured Audio Output Device to verify playback.
pub fn play_speaker_test_tone(settings: &MediaSettings) -> Result<String, String> {
    let host = cpal::default_host();
    let dev = select_output_device(&host, settings.output_device.as_deref())
        .ok_or_else(|| "No audio output device found".to_string())?;
    let dev_name = device_name(&dev);
    let gain = if settings.output_deafened {
        0.0f32
    } else {
        (settings.output_volume as f32 / 100.0) * 0.25
    };
    let desired_name = settings.output_device.clone();

    thread::Builder::new()
        .name("streuen-speaker-test".into())
        .spawn(move || {
            let host = cpal::default_host();
            let Some(dev) = select_output_device(&host, desired_name.as_deref()) else {
                return;
            };
            let sample_idx = Arc::new(Mutex::new(0usize));
            let idx_cb = sample_idx.clone();
            let Ok((_stream, _rate, _ch)) =
                build_output_f32_stream_with_fn(&dev, move |data, channels, rate| {
                    let ch = channels.max(1);
                    let frames = data.len() / ch;
                    let total_samples = (rate as usize * 45) / 100; // 450 ms
                    let half = total_samples / 2;
                    let mut pos = idx_cb.lock().unwrap();
                    for f in 0..frames {
                        let s = if *pos < total_samples {
                            let freq = if *pos < half { 523.25f32 } else { 659.25f32 }; // C5 -> E5
                            let t = *pos as f32 / rate as f32;
                            let local_pos = if *pos < half { *pos } else { *pos - half };
                            let seg_len = half.max(1) as f32;
                            let env = ((local_pos as f32 / (seg_len * 0.12)).min(1.0))
                                * (((seg_len - local_pos as f32) / (seg_len * 0.25))
                                    .clamp(0.0, 1.0));
                            (2.0 * std::f32::consts::PI * freq * t).sin() * gain * env
                        } else {
                            0.0
                        };
                        *pos = pos.saturating_add(1);
                        for c in 0..ch {
                            data[f * ch + c] = s;
                        }
                    }
                })
            else {
                return;
            };
            thread::sleep(Duration::from_millis(520));
        })
        .map_err(|e| e.to_string())?;

    Ok(format!(
        "Playing test chime on {dev_name} (vol {}%)",
        settings.output_volume
    ))
}

/// Standalone microphone + speaker loopback test handle for the Settings panel.
pub struct NativeMicTestHandle {
    stop_flag: Arc<AtomicBool>,
    level: Arc<AtomicU8>,
    speaking: Arc<AtomicBool>,
    _input_stream: Option<Stream>,
    _output_stream: Option<Stream>,
    status: String,
}

impl NativeMicTestHandle {
    pub fn start(settings: MediaSettings) -> Self {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let level = Arc::new(AtomicU8::new(0));
        let speaking = Arc::new(AtomicBool::new(false));

        if let Some(perm_msg) = request_os_mic_permission_if_needed() {
            return Self {
                stop_flag,
                level,
                speaking,
                _input_stream: None,
                _output_stream: None,
                status: perm_msg,
            };
        }

        let host = cpal::default_host();
        let loopback_peer = PeerId::random();
        let mixer = Arc::new(Mutex::new(AudioMixer::new(48_000)));
        let settings_arc = Arc::new(Mutex::new(settings.clone()));
        let deafened = Arc::new(AtomicBool::new(settings.output_deafened));

        let (output_stream, out_note) =
            match select_output_device(&host, settings.output_device.as_deref()) {
                Some(dev) => {
                    let name = device_name(&dev);
                    match build_output_f32_stream(
                        &dev,
                        mixer.clone(),
                        settings_arc.clone(),
                        deafened,
                    ) {
                        Ok((s, _)) => (Some(s), format!(" → {name}")),
                        Err(_) => (None, String::new()),
                    }
                }
                None => (None, String::new()),
            };

        let (input_stream, status) =
            match select_input_device(&host, settings.input_device.as_deref()) {
                Some(dev) => {
                    let dev_name = device_name(&dev);
                    let dsp = Arc::new(Mutex::new(AudioCaptureDsp::new()));
                    let level_cb = level.clone();
                    let speaking_cb = speaking.clone();
                    let stop_cb = stop_flag.clone();
                    let settings_cb = settings.clone();
                    let mixer_cb = mixer.clone();
                    match build_input_f32_stream(&dev, move |mono, hw_rate| {
                        if stop_cb.load(Ordering::Relaxed) {
                            return;
                        }
                        let resampled = resample_mono(mono, hw_rate, settings_cb.sample_rate_hz);
                        let res = dsp
                            .lock()
                            .unwrap()
                            .process_frame(&resampled, &settings_cb, false, 0.0);
                        level_cb.store(res.level, Ordering::Relaxed);
                        speaking_cb.store(res.speaking, Ordering::Relaxed);
                        if !res.processed_pcm.is_empty() {
                            mixer_cb.lock().unwrap().push_peer_audio(
                                loopback_peer,
                                &res.processed_pcm,
                                settings_cb.sample_rate_hz,
                            );
                        }
                    }) {
                        Ok((s, rate)) => (
                            Some(s),
                            format!("Live Mic Test: {dev_name} ({rate}Hz){out_note}"),
                        ),
                        Err(e) => (None, format!("Mic test unavailable: {e}")),
                    }
                }
                None => (None, "No audio input device found".to_string()),
            };

        Self {
            stop_flag,
            level,
            speaking,
            _input_stream: input_stream,
            _output_stream: output_stream,
            status,
        }
    }

    pub fn level(&self) -> u8 {
        self.level.load(Ordering::Relaxed)
    }

    pub fn speaking(&self) -> bool {
        self.speaking.load(Ordering::Relaxed)
    }

    pub fn status(&self) -> &str {
        &self.status
    }
}

impl Drop for NativeMicTestHandle {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
    }
}
