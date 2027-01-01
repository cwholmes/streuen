//! Transport-agnostic real-time E2EE Audio & Video media plane.
//!
//! Runs two completely independent async lane loops (one for Audio, one for Video) plus an
//! off-loop inbound JPEG video decoder thread. Operates strictly over [`BoxedMediaStream`]s and
//! [`NetworkHandle::open_media_stream`] so any [`crate::network::NetworkBackend`] automatically
//! inherits low-latency per-peer drop-oldest queues, `RwLock`-backed [`MediaKeyCache`],
//! loop-free zero-decryption peer-relayed forwarding, and adaptive audio jitter buffering.

mod drop_oldest;
mod key_cache;
mod video_decoder;

pub use key_cache::MediaKeyCache;

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::sync::{Arc, Mutex};

use futures::{AsyncReadExt, AsyncWriteExt, StreamExt, select};
use futures_channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use streuen_storage::{ConversationId, LocalStore, PeerId, now_ms};

use drop_oldest::{DropOldestReceiver, DropOldestSender, drop_oldest_channel};
use video_decoder::{InboundVideoDecoder, PendingVideoDecode, VideoTrack, install_decoded_video_frame};

use crate::app::{ToApp, ToChat};
use crate::call::{
    CallRegistry, DEFAULT_MEDIA_MAX_HOPS, EncryptedMediaKind, MAX_MEDIA_WIRE_FRAME_BYTES,
    MediaFrameWire, MediaLane, MediaRelayRouter, PacketOrderDecision, VideoFrame, media_packet_aad,
};
use crate::media::{AudioMixer, decode_mulaw_f32, decode_video_frame_jpeg, pcm_rms_to_level};
use crate::network::{BoxedMediaStream, MediaStreamLifecycle, NetworkHandle};

/// Maximum outbound audio frames buffered per peer before dropping the oldest frame
/// (supports concurrent voice + screen-share application audio without mutual eviction).
pub const MAX_AUDIO_QUEUE_FRAMES: usize = 8;

/// Maximum outbound video/screen frames buffered per peer before dropping the oldest frame (keeps video fresh).
pub const MAX_VIDEO_QUEUE_FRAMES: usize = 2;

/// Maximum concurrent inbound media substreams accepted per peer per lane.
const MAX_INBOUND_STREAMS_PER_PEER_LANE: usize = 8;

fn max_outbound_queue_for_lane(lane: MediaLane) -> usize {
    match lane {
        MediaLane::Audio => MAX_AUDIO_QUEUE_FRAMES,
        MediaLane::Video | MediaLane::Screen => MAX_VIDEO_QUEUE_FRAMES,
    }
}

struct OutboundMediaPacket {
    conversation_id: ConversationId,
    media_kind: EncryptedMediaKind,
    payload: Vec<u8>,
}

enum LaneControl {
    InjectInboundFrame {
        from_peer: PeerId,
        frame: MediaFrameWire,
    },
    WriterClosed {
        peer_id: PeerId,
        writer_id: u64,
    },
    ReaderClosed {
        peer_id: PeerId,
    },
    PeerDisconnected(PeerId),
    ClearConversation(ConversationId),
    Shutdown,
}

/// Cloneable handle to the independent Audio, Video, and Screen-Share media event loops.
///
/// Media frames dispatched through this handle bypass the control-plane sync engine completely,
/// running on dedicated per-lane async loops and per-peer stream reader/writer tasks.
#[derive(Clone)]
pub(crate) struct MediaPlaneHandle {
    audio_outbound_tx: UnboundedSender<OutboundMediaPacket>,
    video_outbound_tx: UnboundedSender<OutboundMediaPacket>,
    screen_outbound_tx: UnboundedSender<OutboundMediaPacket>,
    audio_control_tx: UnboundedSender<LaneControl>,
    video_control_tx: UnboundedSender<LaneControl>,
    screen_control_tx: UnboundedSender<LaneControl>,
    video_decoder: InboundVideoDecoder,
}

impl MediaPlaneHandle {
    pub(crate) fn send_audio(
        &self,
        conversation_id: ConversationId,
        sample_rate_hz: u32,
        mulaw_bytes: Vec<u8>,
    ) {
        let _ = self.audio_outbound_tx.unbounded_send(OutboundMediaPacket {
            conversation_id,
            media_kind: EncryptedMediaKind::AudioMulaw { sample_rate_hz },
            payload: mulaw_bytes,
        });
    }

    pub(crate) fn send_screen_audio(
        &self,
        conversation_id: ConversationId,
        sample_rate_hz: u32,
        mulaw_bytes: Vec<u8>,
    ) {
        let _ = self.audio_outbound_tx.unbounded_send(OutboundMediaPacket {
            conversation_id,
            media_kind: EncryptedMediaKind::ScreenAudioMulaw { sample_rate_hz },
            payload: mulaw_bytes,
        });
    }

