use std::collections::{BTreeMap, HashMap};

use libp2p::PeerId;
use serde::{Deserialize, Serialize};
use streuen_storage::{ChannelKind, ConversationId, UserId, now_ms};

/// Wire-level call signaling action sent between channel peers over `/streuen/sync/0.1.0`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CallSignalAction {
    Join {
        muted: bool,
        deafened: bool,
        video_enabled: bool,
    },
    Leave,
    StateUpdate {
        muted: bool,
        deafened: bool,
        video_enabled: bool,
        speaking: bool,
        audio_level: u8,
    },
    QueryState,
}

/// Media payload descriptor for an E2EE `EncryptedMediaPacket`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EncryptedMediaKind {
    /// 8-bit G.711 μ-law compressed mono voice audio at `sample_rate_hz`.
    AudioMulaw { sample_rate_hz: u32 },
    /// Compact RGB24 video frame (`width * height * 3` bytes) for low-latency P2P preview.
    VideoRgb { width: u16, height: u16 },
    /// JPEG-compressed RGB video frame for crisp, bandwidth-efficient P2P video calls.
    VideoJpeg { width: u16, height: u16 },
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
        }
    }
}

/// Decoded RGB24 video frame ready for terminal half-block rendering or browser `<canvas>` blitting.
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
    pub audio_seq: u64,
    pub video_seq: u64,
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
        })
    }

    pub fn active_conversation_id(&self) -> Option<ConversationId> {
        self.active_session
            .as_ref()
            .map(|s| s.conversation_id.clone())
    }
}

/// Build deterministic AAD bytes binding an encrypted media packet to its conversation,
/// sender identity, media kind, and sequence number.
pub fn media_packet_aad(
    conversation_id: &ConversationId,
    sender_peer_id: &PeerId,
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
        sender_peer_id.to_base58(),
        kind_tag,
        sequence
    )
    .into_bytes()
}
