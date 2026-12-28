use std::collections::{BTreeMap, HashMap, VecDeque};

use streuen_storage::{PeerId, now_ms};

use super::AUDIO_FRAME_DURATION_MS;
use super::codec::resample_mono;

/// Default minimum pre-buffering delay (in ms) before starting playout of a sequenced network peer.
/// 40 ms = two 20 ms voice frames, absorbing minor packet jitter without noticeable latency.
pub const DEFAULT_JITTER_MIN_DELAY_MS: u32 = 40;
/// Maximum adaptive target jitter delay (in ms) under heavy network jitter.
pub const DEFAULT_JITTER_MAX_DELAY_MS: u32 = 160;
/// Maximum buffered audio per peer before dropping oldest frames to prevent latency drift.
pub const DEFAULT_JITTER_MAX_BUFFER_MS: u32 = 260;

/// Diagnostic snapshot of a remote peer's adaptive jitter buffer.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct JitterBufferStats {
    /// Current EWMA inter-arrival jitter estimate (milliseconds).
    pub jitter_ms: f32,
    /// Current adaptive target playout delay (milliseconds).
    pub target_delay_ms: u32,
    /// Number of complete frames currently queued awaiting playout.
    pub queued_frames: usize,
    /// Number of late/stale packets dropped after their playout slot passed.
    pub dropped_late: u64,
    /// Number of packets concealed via PLC due to underrun or missing sequence.
    pub concealed_frames: u64,
}

/// Per-peer sequence-ordered adaptive jitter buffer with smooth Packet Loss Concealment (PLC).
struct PeerJitterBuffer {
    ordered_frames: BTreeMap<u64, Vec<f32>>,
    playout: VecDeque<f32>,
    last_frame: Vec<f32>,
    next_play_seq: Option<u64>,
    synthetic_seq: u64,
    priming: bool,
    adaptive_priming: bool,
    consecutive_plc_frames: u8,
    last_arrival_ms: Option<u64>,
    last_arrival_seq: Option<u64>,
    jitter_ms: f32,
    target_delay_ms: u32,
    dropped_late: u64,
    concealed_frames: u64,
}

impl PeerJitterBuffer {
    fn new(adaptive_priming: bool) -> Self {
        Self {
            ordered_frames: BTreeMap::new(),
            playout: VecDeque::new(),
            last_frame: Vec::new(),
            next_play_seq: None,
            synthetic_seq: 0,
            priming: adaptive_priming,
            adaptive_priming,
            consecutive_plc_frames: 0,
            last_arrival_ms: None,
            last_arrival_seq: None,
            jitter_ms: 0.0,
            target_delay_ms: if adaptive_priming {
                DEFAULT_JITTER_MIN_DELAY_MS
            } else {
                0
            },
            dropped_late: 0,
            concealed_frames: 0,
        }
    }

    fn buffered_samples(&self) -> usize {
        let queued: usize = self.ordered_frames.values().map(Vec::len).sum();
        self.playout.len() + queued
    }