    pub(crate) fn send_video(
        &self,
        conversation_id: ConversationId,
        media_kind: EncryptedMediaKind,
        payload: Vec<u8>,
    ) {
        let _ = self.video_outbound_tx.unbounded_send(OutboundMediaPacket {
            conversation_id,
            media_kind,
            payload,
        });
    }

    pub(crate) fn send_screen_video(
        &self,
        conversation_id: ConversationId,
        media_kind: EncryptedMediaKind,
        payload: Vec<u8>,
    ) {
        let _ = self.screen_outbound_tx.unbounded_send(OutboundMediaPacket {
            conversation_id,
            media_kind,
            payload,
        });
    }

    /// Route a legacy `SyncRequest::EncryptedMediaPacket` frame directly into the matching lane loop.
    pub(crate) fn inject_legacy_frame(&self, from_peer: PeerId, frame: MediaFrameWire) {
        let tx = match frame.lane() {
            MediaLane::Audio => &self.audio_control_tx,
            MediaLane::Video => &self.video_control_tx,
            MediaLane::Screen => &self.screen_control_tx,
        };
        let _ = tx.unbounded_send(LaneControl::InjectInboundFrame { from_peer, frame });
    }

    pub(crate) fn peer_disconnected(&self, peer_id: PeerId) {
        let _ = self
            .audio_control_tx
            .unbounded_send(LaneControl::PeerDisconnected(peer_id));
        let _ = self
            .video_control_tx
            .unbounded_send(LaneControl::PeerDisconnected(peer_id));
        let _ = self
            .screen_control_tx
            .unbounded_send(LaneControl::PeerDisconnected(peer_id));
    }

    pub(crate) fn clear_conversation(&self, conversation_id: &ConversationId) {
        let _ = self
            .audio_control_tx
            .unbounded_send(LaneControl::ClearConversation(conversation_id.clone()));
        let _ = self
            .video_control_tx
            .unbounded_send(LaneControl::ClearConversation(conversation_id.clone()));
        let _ = self
            .screen_control_tx
            .unbounded_send(LaneControl::ClearConversation(conversation_id.clone()));
    }

    pub(crate) fn shutdown(&self) {
        let _ = self.audio_control_tx.unbounded_send(LaneControl::Shutdown);
        let _ = self.video_control_tx.unbounded_send(LaneControl::Shutdown);
        let _ = self.screen_control_tx.unbounded_send(LaneControl::Shutdown);
        self.video_decoder.shutdown();
    }
}

#[derive(Clone)]
pub(crate) struct MediaPlaneDeps {
    pub local_peer_id: PeerId,
    pub store: Arc<Mutex<LocalStore>>,
    pub media_keys: MediaKeyCache,
    pub connected_peers: Arc<Mutex<HashSet<PeerId>>>,
    pub calls: Arc<Mutex<CallRegistry>>,
    pub audio_mixer: Arc<Mutex<AudioMixer>>,
    pub app_tx: UnboundedSender<ToApp>,
    pub engine_tx: UnboundedSender<ToChat>,
}

/// Spawn the independent Audio, Video, and Screen-Share event loops and off-loop
/// inbound video/screen JPEG decoder worker.
pub(crate) fn spawn_media_plane(
    deps: MediaPlaneDeps,
    transport: Arc<dyn NetworkHandle>,
    audio_lifecycle_rx: UnboundedReceiver<MediaStreamLifecycle>,
    video_lifecycle_rx: UnboundedReceiver<MediaStreamLifecycle>,
    screen_lifecycle_rx: UnboundedReceiver<MediaStreamLifecycle>,
) -> MediaPlaneHandle {
    let (audio_outbound_tx, audio_outbound_rx) = mpsc::unbounded();
    let (video_outbound_tx, video_outbound_rx) = mpsc::unbounded();
    let (screen_outbound_tx, screen_outbound_rx) = mpsc::unbounded();
    let (audio_control_tx, audio_control_rx) = mpsc::unbounded();
    let (video_control_tx, video_control_rx) = mpsc::unbounded();
    let (screen_control_tx, screen_control_rx) = mpsc::unbounded();

    let video_decoder = InboundVideoDecoder::start(deps.calls.clone(), deps.app_tx.clone());

    spawn_media_task(run_media_lane_loop(
        MediaLane::Audio,
        deps.clone(),
        transport.clone(),
        audio_outbound_rx,
        audio_lifecycle_rx,
        audio_control_tx.clone(),
        audio_control_rx,
        None,
    ));

    spawn_media_task(run_media_lane_loop(
        MediaLane::Video,
        deps.clone(),
        transport.clone(),
        video_outbound_rx,
        video_lifecycle_rx,
        video_control_tx.clone(),
        video_control_rx,
        Some(video_decoder.clone()),
    ));

    spawn_media_task(run_media_lane_loop(
        MediaLane::Screen,
        deps,
        transport,
        screen_outbound_rx,
        screen_lifecycle_rx,
        screen_control_tx.clone(),
        screen_control_rx,
        Some(video_decoder.clone()),
    ));

    MediaPlaneHandle {
        audio_outbound_tx,
        video_outbound_tx,
        screen_outbound_tx,
        audio_control_tx,
        video_control_tx,
        screen_control_tx,
        video_decoder,
    }
}

