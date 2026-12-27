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

pub(crate) struct PendingVideoDecode {
    pub conversation_id: ConversationId,
    pub origin_peer: PeerId,
    pub sender_uid: UserId,
    pub was_relayed: bool,
    pub jpeg_bytes: Vec<u8>,
}

pub(super) fn install_decoded_video_frame(
    calls: &Arc<Mutex<CallRegistry>>,
    app_tx: &UnboundedSender<ToApp>,
    conversation_id: ConversationId,
    origin_peer: PeerId,
    sender_uid: UserId,
    was_relayed: bool,
    video_frame: VideoFrame,
) {
    {
        let mut calls_guard = calls.lock().unwrap();
        if let Some(session) = &mut calls_guard.active_session
            && session.conversation_id == conversation_id
        {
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
        if let Some(p) = calls_guard
            .rosters
            .get_mut(&conversation_id)
            .and_then(|m| m.get_mut(&origin_peer))
        {
            p.video_enabled = true;
            p.last_seen_ms = now_ms();
        }
    }
    let _ = app_tx.unbounded_send(ToApp::CallMediaUpdated { conversation_id });
}

#[cfg(not(target_arch = "wasm32"))]
struct DecoderQueueState {
    order: VecDeque<UserId>,
    slots: HashMap<UserId, PendingVideoDecode>,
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
            let uid = job.sender_uid.clone();
            if !guard.slots.contains_key(&uid) {
                guard.order.push_back(uid.clone());
            }
            // Latest-frame-wins per remote sender: replace any unstarted stale JPEG immediately.
            guard.slots.insert(uid, job);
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
