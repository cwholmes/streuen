use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};

use libp2p::PeerId;
use serde::{Deserialize, Serialize};
use streuen_storage::{ChannelKind, ContentHash, ConversationId, LocalStore, UserId, now_ms};

/// Default maximum relay hops for peer-forwarded call media packets (`0` = direct only).
pub const DEFAULT_MEDIA_MAX_HOPS: u8 = 2;

/// Maximum binary media frame payload size accepted over persistent media streams (2 MiB).
pub const MAX_MEDIA_WIRE_FRAME_BYTES: usize = 2 * 1024 * 1024;

/// Binary framing format version for `/streuen/media-audio/0.1.0` and `/streuen/media-video/0.1.0`.
const MEDIA_WIRE_VERSION: u8 = 1;

/// Independent transport lane separating voice from video to eliminate head-of-line blocking.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MediaLane {
    Audio,
    Video,
}

/// Wire-level call signaling action sent between channel peers over `/streuen/sync/0.1.0`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CallSignalAction {
    Join {
        muted: bool,
        deafened: bool,
        video_enabled: bool,
        /// Subset of call peers this device is directly connected to (enables topology-aware relaying).
        #[serde(default)]
        direct_peers: Vec<PeerId>,
    },
    Leave,
    StateUpdate {
        muted: bool,
        deafened: bool,
        video_enabled: bool,
        speaking: bool,
        audio_level: u8,
        /// Updated subset of call peers this device is directly connected to.
        #[serde(default)]
        direct_peers: Vec<PeerId>,
    },
    QueryState,
    /// Relayed call roster synchronization pushed by an intermediate call member so NAT-blocked
    /// participants discover peers reachable via relay hops.
    RosterSync {
        participants: Vec<CallParticipantWire>,
    },
}

/// Media payload descriptor for an E2EE `MediaFrameWire` / `EncryptedMediaPacket`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EncryptedMediaKind {
    /// 8-bit G.711 μ-law compressed mono voice audio at `sample_rate_hz`.
    AudioMulaw { sample_rate_hz: u32 },
    /// Compact RGB24 video frame (`width * height * 3` bytes) for low-latency P2P preview.
    VideoRgb { width: u16, height: u16 },
    /// JPEG-compressed RGB video frame for crisp, bandwidth-efficient P2P video calls.
    VideoJpeg { width: u16, height: u16 },
}

impl EncryptedMediaKind {
    pub fn lane(&self) -> MediaLane {
        match self {
            Self::AudioMulaw { .. } => MediaLane::Audio,
            Self::VideoRgb { .. } | Self::VideoJpeg { .. } => MediaLane::Video,
        }
    }
}

/// Binary-framed, end-to-end encrypted real-time media packet transmitted over persistent
/// `/streuen/media-audio/0.1.0` and `/streuen/media-video/0.1.0` substreams.
///
/// The ciphertext is authenticated with AES-256-GCM + HKDF-SHA512 using AAD bound to
/// `(conversation_id, origin_peer_id, media_kind, sequence)`. Intermediate call members
/// forwarding the frame increment `hop_count` without decrypting or re-encoding `ciphertext`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaFrameWire {
    pub conversation_id: ConversationId,
    /// Original authoring device PeerId (bound into AES-256-GCM AAD).
    pub origin_peer_id: PeerId,
    /// Relay hops traversed so far (`0` = direct from origin).
    pub hop_count: u8,
    /// Maximum relay hops permitted (`DEFAULT_MEDIA_MAX_HOPS` = 2).
    pub max_hops: u8,
    pub media_kind: EncryptedMediaKind,
    pub sequence: u64,
    pub epoch: u64,
    pub key_id: ContentHash,
    pub nonce: [u8; 12],
    pub salt: [u8; 16],
    pub ciphertext: Vec<u8>,
}

impl MediaFrameWire {
    pub fn lane(&self) -> MediaLane {
        self.media_kind.lane()
    }

