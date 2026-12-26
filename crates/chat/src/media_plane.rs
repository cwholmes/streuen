//! Transport-agnostic real-time E2EE Audio & Video media plane.
//!
//! Runs two completely independent async lane loops (one for Audio, one for Video) plus an
//! off-loop inbound JPEG video decoder thread. Operates strictly over [`BoxedMediaStream`]s and
//! [`NetworkHandle::open_media_stream`] so any [`crate::network::NetworkBackend`] automatically
//! inherits low-latency per-peer drop-oldest queues, `RwLock`-backed [`MediaKeyCache`],
//! loop-free zero-decryption peer-relayed forwarding, and adaptive audio jitter buffering.

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::sync::{Arc, Mutex, RwLock};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Condvar;
use std::task::{Poll, Waker};

use futures::{AsyncReadExt, AsyncWriteExt, StreamExt, future, select};
use futures_channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use streuen_storage::{
    ContentHash, ConversationId, ConversationKeyRing, LocalStore, PeerId, UserId, now_ms,
};

use crate::app::{ToApp, ToChat};
use crate::call::{
    CallRegistry, DEFAULT_MEDIA_MAX_HOPS, EncryptedMediaKind, MAX_MEDIA_WIRE_FRAME_BYTES,
    MediaFrameWire, MediaLane, MediaRelayRouter, PacketOrderDecision, VideoFrame, media_packet_aad,
};
use crate::media::{AudioMixer, decode_mulaw_f32, decode_video_frame_jpeg};
use crate::network::{BoxedMediaStream, MediaStreamLifecycle, NetworkHandle};

/// Maximum outbound audio frames buffered per peer before dropping the oldest frame (~80 ms at 20 ms/frame).
pub const MAX_AUDIO_QUEUE_FRAMES: usize = 4;

/// Maximum outbound video frames buffered per peer before dropping the oldest frame (keeps video fresh).
pub const MAX_VIDEO_QUEUE_FRAMES: usize = 2;

/// Maximum concurrent inbound media substreams accepted per peer per lane.
const MAX_INBOUND_STREAMS_PER_PEER_LANE: usize = 8;

fn max_outbound_queue_for_lane(lane: MediaLane) -> usize {
    match lane {
        MediaLane::Audio => MAX_AUDIO_QUEUE_FRAMES,
        MediaLane::Video => MAX_VIDEO_QUEUE_FRAMES,
    }
}

// ============================================================================
// Decoupled RwLock Media Key & Authorized-Device Cache
// ============================================================================

#[derive(Default)]
struct MediaKeyCacheInner {
    key_rings: HashMap<ConversationId, ConversationKeyRing>,
    device_users: HashMap<PeerId, UserId>,
}

/// Read-optimized cache of conversation symmetric key rings and authorized device mappings.
///
/// Allows the independent Audio and Video event loops to encrypt, decrypt, and authorize
/// real-time frames under a fast `RwLock` read lock without ever blocking on `Mutex<LocalStore>`
/// or synchronous `FileStorage::save()` disk writes.
#[derive(Clone, Default)]
pub struct MediaKeyCache {
    inner: Arc<RwLock<MediaKeyCacheInner>>,
}

impl MediaKeyCache {
    pub fn from_store(store: &LocalStore) -> Self {
        let cache = Self::default();
        cache.sync_from_store(store);
        cache
    }

    /// Refresh cached conversation key rings and authorized `PeerId -> UserId` mappings
    /// from `LocalStore` (called only on control-plane key/identity mutations).
    pub fn sync_from_store(&self, store: &LocalStore) {
        let key_rings: HashMap<ConversationId, ConversationKeyRing> =
            store.all_conversation_keys().into_iter().collect();
        let device_users: HashMap<PeerId, UserId> =
            store.all_authorized_device_users().into_iter().collect();

        let mut guard = self.inner.write().unwrap();
        guard.key_rings = key_rings;
        guard.device_users = device_users;
    }