    fn push_sequenced(
        &mut self,
        sequence: u64,
        samples: Vec<f32>,
        output_sample_rate: u32,
        arrival_ms: u64,
    ) {
        if samples.is_empty() {
            return;
        }

        // Update RFC 3550 EWMA jitter estimate for sequenced network packets.
        if self.adaptive_priming {
            if let (Some(prev_ms), Some(prev_seq)) = (self.last_arrival_ms, self.last_arrival_seq)
                && sequence > prev_seq
            {
                let expected_delta_ms =
                    (sequence - prev_seq) as f32 * AUDIO_FRAME_DURATION_MS as f32;
                let actual_delta_ms = arrival_ms.saturating_sub(prev_ms) as f32;
                let transit_diff = (actual_delta_ms - expected_delta_ms).abs();
                if actual_delta_ms < 250.0 {
                    self.jitter_ms += (transit_diff - self.jitter_ms) / 16.0;
                    let adaptive =
                        (DEFAULT_JITTER_MIN_DELAY_MS as f32 + self.jitter_ms * 2.5).round() as u32;
                    self.target_delay_ms =
                        adaptive.clamp(DEFAULT_JITTER_MIN_DELAY_MS, DEFAULT_JITTER_MAX_DELAY_MS);
                }
            }
            self.last_arrival_ms = Some(arrival_ms);
            self.last_arrival_seq = Some(sequence);
        }

        // Drop packets that arrived after their sequence slot was already played.
        if let Some(next_seq) = self.next_play_seq {
            if sequence < next_seq {
                if next_seq - sequence > 1000 {
                    self.ordered_frames.clear();
                    self.next_play_seq = Some(sequence);
                    self.priming = self.adaptive_priming;
                } else {
                    self.dropped_late = self.dropped_late.saturating_add(1);
                    return;
                }
            }
        } else {
            self.next_play_seq = Some(sequence);
        }

        self.ordered_frames.insert(sequence, samples);

        // Drift catch-up: keep total buffered audio bounded to DEFAULT_JITTER_MAX_BUFFER_MS.
        let max_samples =
            (output_sample_rate as usize * DEFAULT_JITTER_MAX_BUFFER_MS as usize) / 1000;
        while self.buffered_samples() > max_samples {
            if let Some((&oldest_seq, _)) = self.ordered_frames.first_key_value() {
                self.ordered_frames.remove(&oldest_seq);
                if let Some(next) = self.next_play_seq
                    && next <= oldest_seq
                {
                    self.next_play_seq = Some(oldest_seq.saturating_add(1));
                }
            } else if !self.playout.is_empty() {
                let excess = self.buffered_samples().saturating_sub(max_samples);
                let drain = excess.min(self.playout.len());
                self.playout.drain(..drain);
            } else {
                break;
            }
        }
    }

    fn pull_next_sample(&mut self, output_sample_rate: u32) -> Option<f32> {
        if let Some(s) = self.playout.pop_front() {
            return Some(s);
        }

        if self.priming {
            let target_samples =
                (output_sample_rate as usize * self.target_delay_ms as usize) / 1000;
            if self.buffered_samples() < target_samples {
                return None;
            }
            self.priming = false;
            if let Some((&first_seq, _)) = self.ordered_frames.first_key_value() {
                self.next_play_seq = Some(first_seq);
            }
        }

        if let Some(expected_seq) = self.next_play_seq {
            if let Some(frame) = self.ordered_frames.remove(&expected_seq) {
                self.next_play_seq = Some(expected_seq.saturating_add(1));
                self.consecutive_plc_frames = 0;
                self.last_frame = frame.clone();
                self.playout.extend(frame);
                return self.playout.pop_front();
            }

            if let Some((&earliest_avail, _)) = self.ordered_frames.first_key_value()
                && earliest_avail > expected_seq
            {
                let gap = earliest_avail - expected_seq;
                if gap <= 3 && !self.last_frame.is_empty() && self.consecutive_plc_frames < 2 {
                    self.next_play_seq = Some(expected_seq.saturating_add(1));
                    self.consecutive_plc_frames += 1;
                    self.concealed_frames = self.concealed_frames.saturating_add(1);
                    let plc = synthesize_plc_frame(&self.last_frame, self.consecutive_plc_frames);
                    self.playout.extend(plc);
                    return self.playout.pop_front();
                } else if let Some(frame) = self.ordered_frames.remove(&earliest_avail) {
                    self.next_play_seq = Some(earliest_avail.saturating_add(1));
                    self.consecutive_plc_frames = 0;
                    self.last_frame = frame.clone();
                    self.playout.extend(frame);
                    return self.playout.pop_front();
                }
            }
        }

        // Buffer ran dry: emit one short smooth fade-out tail to prevent an audible click,
        // then return to priming mode for the next talkspurt.
        if !self.last_frame.is_empty() && self.consecutive_plc_frames == 0 {
            self.consecutive_plc_frames = 1;
            self.concealed_frames = self.concealed_frames.saturating_add(1);
            let fade_len = (self.last_frame.len() / 2)
                .max(16)
                .min(self.last_frame.len());
            for (i, &s) in self.last_frame[..fade_len].iter().enumerate() {
                let ramp = 1.0 - (i as f32 / fade_len as f32);
                self.playout.push_back(s * ramp * 0.5);
            }
            self.last_frame.clear();
            return self.playout.pop_front();
        }

        if self.adaptive_priming {
            self.priming = true;
            self.next_play_seq = None;
        }
        None
    }