    /// Encode this frame into a compact big-endian binary payload (without outer length prefix).
    pub fn encode_binary(&self) -> Result<Vec<u8>, String> {
        let conv_bytes = self.conversation_id.as_str().as_bytes();
        let peer_bytes = self.origin_peer_id.to_bytes();
        if conv_bytes.len() > u16::MAX as usize || peer_bytes.len() > u16::MAX as usize {
            return Err("media frame header field too large".to_string());
        }
        if self.ciphertext.len() > MAX_MEDIA_WIRE_FRAME_BYTES {
            return Err("media frame ciphertext exceeds maximum size".to_string());
        }

        let mut buf = Vec::with_capacity(
            1 + 5 + 2 + 16 + 32 + 12 + 16 + 2 + conv_bytes.len() + 2 + peer_bytes.len() + 4
                + self.ciphertext.len(),
        );
        buf.push(MEDIA_WIRE_VERSION);
        match self.media_kind {
            EncryptedMediaKind::AudioMulaw { sample_rate_hz } => {
                buf.push(0u8);
                buf.extend_from_slice(&sample_rate_hz.to_be_bytes());
            }
            EncryptedMediaKind::VideoRgb { width, height } => {
                buf.push(1u8);
                buf.extend_from_slice(&width.to_be_bytes());
                buf.extend_from_slice(&height.to_be_bytes());
            }
            EncryptedMediaKind::VideoJpeg { width, height } => {
                buf.push(2u8);
                buf.extend_from_slice(&width.to_be_bytes());
                buf.extend_from_slice(&height.to_be_bytes());
            }
        }
        buf.push(self.hop_count);
        buf.push(self.max_hops);
        buf.extend_from_slice(&self.sequence.to_be_bytes());
        buf.extend_from_slice(&self.epoch.to_be_bytes());
        buf.extend_from_slice(self.key_id.as_bytes());
        buf.extend_from_slice(&self.nonce);
        buf.extend_from_slice(&self.salt);
        buf.extend_from_slice(&(conv_bytes.len() as u16).to_be_bytes());
        buf.extend_from_slice(conv_bytes);
        buf.extend_from_slice(&(peer_bytes.len() as u16).to_be_bytes());
        buf.extend_from_slice(&peer_bytes);
        buf.extend_from_slice(&(self.ciphertext.len() as u32).to_be_bytes());
        buf.extend_from_slice(&self.ciphertext);
        Ok(buf)
    }

    /// Decode a compact binary payload produced by `encode_binary`.
    pub fn decode_binary(data: &[u8]) -> Result<Self, String> {
        let mut cursor = 0usize;
        let read_exact = |cur: &mut usize, n: usize| -> Result<&[u8], String> {
            if cur.saturating_add(n) > data.len() {
                return Err("truncated media frame".to_string());
            }
            let slice = &data[*cur..*cur + n];
            *cur += n;
            Ok(slice)
        };

        let ver = read_exact(&mut cursor, 1)?[0];
        if ver != MEDIA_WIRE_VERSION {
            return Err(format!("unsupported media wire version {ver}"));
        }
        let kind_tag = read_exact(&mut cursor, 1)?[0];
        let media_kind = match kind_tag {
            0 => {
                let sr = u32::from_be_bytes(read_exact(&mut cursor, 4)?.try_into().unwrap());
                EncryptedMediaKind::AudioMulaw { sample_rate_hz: sr }
            }
            1 => {
                let width = u16::from_be_bytes(read_exact(&mut cursor, 2)?.try_into().unwrap());
                let height = u16::from_be_bytes(read_exact(&mut cursor, 2)?.try_into().unwrap());
                EncryptedMediaKind::VideoRgb { width, height }
            }
            2 => {
                let width = u16::from_be_bytes(read_exact(&mut cursor, 2)?.try_into().unwrap());
                let height = u16::from_be_bytes(read_exact(&mut cursor, 2)?.try_into().unwrap());
                EncryptedMediaKind::VideoJpeg { width, height }
            }
            other => return Err(format!("unknown media kind tag {other}")),
        };
        let hop_count = read_exact(&mut cursor, 1)?[0];
        let max_hops = read_exact(&mut cursor, 1)?[0];
        let sequence = u64::from_be_bytes(read_exact(&mut cursor, 8)?.try_into().unwrap());
        let epoch = u64::from_be_bytes(read_exact(&mut cursor, 8)?.try_into().unwrap());
        let key_id = ContentHash::from_bytes(read_exact(&mut cursor, 32)?.try_into().unwrap());
        let nonce: [u8; 12] = read_exact(&mut cursor, 12)?.try_into().unwrap();
        let salt: [u8; 16] = read_exact(&mut cursor, 16)?.try_into().unwrap();

        let conv_len = u16::from_be_bytes(read_exact(&mut cursor, 2)?.try_into().unwrap()) as usize;
        let conv_str = std::str::from_utf8(read_exact(&mut cursor, conv_len)?)
            .map_err(|_| "invalid utf8 conversation_id".to_string())?;
        let conversation_id = ConversationId::from(conv_str.to_string());

        let peer_len = u16::from_be_bytes(read_exact(&mut cursor, 2)?.try_into().unwrap()) as usize;
        let origin_peer_id = PeerId::from_bytes(read_exact(&mut cursor, peer_len)?)
            .map_err(|_| "invalid origin_peer_id".to_string())?;

        let ct_len = u32::from_be_bytes(read_exact(&mut cursor, 4)?.try_into().unwrap()) as usize;
        if ct_len > MAX_MEDIA_WIRE_FRAME_BYTES {
            return Err("media frame ciphertext exceeds limit".to_string());
        }
        let ciphertext = read_exact(&mut cursor, ct_len)?.to_vec();

        Ok(Self {
            conversation_id,
            origin_peer_id,
            hop_count,
            max_hops,
            media_kind,
            sequence,
            epoch,
            key_id,
            nonce,
            salt,
            ciphertext,
        })
    }
}