enum PeerOutboundState {
    Opening {
        pending: VecDeque<Vec<u8>>,
    },
    Active {
        tx: DropOldestSender,
        writer_id: u64,
    },
}

struct LaneOutboundTable {
    lane: MediaLane,
    transport: Arc<dyn NetworkHandle>,
    control_tx: UnboundedSender<LaneControl>,
    peers: HashMap<PeerId, PeerOutboundState>,
    next_writer_id: u64,
}

impl LaneOutboundTable {
    fn new(
        lane: MediaLane,
        transport: Arc<dyn NetworkHandle>,
        control_tx: UnboundedSender<LaneControl>,
    ) -> Self {
        Self {
            lane,
            transport,
            control_tx,
            peers: HashMap::new(),
            next_writer_id: 1,
        }
    }

    fn send_encoded_to_peers(&mut self, targets: &[PeerId], encoded: &[u8]) {
        let cap = max_outbound_queue_for_lane(self.lane);
        for &peer_id in targets {
            let needs_reopen = match self.peers.get_mut(&peer_id) {
                Some(PeerOutboundState::Active { tx, .. }) => !tx.send(encoded.to_vec()),
                Some(PeerOutboundState::Opening { pending }) => {
                    while pending.len() >= cap {
                        pending.pop_front();
                    }
                    pending.push_back(encoded.to_vec());
                    false
                }
                None => true,
            };

            if needs_reopen {
                let mut pending = VecDeque::with_capacity(cap + 1);
                pending.push_back(encoded.to_vec());
                self.peers
                    .insert(peer_id, PeerOutboundState::Opening { pending });
                self.transport.open_media_stream(peer_id, self.lane);
            }
        }
    }

    fn on_outbound_opened(&mut self, peer_id: PeerId, stream: BoxedMediaStream) {
        let cap = max_outbound_queue_for_lane(self.lane);
        let (tx, rx) = drop_oldest_channel(cap);

        if let Some(PeerOutboundState::Opening { mut pending }) = self.peers.remove(&peer_id) {
            while let Some(frame) = pending.pop_front() {
                tx.send(frame);
            }
        }

        let writer_id = self.next_writer_id;
        self.next_writer_id = self.next_writer_id.wrapping_add(1);
        self.peers
            .insert(peer_id, PeerOutboundState::Active { tx, writer_id });

        let done_tx = self.control_tx.clone();
        spawn_media_task(run_peer_writer(peer_id, writer_id, stream, rx, done_tx));
    }

    fn on_outbound_failed(&mut self, peer_id: PeerId) {
        if matches!(
            self.peers.get(&peer_id),
            Some(PeerOutboundState::Opening { .. })
        ) {
            self.peers.remove(&peer_id);
        }
    }

    fn on_writer_closed(&mut self, peer_id: PeerId, closed_writer_id: u64) {
        let should_remove = matches!(
            self.peers.get(&peer_id),
            Some(PeerOutboundState::Active { writer_id, .. }) if *writer_id == closed_writer_id
        );
        if should_remove {
            self.peers.remove(&peer_id);
        }
    }

    fn remove_peer(&mut self, peer_id: &PeerId) {
        self.peers.remove(peer_id);
    }

    fn clear_all(&mut self) {
        self.peers.clear();
    }
}

async fn run_peer_writer(
    peer_id: PeerId,
    writer_id: u64,
    mut stream: BoxedMediaStream,
    mut rx: DropOldestReceiver,
    control_tx: UnboundedSender<LaneControl>,
) {
    while let Some(payload) = rx.recv().await {
        let len_prefix = (payload.len() as u32).to_be_bytes();
        if stream.write_all(&len_prefix).await.is_err()
            || stream.write_all(&payload).await.is_err()
            || stream.flush().await.is_err()
        {
            break;
        }
    }
    let _ = control_tx.unbounded_send(LaneControl::WriterClosed { peer_id, writer_id });
}

