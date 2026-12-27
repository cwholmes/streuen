//! Active native call audio & video capture/playback coordinator.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU8, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

use cpal::Stream;
use streuen_storage::MediaSettings;

#[cfg(target_os = "macos")]
use super::macos_av;
use super::native_audio::{
    build_input_f32_stream, build_output_f32_stream, device_name,
    request_os_mic_permission_if_needed, select_input_device, select_output_device,
};
#[cfg(not(target_os = "macos"))]
use super::native_video::{ffmpeg_available, run_video_capture_loop_generic};
#[cfg(target_os = "macos")]
use super::native_video::run_video_capture_loop_macos;
use super::native_video::wants_virtual_camera;
use super::{
    AUDIO_FRAME_DURATION_MS, AudioCaptureDsp, AudioMixer, OutboundMediaEvent, resample_mono,
};

/// Running native call audio + video capture/playback handle.
/// Dropping this struct cleanly tears down all OS streams and capture threads.
pub struct NativeCallMediaHandle {
    stop_flag: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    deafened: Arc<AtomicBool>,
    video_enabled: Arc<AtomicBool>,
    audio_level: Arc<AtomicU8>,
    settings: Arc<Mutex<MediaSettings>>,
    mixer: Arc<Mutex<AudioMixer>>,
    _input_stream: Option<Stream>,
    _output_stream: Option<Stream>,
    audio_status: String,
    video_status: String,
}