/// Wire-serializable snapshot of an active call participant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallParticipantWire {
    pub user_id: UserId,
    pub device_peer_id: PeerId,
    pub display_name: String,
    pub muted: bool,
    pub deafened: bool,
    pub video_enabled: bool,
    pub speaking: bool,
    pub audio_level: u8,
    pub joined_at_ms: u64,
    /// Call peers directly connected to this participant (used to avoid redundant relaying).
    #[serde(default)]
    pub direct_peers: Vec<PeerId>,
}

/// Live participant inside a voice or video channel call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallParticipant {
    pub user_id: UserId,
    pub device_peer_id: PeerId,
    pub display_name: String,
    pub muted: bool,
    pub deafened: bool,
    pub video_enabled: bool,
    pub speaking: bool,
    pub audio_level: u8,
    pub joined_at_ms: u64,
    pub last_seen_ms: u64,
    pub direct_peers: Vec<PeerId>,
}

impl From<CallParticipant> for CallParticipantWire {
    fn from(p: CallParticipant) -> Self {
        Self {
            user_id: p.user_id,
            device_peer_id: p.device_peer_id,
            display_name: p.display_name,
            muted: p.muted,
            deafened: p.deafened,
            video_enabled: p.video_enabled,
            speaking: p.speaking,
            audio_level: p.audio_level,
            joined_at_ms: p.joined_at_ms,
            direct_peers: p.direct_peers,
        }
    }
}

impl From<CallParticipantWire> for CallParticipant {
    fn from(w: CallParticipantWire) -> Self {
        Self {
            user_id: w.user_id,
            device_peer_id: w.device_peer_id,
            display_name: w.display_name,
            muted: w.muted,
            deafened: w.deafened,
            video_enabled: w.video_enabled,
            speaking: w.speaking,
            audio_level: w.audio_level,
            joined_at_ms: w.joined_at_ms,
            last_seen_ms: now_ms(),
            direct_peers: w.direct_peers,
        }
    }
}

/// Decoded RGB24 video frame ready for terminal half-block, GPUI `RenderImage`, or browser `<canvas>` rendering.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoFrame {
    pub width: u16,
    pub height: u16,
    /// `width * height * 3` tightly packed RGB888 bytes.
    pub rgb: Vec<u8>,
}

impl VideoFrame {
    pub fn pixel(&self, x: u16, y: u16) -> (u8, u8, u8) {
        let w = self.width as usize;
        let h = self.height as usize;
        if w == 0 || h == 0 {
            return (0, 0, 0);
        }
        let cx = (x as usize).min(w - 1);
        let cy = (y as usize).min(h - 1);
        let idx = (cy * w + cx) * 3;
        if idx + 2 < self.rgb.len() {
            (self.rgb[idx], self.rgb[idx + 1], self.rgb[idx + 2])
        } else {
            (0, 0, 0)
        }
    }