async fn run_inbound_reader(
    peer_id: PeerId,
    expected_lane: MediaLane,
    mut stream: BoxedMediaStream,
    inbound_tx: UnboundedSender<(PeerId, MediaFrameWire)>,
    control_tx: UnboundedSender<LaneControl>,
) {
    let mut len_buf = [0u8; 4];
    loop {
        if stream.read_exact(&mut len_buf).await.is_err() {
            break;
        }
        let len = u32::from_be_bytes(len_buf) as usize;
        if len == 0 || len > MAX_MEDIA_WIRE_FRAME_BYTES {
            break;
        }
        let mut payload = vec![0u8; len];
        if stream.read_exact(&mut payload).await.is_err() {
            break;
        }
        if let Ok(frame) = MediaFrameWire::decode_binary(&payload)
            && frame.lane() == expected_lane
            && inbound_tx.unbounded_send((peer_id, frame)).is_err()
        {
            break;
        }
    }
    let _ = control_tx.unbounded_send(LaneControl::ReaderClosed { peer_id });
}

#[allow(clippy::too_many_arguments)]
async fn run_media_lane_loop(
    lane: MediaLane,
    deps: MediaPlaneDeps,
    transport: Arc<dyn NetworkHandle>,
    mut outbound_rx: UnboundedReceiver<OutboundMediaPacket>,
    mut lifecycle_rx: UnboundedReceiver<MediaStreamLifecycle>,
    control_tx: UnboundedSender<LaneControl>,
    mut control_rx: UnboundedReceiver<LaneControl>,
    video_decoder: Option<InboundVideoDecoder>,
) {
    let mut outbound_table = LaneOutboundTable::new(lane, transport, control_tx.clone());
    let mut media_router = MediaRelayRouter::new();
    let mut inbound_reader_counts: HashMap<PeerId, usize> = HashMap::new();
    let (inbound_frame_tx, mut inbound_frame_rx) = mpsc::unbounded::<(PeerId, MediaFrameWire)>();

    loop {
        select! {
            ctrl = control_rx.next() => {
                let Some(ctrl) = ctrl else {
                    break;
                };
                match ctrl {
                    LaneControl::InjectInboundFrame { from_peer, frame } => {
                        handle_inbound_lane_frame(
                            &deps,
                            &mut media_router,
                            &mut outbound_table,
                            video_decoder.as_ref(),
                            from_peer,
                            frame,
                        );
                    }
                    LaneControl::WriterClosed { peer_id, writer_id } => {
                        outbound_table.on_writer_closed(peer_id, writer_id);
                    }
                    LaneControl::ReaderClosed { peer_id } => {
                        if let Some(count) = inbound_reader_counts.get_mut(&peer_id) {
                            *count = count.saturating_sub(1);
                            if *count == 0 {
                                inbound_reader_counts.remove(&peer_id);
                            }
                        }
                    }
                    LaneControl::PeerDisconnected(peer_id) => {
                        outbound_table.remove_peer(&peer_id);
                        media_router.remove_peer(&peer_id);
                    }
                    LaneControl::ClearConversation(conversation_id) => {
                        media_router.clear_conversation(&conversation_id);
                    }
                    LaneControl::Shutdown => {
                        outbound_table.clear_all();
                        break;
                    }
                }
            }
            ev = lifecycle_rx.next() => {
                let Some(ev) = ev else {
                    break;
                };
                match ev {
                    MediaStreamLifecycle::InboundOpened { peer_id, stream } => {
                        let count = inbound_reader_counts.entry(peer_id).or_insert(0);
                        if *count < MAX_INBOUND_STREAMS_PER_PEER_LANE {
                            *count += 1;
                            spawn_media_task(run_inbound_reader(
                                peer_id,
                                lane,
                                stream,
                                inbound_frame_tx.clone(),
                                control_tx.clone(),
                            ));
                        }
                    }
                    MediaStreamLifecycle::OutboundOpened { peer_id, stream } => {
                        outbound_table.on_outbound_opened(peer_id, stream);
                    }
                    MediaStreamLifecycle::OutboundFailed { peer_id } => {
                        outbound_table.on_outbound_failed(peer_id);
                    }
                }
            }
            pkt = outbound_rx.next() => {
                let Some(pkt) = pkt else {
                    break;
                };
                handle_outbound_lane_packet(&deps, &mut outbound_table, pkt);
            }
            inbound = inbound_frame_rx.next() => {
                let Some((from_peer, frame)) = inbound else {
                    break;
                };
                handle_inbound_lane_frame(
                    &deps,
                    &mut media_router,
                    &mut outbound_table,
                    video_decoder.as_ref(),
                    from_peer,
                    frame,
                );
            }
        }
    }
}