    fn drain_silent(&mut self, samples: usize) {
        let mut remaining = samples;
        let from_playout = remaining.min(self.playout.len());
        self.playout.drain(..from_playout);
        remaining -= from_playout;
        while remaining > 0 {
            let Some((&first_seq, _)) = self.ordered_frames.first_key_value() else {
                break;
            };
            if let Some(frame) = self.ordered_frames.remove(&first_seq) {
                self.next_play_seq = Some(first_seq.saturating_add(1));
                remaining = remaining.saturating_sub(frame.len());
            }
        }
    }

    fn is_idle(&self) -> bool {
        self.playout.is_empty() && self.ordered_frames.is_empty() && self.last_frame.is_empty()
    }

    fn stats(&self) -> JitterBufferStats {
        JitterBufferStats {
            jitter_ms: self.jitter_ms,
            target_delay_ms: self.target_delay_ms,
            queued_frames: self.ordered_frames.len(),
            dropped_late: self.dropped_late,
            concealed_frames: self.concealed_frames,
        }
    }
}

/// Produce a smoothly attenuated PLC replacement frame from the previous frame to mask packet loss.
fn synthesize_plc_frame(prev: &[f32], loss_streak: u8) -> Vec<f32> {
    let base_atten = if loss_streak <= 1 { 0.65 } else { 0.30 };
    let len = prev.len().max(1);
    prev.iter()
        .enumerate()
        .map(|(i, &s)| {
            let decay = 1.0 - 0.35 * (i as f32 / len as f32);
            s * base_atten * decay
        })
        .collect()
}

/// Logical audio stream track per remote peer so microphone voice and shared application audio
/// maintain independent adaptive jitter buffers and never collide on sequence numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AudioTrack {
    Voice,
    ScreenAudio,
}

/// Multi-peer audio mixer backed by per-peer, per-track sequence-ordered adaptive jitter buffers.
pub struct AudioMixer {
    output_sample_rate: u32,
    peers: HashMap<(PeerId, AudioTrack), PeerJitterBuffer>,
    last_playback_rms: f32,
}

impl AudioMixer {
    pub fn new(output_sample_rate: u32) -> Self {
        Self {
            output_sample_rate: output_sample_rate.max(8_000),
            peers: HashMap::new(),
            last_playback_rms: 0.0,
        }
    }

    pub fn set_output_sample_rate(&mut self, rate: u32) {
        self.output_sample_rate = rate.max(8_000);
    }

    /// Push unsequenced mono samples (e.g., local microphone loopback or legacy callers)
    /// for immediate 0-delay playout.
    pub fn push_peer_audio(&mut self, peer: PeerId, samples: &[f32], src_rate: u32) {
        if samples.is_empty() {
            return;
        }
        let resampled = resample_mono(samples, src_rate, self.output_sample_rate);
        let buf = self
            .peers
            .entry((peer, AudioTrack::Voice))
            .or_insert_with(|| PeerJitterBuffer::new(false));
        buf.synthetic_seq = buf.synthetic_seq.wrapping_add(1);
        let seq = buf.synthetic_seq;
        buf.push_sequenced(seq, resampled, self.output_sample_rate, now_ms());
    }

    /// Push a sequenced remote voice frame into that peer's adaptive jitter buffer.
    pub fn push_peer_audio_sequenced(
        &mut self,
        peer: PeerId,
        sequence: u64,
        samples: &[f32],
        src_rate: u32,
    ) {
        self.push_peer_track_sequenced(peer, AudioTrack::Voice, sequence, samples, src_rate);
    }

    /// Push a sequenced remote screen-share application audio frame into its own jitter buffer.
    pub fn push_peer_screen_audio_sequenced(
        &mut self,
        peer: PeerId,
        sequence: u64,
        samples: &[f32],
        src_rate: u32,
    ) {
        self.push_peer_track_sequenced(peer, AudioTrack::ScreenAudio, sequence, samples, src_rate);
    }

    fn push_peer_track_sequenced(
        &mut self,
        peer: PeerId,
        track: AudioTrack,
        sequence: u64,
        samples: &[f32],
        src_rate: u32,
    ) {
        if samples.is_empty() {
            return;
        }
        let resampled = resample_mono(samples, src_rate, self.output_sample_rate);
        let buf = self
            .peers
            .entry((peer, track))
            .or_insert_with(|| PeerJitterBuffer::new(true));
        buf.push_sequenced(sequence, resampled, self.output_sample_rate, now_ms());
    }

    pub fn jitter_stats_for(&self, peer: &PeerId) -> Option<JitterBufferStats> {
        self.peers
            .get(&(*peer, AudioTrack::Voice))
            .map(PeerJitterBuffer::stats)
    }