    pub fn is_valid(&self) -> bool {
        self.width > 0
            && self.height > 0
            && self.rgb.len() == (self.width as usize) * (self.height as usize) * 3
    }
}

/// Immutable snapshot of the local node's active call session for UI rendering.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveCallSnapshot {
    pub conversation_id: ConversationId,
    pub channel_name: String,
    pub channel_kind: ChannelKind,
    pub local_muted: bool,
    pub local_deafened: bool,
    pub local_video_enabled: bool,
    pub local_speaking: bool,
    pub local_audio_level: u8,
    pub participants: Vec<CallParticipant>,
    pub local_video_frame: Option<VideoFrame>,
    pub remote_video_frames: BTreeMap<UserId, VideoFrame>,
    pub audio_engine_status: String,
    pub video_engine_status: String,
    pub tx_audio_packets: u64,
    pub rx_audio_packets: u64,
    pub tx_video_frames: u64,
    pub rx_video_frames: u64,
    /// Encrypted packets forwarded by this node on behalf of other call members.
    pub relayed_tx_packets: u64,
    /// Encrypted packets received via an intermediate call-member relay (`hop_count > 0`).
    pub relayed_rx_packets: u64,
}

/// Local active call session metadata stored inside `CallRegistry`.
#[derive(Clone, Debug)]
pub struct LocalCallSession {
    pub conversation_id: ConversationId,
    pub channel_name: String,
    pub channel_kind: ChannelKind,
    pub muted: bool,
    pub deafened: bool,
    pub video_enabled: bool,
    pub speaking: bool,
    pub audio_level: u8,
    pub audio_engine_status: String,
    pub video_engine_status: String,
    pub local_video_frame: Option<VideoFrame>,
    pub remote_video_frames: BTreeMap<UserId, VideoFrame>,
    pub tx_audio_packets: u64,
    pub rx_audio_packets: u64,
    pub tx_video_frames: u64,
    pub rx_video_frames: u64,
    pub relayed_tx_packets: u64,
    pub relayed_rx_packets: u64,
    pub audio_seq: u64,
    pub video_seq: u64,
    /// Monotonic generation counter incremented whenever `local_video_frame` changes.
    pub local_video_gen: u64,
    /// Per-user monotonic generation counters incremented whenever `remote_video_frames[uid]` changes.
    pub remote_video_gens: BTreeMap<UserId, u64>,
}

/// Outcome of inspecting an inbound media packet's sequence number against the sliding dedup window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PacketOrderDecision {
    /// Fresh packet that should be processed and (if eligible) relayed.
    Accept,
    /// Already seen via direct or alternate relay path — drop to prevent loops & double playback.
    Duplicate,
    /// Out-of-order video frame older than the latest displayed frame — drop to prevent flicker.
    StaleVideo,
}

/// O(1) 128-packet sliding deduplication and sequence tracker for one `(conversation, origin, lane)`.
#[derive(Clone, Copy, Debug, Default)]
struct SequenceWindow {
    initialized: bool,
    highest_seq: u64,
    /// Bit `i` (for `0 <= i < 128`) marks whether `highest_seq - i` has been seen.
    seen_mask: u128,
}

impl SequenceWindow {
    fn check_and_mark(&mut self, seq: u64, lane: MediaLane) -> PacketOrderDecision {
        if !self.initialized {
            self.initialized = true;
            self.highest_seq = seq;
            self.seen_mask = 1;
            return PacketOrderDecision::Accept;
        }

        if seq > self.highest_seq {
            let diff = seq - self.highest_seq;
            self.seen_mask = if diff >= 128 {
                1
            } else {
                (self.seen_mask << diff) | 1
            };
            self.highest_seq = seq;
            return PacketOrderDecision::Accept;
        }

        let age = self.highest_seq - seq;
        // Handle sender restart/sequence reset if jump is large (> 2000 packets behind).
        if age > 2000 {
            self.highest_seq = seq;
            self.seen_mask = 1;
            return PacketOrderDecision::Accept;
        }

        if age >= 128 {
            return PacketOrderDecision::Duplicate;
        }

        let bit = 1u128 << age;
        if (self.seen_mask & bit) != 0 {
            return PacketOrderDecision::Duplicate;
        }
        self.seen_mask |= bit;

        // Video frames are independent keyframes (JPEG/RGB): never overwrite a newer frame with a late one.
        if lane == MediaLane::Video {
            PacketOrderDecision::StaleVideo
        } else {
            PacketOrderDecision::Accept
        }
    }
}