fn handle_outbound_lane_packet(
    deps: &MediaPlaneDeps,
    outbound_table: &mut LaneOutboundTable,
    pkt: OutboundMediaPacket,
) {
    let local_peer = deps.local_peer_id;
    let connected_snapshot: HashSet<PeerId> = deps.connected_peers.lock().unwrap().clone();

    let is_screen_track = pkt.media_kind.track().is_screen();
    let (targets, sequence) = {
        let mut calls = deps.calls.lock().unwrap();
        let roster = calls.participants_for(&pkt.conversation_id);
        let targets: Vec<PeerId> = if is_screen_track {
            MediaRelayRouter::select_screen_origin_targets(
                local_peer,
                &connected_snapshot,
                &roster,
            )
        } else {
            roster
                .into_iter()
                .map(|p| p.device_peer_id)
                .filter(|pid| *pid != local_peer && connected_snapshot.contains(pid))
                .collect()
        };
        let seq = if let Some(session) = &mut calls.active_session
            && session.conversation_id == pkt.conversation_id
        {
            match pkt.media_kind {
                EncryptedMediaKind::AudioMulaw { .. } => {
                    session.audio_seq = session.audio_seq.wrapping_add(1);
                    if !targets.is_empty() {
                        session.tx_audio_packets = session.tx_audio_packets.saturating_add(1);
                    }
                    session.audio_seq
                }
                EncryptedMediaKind::ScreenAudioMulaw { .. } => {
                    session.screen_audio_seq = session.screen_audio_seq.wrapping_add(1);
                    if !targets.is_empty() {
                        session.tx_audio_packets = session.tx_audio_packets.saturating_add(1);
                    }
                    session.screen_audio_seq
                }
                EncryptedMediaKind::VideoRgb { .. } | EncryptedMediaKind::VideoJpeg { .. } => {
                    session.video_seq = session.video_seq.wrapping_add(1);
                    if !targets.is_empty() {
                        session.tx_video_frames = session.tx_video_frames.saturating_add(1);
                    }
                    session.video_seq
                }
                EncryptedMediaKind::ScreenVideoRgb { .. }
                | EncryptedMediaKind::ScreenVideoJpeg { .. } => {
                    session.screen_video_seq = session.screen_video_seq.wrapping_add(1);
                    if !targets.is_empty() {
                        session.tx_screen_frames = session.tx_screen_frames.saturating_add(1);
                    }
                    session.screen_video_seq
                }
            }
        } else {
            0
        };
        (targets, seq)
    };

    if targets.is_empty() {
        return;
    }

    let aad = media_packet_aad(&pkt.conversation_id, &local_peer, &pkt.media_kind, sequence);

    // Hot path: encrypt using `MediaKeyCache` read lock (zero `Mutex<LocalStore>` contention).
    let encrypted = match deps
        .media_keys
        .encrypt_frame(&pkt.conversation_id, &pkt.payload, &aad)
    {
        Some(res) => res,
        None => {
            let mut store = deps.store.lock().unwrap();
            let res = store
                .encrypt_media_frame(&pkt.conversation_id, &pkt.payload, &aad)
                .map_err(|e| e.to_string());
            deps.media_keys.sync_from_store(&store);
            res
        }
    };

    if let Ok((epoch, key_id, nonce, salt, ciphertext)) = encrypted {
        let wire = MediaFrameWire {
            conversation_id: pkt.conversation_id,
            origin_peer_id: local_peer,
            hop_count: 0,
            max_hops: DEFAULT_MEDIA_MAX_HOPS,
            media_kind: pkt.media_kind,
            sequence,
            epoch,
            key_id,
            nonce,
            salt,
            ciphertext,
        };
        if let Ok(encoded) = wire.encode_binary() {
            outbound_table.send_encoded_to_peers(&targets, &encoded);
        }
    }
}