impl NativeCallMediaHandle {
    pub fn start<F>(
        initial_settings: MediaSettings,
        initial_muted: bool,
        initial_deafened: bool,
        video_channel: bool,
        initial_video_enabled: bool,
        mixer: Arc<Mutex<AudioMixer>>,
        on_outbound: F,
    ) -> Self
    where
        F: Fn(OutboundMediaEvent) + Send + Sync + 'static,
    {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let muted = Arc::new(AtomicBool::new(initial_muted));
        let deafened = Arc::new(AtomicBool::new(initial_deafened));
        let video_enabled = Arc::new(AtomicBool::new(video_channel && initial_video_enabled));
        let audio_level = Arc::new(AtomicU8::new(0));
        let settings = Arc::new(Mutex::new(initial_settings.clone()));
        let on_outbound = Arc::new(on_outbound);

        let host = cpal::default_host();

        // 1. Open speaker output stream
        let (output_stream, out_label) = match select_output_device(
            &host,
            initial_settings.output_device.as_deref(),
        ) {
            Some(dev) => {
                let dev_name = device_name(&dev);
                match build_output_f32_stream(&dev, mixer.clone(), settings.clone(), deafened.clone())
                {
                    Ok((stream, rate)) => (Some(stream), format!("Out: {dev_name} ({rate}Hz)")),
                    Err(err) => {
                        tracing::warn!("Audio output init fallback: {err}");
                        (None, format!("Out: unavailable ({err})"))
                    }
                }
            }
            None => (None, "Out: Virtual".to_string()),
        };

        // 2. Open microphone capture stream
        let mic_perm_err = request_os_mic_permission_if_needed();
        let (input_stream, in_label) = if let Some(perm_msg) = mic_perm_err {
            tracing::warn!("{perm_msg}");
            (None, perm_msg)
        } else {
            match select_input_device(&host, initial_settings.input_device.as_deref()) {
                Some(dev) => {
                    let dev_name = device_name(&dev);
                    let dsp = Arc::new(Mutex::new(AudioCaptureDsp::new()));
                    let accum = Arc::new(Mutex::new(Vec::<f32>::new()));
                    let settings_cb = settings.clone();
                    let muted_cb = muted.clone();
                    let level_cb = audio_level.clone();
                    let mixer_cb = mixer.clone();
                    let outbound_cb = on_outbound.clone();
                    let stop_cb = stop_flag.clone();
                    let last_state_emit = Arc::new(Mutex::new(Instant::now()));
                    let prev_speaking = Arc::new(AtomicBool::new(false));

                    match build_input_f32_stream(&dev, move |mono, hw_rate| {
                        if stop_cb.load(Ordering::Relaxed) {
                            return;
                        }
                        let cur_settings = settings_cb.lock().unwrap().clone();
                        let target_rate = cur_settings.sample_rate_hz;
                        let resampled = resample_mono(mono, hw_rate, target_rate);
                        let frame_samples = ((target_rate as usize) * AUDIO_FRAME_DURATION_MS) / 1000;

                        let mut buf = accum.lock().unwrap();
                        buf.extend_from_slice(&resampled);

                        while buf.len() >= frame_samples {
                            let chunk: Vec<f32> = buf.drain(..frame_samples).collect();
                            let is_muted = muted_cb.load(Ordering::Relaxed);
                            let playback_rms = mixer_cb.lock().unwrap().last_playback_rms();
                            let processed = dsp.lock().unwrap().process_frame(
                                &chunk,
                                &cur_settings,
                                is_muted,
                                playback_rms,
                            );
                            level_cb.store(processed.level, Ordering::Relaxed);

                            let was_speaking =
                                prev_speaking.swap(processed.speaking, Ordering::Relaxed);

                            if processed.transmit && !processed.mulaw_bytes.is_empty() {
                                outbound_cb(OutboundMediaEvent::AudioFrame {
                                    mulaw_bytes: processed.mulaw_bytes,
                                    sample_rate_hz: target_rate,
                                    speaking: processed.speaking,
                                    level: processed.level,
                                });
                                *last_state_emit.lock().unwrap() = Instant::now();
                            } else {
                                let mut last = last_state_emit.lock().unwrap();
                                if was_speaking != processed.speaking
                                    || last.elapsed() >= Duration::from_millis(250)
                                {
                                    *last = Instant::now();
                                    outbound_cb(OutboundMediaEvent::VoiceState {
                                        speaking: processed.speaking,
                                        level: processed.level,
                                    });
                                }
                            }
                        }
                    }) {
                        Ok((stream, hw_rate)) => {
                            (Some(stream), format!("In: {dev_name} ({hw_rate}Hz)"))
                        }
                        Err(err) => {
                            tracing::warn!("Audio input init fallback: {err}");
                            (None, format!("In: unavailable ({err})"))
                        }
                    }
                }
                None => (None, "In: Virtual".to_string()),
            }
        };

        let audio_status = format!("{in_label} · {out_label}");

        // 3. Video capture loop (only active for Video channels)
        let video_status = if video_channel {
            let stop_v = stop_flag.clone();
            let enabled_v = video_enabled.clone();
            let settings_v = settings.clone();
            let level_v = audio_level.clone();
            let outbound_v = on_outbound.clone();
            let wanted_virtual = wants_virtual_camera(initial_settings.video_device.as_deref());

            #[cfg(target_os = "macos")]
            let (initial_macos_cam, status_str) = if !wanted_virtual {
                let (pw, ph) = initial_settings.video_resolution.preview_dimensions();
                match macos_av::MacosCameraCapture::start(
                    initial_settings.video_device.as_deref(),
                    pw,
                    ph,
                ) {
                    Ok(cam) => {
                        let label = format!("Camera: {} (live AVFoundation)", cam.device_name());
                        (Some(cam), label)
                    }
                    Err(err) => {
                        tracing::warn!("macOS camera init fallback to test pattern: {err}");
                        (None, format!("Camera: Test Pattern ({err})"))
                    }
                }
            } else {
                (None, "Camera: Virtual Test Pattern (selected)".to_string())
            };

            #[cfg(not(target_os = "macos"))]
            let (use_ffmpeg_cam, status_str) = {
                let use_ff = !wanted_virtual && ffmpeg_available();
                let label = if use_ff {
                    format!(
                        "Camera: {} (live)",
                        initial_settings
                            .video_device
                            .as_deref()
                            .unwrap_or("Default")
                    )
                } else {
                    "Camera: Live Test Pattern (RGB24)".to_string()
                };
                (use_ff, label)
            };

            thread::Builder::new()
                .name("streuen-video-capture".into())
                .spawn(move || {
                    #[cfg(target_os = "macos")]
                    run_video_capture_loop_macos(
                        stop_v,
                        enabled_v,
                        settings_v,
                        level_v,
                        outbound_v,
                        initial_macos_cam,
                    );
                    #[cfg(not(target_os = "macos"))]
                    run_video_capture_loop_generic(
                        stop_v,
                        enabled_v,
                        settings_v,
                        level_v,
                        outbound_v,
                        use_ffmpeg_cam,
                    );
                })
                .ok();

            status_str
        } else {
            "Voice only".to_string()
        };

        Self {
            stop_flag,
            muted,
            deafened,
            video_enabled,
            audio_level,
            settings,
            mixer,
            _input_stream: input_stream,
            _output_stream: output_stream,
            audio_status,
            video_status,
        }
    }

    pub fn set_muted(&self, val: bool) {
        self.muted.store(val, Ordering::Relaxed);
        if val {
            self.audio_level.store(0, Ordering::Relaxed);
        }
    }

    pub fn set_deafened(&self, val: bool) {
        self.deafened.store(val, Ordering::Relaxed);
    }

    pub fn set_video_enabled(&self, val: bool) {
        self.video_enabled.store(val, Ordering::Relaxed);
    }

    pub fn update_settings(&self, new_settings: MediaSettings) {
        *self.settings.lock().unwrap() = new_settings;
    }

    pub fn audio_status(&self) -> &str {
        &self.audio_status
    }

    pub fn video_status(&self) -> &str {
        &self.video_status
    }

    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        self.mixer.lock().unwrap().clear();
    }
}

impl Drop for NativeCallMediaHandle {
    fn drop(&mut self) {
        self.stop();
    }
}