/// Loop-free deduplication and topology-aware relay router for peer-relayed encrypted call media.
#[derive(Default)]
pub struct MediaRelayRouter {
    windows: HashMap<(ConversationId, PeerId, MediaLane), SequenceWindow>,
}

impl MediaRelayRouter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Check deduplication and ordering for `(conversation_id, origin_peer_id, lane, sequence)`.
    pub fn accept_and_order(
        &mut self,
        conversation_id: &ConversationId,
        origin_peer_id: PeerId,
        lane: MediaLane,
        sequence: u64,
    ) -> PacketOrderDecision {
        self.windows
            .entry((conversation_id.clone(), origin_peer_id, lane))
            .or_default()
            .check_and_mark(sequence, lane)
    }

    /// Remove all tracking state for a peer (e.g., when they leave a call or disconnect).
    pub fn remove_peer(&mut self, peer_id: &PeerId) {
        self.windows.retain(|(_, origin, _), _| origin != peer_id);
    }

    /// Clear state for an ended call.
    pub fn clear_conversation(&mut self, conversation_id: &ConversationId) {
        self.windows.retain(|(cid, _, _), _| cid != conversation_id);
    }

    /// Compute connected call peers that should receive a relayed copy of an encrypted packet.
    ///
    /// Topology-aware filtering avoids redundant relaying when `origin_peer_id` and a candidate
    /// target are already known to share a direct link (`direct_peers`).
    pub fn select_relay_targets(
        origin_peer_id: PeerId,
        from_peer: PeerId,
        local_peer: PeerId,
        hop_count: u8,
        max_hops: u8,
        connected_peers: &HashSet<PeerId>,
        roster: &[CallParticipant],
    ) -> Vec<PeerId> {
        if hop_count >= max_hops {
            return Vec::new();
        }

        let origin_direct: HashSet<PeerId> = roster
            .iter()
            .find(|p| p.device_peer_id == origin_peer_id)
            .map(|p| p.direct_peers.iter().copied().collect())
            .unwrap_or_default();

        roster
            .iter()
            .filter_map(|candidate| {
                let pid = candidate.device_peer_id;
                if pid == local_peer || pid == origin_peer_id || pid == from_peer {
                    return None;
                }
                if !connected_peers.contains(&pid) {
                    return None;
                }
                // Skip if origin and candidate already maintain a direct connection.
                if origin_direct.contains(&pid) || candidate.direct_peers.contains(&origin_peer_id)
                {
                    return None;
                }
                Some(pid)
            })
            .collect()
    }
}

/// Thread-safe call roster and active call session state shared between `ChatApp`,
/// the background libp2p swarm loop, and the media capture/playback engine.
#[derive(Default)]
pub struct CallRegistry {
    pub active_session: Option<LocalCallSession>,
    /// All known call participants across every voice/video channel, keyed by `(ConversationId, PeerId)`.
    pub rosters: BTreeMap<ConversationId, HashMap<PeerId, CallParticipant>>,
}

