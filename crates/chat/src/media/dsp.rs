use streuen_storage::MediaSettings;

use super::codec::{encode_mulaw_f32, rms_to_dbfs_and_level};

/// Result of processing a captured audio frame through [`AudioCaptureDsp`].
#[derive(Clone, Debug)]
pub struct ProcessedAudioFrame {
    /// Whether this frame should be transmitted (respects mute and VAD).
    pub transmit: bool,
    /// Whether voice activity is currently detected.
    pub speaking: bool,
    /// Visual level meter value (`0..=100`).
    pub level: u8,
    /// Processed mono PCM samples (for optional local loopback monitoring).
    pub processed_pcm: Vec<f32>,
    /// μ-law encoded payload ready for E2EE encryption.
    pub mulaw_bytes: Vec<u8>,
}

/// Stateful mono audio processor applied to captured microphone frames
/// (Gain, High-Pass Noise Suppression, Echo Attenuation, AGC, and VAD).
pub struct AudioCaptureDsp {
    hp_prev_in: f32,
    hp_prev_out: f32,
    agc_gain: f32,
    vad_hangover_frames: u8,
}

impl Default for AudioCaptureDsp {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioCaptureDsp {
    pub fn new() -> Self {
        Self {
            hp_prev_in: 0.0,
            hp_prev_out: 0.0,
            agc_gain: 1.0,
            vad_hangover_frames: 0,
        }
    }

    /// Process a mono frame of `f32` samples using current `MediaSettings`, `muted`,
    /// and recent speaker `playback_rms` (for acoustic echo attenuation).
    pub fn process_frame(
        &mut self,
        input: &[f32],
        settings: &MediaSettings,
        muted: bool,
        playback_rms: f32,
    ) -> ProcessedAudioFrame {
        if muted || input.is_empty() {
            self.vad_hangover_frames = 0;
            return ProcessedAudioFrame {
                transmit: false,
                speaking: false,
                level: 0,
                processed_pcm: Vec::new(),
                mulaw_bytes: Vec::new(),
            };
        }

        let user_gain = settings.input_volume as f32 / 100.0;
        let mut buf = Vec::with_capacity(input.len());

        // 1. User gain + optional 1st-order high-pass filter (~100 Hz) for noise suppression
        for &raw in input {
            let mut s = raw * user_gain;
            if settings.noise_suppression {
                let hp = 0.96 * (self.hp_prev_out + s - self.hp_prev_in);
                self.hp_prev_in = s;
                self.hp_prev_out = hp;
                s = hp;
            }
            buf.push(s);
        }

        // 2. Compute RMS level
        let sum_sq: f32 = buf.iter().map(|s| s * s).sum();
        let mut rms = (sum_sq / buf.len() as f32).sqrt();

        // 3. Acoustic echo reduction: attenuate mic slightly when speaker playback dominates
        if settings.echo_cancellation && playback_rms > 0.02 {
            let attenuation = if rms < playback_rms * 0.55 { 0.2 } else { 0.7 };
            for s in &mut buf {
                *s *= attenuation;
            }
            rms *= attenuation;
        }

        // 4. Optional Auto Gain Control (AGC)
        if settings.auto_gain_control && rms > 0.002 {
            let target_rms = 0.14f32;
            let desired = (target_rms / rms).clamp(0.4, 3.5);
            self.agc_gain = self.agc_gain * 0.85 + desired * 0.15;
            for s in &mut buf {
                *s = (*s * self.agc_gain).clamp(-1.0, 1.0);
            }
            rms = (rms * self.agc_gain).min(1.0);
        } else {
            self.agc_gain = self.agc_gain * 0.95 + 0.05;
        }

        // 5. Convert RMS to dBFS and 0..=100 visual meter
        let (db, level) = rms_to_dbfs_and_level(rms);

        // 6. Voice Activity Detection (with ~320ms hangover = 16 x 20ms frames)
        let above_gate = db >= settings.vad_threshold_db as f32;
        if above_gate {
            self.vad_hangover_frames = 16;
        } else if self.vad_hangover_frames > 0 {
            self.vad_hangover_frames -= 1;
        }

        let speaking = above_gate || self.vad_hangover_frames > 0;
        let transmit = !settings.voice_activity_detection || speaking;

        // Soft noise gate when below threshold during noise suppression
        if settings.noise_suppression && !speaking {
            for s in &mut buf {
                *s *= 0.15;
            }
        }

        let mulaw_bytes = if transmit {
            encode_mulaw_f32(&buf)
        } else {
            Vec::new()
        };

        ProcessedAudioFrame {
            transmit,
            speaking,
            level,
            processed_pcm: buf,
            mulaw_bytes,
        }
    }
}