    pub fn user_id_for_device(&self, peer_id: &PeerId) -> Option<UserId> {
        self.inner.read().unwrap().device_users.get(peer_id).cloned()
    }

    pub fn encrypt_frame(
        &self,
        conversation_id: &ConversationId,
        plaintext: &[u8],
        aad: &[u8],
    ) -> Option<Result<(u64, ContentHash, [u8; 12], [u8; 16], Vec<u8>), String>> {
        let key = {
            let guard = self.inner.read().unwrap();
            guard
                .key_rings
                .get(conversation_id)
                .and_then(|ring| ring.active())
                .cloned()?
        };
        Some(
            key.encrypt_with_aad(plaintext, aad)
                .map(|(nonce, salt, ct)| (key.epoch, key.key_id, nonce, salt, ct))
                .map_err(|e| e.to_string()),
        )
    }

    pub fn decrypt_frame(
        &self,
        conversation_id: &ConversationId,
        key_id: &ContentHash,
        nonce: &[u8; 12],
        salt: &[u8; 16],
        ciphertext: &[u8],
        aad: &[u8],
    ) -> Result<Vec<u8>, String> {
        let key = {
            let guard = self.inner.read().unwrap();
            let ring = guard
                .key_rings
                .get(conversation_id)
                .ok_or_else(|| format!("missing conversation key ring for {conversation_id}"))?;
            ring.get(key_id)
                .cloned()
                .ok_or_else(|| format!("missing conversation key {}", key_id.short()))?
        };
        key.decrypt_with_aad(nonce, salt, ciphertext, aad)
            .map_err(|e| e.to_string())
    }
}

// ============================================================================
// Cross-Platform Bounded Drop-Oldest Async Frame Queue
// ============================================================================

struct DropOldestInner {
    cap: usize,
    queue: VecDeque<Vec<u8>>,
    closed: bool,
    waker: Option<Waker>,
}

struct DropOldestSender {
    inner: Arc<Mutex<DropOldestInner>>,
}

struct DropOldestReceiver {
    inner: Arc<Mutex<DropOldestInner>>,
}

fn drop_oldest_channel(cap: usize) -> (DropOldestSender, DropOldestReceiver) {
    let inner = Arc::new(Mutex::new(DropOldestInner {
        cap: cap.max(1),
        queue: VecDeque::with_capacity(cap.max(1) + 1),
        closed: false,
        waker: None,
    }));
    (
        DropOldestSender {
            inner: inner.clone(),
        },
        DropOldestReceiver { inner },
    )
}

impl DropOldestSender {
    fn send(&self, frame: Vec<u8>) -> bool {
        let mut guard = self.inner.lock().unwrap();
        if guard.closed {
            return false;
        }
        while guard.queue.len() >= guard.cap {
            guard.queue.pop_front();
        }
        guard.queue.push_back(frame);
        if let Some(w) = guard.waker.take() {
            w.wake();
        }
        true
    }

    fn close(&self) {
        let mut guard = self.inner.lock().unwrap();
        guard.closed = true;
        guard.queue.clear();
        if let Some(w) = guard.waker.take() {
            w.wake();
        }
    }
}

impl Drop for DropOldestSender {
    fn drop(&mut self) {
        self.close();
    }
}

impl DropOldestReceiver {
    async fn recv(&mut self) -> Option<Vec<u8>> {
        future::poll_fn(|cx| {
            let mut guard = self.inner.lock().unwrap();
            if let Some(frame) = guard.queue.pop_front() {
                return Poll::Ready(Some(frame));
            }
            if guard.closed {
                return Poll::Ready(None);
            }
            guard.waker = Some(cx.waker().clone());
            Poll::Pending
        })
        .await
    }
}

impl Drop for DropOldestReceiver {
    fn drop(&mut self) {
        let mut guard = self.inner.lock().unwrap();
        guard.closed = true;
        guard.queue.clear();
    }
}

// ============================================================================
// Off-Loop Inbound Video JPEG Decoder (Per-Sender Latest-Frame-Wins)
// ============================================================================