impl CallRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn upsert_participant(
        &mut self,
        conversation_id: &ConversationId,
        participant: CallParticipant,
    ) {
        self.rosters
            .entry(conversation_id.clone())
            .or_default()
            .insert(participant.device_peer_id, participant);
    }

    pub fn remove_participant(
        &mut self,
        conversation_id: &ConversationId,
        device_peer_id: &PeerId,
    ) -> bool {
        let mut removed = false;
        let mut remove_conv = false;
        if let Some(map) = self.rosters.get_mut(conversation_id) {
            if let Some(prev) = map.remove(device_peer_id) {
                removed = true;
                if let Some(session) = &mut self.active_session {
                    if &session.conversation_id == conversation_id {
                        let still_present = map.values().any(|p| p.user_id == prev.user_id);
                        if !still_present {
                            session.remote_video_frames.remove(&prev.user_id);
                            session.remote_video_gens.remove(&prev.user_id);
                        }
                    }
                }
            }
            if map.is_empty() {
                remove_conv = true;
            }
        }
        if remove_conv {
            self.rosters.remove(conversation_id);
        }
        removed
    }

    /// Remove a disconnected peer from every channel call roster. Returns affected channel IDs.
    pub fn remove_peer_everywhere(&mut self, device_peer_id: &PeerId) -> Vec<ConversationId> {
        let mut affected = Vec::new();
        let conv_ids: Vec<ConversationId> = self.rosters.keys().cloned().collect();
        for cid in conv_ids {
            if self.remove_participant(&cid, device_peer_id) {
                affected.push(cid);
            }
        }
        affected
    }

    pub fn participants_for(&self, conversation_id: &ConversationId) -> Vec<CallParticipant> {
        let mut list: Vec<CallParticipant> = self
            .rosters
            .get(conversation_id)
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default();
        list.sort_by(|a, b| {
            a.joined_at_ms
                .cmp(&b.joined_at_ms)
                .then_with(|| a.display_name.to_lowercase().cmp(&b.display_name.to_lowercase()))
        });
        list
    }

    pub fn participant_user_id(
        &self,
        conversation_id: &ConversationId,
        device_peer_id: &PeerId,
    ) -> Option<UserId> {
        self.rosters
            .get(conversation_id)
            .and_then(|m| m.get(device_peer_id))
            .map(|p| p.user_id.clone())
    }

    pub fn all_call_counts(&self) -> BTreeMap<ConversationId, usize> {
        self.rosters
            .iter()
            .filter(|(_, m)| !m.is_empty())
            .map(|(cid, m)| (cid.clone(), m.len()))
            .collect()
    }

    pub fn snapshot(&self) -> Option<ActiveCallSnapshot> {
        let session = self.active_session.as_ref()?;
        Some(ActiveCallSnapshot {
            conversation_id: session.conversation_id.clone(),
            channel_name: session.channel_name.clone(),
            channel_kind: session.channel_kind,
            local_muted: session.muted,
            local_deafened: session.deafened,
            local_video_enabled: session.video_enabled,
            local_speaking: session.speaking,
            local_audio_level: session.audio_level,
            participants: self.participants_for(&session.conversation_id),
            local_video_frame: session.local_video_frame.clone(),
            remote_video_frames: session.remote_video_frames.clone(),
            audio_engine_status: session.audio_engine_status.clone(),
            video_engine_status: session.video_engine_status.clone(),
            tx_audio_packets: session.tx_audio_packets,
            rx_audio_packets: session.rx_audio_packets,
            tx_video_frames: session.tx_video_frames,
            rx_video_frames: session.rx_video_frames,
            relayed_tx_packets: session.relayed_tx_packets,
            relayed_rx_packets: session.relayed_rx_packets,
        })
    }

    /// Lightweight snapshot of the active call WITHOUT cloning large RGB video frame buffers,
    /// paired with `(local_video_gen, remote_video_gens)` so UIs only fetch changed frames.
    pub fn snapshot_without_frames(
        &self,
    ) -> Option<(ActiveCallSnapshot, u64, BTreeMap<UserId, u64>)> {
        let session = self.active_session.as_ref()?;
        let snap = ActiveCallSnapshot {
            conversation_id: session.conversation_id.clone(),
            channel_name: session.channel_name.clone(),
            channel_kind: session.channel_kind,
            local_muted: session.muted,
            local_deafened: session.deafened,
            local_video_enabled: session.video_enabled,
            local_speaking: session.speaking,
            local_audio_level: session.audio_level,
            participants: self.participants_for(&session.conversation_id),
            local_video_frame: None,
            remote_video_frames: BTreeMap::new(),
            audio_engine_status: session.audio_engine_status.clone(),
            video_engine_status: session.video_engine_status.clone(),
            tx_audio_packets: session.tx_audio_packets,
            rx_audio_packets: session.rx_audio_packets,
            tx_video_frames: session.tx_video_frames,
            rx_video_frames: session.rx_video_frames,
            relayed_tx_packets: session.relayed_tx_packets,
            relayed_rx_packets: session.relayed_rx_packets,
        };
        Some((
            snap,
            session.local_video_gen,
            session.remote_video_gens.clone(),
        ))
    }

    pub fn local_video_frame(&self) -> Option<VideoFrame> {
        self.active_session
            .as_ref()
            .and_then(|s| s.local_video_frame.clone())
    }

    pub fn remote_video_frame(&self, user_id: &UserId) -> Option<VideoFrame> {
        self.active_session
            .as_ref()
            .and_then(|s| s.remote_video_frames.get(user_id).cloned())
    }

    pub fn active_conversation_id(&self) -> Option<ConversationId> {
        self.active_session
            .as_ref()
            .map(|s| s.conversation_id.clone())
    }
}