fn handle_inbound_lane_frame(
    deps: &MediaPlaneDeps,
    media_router: &mut MediaRelayRouter,
    outbound_table: &mut LaneOutboundTable,
    video_decoder: Option<&InboundVideoDecoder>,
    from_peer: PeerId,
    frame: MediaFrameWire,
) {
    let local_peer = deps.local_peer_id;
    if frame.origin_peer_id == local_peer {
        return;
    }

    // 1. Loop-free O(1) deduplication & video freshness check (per-track so camera/screen and voice/app audio never collide).
    let track = frame.track();
    let decision = media_router.accept_and_order(
        &frame.conversation_id,
        frame.origin_peer_id,
        track,
        frame.sequence,
    );
    if decision != PacketOrderDecision::Accept {
        return;
    }

    // 2. Inspect call roster & compute topology-aware (and subscription-aware for screen share) relay targets.
    let connected_snapshot: HashSet<PeerId> = deps.connected_peers.lock().unwrap().clone();
    let (in_this_call, origin_authorized, relay_targets, roster_uid) = {
        let calls = deps.calls.lock().unwrap();
        let in_call = calls.active_conversation_id().as_ref() == Some(&frame.conversation_id);
        let roster = calls.participants_for(&frame.conversation_id);
        let roster_uid = calls.participant_user_id(&frame.conversation_id, &frame.origin_peer_id);
        let origin_in_roster = roster_uid.is_some();
        let targets = if origin_in_roster && frame.hop_count < frame.max_hops {
            if track.is_screen() {
                MediaRelayRouter::select_screen_relay_targets(
                    frame.origin_peer_id,
                    from_peer,
                    local_peer,
                    frame.hop_count,
                    frame.max_hops,
                    &connected_snapshot,
                    &roster,
                )
            } else {
                MediaRelayRouter::select_relay_targets(
                    frame.origin_peer_id,
                    from_peer,
                    local_peer,
                    frame.hop_count,
                    frame.max_hops,
                    &connected_snapshot,
                    &roster,
                )
            }
        } else {
            Vec::new()
        };
        (in_call, origin_in_roster, targets, roster_uid)
    };

    // Read-lock lookup against `MediaKeyCache` (never locks `LocalStore`).
    let known_store_uid = deps.media_keys.user_id_for_device(&frame.origin_peer_id);
    if !origin_authorized && known_store_uid.is_none() {
        return;
    }

    // 3. Zero-decryption E2EE peer-relayed forwarding directly on this lane's writers.
    if !relay_targets.is_empty() {
        let mut forwarded = frame.clone();
        forwarded.hop_count = forwarded.hop_count.saturating_add(1);
        if let Ok(encoded) = forwarded.encode_binary() {
            outbound_table.send_encoded_to_peers(&relay_targets, &encoded);
        }

        let mut calls = deps.calls.lock().unwrap();
        if let Some(session) = &mut calls.active_session
            && session.conversation_id == frame.conversation_id
        {
            session.relayed_tx_packets = session
                .relayed_tx_packets
                .saturating_add(relay_targets.len() as u64);
        }
    }

    if !in_this_call {
        return;
    }

    // 4. End-to-end AES-256-GCM decryption via `MediaKeyCache` read lock (zero `LocalStore` lock).
    let aad = media_packet_aad(
        &frame.conversation_id,
        &frame.origin_peer_id,
        &frame.media_kind,
        frame.sequence,
    );
    let decrypted = deps.media_keys.decrypt_frame(
        &frame.conversation_id,
        &frame.key_id,
        &frame.nonce,
        &frame.salt,
        &frame.ciphertext,
        &aad,
    );

    if let Err(err) = &decrypted {
        tracing::debug!(
            "Media decrypt failed from origin={} via={} in {}: {err}; requesting key {}",
            frame.origin_peer_id,
            from_peer,
            frame.conversation_id,
            frame.key_id.short()
        );
        let _ = deps
            .engine_tx
            .unbounded_send(ToChat::RequestMissingMediaKey {
                peer: from_peer,
                conversation_id: frame.conversation_id.clone(),
                key_id: frame.key_id,
            });
        return;
    }

    let sender_uid = known_store_uid.or(roster_uid);
    let (Some(sender_uid), Ok(plaintext)) = (sender_uid, decrypted) else {
        return;
    };

    let was_relayed = frame.hop_count > 0;
    let origin_peer = frame.origin_peer_id;
    let conversation_id = frame.conversation_id;

    match frame.media_kind {
        EncryptedMediaKind::AudioMulaw { sample_rate_hz } => {
            let pcm = decode_mulaw_f32(&plaintext);
            let (_, level) = pcm_rms_to_level(&pcm);
            let speaking = level >= 15;

            deps.audio_mixer
                .lock()
                .unwrap()
                .push_peer_audio_sequenced(origin_peer, frame.sequence, &pcm, sample_rate_hz);

            {
                let mut calls = deps.calls.lock().unwrap();
                if let Some(session) = &mut calls.active_session
                    && session.conversation_id == conversation_id
                {
                    session.rx_audio_packets = session.rx_audio_packets.saturating_add(1);
                    if was_relayed {
                        session.relayed_rx_packets = session.relayed_rx_packets.saturating_add(1);
                    }
                }
                if let Some(p) = calls
                    .rosters
                    .get_mut(&conversation_id)
                    .and_then(|m| m.get_mut(&origin_peer))
                {
                    p.speaking = speaking;
                    p.audio_level = level;
                    p.last_seen_ms = now_ms();
                }
            }
            let _ = deps.app_tx.unbounded_send(ToApp::AudioFrameReceived {
                conversation_id,
                sender_user_id: sender_uid,
                sample_rate_hz,
                mulaw_bytes: plaintext,
            });
        }
        EncryptedMediaKind::ScreenAudioMulaw { sample_rate_hz } => {
            // Only play application audio if we are actively watching this user's screen share
            // and have not muted their stream audio.
            let should_play = {
                let mut calls = deps.calls.lock().unwrap();
                let allowed = calls.active_session.as_ref().is_some_and(|s| {
                    s.conversation_id == conversation_id
                        && s.watched_screen_shares.contains(&sender_uid)
                        && !s.muted_screen_audio.contains(&sender_uid)
                });
                if allowed
                    && let Some(session) = &mut calls.active_session
                    && session.conversation_id == conversation_id
                {
                    session.rx_audio_packets = session.rx_audio_packets.saturating_add(1);
                    if was_relayed {
                        session.relayed_rx_packets = session.relayed_rx_packets.saturating_add(1);
                    }
                }
                allowed
            };
            if should_play {
                let pcm = decode_mulaw_f32(&plaintext);
                deps.audio_mixer
                    .lock()
                    .unwrap()
                    .push_peer_screen_audio_sequenced(
                        origin_peer,
                        frame.sequence,
                        &pcm,
                        sample_rate_hz,
                    );
                let _ = deps.app_tx.unbounded_send(ToApp::AudioFrameReceived {
                    conversation_id,
                    sender_user_id: sender_uid,
                    sample_rate_hz,
                    mulaw_bytes: plaintext,
                });
            }
        }
        EncryptedMediaKind::VideoJpeg { .. } => {
            let camera_disabled = deps
                .calls
                .lock()
                .unwrap()
                .rosters
                .get(&conversation_id)
                .and_then(|m| m.get(&origin_peer))
                .is_some_and(|p| !p.video_enabled);
            if camera_disabled {
                return;
            }
            if let Some(decoder) = video_decoder {
                decoder.submit(PendingVideoDecode {
                    conversation_id,
                    origin_peer,
                    sender_uid,
                    track: VideoTrack::Camera,
                    was_relayed,
                    jpeg_bytes: plaintext,
                });
            } else if let Some(video_frame) = decode_video_frame_jpeg(&plaintext) {
                install_decoded_video_frame(
                    &deps.calls,
                    &deps.app_tx,
                    conversation_id,
                    origin_peer,
                    sender_uid,
                    VideoTrack::Camera,
                    was_relayed,
                    video_frame,
                );
            }
        }
        EncryptedMediaKind::VideoRgb { width, height } => {
            let camera_disabled = deps
                .calls
                .lock()
                .unwrap()
                .rosters
                .get(&conversation_id)
                .and_then(|m| m.get(&origin_peer))
                .is_some_and(|p| !p.video_enabled);
            if camera_disabled {
                return;
            }
            let f = VideoFrame {
                width,
                height,
                rgb: plaintext,
            };
            if f.is_valid() {
                install_decoded_video_frame(
                    &deps.calls,
                    &deps.app_tx,
                    conversation_id,
                    origin_peer,
                    sender_uid,
                    VideoTrack::Camera,
                    was_relayed,
                    f,
                );
            }
        }
        EncryptedMediaKind::ScreenVideoJpeg { .. } => {
            let watching = deps
                .calls
                .lock()
                .unwrap()
                .active_session
                .as_ref()
                .is_some_and(|s| {
                    s.conversation_id == conversation_id
                        && s.watched_screen_shares.contains(&sender_uid)
                });
            if !watching {
                return;
            }
            if let Some(decoder) = video_decoder {
                decoder.submit(PendingVideoDecode {
                    conversation_id,
                    origin_peer,
                    sender_uid,
                    track: VideoTrack::Screen,
                    was_relayed,
                    jpeg_bytes: plaintext,
                });
            } else if let Some(video_frame) = decode_video_frame_jpeg(&plaintext) {
                install_decoded_video_frame(
                    &deps.calls,
                    &deps.app_tx,
                    conversation_id,
                    origin_peer,
                    sender_uid,
                    VideoTrack::Screen,
                    was_relayed,
                    video_frame,
                );
            }
        }
        EncryptedMediaKind::ScreenVideoRgb { width, height } => {
            let watching = deps
                .calls
                .lock()
                .unwrap()
                .active_session
                .as_ref()
                .is_some_and(|s| {
                    s.conversation_id == conversation_id
                        && s.watched_screen_shares.contains(&sender_uid)
                });
            if !watching {
                return;
            }
            let f = VideoFrame {
                width,
                height,
                rgb: plaintext,
            };
            if f.is_valid() {
                install_decoded_video_frame(
                    &deps.calls,
                    &deps.app_tx,
                    conversation_id,
                    origin_peer,
                    sender_uid,
                    VideoTrack::Screen,
                    was_relayed,
                    f,
                );
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn spawn_media_task<F: Future<Output = ()> + 'static>(future: F) {
    wasm_bindgen_futures::spawn_local(future);
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_media_task<F: Future<Output = ()> + Send + 'static>(future: F) {
    tokio::task::spawn(future);
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use streuen_storage::{ChannelKind, MemoryStorage, SigningKeypair, UserId};

    use super::*;
    use crate::call::LocalCallSession;
    use crate::media::{encode_video_frame_jpeg, generate_test_pattern_frame};

    #[test]
    fn media_key_cache_isolates_crypto_and_identity_from_local_store() {
        let mut alice_store = LocalStore::load_or_init(
            "Alice".into(),
            "Laptop".into(),
            Box::new(MemoryStorage::new()),
        )
        .unwrap();
        let conv_id = ConversationId::channel_with_kind("isolated-media", ChannelKind::Video);
        alice_store.ensure_conversation_key(&conv_id).unwrap();

        let cache = MediaKeyCache::from_store(&alice_store);
        let alice_peer = alice_store.device_peer_id();
        assert_eq!(
            cache.user_id_for_device(&alice_peer),
            Some(alice_store.user_id().clone())
        );

        let store_arc = Arc::new(Mutex::new(alice_store));
        let _store_lock = store_arc.lock().unwrap();

        let aad = media_packet_aad(
            &conv_id,
            &alice_peer,
            &EncryptedMediaKind::AudioMulaw {
                sample_rate_hz: 16_000,
            },
            7,
        );
        let payload = vec![0xAAu8; 320];
        let (_epoch, key_id, nonce, salt, ct) = cache
            .encrypt_frame(&conv_id, &payload, &aad)
            .expect("cached key exists")
            .expect("encrypt succeeds");
        let dec = cache
            .decrypt_frame(&conv_id, &key_id, &nonce, &salt, &ct, &aad)
            .expect("decrypt succeeds");
        assert_eq!(dec, payload);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn inbound_video_decoder_decodes_off_loop_and_updates_call_registry() {
        use std::collections::BTreeSet;

        let conv_id = ConversationId::channel_with_kind("decode-worker", ChannelKind::Video);
        let sender_peer = PeerId::random();
        let sender_uid = UserId::from_root_keypair(&SigningKeypair::generate_ed25519());

        let calls = Arc::new(Mutex::new(CallRegistry::new()));
        {
            let mut reg = calls.lock().unwrap();
            let mut watched = BTreeSet::new();
            watched.insert(sender_uid.clone());
            reg.active_session = Some(LocalCallSession {
                conversation_id: conv_id.clone(),
                channel_name: "decode-worker".into(),
                channel_kind: ChannelKind::Video,
                muted: false,
                deafened: false,
                video_enabled: true,
                external_video_override: false,
                speaking: false,
                audio_level: 0,
                screen_sharing: false,
                screen_share_audio: false,
                screen_share_label: None,
                screen_share_status: String::new(),
                watched_screen_shares: watched,
                muted_screen_audio: BTreeSet::new(),
                audio_engine_status: String::new(),
                video_engine_status: String::new(),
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
        }

        let (app_tx, mut app_rx) = mpsc::unbounded();
        let decoder = InboundVideoDecoder::start(calls.clone(), app_tx);

        let frame1 = generate_test_pattern_frame(160, 120, 1, 10, false);
        let frame2 = generate_test_pattern_frame(160, 120, 5, 80, false);
        let screen_frame = generate_test_pattern_frame(320, 180, 9, 40, false);
        let jpeg1 = encode_video_frame_jpeg(&frame1, 500).unwrap();
        let jpeg2 = encode_video_frame_jpeg(&frame2, 500).unwrap();
        let screen_jpeg = encode_video_frame_jpeg(&screen_frame, 1000).unwrap();

        decoder.submit(PendingVideoDecode {
            conversation_id: conv_id.clone(),
            origin_peer: sender_peer,
            sender_uid: sender_uid.clone(),
            track: VideoTrack::Camera,
            was_relayed: true,
            jpeg_bytes: jpeg1,
        });
        decoder.submit(PendingVideoDecode {
            conversation_id: conv_id.clone(),
            origin_peer: sender_peer,
            sender_uid: sender_uid.clone(),
            track: VideoTrack::Camera,
            was_relayed: true,
            jpeg_bytes: jpeg2,
        });
        decoder.submit(PendingVideoDecode {
            conversation_id: conv_id.clone(),
            origin_peer: sender_peer,
            sender_uid: sender_uid.clone(),
            track: VideoTrack::Screen,
            was_relayed: false,
            jpeg_bytes: screen_jpeg,
        });

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut got_both = false;
        while std::time::Instant::now() < deadline {
            while app_rx.try_recv().is_ok() {}
            let snap = calls.lock().unwrap().snapshot().unwrap();
            if snap.remote_video_frames.contains_key(&sender_uid)
                && snap.remote_screen_frames.contains_key(&sender_uid)
            {
                got_both = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(got_both, "decoder thread did not decode both camera and screen frames");

        let snap = calls.lock().unwrap().snapshot().unwrap();
        let decoded = snap
            .remote_video_frames
            .get(&sender_uid)
            .expect("decoded video frame stored");
        assert_eq!((decoded.width, decoded.height), (160, 120));
        let decoded_screen = snap
            .remote_screen_frames
            .get(&sender_uid)
            .expect("decoded screen frame stored");
        assert_eq!((decoded_screen.width, decoded_screen.height), (320, 180));
        assert!(snap.rx_video_frames >= 1);
        assert!(snap.rx_screen_frames >= 1);
        assert!(snap.relayed_rx_packets >= 1);

        decoder.shutdown();
    }
}