    pub fn remove_peer_track(&mut self, peer: &PeerId, track: AudioTrack) {
        self.peers.remove(&(*peer, track));
    }

    pub fn remove_peer(&mut self, peer: &PeerId) {
        self.peers.retain(|(p, _), _| p != peer);
    }

    pub fn clear(&mut self) {
        self.peers.clear();
        self.last_playback_rms = 0.0;
    }

    pub fn last_playback_rms(&self) -> f32 {
        self.last_playback_rms
    }

    /// Mix `frame_count` mono samples across all active remote peers, applying `output_volume`
    /// and `deafened` state, and write interleaved frames into `out` (`channels` wide).
    pub fn mix_into_interleaved(
        &mut self,
        out: &mut [f32],
        channels: usize,
        output_volume: u8,
        deafened: bool,
    ) {
        let ch = channels.max(1);
        let frames = out.len() / ch;
        if deafened || frames == 0 {
            out.fill(0.0);
            for buf in self.peers.values_mut() {
                buf.drain_silent(frames);
            }
            self.last_playback_rms = 0.0;
            return;
        }

        let gain = output_volume as f32 / 100.0;
        let mut sum_sq = 0.0f32;
        let rate = self.output_sample_rate;

        for f in 0..frames {
            let mut mixed = 0.0f32;
            for buf in self.peers.values_mut() {
                if let Some(s) = buf.pull_next_sample(rate) {
                    mixed += s;
                }
            }
            let sample = (mixed * gain).tanh();
            sum_sq += sample * sample;
            for c in 0..ch {
                out[f * ch + c] = sample;
            }
        }

        self.peers
            .retain(|_, buf| buf.adaptive_priming || !buf.is_idle());
        self.last_playback_rms = (sum_sq / frames as f32).sqrt();
    }
}

#[cfg(test)]
mod tests {
    use streuen_storage::MediaSettings;

    use super::*;
    use crate::media::{
        AudioCaptureDsp, decode_mulaw_f32, decode_video_frame_jpeg, encode_mulaw_f32,
        encode_video_frame_jpeg, generate_test_pattern_frame, mirror_video_frame,
    };

