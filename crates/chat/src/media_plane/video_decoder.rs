#[cfg(not(target_arch = "wasm32"))]
use std::collections::{HashMap, VecDeque};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Condvar;
use std::sync::{Arc, Mutex};

use futures_channel::mpsc::UnboundedSender;
use streuen_storage::{ConversationId, PeerId, UserId, now_ms};

use crate::app::ToApp;
use crate::call::{CallRegistry, VideoFrame};
use crate::media::decode_video_frame_jpeg;

/// Distinguishes camera video decode slots from screen-share video decode slots so
/// simultaneous camera + screen share from the same sender never overwrite each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum VideoTrack {
    Camera,
    Screen,
}

pub(crate) struct PendingVideoDecode {
    pub conversation_id: ConversationId,
    pub origin_peer: PeerId,
    pub sender_uid: UserId,
    pub track: VideoTrack,
    pub was_relayed: bool,
    pub jpeg_bytes: Vec<u8>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn install_decoded_video_frame(
    calls: &Arc<Mutex<CallRegistry>>,
    app_tx: &UnboundedSender<ToApp>,
    conversation_id: ConversationId,
    origin_peer: PeerId,
    sender_uid: UserId,
    track: VideoTrack,
    was_relayed: bool,
    video_frame: VideoFrame,
) {
    {
        let mut calls_guard = calls.lock().unwrap();
        // Drop late in-flight frames if the remote device has already signaled camera/screen off.
        let roster_disabled = calls_guard
            .rosters
            .get(&conversation_id)
            .and_then(|m| m.get(&origin_peer))
            .is_some_and(|p| match track {
                VideoTrack::Camera => !p.video_enabled,
                VideoTrack::Screen => !p.screen_sharing,
            });
        if roster_disabled {
            return;
        }
        if let Some(session) = &mut calls_guard.active_session
            && session.conversation_id == conversation_id
        {
            match track {
                VideoTrack::Camera => {
                    session.rx_video_frames = session.rx_video_frames.saturating_add(1);
                    if was_relayed {
                        session.relayed_rx_packets = session.relayed_rx_packets.saturating_add(1);
                    }
                    session
                        .remote_video_frames
                        .insert(sender_uid.clone(), video_frame);
                    let entry = session
                        .remote_video_gens
                        .entry(sender_uid.clone())
                        .or_insert(0);
                    *entry = entry.wrapping_add(1);
                }
                VideoTrack::Screen => {
                    if !session.watched_screen_shares.contains(&sender_uid) {
                        return;
                    }
                    session.rx_screen_frames = session.rx_screen_frames.saturating_add(1);
                    if was_relayed {
                        session.relayed_rx_packets = session.relayed_rx_packets.saturating_add(1);
                    }
                    session
                        .remote_screen_frames
                        .insert(sender_uid.clone(), video_frame);
                    let entry = session
                        .remote_screen_gens
                        .entry(sender_uid.clone())
                        .or_insert(0);
                    *entry = entry.wrapping_add(1);
                }
            }
        }
        if let Some(p) = calls_guard
            .rosters
            .get_mut(&conversation_id)
            .and_then(|m| m.get_mut(&origin_peer))
        {
            p.last_seen_ms = now_ms();
        }
    }
    let _ = app_tx.unbounded_send(ToApp::CallMediaUpdated { conversation_id });
}

#[cfg(not(target_arch = "wasm32"))]
struct DecoderQueueState {
    order: VecDeque<(UserId, VideoTrack)>,
    slots: HashMap<(UserId, VideoTrack), PendingVideoDecode>,
    shutdown: bool,
}

/// Dedicated background worker thread (`streuen-video-decoder`) that decodes inbound JPEG
/// frames off the network loop with per-sender latest-frame-wins semantics and round-robin
/// fairness across multiple remote video participants.
#[derive(Clone)]
pub(crate) struct InboundVideoDecoder {
    #[cfg(not(target_arch = "wasm32"))]
    state: Arc<(Mutex<DecoderQueueState>, Condvar)>,
    #[cfg(target_arch = "wasm32")]
    calls: Arc<Mutex<CallRegistry>>,
    #[cfg(target_arch = "wasm32")]
    app_tx: UnboundedSender<ToApp>,
}

impl InboundVideoDecoder {
    pub(crate) fn start(calls: Arc<Mutex<CallRegistry>>, app_tx: UnboundedSender<ToApp>) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let state = Arc::new((
                Mutex::new(DecoderQueueState {
                    order: VecDeque::new(),
                    slots: HashMap::new(),
                    shutdown: false,
                }),
                Condvar::new(),
            ));
            let worker_state = state.clone();
            let _ = std::thread::Builder::new()
                .name("streuen-video-decoder".into())
                .spawn(move || {
                    let (lock, cvar) = &*worker_state;
                    loop {
                        let job = {
                            let mut guard = lock.lock().unwrap();
                            while guard.order.is_empty() && !guard.shutdown {
                                guard = cvar.wait(guard).unwrap();
                            }
                            if guard.shutdown {
                                break;
                            }
                            guard
                                .order
                                .pop_front()
                                .and_then(|uid| guard.slots.remove(&uid))
                        };
                        let Some(job) = job else {
                            continue;
                        };
                        if let Some(video_frame) = decode_video_frame_jpeg(&job.jpeg_bytes) {
                            install_decoded_video_frame(
                                &calls,
                                &app_tx,
                                job.conversation_id,
                                job.origin_peer,
                                job.sender_uid,
                                job.track,
                                job.was_relayed,
                                video_frame,
                            );
                        }
                    }
                });
            Self { state }
        }
        #[cfg(target_arch = "wasm32")]
        {
            Self { calls, app_tx }
        }
    }

    pub(crate) fn submit(&self, job: PendingVideoDecode) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (lock, cvar) = &*self.state;
            let mut guard = lock.lock().unwrap();
            if guard.shutdown {
                return;
            }
            let key = (job.sender_uid.clone(), job.track);
            if !guard.slots.contains_key(&key) {
                guard.order.push_back(key.clone());
            }
            // Latest-frame-wins per (sender, track): replace any unstarted stale JPEG immediately.
            guard.slots.insert(key, job);
            cvar.notify_one();
        }
        #[cfg(target_arch = "wasm32")]
        {
            if let Some(video_frame) = decode_video_frame_jpeg(&job.jpeg_bytes) {
                install_decoded_video_frame(
                    &self.calls,
                    &self.app_tx,
                    job.conversation_id,
                    job.origin_peer,
                    job.sender_uid,
                    job.track,
                    job.was_relayed,
                    video_frame,
                );
            }
        }
    }

    pub(crate) fn shutdown(&self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (lock, cvar) = &*self.state;
            let mut guard = lock.lock().unwrap();
            guard.shutdown = true;
            guard.order.clear();
            guard.slots.clear();
            cvar.notify_all();
        }
    }
}