/// Thread-safe, read-only handle to active call state, video frames, and participant display names.
///
/// Designed to be shared with out-of-band call window UIs (e.g., popped-out windows from
/// `streuen-chat-cli` or `streuen-chat-gui`) without holding a reference to `ChatApp` or locking
/// `LocalStore` on the 60 Hz video frame polling hot path.
#[derive(Clone)]
pub struct CallReadHandle {
    local_user_id: UserId,
    calls: Arc<Mutex<CallRegistry>>,
    store: Arc<Mutex<LocalStore>>,
}

impl CallReadHandle {
    pub(crate) fn new(
        local_user_id: UserId,
        calls: Arc<Mutex<CallRegistry>>,
        store: Arc<Mutex<LocalStore>>,
    ) -> Self {
        Self {
            local_user_id,
            calls,
            store,
        }
    }

    pub fn local_user_id(&self) -> UserId {
        self.local_user_id.clone()
    }

    /// Lightweight snapshot of active call metadata without cloning RGB buffers, paired with
    /// `(local_video_gen, remote_video_gens)`. Locks only `CallRegistry`.
    pub fn active_call_light(&self) -> Option<(ActiveCallSnapshot, u64, BTreeMap<UserId, u64>)> {
        self.calls.lock().unwrap().snapshot_without_frames()
    }

    /// Fetch the latest local video frame for the active call.
    pub fn local_video_frame(&self) -> Option<VideoFrame> {
        self.calls.lock().unwrap().local_video_frame()
    }

    /// Fetch the latest remote video frame for `user_id`.
    pub fn remote_video_frame(&self, user_id: &UserId) -> Option<VideoFrame> {
        self.calls.lock().unwrap().remote_video_frame(user_id)
    }

    /// Resolve a human-readable display name for `user_id` ("You", contact nickname,
    /// known display name, active call roster name, or short user ID).
    pub fn resolve_display_name(&self, user_id: &UserId) -> String {
        if user_id == &self.local_user_id {
            return "You".to_string();
        }
        if let Ok(store) = self.store.try_lock() {
            let state = store.account_state_view();
            if let Some(contact) = state.contacts.get(user_id)
                && !contact.nickname.trim().is_empty()
            {
                return contact.nickname.clone();
            }
            if let Some(name) = store.known_display_names().get(user_id)
                && !name.trim().is_empty()
            {
                return name.clone();
            }
        }
        if let Ok(calls) = self.calls.lock()
            && let Some(session) = calls.active_session.as_ref()
            && let Some(roster) = calls.rosters.get(&session.conversation_id)
            && let Some(participant) = roster.values().find(|p| &p.user_id == user_id)
            && !participant.display_name.trim().is_empty()
        {
            return participant.display_name.clone();
        }
        user_id.short()
    }
}

/// Build deterministic AAD bytes binding an encrypted media packet to its conversation,
/// original authoring device identity, media kind, and sequence number.
pub fn media_packet_aad(
    conversation_id: &ConversationId,
    origin_peer_id: &PeerId,
    media_kind: &EncryptedMediaKind,
    sequence: u64,
) -> Vec<u8> {
    let kind_tag = match media_kind {
        EncryptedMediaKind::AudioMulaw { sample_rate_hz } => format!("audio:{sample_rate_hz}"),
        EncryptedMediaKind::VideoRgb { width, height } => format!("video:{width}x{height}"),
        EncryptedMediaKind::VideoJpeg { width, height } => {
            format!("video-jpeg:{width}x{height}")
        }
    };
    format!(
        "streuen-media-v1|{}|{}|{}|{}",
        conversation_id.as_str(),
        origin_peer_id.to_base58(),
        kind_tag,
        sequence
    )
    .into_bytes()
}