    #[test]
    fn mulaw_codec_dsp_audio_mixer_and_video_pattern_roundtrip() {
        let sine: Vec<f32> = (0..640)
            .map(|i| (2.0 * std::f32::consts::PI * 440.0 * (i as f32 / 16_000.0)).sin() * 0.4)
            .collect();
        let encoded = encode_mulaw_f32(&sine);
        assert_eq!(encoded.len(), sine.len());
        let decoded = decode_mulaw_f32(&encoded);
        let max_err = sine
            .iter()
            .zip(decoded.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(max_err < 0.05, "mu-law quantization error too high: {max_err}");

        let mut dsp = AudioCaptureDsp::new();
        let settings = MediaSettings::default();
        let res = dsp.process_frame(&sine, &settings, false, 0.0);
        assert!(res.transmit);
        assert!(res.speaking);
        assert!(res.level > 20);
        assert_eq!(res.mulaw_bytes.len(), sine.len());

        let muted_res = dsp.process_frame(&sine, &settings, true, 0.0);
        assert!(!muted_res.transmit);
        assert_eq!(muted_res.level, 0);

        let mut mixer = AudioMixer::new(16_000);
        let p1 = PeerId::random();
        mixer.push_peer_audio(p1, &sine, 16_000);
        let mut out = vec![0.0f32; 640 * 2];
        mixer.mix_into_interleaved(&mut out, 2, 100, false);
        assert!(out.iter().any(|s| s.abs() > 0.05));

        let mut deaf_out = vec![1.0f32; 320];
        mixer.mix_into_interleaved(&mut deaf_out, 2, 100, true);
        assert!(deaf_out.iter().all(|&s| s == 0.0));

        let mut frame = generate_test_pattern_frame(32, 20, 3, 75, false);
        assert!(frame.is_valid());
        let left_px = frame.pixel(0, 0);
        let right_px = frame.pixel(31, 0);
        mirror_video_frame(&mut frame);
        assert_eq!(frame.pixel(0, 0), right_px);
        assert_eq!(frame.pixel(31, 0), left_px);

        let hd = generate_test_pattern_frame(320, 240, 5, 50, false);
        let jpeg = encode_video_frame_jpeg(&hd, 1000).expect("jpeg encode");
        assert!(jpeg.len() < hd.rgb.len() / 5);
        let decoded_vid = decode_video_frame_jpeg(&jpeg).expect("jpeg decode");
        assert_eq!((decoded_vid.width, decoded_vid.height), (320, 240));
        assert!(decoded_vid.is_valid());
    }

    #[test]
    fn adaptive_audio_jitter_buffer_reorders_and_conceals_loss() {
        let mut mixer = AudioMixer::new(16_000);
        let peer = PeerId::random();
        let frame_len = (16_000 * AUDIO_FRAME_DURATION_MS) / 1000;

        let f1 = vec![0.10f32; frame_len];
        let f2 = vec![0.25f32; frame_len];
        let f3 = vec![0.40f32; frame_len];
        let f5 = vec![0.60f32; frame_len]; // sequence 4 intentionally dropped!

        // Deliver out of order: 1, 3, 2, 5.
        mixer.push_peer_audio_sequenced(peer, 1, &f1, 16_000);
        let mut prime_out = vec![0.0f32; frame_len];
        mixer.mix_into_interleaved(&mut prime_out, 1, 100, false);
        assert!(prime_out.iter().all(|&s| s == 0.0));

        mixer.push_peer_audio_sequenced(peer, 3, &f3, 16_000);
        mixer.push_peer_audio_sequenced(peer, 2, &f2, 16_000);
        mixer.push_peer_audio_sequenced(peer, 5, &f5, 16_000);

        let mut play_1 = vec![0.0f32; frame_len];
        let mut play_2 = vec![0.0f32; frame_len];
        let mut play_3 = vec![0.0f32; frame_len];
        let mut play_4_plc = vec![0.0f32; frame_len];
        let mut play_5 = vec![0.0f32; frame_len];

        mixer.mix_into_interleaved(&mut play_1, 1, 100, false);
        mixer.mix_into_interleaved(&mut play_2, 1, 100, false);
        mixer.mix_into_interleaved(&mut play_3, 1, 100, false);
        mixer.mix_into_interleaved(&mut play_4_plc, 1, 100, false);
        mixer.mix_into_interleaved(&mut play_5, 1, 100, false);

        assert!((play_1[10] - 0.10f32.tanh()).abs() < 0.01);
        assert!((play_2[10] - 0.25f32.tanh()).abs() < 0.01);
        assert!((play_3[10] - 0.40f32.tanh()).abs() < 0.01);
        assert!(play_4_plc[0] > 0.10 && play_4_plc[0] < play_3[0]);
        assert!((play_5[10] - 0.60f32.tanh()).abs() < 0.01);

        let stats = mixer.jitter_stats_for(&peer).expect("jitter stats present");
        assert!(stats.concealed_frames >= 1);

        // Late packet (seq 2 after seq 5 already played) is dropped cleanly.
        mixer.push_peer_audio_sequenced(peer, 2, &f2, 16_000);
        let stats_after = mixer.jitter_stats_for(&peer).unwrap();
        assert_eq!(stats_after.dropped_late, 1);

        // Concurrent ScreenAudio track for the same peer mixes cleanly without colliding on seq.
        // Drain one frame first so the voice track's fade-out tail completes cleanly.
        let mut fade_out = vec![0.0f32; frame_len];
        mixer.mix_into_interleaved(&mut fade_out, 1, 100, false);

        let sa1 = vec![0.15f32; frame_len];
        let sa2 = vec![0.15f32; frame_len];
        let sa3 = vec![0.15f32; frame_len];
        mixer.push_peer_screen_audio_sequenced(peer, 1, &sa1, 16_000);
        mixer.push_peer_screen_audio_sequenced(peer, 2, &sa2, 16_000);
        mixer.push_peer_screen_audio_sequenced(peer, 3, &sa3, 16_000);
        let mut mixed_out = vec![0.0f32; frame_len];
        mixer.mix_into_interleaved(&mut mixed_out, 1, 100, false);
        assert!((mixed_out[10] - 0.15f32.tanh()).abs() < 0.02);

        // Removing only ScreenAudio leaves Voice track intact.
        mixer.remove_peer_track(&peer, AudioTrack::ScreenAudio);
        assert!(mixer.jitter_stats_for(&peer).is_some());
    }
}