pub(crate) struct PendingVideoDecode {
    pub conversation_id: ConversationId,
    pub origin_peer: PeerId,
    pub sender_uid: UserId,
    pub was_relayed: bool,
    pub jpeg_bytes: Vec<u8>,
}

fn install_decoded_video_frame(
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
        if let Some(session) = &mut calls_guard.active_session {
            if session.conversation_id == conversation_id {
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

// ============================================================================
// Independent Audio & Video Media Plane Loops
// ============================================================================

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

/// Cloneable handle to the independent Audio and Video media event loops.
///
/// Audio and video frames dispatched through this handle bypass the control-plane sync engine
/// completely, running on dedicated per-lane async loops and per-peer stream reader/writer tasks.
#[derive(Clone)]
pub(crate) struct MediaPlaneHandle {
    audio_outbound_tx: UnboundedSender<OutboundMediaPacket>,
    video_outbound_tx: UnboundedSender<OutboundMediaPacket>,
    audio_control_tx: UnboundedSender<LaneControl>,
    video_control_tx: UnboundedSender<LaneControl>,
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

    pub(crate) fn send_packet(
        &self,
        conversation_id: ConversationId,
        media_kind: EncryptedMediaKind,
        payload: Vec<u8>,
    ) {
        match media_kind.lane() {
            MediaLane::Audio => {
                let _ = self.audio_outbound_tx.unbounded_send(OutboundMediaPacket {
                    conversation_id,
                    media_kind,
                    payload,
                });
            }
            MediaLane::Video => {
                let _ = self.video_outbound_tx.unbounded_send(OutboundMediaPacket {
                    conversation_id,
                    media_kind,
                    payload,
                });
            }
        }
    }

    /// Route a legacy `SyncRequest::EncryptedMediaPacket` frame directly into the matching lane loop.
    pub(crate) fn inject_legacy_frame(&self, from_peer: PeerId, frame: MediaFrameWire) {
        let tx = match frame.lane() {
            MediaLane::Audio => &self.audio_control_tx,
            MediaLane::Video => &self.video_control_tx,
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
    }

    pub(crate) fn clear_conversation(&self, conversation_id: &ConversationId) {
        let _ = self
            .audio_control_tx
            .unbounded_send(LaneControl::ClearConversation(conversation_id.clone()));
        let _ = self
            .video_control_tx
            .unbounded_send(LaneControl::ClearConversation(conversation_id.clone()));
    }

    pub(crate) fn shutdown(&self) {
        let _ = self.audio_control_tx.unbounded_send(LaneControl::Shutdown);
        let _ = self.video_control_tx.unbounded_send(LaneControl::Shutdown);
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

/// Spawn the independent Audio event loop, independent Video event loop, and off-loop
/// inbound video JPEG decoder worker.
pub(crate) fn spawn_media_plane(
    deps: MediaPlaneDeps,
    transport: Arc<dyn NetworkHandle>,
    audio_lifecycle_rx: UnboundedReceiver<MediaStreamLifecycle>,
    video_lifecycle_rx: UnboundedReceiver<MediaStreamLifecycle>,
) -> MediaPlaneHandle {
    let (audio_outbound_tx, audio_outbound_rx) = mpsc::unbounded();
    let (video_outbound_tx, video_outbound_rx) = mpsc::unbounded();
    let (audio_control_tx, audio_control_rx) = mpsc::unbounded();
    let (video_control_tx, video_control_rx) = mpsc::unbounded();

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
        deps,
        transport,
        video_outbound_rx,
        video_lifecycle_rx,
        video_control_tx.clone(),
        video_control_rx,
        Some(video_decoder.clone()),
    ));

    MediaPlaneHandle {
        audio_outbound_tx,
        video_outbound_tx,
        audio_control_tx,
        video_control_tx,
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
        if let Ok(frame) = MediaFrameWire::decode_binary(&payload) {
            if frame.lane() == expected_lane && inbound_tx.unbounded_send((peer_id, frame)).is_err()
            {
                break;
            }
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

    let (targets, sequence) = {
        let mut calls = deps.calls.lock().unwrap();
        let targets: Vec<PeerId> = calls
            .participants_for(&pkt.conversation_id)
            .into_iter()
            .map(|p| p.device_peer_id)
            .filter(|pid| *pid != local_peer && connected_snapshot.contains(pid))
            .collect();
        let seq = if let Some(session) = &mut calls.active_session {
            if session.conversation_id == pkt.conversation_id {
                match pkt.media_kind {
                    EncryptedMediaKind::AudioMulaw { .. } => {
                        session.audio_seq = session.audio_seq.wrapping_add(1);
                        if !targets.is_empty() {
                            session.tx_audio_packets = session.tx_audio_packets.saturating_add(1);
                        }
                        session.audio_seq
                    }
                    EncryptedMediaKind::VideoRgb { .. } | EncryptedMediaKind::VideoJpeg { .. } => {
                        session.video_seq = session.video_seq.wrapping_add(1);
                        if !targets.is_empty() {
                            session.tx_video_frames = session.tx_video_frames.saturating_add(1);
                        }
                        session.video_seq
                    }
                }
            } else {
                0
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
            // One-time fallback if a conversation key was created outside `join_call`.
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

    // 1. Loop-free O(1) deduplication & video freshness check (local to this lane loop).
    let decision = media_router.accept_and_order(
        &frame.conversation_id,
        frame.origin_peer_id,
        frame.lane(),
        frame.sequence,
    );
    if decision != PacketOrderDecision::Accept {
        return;
    }

    // 2. Inspect call roster & compute topology-aware relay targets.
    let connected_snapshot: HashSet<PeerId> = deps.connected_peers.lock().unwrap().clone();
    let (in_this_call, origin_authorized, relay_targets, roster_uid) = {
        let calls = deps.calls.lock().unwrap();
        let in_call = calls.active_conversation_id().as_ref() == Some(&frame.conversation_id);
        let roster = calls.participants_for(&frame.conversation_id);
        let roster_uid = calls.participant_user_id(&frame.conversation_id, &frame.origin_peer_id);
        let origin_in_roster = roster_uid.is_some();
        let targets = if origin_in_roster && frame.hop_count < frame.max_hops {
            MediaRelayRouter::select_relay_targets(
                frame.origin_peer_id,
                from_peer,
                local_peer,
                frame.hop_count,
                frame.max_hops,
                &connected_snapshot,
                &roster,
            )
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
        if let Some(session) = &mut calls.active_session {
            if session.conversation_id == frame.conversation_id {
                session.relayed_tx_packets = session
                    .relayed_tx_packets
                    .saturating_add(relay_targets.len() as u64);
            }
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
            let rms = if pcm.is_empty() {
                0.0f32
            } else {
                (pcm.iter().map(|s| s * s).sum::<f32>() / pcm.len() as f32).sqrt()
            };
            let db = if rms > 1e-6 {
                20.0 * rms.log10()
            } else {
                -96.0
            };
            let level = (((db + 60.0) / 60.0).clamp(0.0, 1.0) * 100.0).round() as u8;
            let speaking = level >= 15;

            deps.audio_mixer
                .lock()
                .unwrap()
                .push_peer_audio_sequenced(origin_peer, frame.sequence, &pcm, sample_rate_hz);

            {
                let mut calls = deps.calls.lock().unwrap();
                if let Some(session) = &mut calls.active_session {
                    if session.conversation_id == conversation_id {
                        session.rx_audio_packets = session.rx_audio_packets.saturating_add(1);
                        if was_relayed {
                            session.relayed_rx_packets =
                                session.relayed_rx_packets.saturating_add(1);
                        }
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
        EncryptedMediaKind::VideoJpeg { .. } => {
            if let Some(decoder) = video_decoder {
                decoder.submit(PendingVideoDecode {
                    conversation_id,
                    origin_peer,
                    sender_uid,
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
                    was_relayed,
                    video_frame,
                );
            }
        }
        EncryptedMediaKind::VideoRgb { width, height } => {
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
