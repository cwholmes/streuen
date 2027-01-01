//! Voice/video call lifecycle, device testing, and background outbound video encoding for [`ChatApp`].

use std::collections::{BTreeMap, BTreeSet};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Arc, Condvar, Mutex};
use std::sync::atomic::Ordering;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::AtomicU32;

use streuen_storage::{ConversationId, MediaSettings, PeerId, UserId, now_ms};

use super::{ChatApp, ToApp, ToChat, error::ChatAppError};
use crate::call::{
    ActiveCallLight, ActiveCallSnapshot, CallParticipant, CallReadHandle, CallRegistry,
    CallSignalAction, LocalCallSession, MediaRelayRouter, VideoFrame,
};
use crate::media::{
    AppAudioSource, AudioTrack, DeviceInventory, ScreenPermissionStatus, ScreenShareConfig,
    ScreenShareSource, encode_screen_frame_for_wire, encode_video_frame_for_wire,
    enumerate_app_audio_sources, enumerate_media_devices, enumerate_screen_share_sources,
    request_screen_permission, screen_permission_status,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::media::{
    NativeCallMediaHandle, NativeCameraTestHandle, NativeMicTestHandle, NativeScreenShareHandle,
    OutboundMediaEvent, play_speaker_test_tone,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::media_plane::MediaPlaneHandle;

struct LocalCallStateSnapshot {
    conversation_id: ConversationId,
    muted: bool,
    deafened: bool,
    video_enabled: bool,
    speaking: bool,
    audio_level: u8,
    screen_sharing: bool,
    screen_share_audio: bool,
    screen_share_label: Option<String>,
    watching_screen_shares: Vec<PeerId>,
}

#[cfg(not(target_arch = "wasm32"))]
struct EncoderSlotState {
    pending: Option<VideoFrame>,
    shutdown: bool,
}

#[cfg(not(target_arch = "wasm32"))]
type SharedEncoderSlot = Arc<(Mutex<EncoderSlotState>, Condvar)>;

/// Dedicated latest-frame-wins background JPEG encoder thread (`streuen-video-encoder`) so
/// outbound video compression never stalls camera capture or local self-preview FPS.
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct OutboundVideoEncoder {
    slot: SharedEncoderSlot,
}

#[cfg(not(target_arch = "wasm32"))]
impl OutboundVideoEncoder {
    fn start(
        conversation_id: ConversationId,
        media_plane: MediaPlaneHandle,
        bitrate_kbps: Arc<AtomicU32>,
    ) -> Self {
        let slot = Arc::new((
            Mutex::new(EncoderSlotState {
                pending: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let worker_slot = slot.clone();
        let _ = std::thread::Builder::new()
            .name("streuen-video-encoder".into())
            .spawn(move || {
                let (lock, cvar) = &*worker_slot;
                loop {
                    let frame = {
                        let mut guard = lock.lock().unwrap();
                        while guard.pending.is_none() && !guard.shutdown {
                            guard = cvar.wait(guard).unwrap();
                        }
                        if guard.shutdown {
                            break;
                        }
                        guard.pending.take()
                    };
                    let Some(frame) = frame else {
                        continue;
                    };
                    let bitrate = bitrate_kbps.load(Ordering::Relaxed);
                    let (media_kind, payload) = encode_video_frame_for_wire(frame, bitrate);
                    media_plane.send_video(conversation_id.clone(), media_kind, payload);
                }
            });
        Self { slot }
    }

    fn handle(&self) -> OutboundVideoEncoderHandle {
        OutboundVideoEncoderHandle {
            slot: self.slot.clone(),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for OutboundVideoEncoder {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.slot;
        lock.lock().unwrap().shutdown = true;
        cvar.notify_all();
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
struct OutboundVideoEncoderHandle {
    slot: SharedEncoderSlot,
}

#[cfg(not(target_arch = "wasm32"))]
impl OutboundVideoEncoderHandle {
    fn submit(&self, frame: VideoFrame) {
        let (lock, cvar) = &*self.slot;
        if let Ok(mut guard) = lock.lock()
            && !guard.shutdown
        {
            guard.pending = Some(frame);
            cvar.notify_one();
        }
    }
}

/// Dedicated latest-frame-wins background JPEG encoder thread (`streuen-screen-encoder`)
/// for high-resolution screen-share frames, with pixel-hash change detection + 2 s keepalive
/// so static screens consume near-zero CPU and P2P bandwidth.
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct OutboundScreenEncoder {
    slot: SharedEncoderSlot,
}

#[cfg(not(target_arch = "wasm32"))]
impl OutboundScreenEncoder {
    fn start(
        conversation_id: ConversationId,
        media_plane: MediaPlaneHandle,
        bitrate_kbps: Arc<AtomicU32>,
    ) -> Self {
        let slot = Arc::new((
            Mutex::new(EncoderSlotState {
                pending: None,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let worker_slot = slot.clone();
        let _ = std::thread::Builder::new()
            .name("streuen-screen-encoder".into())
            .spawn(move || {
                let (lock, cvar) = &*worker_slot;
                let mut last_hash: Option<(u16, u16, u64)> = None;
                let mut last_sent = std::time::Instant::now()
                    .checked_sub(std::time::Duration::from_secs(5))
                    .unwrap_or_else(std::time::Instant::now);

                loop {
                    let frame = {
                        let mut guard = lock.lock().unwrap();
                        while guard.pending.is_none() && !guard.shutdown {
                            guard = cvar.wait(guard).unwrap();
                        }
                        if guard.shutdown {
                            break;
                        }
                        guard.pending.take()
                    };
                    let Some(frame) = frame else {
                        continue;
                    };

                    // Fast FNV-1a sampled hash across the frame to skip redundant identical screens.
                    let hash = fast_frame_fingerprint(&frame);
                    let key = (frame.width, frame.height, hash);
                    if last_hash == Some(key)
                        && last_sent.elapsed() < std::time::Duration::from_secs(2)
                    {
                        continue;
                    }
                    last_hash = Some(key);
                    last_sent = std::time::Instant::now();

                    let bitrate = bitrate_kbps.load(Ordering::Relaxed);
                    let (media_kind, payload) = encode_screen_frame_for_wire(frame, bitrate);
                    media_plane.send_screen_video(conversation_id.clone(), media_kind, payload);
                }
            });
        Self { slot }
    }

    fn handle(&self) -> OutboundVideoEncoderHandle {
        OutboundVideoEncoderHandle {
            slot: self.slot.clone(),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for OutboundScreenEncoder {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.slot;
        lock.lock().unwrap().shutdown = true;
        cvar.notify_all();
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn fast_frame_fingerprint(frame: &VideoFrame) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    let step = (frame.rgb.len() / 4096).max(1);
    for &b in frame.rgb.iter().step_by(step) {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

impl ChatApp {
    /// Return the current persisted audio/video device & DSP settings.
    pub fn media_settings(&self) -> MediaSettings {
        self.store.lock().unwrap().media_settings().clone()
    }

    /// Persist updated audio/video device settings and hot-apply them to any active call.
    pub fn update_media_settings(
        &mut self,
        settings: MediaSettings,
    ) -> Result<MediaSettings, ChatAppError> {
        let prev = self.media_settings();
        let saved = self.store.lock().unwrap().update_media_settings(settings)?;

        let device_changed = prev.input_device != saved.input_device
            || prev.output_device != saved.output_device
            || prev.video_device != saved.video_device;

        self.video_bitrate_kbps
            .store(saved.video_bitrate_kbps, Ordering::Relaxed);
        self.screen_bitrate_kbps
            .store(saved.screen_share_bitrate_kbps, Ordering::Relaxed);

        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.mic_test.is_some() {
                self.mic_test = Some(NativeMicTestHandle::start(saved.clone()));
            }
            if let Some(ref cam) = self.camera_test {
                if prev.video_device != saved.video_device {
                    self.camera_test = Some(NativeCameraTestHandle::start(saved.clone()));
                } else {
                    cam.update_settings(saved.clone());
                }
            }
            if let Some(ref handle) = self.media_handle
                && !device_changed
            {
                handle.update_settings(saved.clone());
            }
            if let Some(ref screen) = self.screen_share_handle {
                screen.update_settings(saved.clone());
            }
        }

        if device_changed {
            let active_id = self.calls.lock().unwrap().active_conversation_id();
            if let Some(cid) = active_id {
                self.restart_native_media_engine(&cid);
            }
        }

        Ok(saved)
    }

    /// Enumerate available OS microphones, speakers, and cameras.
    pub fn enumerate_media_devices(&self) -> DeviceInventory {
        enumerate_media_devices()
    }

    /// Start a standalone microphone test (for Settings UI level meter).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start_mic_test(&mut self) {
        let settings = self.media_settings();
        self.mic_test = Some(NativeMicTestHandle::start(settings));
    }

    /// Stop the standalone microphone test.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn stop_mic_test(&mut self) {
        self.mic_test = None;
    }

    /// Return `(active, level_0_to_100, speaking, status_label)` for the Settings mic test.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn mic_test_status(&self) -> (bool, u8, bool, String) {
        match &self.mic_test {
            Some(h) => (true, h.level(), h.speaking(), h.status().to_string()),
            None => (false, 0, false, "Mic test stopped".to_string()),
        }
    }

    /// Play a short 2-note test chime on the configured Audio Output Device.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn test_speaker(&self) -> Result<String, ChatAppError> {
        let settings = self.media_settings();
        play_speaker_test_tone(&settings).map_err(ChatAppError::CallError)
    }

    /// Start a standalone live camera preview (for the Settings panel).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start_camera_test(&mut self) {
        let settings = self.media_settings();
        self.camera_test = Some(NativeCameraTestHandle::start(settings));
    }

    /// Stop the standalone live camera preview.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn stop_camera_test(&mut self) {
        self.camera_test = None;
    }

    /// Return `(active, latest_frame, status_label)` for the Settings live camera preview.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn camera_test_status(&self) -> (bool, Option<VideoFrame>, String) {
        match &self.camera_test {
            Some(h) => (true, h.latest_frame(), h.status().to_string()),
            None => (false, None, "Camera preview stopped".to_string()),
        }
    }

    /// Return `(active, frame_gen, changed_frame, status_label)` without cloning RGB bytes if unchanged.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn camera_test_status_if_changed(
        &self,
        last_gen: u64,
    ) -> (bool, u64, Option<VideoFrame>, String) {
        match &self.camera_test {
            Some(h) => {
                let (gen_id, frame) = h.latest_frame_if_changed(last_gen);
                (true, gen_id, frame, h.status().to_string())
            }
            None => (false, 0, None, "Camera preview stopped".to_string()),
        }
    }

    /// Join an active voice or video call in `conversation_id`.
    /// If already in another call, automatically drops the previous call first.
    pub fn join_call(
        &mut self,
        conversation_id: ConversationId,
    ) -> Result<ActiveCallSnapshot, ChatAppError> {
        let (channel_name, channel_kind, settings, local_uid, local_peer, display_name) = {
            let mut store = self.store.lock().unwrap();
            let kind = store.channel_kind(&conversation_id);
            if !kind.is_call_channel() {
                return Err(ChatAppError::CallError(format!(
                    "Channel {conversation_id} is a Text channel; create a Voice or Video channel to start a call"
                )));
            }
            let _ = store.ensure_conversation_key(&conversation_id)?;
            self.media_keys.sync_from_store(&store);
            let name = store
                .account_state_view()
                .channels
                .get(&conversation_id)
                .cloned()
                .or_else(|| store.conversation(&conversation_id).and_then(|l| l.title()))
                .unwrap_or_else(|| conversation_id.as_str().to_string());
            (
                name,
                kind,
                store.media_settings().clone(),
                store.user_id().clone(),
                store.device_peer_id(),
                store.display_name(),
            )
        };

        if self.calls.lock().unwrap().active_conversation_id().as_ref() == Some(&conversation_id)
            && let Some(snap) = self.active_call()
        {
            return Ok(snap);
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            self.mic_test = None;
            self.camera_test = None;
        }

        if self.calls.lock().unwrap().active_session.is_some() {
            let _ = self.drop_call();
        }

        let muted = settings.input_muted;
        let deafened = settings.output_deafened;
        let video_enabled = channel_kind.supports_video() && settings.camera_enabled_on_join;

        let ts = now_ms();
        {
            let mut calls = self.calls.lock().unwrap();
            calls.active_session = Some(LocalCallSession {
                conversation_id: conversation_id.clone(),
                channel_name,
                channel_kind,
                muted,
                deafened,
                video_enabled,
                external_video_override: false,
                speaking: false,
                audio_level: 0,
                screen_sharing: false,
                screen_share_audio: false,
                screen_share_label: None,
                screen_share_status: "Not sharing".to_string(),
                watched_screen_shares: BTreeSet::new(),
                muted_screen_audio: BTreeSet::new(),
                audio_engine_status: "Initializing audio...".to_string(),
                video_engine_status: if channel_kind.supports_video() {
                    "Initializing camera...".to_string()
                } else {
                    "Voice only".to_string()
                },
                local_video_frame: None,
                remote_video_frames: BTreeMap::new(),
                local_screen_frame: None,
                remote_screen_frames: BTreeMap::new(),
                tx_audio_packets: 0,
                rx_audio_packets: 0,
                tx_video_frames: 0,
                rx_video_frames: 0,
                tx_screen_frames: 0,
                rx_screen_frames: 0,
                relayed_tx_packets: 0,
                relayed_rx_packets: 0,
                audio_seq: 0,
                screen_audio_seq: 0,
                video_seq: 0,
                screen_video_seq: 0,
                local_video_gen: 0,
                remote_video_gens: BTreeMap::new(),
                local_screen_gen: 0,
                remote_screen_gens: BTreeMap::new(),
            });
            calls.upsert_participant(
                &conversation_id,
                CallParticipant {
                    user_id: local_uid,
                    device_peer_id: local_peer,
                    display_name,
                    muted,
                    deafened,
                    video_enabled,
                    speaking: false,
                    audio_level: 0,
                    joined_at_ms: ts,
                    last_seen_ms: ts,
                    direct_peers: Vec::new(),
                    screen_sharing: false,
                    screen_share_audio: false,
                    screen_share_label: None,
                    watching_screen_shares: Vec::new(),
                },
            );
        }

        self.restart_native_media_engine(&conversation_id);

        self.chat_dispatch(ToChat::SendCallSignal {
            conversation_id: conversation_id.clone(),
            action: CallSignalAction::Join {
                muted,
                deafened,
                video_enabled,
                direct_peers: Vec::new(),
                screen_sharing: false,
                screen_share_audio: false,
                screen_share_label: None,
                watching_screen_shares: Vec::new(),
            },
        });
        let _ = self.app_tx.unbounded_send(ToApp::CallParticipantsUpdated {
            conversation_id,
        });

        self.active_call()
            .ok_or_else(|| ChatAppError::CallError("failed to initialize call".into()))
    }

    /// Drop (leave) the currently active voice/video call without leaving the channel.
    pub fn drop_call(&mut self) -> Result<(), ChatAppError> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.screen_encoder = None;
            self.screen_share_handle = None;
            self.video_encoder = None;
            // Dropping `media_handle` runs `stop()`, which stops OS streams and clears `audio_mixer`.
            let had_handle = self.media_handle.take().is_some();
            if !had_handle {
                self.audio_mixer.lock().unwrap().clear();
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.audio_mixer.lock().unwrap().clear();
        }

        let local_peer = self.device_peer_id();
        let left_conv = {
            let mut calls = self.calls.lock().unwrap();
            if let Some(session) = calls.active_session.take() {
                calls.remove_participant(&session.conversation_id, &local_peer);
                Some(session.conversation_id)
            } else {
                None
            }
        };

        if let Some(conversation_id) = left_conv {
            self.chat_dispatch(ToChat::SendCallSignal {
                conversation_id: conversation_id.clone(),
                action: CallSignalAction::Leave,
            });
            let _ = self.app_tx.unbounded_send(ToApp::CallParticipantsUpdated {
                conversation_id,
            });
        }
        Ok(())
    }

    fn capture_local_call_state(calls: &CallRegistry) -> Option<LocalCallStateSnapshot> {
        let session = calls.active_session.as_ref()?;
        let watching = calls.watched_screen_peer_ids(&session.conversation_id);
        Some(LocalCallStateSnapshot {
            conversation_id: session.conversation_id.clone(),
            muted: session.muted,
            deafened: session.deafened,
            video_enabled: session.video_enabled,
            speaking: session.speaking,
            audio_level: session.audio_level,
            screen_sharing: session.screen_sharing,
            screen_share_audio: session.screen_share_audio,
            screen_share_label: session.screen_share_label.clone(),
            watching_screen_shares: watching,
        })
    }

    fn emit_local_call_state_update(&mut self, state: LocalCallStateSnapshot) {
        self.chat_dispatch(ToChat::SendCallSignal {
            conversation_id: state.conversation_id.clone(),
            action: CallSignalAction::StateUpdate {
                muted: state.muted,
                deafened: state.deafened,
                video_enabled: state.video_enabled,
                speaking: state.speaking,
                audio_level: state.audio_level,
                direct_peers: Vec::new(),
                screen_sharing: state.screen_sharing,
                screen_share_audio: state.screen_share_audio,
                screen_share_label: state.screen_share_label,
                watching_screen_shares: state.watching_screen_shares,
            },
        });
        let _ = self.app_tx.unbounded_send(ToApp::CallParticipantsUpdated {
            conversation_id: state.conversation_id,
        });
    }

    /// Toggle microphone mute during an active call. Returns the new `muted` state.
    pub fn toggle_mute(&mut self) -> Result<bool, ChatAppError> {
        let local_peer = self.device_peer_id();
        let updated = {
            let mut calls = self.calls.lock().unwrap();
            let Some(session) = calls.active_session.as_mut() else {
                return Err(ChatAppError::CallError("not in an active call".into()));
            };
            session.muted = !session.muted;
            if session.muted {
                session.speaking = false;
                session.audio_level = 0;
            }
            let cid = session.conversation_id.clone();
            let muted = session.muted;
            if let Some(p) = calls
                .rosters
                .get_mut(&cid)
                .and_then(|m| m.get_mut(&local_peer))
            {
                p.muted = muted;
                if muted {
                    p.speaking = false;
                    p.audio_level = 0;
                }
            }
            Self::capture_local_call_state(&calls).unwrap()
        };

        #[cfg(not(target_arch = "wasm32"))]
        if let Some(ref handle) = self.media_handle {
            handle.set_muted(updated.muted);
        }

        let muted = updated.muted;
        self.emit_local_call_state_update(updated);
        Ok(muted)
    }

    /// Toggle speaker deafen during an active call. Returns the new `deafened` state.
    pub fn toggle_deafen(&mut self) -> Result<bool, ChatAppError> {
        let local_peer = self.device_peer_id();
        let updated = {
            let mut calls = self.calls.lock().unwrap();
            let Some(session) = calls.active_session.as_mut() else {
                return Err(ChatAppError::CallError("not in an active call".into()));
            };
            session.deafened = !session.deafened;
            let cid = session.conversation_id.clone();
            let deafened = session.deafened;
            if let Some(p) = calls
                .rosters
                .get_mut(&cid)
                .and_then(|m| m.get_mut(&local_peer))
            {
                p.deafened = deafened;
            }
            Self::capture_local_call_state(&calls).unwrap()
        };

        #[cfg(not(target_arch = "wasm32"))]
        if let Some(ref handle) = self.media_handle {
            handle.set_deafened(updated.deafened);
        }

        let deafened = updated.deafened;
        self.emit_local_call_state_update(updated);
        Ok(deafened)
    }

    /// Toggle camera on/off during an active Video channel call. Returns the new `video_enabled` state.
    pub fn toggle_video(&mut self) -> Result<bool, ChatAppError> {
        let local_peer = self.device_peer_id();
        let updated = {
            let mut calls = self.calls.lock().unwrap();
            let Some(session) = calls.active_session.as_mut() else {
                return Err(ChatAppError::CallError("not in an active call".into()));
            };
            if !session.channel_kind.supports_video() {
                return Err(ChatAppError::CallError(
                    "camera is only available in Video channels".into(),
                ));
            }
            session.video_enabled = !session.video_enabled;
            if session.video_enabled {
                session.external_video_override = false;
            } else {
                session.local_video_frame = None;
                session.local_video_gen = session.local_video_gen.wrapping_add(1);
            }
            let cid = session.conversation_id.clone();
            let video_enabled = session.video_enabled;
            if let Some(p) = calls
                .rosters
                .get_mut(&cid)
                .and_then(|m| m.get_mut(&local_peer))
            {
                p.video_enabled = video_enabled;
            }
            Self::capture_local_call_state(&calls).unwrap()
        };

        #[cfg(not(target_arch = "wasm32"))]
        if let Some(ref handle) = self.media_handle {
            handle.set_video_enabled(updated.video_enabled);
        }

        let video_enabled = updated.video_enabled;
        self.emit_local_call_state_update(updated);
        Ok(video_enabled)
    }

    /// Check OS screen-capture permission status (macOS Screen Recording).
    pub fn screen_permission_status(&self) -> ScreenPermissionStatus {
        screen_permission_status()
    }

    /// Trigger OS screen-capture permission prompt if applicable.
    pub fn request_screen_permission(&self) -> ScreenPermissionStatus {
        request_screen_permission()
    }

    /// Enumerate available monitors and applications for screen sharing on this OS.
    pub fn enumerate_screen_share_sources(&self) -> Result<Vec<ScreenShareSource>, ChatAppError> {
        enumerate_screen_share_sources().map_err(|e| ChatAppError::CallError(e.to_string()))
    }

    /// Enumerate active per-application audio streams (used on Linux Wayland).
    pub fn enumerate_app_audio_sources(&self) -> Vec<AppAudioSource> {
        enumerate_app_audio_sources()
    }

    /// Begin sharing a monitor or single application (optionally with per-application audio)
    /// in the currently active Voice or Video call.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start_screen_share(&mut self, config: ScreenShareConfig) -> Result<(), ChatAppError> {
        let conversation_id = {
            let calls = self.calls.lock().unwrap();
            calls
                .active_conversation_id()
                .ok_or_else(|| ChatAppError::CallError("join a call first to share your screen".into()))?
        };

        // Tear down any previous screen share first.
        self.screen_encoder = None;
        self.screen_share_handle = None;

        let settings = self.media_settings();
        self.screen_bitrate_kbps
            .store(settings.screen_share_bitrate_kbps, Ordering::Relaxed);

        let encoder = OutboundScreenEncoder::start(
            conversation_id.clone(),
            self.media_plane.clone(),
            self.screen_bitrate_kbps.clone(),
        );
        let encoder_handle = encoder.handle();

        let calls_cb = self.calls.clone();
        let connected_cb = self.connected_peers.clone();
        let engine_cb = self.engine_sender.clone();
        let media_plane_cb = self.media_plane.clone();
        let app_tx_cb = self.app_tx.clone();
        let cid = conversation_id.clone();
        let local_peer = self.device_peer_id();

        let handle = NativeScreenShareHandle::start(config, settings, move |event| match event {
            OutboundMediaEvent::ScreenVideoFrame(frame) => {
                let frame_for_network = {
                    let connected = connected_cb.lock().unwrap();
                    let mut calls = calls_cb.lock().unwrap();
                    let is_sharing = calls
                        .active_session
                        .as_ref()
                        .is_some_and(|s| s.conversation_id == cid && s.screen_sharing);
                    if !is_sharing {
                        return;
                    }
                    let roster = calls.participants_for(&cid);
                    let has_watcher = !MediaRelayRouter::select_screen_origin_targets(
                        local_peer,
                        &connected,
                        &roster,
                    )
                    .is_empty();
                    let net_copy = has_watcher.then(|| frame.clone());
                    if let Some(s) = calls.active_session.as_mut()
                        && s.conversation_id == cid
                    {
                        s.local_screen_frame = Some(frame);
                        s.local_screen_gen = s.local_screen_gen.wrapping_add(1);
                    }
                    net_copy
                };
                let _ = app_tx_cb.unbounded_send(ToApp::CallMediaUpdated {
                    conversation_id: cid.clone(),
                });
                if let Some(net_frame) = frame_for_network {
                    encoder_handle.submit(net_frame);
                }
            }
            OutboundMediaEvent::ScreenAudioFrame {
                mulaw_bytes,
                sample_rate_hz,
            } => {
                let should_send = {
                    let connected = connected_cb.lock().unwrap();
                    let calls = calls_cb.lock().unwrap();
                    let active_sharing = calls.active_session.as_ref().is_some_and(|s| {
                        s.conversation_id == cid && s.screen_sharing && s.screen_share_audio
                    });
                    active_sharing
                        && !MediaRelayRouter::select_screen_origin_targets(
                            local_peer,
                            &connected,
                            &calls.participants_for(&cid),
                        )
                        .is_empty()
                };
                if should_send {
                    media_plane_cb.send_screen_audio(cid.clone(), sample_rate_hz, mulaw_bytes);
                }
            }
            OutboundMediaEvent::ScreenShareEnded { reason } => {
                let signal_state = {
                    let mut calls = calls_cb.lock().unwrap();
                    if let Some(s) = calls.active_session.as_mut()
                        && s.conversation_id == cid
                    {
                        s.screen_sharing = false;
                        s.screen_share_audio = false;
                        s.screen_share_label = None;
                        s.screen_share_status = format!("Stopped ({reason})");
                        s.local_screen_frame = None;
                        s.local_screen_gen = s.local_screen_gen.wrapping_add(1);
                    }
                    if let Some(p) = calls
                        .rosters
                        .get_mut(&cid)
                        .and_then(|m| m.get_mut(&local_peer))
                    {
                        p.screen_sharing = false;
                        p.screen_share_audio = false;
                        p.screen_share_label = None;
                    }
                    ChatApp::capture_local_call_state(&calls)
                };
                if let Some(st) = signal_state {
                    engine_cb.send(ToChat::SendCallSignal {
                        conversation_id: st.conversation_id.clone(),
                        action: CallSignalAction::StateUpdate {
                            muted: st.muted,
                            deafened: st.deafened,
                            video_enabled: st.video_enabled,
                            speaking: st.speaking,
                            audio_level: st.audio_level,
                            direct_peers: Vec::new(),
                            screen_sharing: false,
                            screen_share_audio: false,
                            screen_share_label: None,
                            watching_screen_shares: st.watching_screen_shares,
                        },
                    });
                }
                let _ = app_tx_cb.unbounded_send(ToApp::ScreenShareEnded {
                    conversation_id: cid.clone(),
                    reason,
                });
                let _ = app_tx_cb.unbounded_send(ToApp::CallParticipantsUpdated {
                    conversation_id: cid.clone(),
                });
            }
            _ => {}
        })
        .map_err(|e| ChatAppError::CallError(e.to_string()))?;

        let label = handle.label().to_string();
        let sharing_audio = handle.sharing_audio();
        let status = handle.status().to_string();

        self.screen_encoder = Some(encoder);
        self.screen_share_handle = Some(handle);

        let updated = {
            let mut calls = self.calls.lock().unwrap();
            if let Some(s) = calls.active_session.as_mut()
                && s.conversation_id == conversation_id
            {
                s.screen_sharing = true;
                s.screen_share_audio = sharing_audio;
                s.screen_share_label = Some(label.clone());
                s.screen_share_status = status;
            }
            if let Some(p) = calls
                .rosters
                .get_mut(&conversation_id)
                .and_then(|m| m.get_mut(&local_peer))
            {
                p.screen_sharing = true;
                p.screen_share_audio = sharing_audio;
                p.screen_share_label = Some(label);
            }
            Self::capture_local_call_state(&calls)
        };

        if let Some(st) = updated {
            self.emit_local_call_state_update(st);
        }
        Ok(())
    }

    #[cfg(target_arch = "wasm32")]
    pub fn start_screen_share(&mut self, _config: ScreenShareConfig) -> Result<(), ChatAppError> {
        Err(ChatAppError::CallError(
            "native screen capture is not available in WASM; use push_external_screen_frame".into(),
        ))
    }

    /// Announce an externally driven screen share (useful for integration tests or browser capture).
    pub fn start_external_screen_share(
        &mut self,
        label: String,
        share_audio: bool,
    ) -> Result<(), ChatAppError> {
        let local_peer = self.device_peer_id();
        let updated = {
            let mut calls = self.calls.lock().unwrap();
            let Some(s) = calls.active_session.as_mut() else {
                return Err(ChatAppError::CallError("not in an active call".into()));
            };
            let cid = s.conversation_id.clone();
            s.screen_sharing = true;
            s.screen_share_audio = share_audio;
            s.screen_share_label = Some(label.clone());
            s.screen_share_status = format!("Sharing {label}");
            if let Some(p) = calls
                .rosters
                .get_mut(&cid)
                .and_then(|m| m.get_mut(&local_peer))
            {
                p.screen_sharing = true;
                p.screen_share_audio = share_audio;
                p.screen_share_label = Some(label);
            }
            Self::capture_local_call_state(&calls).unwrap()
        };
        self.emit_local_call_state_update(updated);
        Ok(())
    }

    /// Stop the local screen share (and any accompanying per-application audio capture).
    pub fn stop_screen_share(&mut self) -> Result<(), ChatAppError> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.screen_encoder = None;
            self.screen_share_handle = None;
        }
        let local_peer = self.device_peer_id();
        let updated = {
            let mut calls = self.calls.lock().unwrap();
            let Some(s) = calls.active_session.as_mut() else {
                return Err(ChatAppError::CallError("not in an active call".into()));
            };
            let cid = s.conversation_id.clone();
            s.screen_sharing = false;
            s.screen_share_audio = false;
            s.screen_share_label = None;
            s.screen_share_status = "Not sharing".to_string();
            s.local_screen_frame = None;
            s.local_screen_gen = s.local_screen_gen.wrapping_add(1);
            if let Some(p) = calls
                .rosters
                .get_mut(&cid)
                .and_then(|m| m.get_mut(&local_peer))
            {
                p.screen_sharing = false;
                p.screen_share_audio = false;
                p.screen_share_label = None;
            }
            Self::capture_local_call_state(&calls).unwrap()
        };
        self.emit_local_call_state_update(updated);
        Ok(())
    }

    /// Opt in to watching a remote call participant's active screen share.
    /// Sends a subscription update so the sharer transmits screen video (and app audio, if enabled).
    pub fn watch_screen_share(&mut self, user_id: UserId) -> Result<(), ChatAppError> {
        let local_peer = self.device_peer_id();
        let updated = {
            let mut calls = self.calls.lock().unwrap();
            let Some(cid) = calls.active_conversation_id() else {
                return Err(ChatAppError::CallError("not in an active call".into()));
            };
            let is_sharing = calls
                .rosters
                .get(&cid)
                .is_some_and(|m| m.values().any(|p| p.user_id == user_id && p.screen_sharing));
            if !is_sharing {
                return Err(ChatAppError::CallError(
                    "that participant is not currently sharing their screen".into(),
                ));
            }
            if let Some(s) = calls.active_session.as_mut() {
                s.watched_screen_shares.insert(user_id);
            }
            let watching = calls.watched_screen_peer_ids(&cid);
            if let Some(p) = calls
                .rosters
                .get_mut(&cid)
                .and_then(|m| m.get_mut(&local_peer))
            {
                p.watching_screen_shares = watching;
            }
            Self::capture_local_call_state(&calls).unwrap()
        };
        self.emit_local_call_state_update(updated);
        Ok(())
    }

    /// Stop watching a remote call participant's screen share and flush any buffered screen audio.
    pub fn stop_watching_screen_share(&mut self, user_id: &UserId) -> Result<(), ChatAppError> {
        let local_peer = self.device_peer_id();
        let (updated, target_peers) = {
            let mut calls = self.calls.lock().unwrap();
            let Some(cid) = calls.active_conversation_id() else {
                return Err(ChatAppError::CallError("not in an active call".into()));
            };
            let target_peers: Vec<PeerId> = calls
                .rosters
                .get(&cid)
                .map(|m| {
                    m.values()
                        .filter(|p| &p.user_id == user_id)
                        .map(|p| p.device_peer_id)
                        .collect()
                })
                .unwrap_or_default();
            if let Some(s) = calls.active_session.as_mut() {
                s.watched_screen_shares.remove(user_id);
                s.muted_screen_audio.remove(user_id);
                s.remote_screen_frames.remove(user_id);
                s.remote_screen_gens.remove(user_id);
            }
            let watching = calls.watched_screen_peer_ids(&cid);
            if let Some(p) = calls
                .rosters
                .get_mut(&cid)
                .and_then(|m| m.get_mut(&local_peer))
            {
                p.watching_screen_shares = watching;
            }
            (Self::capture_local_call_state(&calls).unwrap(), target_peers)
        };
        {
            let mut mixer = self.audio_mixer.lock().unwrap();
            for peer in target_peers {
                mixer.remove_peer_track(&peer, AudioTrack::ScreenAudio);
            }
        }
        self.emit_local_call_state_update(updated);
        Ok(())
    }

    /// Toggle local mute on a specific watched screen share's application audio (without muting
    /// the sharer's voice or deafening the call). Returns the new `muted` state.
    pub fn toggle_screen_share_audio_mute(&mut self, user_id: &UserId) -> Result<bool, ChatAppError> {
        let (muted, target_peers, cid) = {
            let mut calls = self.calls.lock().unwrap();
            let Some(cid) = calls.active_conversation_id() else {
                return Err(ChatAppError::CallError("not in an active call".into()));
            };
            let target_peers: Vec<PeerId> = calls
                .rosters
                .get(&cid)
                .map(|m| {
                    m.values()
                        .filter(|p| &p.user_id == user_id)
                        .map(|p| p.device_peer_id)
                        .collect()
                })
                .unwrap_or_default();
            let muted = if let Some(s) = calls.active_session.as_mut() {
                if s.muted_screen_audio.contains(user_id) {
                    s.muted_screen_audio.remove(user_id);
                    false
                } else {
                    s.muted_screen_audio.insert(user_id.clone());
                    true
                }
            } else {
                false
            };
            (muted, target_peers, cid)
        };
        if muted {
            let mut mixer = self.audio_mixer.lock().unwrap();
            for peer in target_peers {
                mixer.remove_peer_track(&peer, AudioTrack::ScreenAudio);
            }
        }
        let _ = self
            .app_tx
            .unbounded_send(ToApp::CallMediaUpdated { conversation_id: cid });
        Ok(muted)
    }

    /// Snapshot of the currently active voice/video call (if joined).
    pub fn active_call(&self) -> Option<ActiveCallSnapshot> {
        self.calls.lock().unwrap().snapshot()
    }

    /// Lightweight snapshot of active call metadata without cloning large RGB buffers,
    /// paired with monotonic video & screen generation counters for fast change detection.
    pub fn active_call_light(&self) -> Option<ActiveCallLight> {
        self.calls.lock().unwrap().snapshot_without_frames()
    }

    /// Fetch the latest local camera video frame for the active call.
    pub fn active_call_local_frame(&self) -> Option<VideoFrame> {
        self.calls.lock().unwrap().local_video_frame()
    }

    /// Fetch the latest remote camera video frame for `user_id`.
    pub fn active_call_remote_frame(&self, user_id: &UserId) -> Option<VideoFrame> {
        self.calls.lock().unwrap().remote_video_frame(user_id)
    }

    /// Fetch the latest local screen-share preview frame for the active call.
    pub fn active_call_local_screen_frame(&self) -> Option<VideoFrame> {
        self.calls.lock().unwrap().local_screen_frame()
    }

    /// Fetch the latest remote screen-share frame for `user_id`.
    pub fn active_call_remote_screen_frame(&self, user_id: &UserId) -> Option<VideoFrame> {
        self.calls.lock().unwrap().remote_screen_frame(user_id)
    }

    /// Create a thread-safe, read-only handle for observing active call state and video frames
    /// from an external or popped-out call window UI without locking `LocalStore` on the hot path.
    pub fn call_read_handle(&self) -> CallReadHandle {
        CallReadHandle::new(self.user_id(), self.calls.clone(), self.store.clone())
    }

    /// List active call participants for any voice/video channel (even if we have not joined).
    pub fn call_participants_for(&self, conversation_id: &ConversationId) -> Vec<CallParticipant> {
        self.calls.lock().unwrap().participants_for(conversation_id)
    }

    /// Map of `ConversationId -> participant_count` for all channels with active callers.
    pub fn all_call_counts(&self) -> BTreeMap<ConversationId, usize> {
        self.calls.lock().unwrap().all_call_counts()
    }

    /// Submit a locally captured audio frame (G.711 μ-law bytes) from an external capture source
    /// (such as browser WebAudio/MediaDevices on WASM or integration tests) for E2EE P2P broadcast.
    pub fn push_external_audio_frame(
        &mut self,
        mulaw_bytes: Vec<u8>,
        sample_rate_hz: u32,
        speaking: bool,
        audio_level: u8,
    ) {
        let local_peer = self.device_peer_id();
        let active_cid = {
            let mut calls = self.calls.lock().unwrap();
            if let Some(session) = calls.active_session.as_mut() {
                if session.muted {
                    return;
                }
                session.speaking = speaking;
                session.audio_level = audio_level;
                let cid = session.conversation_id.clone();
                if let Some(p) = calls
                    .rosters
                    .get_mut(&cid)
                    .and_then(|m| m.get_mut(&local_peer))
                {
                    p.speaking = speaking;
                    p.audio_level = audio_level;
                    p.last_seen_ms = now_ms();
                }
                Some(cid)
            } else {
                None
            }
        };
        if let Some(conversation_id) = active_cid {
            self.media_plane
                .send_audio(conversation_id, sample_rate_hz, mulaw_bytes);
        }
    }

    /// Submit a locally captured RGB24 `VideoFrame` from an external capture source
    /// (such as browser `<canvas>` / `getUserMedia` on WASM or integration tests) for E2EE P2P broadcast.
    pub fn push_external_video_frame(&mut self, frame: VideoFrame) {
        if !frame.is_valid() {
            return;
        }
        let active_cid = {
            let mut calls = self.calls.lock().unwrap();
            if let Some(session) = calls.active_session.as_mut() {
                if !session.video_enabled || !session.channel_kind.supports_video() {
                    return;
                }
                session.external_video_override = true;
                session.local_video_frame = Some(frame.clone());
                session.local_video_gen = session.local_video_gen.wrapping_add(1);
                Some(session.conversation_id.clone())
            } else {
                None
            }
        };
        #[cfg(not(target_arch = "wasm32"))]
        if active_cid.is_some()
            && let Some(ref handle) = self.media_handle
        {
            handle.set_video_enabled(false);
        }
        if let Some(conversation_id) = active_cid {
            let bitrate = self.video_bitrate_kbps.load(Ordering::Relaxed);
            let (media_kind, payload) = encode_video_frame_for_wire(frame, bitrate);
            self.media_plane
                .send_video(conversation_id.clone(), media_kind, payload);
            let _ = self.app_tx.unbounded_send(ToApp::CallMediaUpdated {
                conversation_id,
            });
        }
    }

    /// Submit a locally captured RGB24 screen-share `VideoFrame` from an external source
    /// (integration tests or browser `getDisplayMedia`) for opt-in E2EE P2P broadcast.
    pub fn push_external_screen_frame(&mut self, frame: VideoFrame) {
        if !frame.is_valid() {
            return;
        }
        let local_peer = self.device_peer_id();
        let (active_cid, has_watcher) = {
            let connected = self.connected_peers.lock().unwrap();
            let mut calls = self.calls.lock().unwrap();
            let Some(cid) = calls.active_conversation_id() else {
                return;
            };
            let is_sharing = calls
                .active_session
                .as_ref()
                .is_some_and(|s| s.screen_sharing);
            if !is_sharing {
                return;
            }
            let has_watcher = !MediaRelayRouter::select_screen_origin_targets(
                local_peer,
                &connected,
                &calls.participants_for(&cid),
            )
            .is_empty();
            if let Some(s) = calls.active_session.as_mut() {
                s.local_screen_frame = Some(frame.clone());
                s.local_screen_gen = s.local_screen_gen.wrapping_add(1);
            }
            (cid, has_watcher)
        };
        let _ = self.app_tx.unbounded_send(ToApp::CallMediaUpdated {
            conversation_id: active_cid.clone(),
        });
        if has_watcher {
            let bitrate = self.screen_bitrate_kbps.load(Ordering::Relaxed);
            let (media_kind, payload) = encode_screen_frame_for_wire(frame, bitrate);
            self.media_plane
                .send_screen_video(active_cid, media_kind, payload);
        }
    }

    /// Submit a locally captured application audio frame (G.711 μ-law) from an external source
    /// accompanying an active screen share with audio enabled.
    pub fn push_external_screen_audio_frame(&mut self, mulaw_bytes: Vec<u8>, sample_rate_hz: u32) {
        let local_peer = self.device_peer_id();
        let active_cid = {
            let connected = self.connected_peers.lock().unwrap();
            let calls = self.calls.lock().unwrap();
            let Some(session) = calls.active_session.as_ref() else {
                return;
            };
            if !session.screen_sharing || !session.screen_share_audio {
                return;
            }
            let cid = session.conversation_id.clone();
            let has_watcher = !MediaRelayRouter::select_screen_origin_targets(
                local_peer,
                &connected,
                &calls.participants_for(&cid),
            )
            .is_empty();
            has_watcher.then_some(cid)
        };
        if let Some(conversation_id) = active_cid {
            self.media_plane
                .send_screen_audio(conversation_id, sample_rate_hz, mulaw_bytes);
        }
    }

    fn restart_native_media_engine(&mut self, conversation_id: &ConversationId) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.video_encoder = None;
            self.media_handle = None;

            let settings = self.media_settings();
            self.video_bitrate_kbps
                .store(settings.video_bitrate_kbps, Ordering::Relaxed);
            let local_peer = self.device_peer_id();
            let (muted, deafened, is_video_chan, video_enabled) = {
                let calls = self.calls.lock().unwrap();
                let Some(s) = &calls.active_session else {
                    return;
                };
                (
                    s.muted,
                    s.deafened,
                    s.channel_kind.supports_video(),
                    s.video_enabled,
                )
            };

            let encoder_handle = if is_video_chan {
                let encoder = OutboundVideoEncoder::start(
                    conversation_id.clone(),
                    self.media_plane.clone(),
                    self.video_bitrate_kbps.clone(),
                );
                let handle = encoder.handle();
                self.video_encoder = Some(encoder);
                Some(handle)
            } else {
                None
            };

            let calls_cb = self.calls.clone();
            let connected_cb = self.connected_peers.clone();
            let engine_cb = self.engine_sender.clone();
            let media_plane_cb = self.media_plane.clone();
            let app_tx_cb = self.app_tx.clone();
            let cid = conversation_id.clone();

            let handle = NativeCallMediaHandle::start(
                settings,
                muted,
                deafened,
                is_video_chan,
                video_enabled,
                self.audio_mixer.clone(),
                move |event| match event {
                    OutboundMediaEvent::AudioFrame {
                        mulaw_bytes,
                        sample_rate_hz,
                        speaking,
                        level,
                    } => {
                        {
                            let mut calls = calls_cb.lock().unwrap();
                            if let Some(s) = calls.active_session.as_mut()
                                && s.conversation_id == cid
                            {
                                s.speaking = speaking;
                                s.audio_level = level;
                            }
                            if let Some(p) = calls
                                .rosters
                                .get_mut(&cid)
                                .and_then(|m| m.get_mut(&local_peer))
                            {
                                p.speaking = speaking;
                                p.audio_level = level;
                                p.last_seen_ms = now_ms();
                            }
                        }
                        media_plane_cb.send_audio(cid.clone(), sample_rate_hz, mulaw_bytes);
                    }
                    OutboundMediaEvent::VoiceState { speaking, level } => {
                        let signal_info = {
                            let mut calls = calls_cb.lock().unwrap();
                            let mut changed = false;
                            if let Some(s) = calls.active_session.as_mut()
                                && s.conversation_id == cid
                            {
                                changed = s.speaking != speaking;
                                s.speaking = speaking;
                                s.audio_level = level;
                            }
                            if let Some(p) = calls
                                .rosters
                                .get_mut(&cid)
                                .and_then(|m| m.get_mut(&local_peer))
                            {
                                p.speaking = speaking;
                                p.audio_level = level;
                                p.last_seen_ms = now_ms();
                            }
                            if changed {
                                ChatApp::capture_local_call_state(&calls)
                            } else {
                                None
                            }
                        };
                        if let Some(st) = signal_info {
                            engine_cb.send(ToChat::SendCallSignal {
                                conversation_id: st.conversation_id,
                                action: CallSignalAction::StateUpdate {
                                    muted: st.muted,
                                    deafened: st.deafened,
                                    video_enabled: st.video_enabled,
                                    speaking: st.speaking,
                                    audio_level: st.audio_level,
                                    direct_peers: Vec::new(),
                                    screen_sharing: st.screen_sharing,
                                    screen_share_audio: st.screen_share_audio,
                                    screen_share_label: st.screen_share_label,
                                    watching_screen_shares: st.watching_screen_shares,
                                },
                            });
                        }
                    }
                    OutboundMediaEvent::VideoFrame(frame) => {
                        let frame_for_network = {
                            let connected = connected_cb.lock().unwrap();
                            let mut calls = calls_cb.lock().unwrap();
                            let video_on = calls.active_session.as_ref().is_some_and(|s| {
                                s.conversation_id == cid
                                    && s.video_enabled
                                    && !s.external_video_override
                            });
                            if !video_on {
                                return;
                            }
                            let has_peer = calls.rosters.get(&cid).is_some_and(|m| {
                                m.keys()
                                    .any(|pid| *pid != local_peer && connected.contains(pid))
                            });
                            let network_copy = has_peer.then(|| frame.clone());
                            if let Some(s) = calls.active_session.as_mut()
                                && s.conversation_id == cid
                            {
                                s.local_video_frame = Some(frame);
                                s.local_video_gen = s.local_video_gen.wrapping_add(1);
                            }
                            network_copy
                        };
                        let _ = app_tx_cb.unbounded_send(ToApp::CallMediaUpdated {
                            conversation_id: cid.clone(),
                        });

                        if let Some(net_frame) = frame_for_network
                            && let Some(ref enc) = encoder_handle
                        {
                            enc.submit(net_frame);
                        }
                    }
                    OutboundMediaEvent::ScreenVideoFrame(_)
                    | OutboundMediaEvent::ScreenAudioFrame { .. }
                    | OutboundMediaEvent::ScreenShareEnded { .. } => {}
                },
            );

            {
                let mut calls = self.calls.lock().unwrap();
                if let Some(s) = calls.active_session.as_mut()
                    && &s.conversation_id == conversation_id
                {
                    s.audio_engine_status = handle.audio_status().to_string();
                    s.video_engine_status = handle.video_status().to_string();
                }
            }
            self.media_handle = Some(handle);
        }

        #[cfg(target_arch = "wasm32")]
        {
            let mut calls = self.calls.lock().unwrap();
            if let Some(s) = calls.active_session.as_mut()
                && &s.conversation_id == conversation_id
            {
                s.audio_engine_status = "Browser WebAudio (ready)".to_string();
                s.video_engine_status = if s.channel_kind.supports_video() {
                    "Browser MediaDevices (ready)".to_string()
                } else {
                    "Voice only".to_string()
                };
            }
        }
    }
}

#[cfg(all(test, feature = "libp2p-backend", not(target_arch = "wasm32")))]
mod tests {
    use std::time::Duration;

    use streuen_storage::{ChannelKind, MemoryStorage};

    use super::*;
    use crate::network::NetworkAddr;

    async fn wait_for_listen_addr(app: &mut ChatApp) -> NetworkAddr {
        for _ in 0..100 {
            for ev in app.drain_events() {
                if let ToApp::ListeningOn(addr) = ev {
                    return addr;
                }
            }
            if let Some(addr) = app.listen_addrs().first().cloned() {
                return addr;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("timed out waiting for listen address");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[allow(clippy::await_holding_lock)]
    async fn independent_media_loops_deliver_frames_while_local_store_is_locked() {
        let mut alice =
            ChatApp::with_storage("Alice".into(), "Laptop".into(), Box::new(MemoryStorage::new()))
                .unwrap();
        let mut bob =
            ChatApp::with_storage("Bob".into(), "Desktop".into(), Box::new(MemoryStorage::new()))
                .unwrap();

        alice.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
        bob.chat_dispatch(ToChat::ListenOn("/ip4/127.0.0.1/tcp/0".parse().unwrap()));
        let _ = wait_for_listen_addr(&mut alice).await;
        let _ = wait_for_listen_addr(&mut bob).await;

        let bob_ticket = bob.create_contact_ticket().unwrap();
        alice.add_contact_ticket(bob_ticket).unwrap();
        let alice_uid = alice.user_id();
        let bob_uid = bob.user_id();

        let mut synced = false;
        for _ in 0..120 {
            let _ = alice.drain_events();
            let _ = bob.drain_events();
            if alice.known_identity(&bob_uid).is_some() && bob.known_identity(&alice_uid).is_some()
            {
                synced = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(synced);

        let (video_id, _) = alice
            .create_channel_with_kind("fast-lane".into(), ChannelKind::Video)
            .unwrap();
        alice
            .invite_user_to_channel(video_id.clone(), "fast-lane".into(), bob_uid.clone())
            .unwrap();

        let mut invited = false;
        for _ in 0..120 {
            let _ = alice.drain_events();
            let _ = bob.drain_events();
            if bob
                .channels_with_info()
                .iter()
                .any(|c| c.conversation_id == video_id)
            {
                invited = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(invited);

        alice.join_call(video_id.clone()).unwrap();
        bob.join_call(video_id.clone()).unwrap();

        let mut both_in_call = false;
        for _ in 0..120 {
            let _ = alice.drain_events();
            let _ = bob.drain_events();
            if alice.call_participants_for(&video_id).len() == 2
                && bob.call_participants_for(&video_id).len() == 2
            {
                both_in_call = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(both_in_call);

        let warmup_audio = crate::media::encode_mulaw_f32(&vec![0.15f32; 160]);
        let warmup_video = crate::media::generate_test_pattern_frame(160, 120, 1, 30, false);
        alice.push_external_audio_frame(warmup_audio, 16_000, true, 50);
        alice.push_external_video_frame(warmup_video);

        let mut warmed_audio = false;
        let mut warmed_video = false;
        for _ in 0..120 {
            let _ = alice.drain_events();
            for ev in bob.drain_events() {
                if matches!(ev, ToApp::AudioFrameReceived { .. }) {
                    warmed_audio = true;
                }
            }
            if bob
                .active_call()
                .is_some_and(|s| s.rx_video_frames >= 1)
            {
                warmed_video = true;
            }
            if warmed_audio && warmed_video {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(warmed_audio && warmed_video, "media substreams should warm up");

        // Hold BOTH nodes' `LocalStore` mutexes (simulating a long disk save / Argon2id write)
        // and verify independent Audio & Video loops still deliver frames without blocking.
        let alice_store = alice.store.clone();
        let bob_store = bob.store.clone();
        let _alice_store_guard = alice_store.lock().unwrap();
        let _bob_store_guard = bob_store.lock().unwrap();

        let locked_audio = crate::media::encode_mulaw_f32(&vec![0.35f32; 160]);
        let locked_video = crate::media::generate_test_pattern_frame(160, 120, 9, 80, false);
        alice.push_external_audio_frame(locked_audio.clone(), 16_000, true, 80);
        alice.push_external_video_frame(locked_video);

        let mut got_locked_audio = false;
        let mut got_locked_video = false;
        for _ in 0..120 {
            for ev in bob.drain_events() {
                if let ToApp::AudioFrameReceived { mulaw_bytes, .. } = ev
                    && mulaw_bytes == locked_audio
                {
                    got_locked_audio = true;
                }
            }
            if bob
                .active_call()
                .is_some_and(|s| s.rx_video_frames >= 2)
            {
                got_locked_video = true;
            }
            if got_locked_audio && got_locked_video {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        drop(_bob_store_guard);
        drop(_alice_store_guard);

        assert!(got_locked_audio, "Audio loop must deliver frames while LocalStore is locked");
        assert!(got_locked_video, "Video loop must deliver frames while LocalStore is locked");

        alice.drop_call().unwrap();
        bob.drop_call().unwrap();
    }
}
