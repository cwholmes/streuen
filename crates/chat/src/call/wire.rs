use serde::{Deserialize, Serialize};
use streuen_storage::{ContentHash, ConversationId, PeerId, UserId, now_ms};

use super::registry::CallParticipant;

/// Default maximum relay hops for peer-forwarded call media packets (`0` = direct only).
pub const DEFAULT_MEDIA_MAX_HOPS: u8 = 2;

/// Maximum binary media frame payload size accepted over persistent media streams (2 MiB).
pub const MAX_MEDIA_WIRE_FRAME_BYTES: usize = 2 * 1024 * 1024;

/// Binary framing format version for `/streuen/media-audio/0.1.0` and `/streuen/media-video/0.1.0`.
const MEDIA_WIRE_VERSION: u8 = 1;

/// Independent transport lane separating voice, camera video, and screen share video
/// to eliminate head-of-line blocking and queue eviction across media classes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MediaLane {
    Audio,
    Video,
    Screen,
}

/// Logical per-peer media track with independent sequence numbering and deduplication.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MediaTrack {
    VoiceAudio,
    ScreenAudio,
    CameraVideo,
    ScreenVideo,
}

impl MediaTrack {
    pub fn lane(self) -> MediaLane {
        match self {
            Self::VoiceAudio | Self::ScreenAudio => MediaLane::Audio,
            Self::CameraVideo => MediaLane::Video,
            Self::ScreenVideo => MediaLane::Screen,
        }
    }

    /// Returns `true` for independent keyframe video tracks where stale out-of-order frames
    /// must be dropped to avoid flicker.
    pub fn is_video(self) -> bool {
        matches!(self, Self::CameraVideo | Self::ScreenVideo)
    }

    /// Returns `true` for screen-share tracks (governed by opt-in viewer subscriptions).
    pub fn is_screen(self) -> bool {
        matches!(self, Self::ScreenVideo | Self::ScreenAudio)
    }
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
        /// Whether this participant is currently sharing a monitor or application screen.
        #[serde(default)]
        screen_sharing: bool,
        /// Whether this participant is also sharing per-application audio with their screen share.
        #[serde(default)]
        screen_share_audio: bool,
        /// Human-readable label of the shared monitor or application (e.g., `"Monitor 1"` or `"Firefox"`).
        #[serde(default)]
        screen_share_label: Option<String>,
        /// Device PeerIds whose screen shares this participant is currently watching.
        #[serde(default)]
        watching_screen_shares: Vec<PeerId>,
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
        /// Whether this participant is currently sharing a monitor or application screen.
        #[serde(default)]
        screen_sharing: bool,
        /// Whether this participant is also sharing per-application audio with their screen share.
        #[serde(default)]
        screen_share_audio: bool,
        /// Human-readable label of the shared monitor or application.
        #[serde(default)]
        screen_share_label: Option<String>,
        /// Device PeerIds whose screen shares this participant is currently watching.
        #[serde(default)]
        watching_screen_shares: Vec<PeerId>,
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
    /// Compact RGB24 camera frame (`width * height * 3` bytes) for low-latency P2P preview.
    VideoRgb { width: u16, height: u16 },
    /// JPEG-compressed RGB camera frame for crisp, bandwidth-efficient P2P video calls.
    VideoJpeg { width: u16, height: u16 },
    /// JPEG-compressed RGB screen-share frame transmitted on the dedicated screen lane.
    ScreenVideoJpeg { width: u16, height: u16 },
    /// Raw RGB24 screen-share frame fallback transmitted on the dedicated screen lane.
    ScreenVideoRgb { width: u16, height: u16 },
    /// 8-bit G.711 μ-law compressed mono application audio accompanying a screen share.
    ScreenAudioMulaw { sample_rate_hz: u32 },
}

impl EncryptedMediaKind {
    pub fn track(&self) -> MediaTrack {
        match self {
            Self::AudioMulaw { .. } => MediaTrack::VoiceAudio,
            Self::ScreenAudioMulaw { .. } => MediaTrack::ScreenAudio,
            Self::VideoRgb { .. } | Self::VideoJpeg { .. } => MediaTrack::CameraVideo,
            Self::ScreenVideoRgb { .. } | Self::ScreenVideoJpeg { .. } => MediaTrack::ScreenVideo,
        }
    }

    pub fn lane(&self) -> MediaLane {
        self.track().lane()
    }
}

struct BinReader<'a> {
    data: &'a [u8],
    cursor: usize,
}

impl<'a> BinReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, cursor: 0 }
    }

    fn read_slice(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .cursor
            .checked_add(n)
            .filter(|&end| end <= self.data.len())
            .ok_or_else(|| "truncated media frame".to_string())?;
        let slice = &self.data[self.cursor..end];
        self.cursor = end;
        Ok(slice)
    }

    fn read_array<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let slice = self.read_slice(N)?;
        let mut arr = [0u8; N];
        arr.copy_from_slice(slice);
        Ok(arr)
    }

    fn read_u8(&mut self) -> Result<u8, String> {
        Ok(self.read_array::<1>()?[0])
    }

    fn read_u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_be_bytes(self.read_array::<2>()?))
    }

    fn read_u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_be_bytes(self.read_array::<4>()?))
    }

    fn read_u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_be_bytes(self.read_array::<8>()?))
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

    pub fn track(&self) -> MediaTrack {
        self.media_kind.track()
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
            EncryptedMediaKind::ScreenVideoJpeg { width, height } => {
                buf.push(3u8);
                buf.extend_from_slice(&width.to_be_bytes());
                buf.extend_from_slice(&height.to_be_bytes());
            }
            EncryptedMediaKind::ScreenVideoRgb { width, height } => {
                buf.push(4u8);
                buf.extend_from_slice(&width.to_be_bytes());
                buf.extend_from_slice(&height.to_be_bytes());
            }
            EncryptedMediaKind::ScreenAudioMulaw { sample_rate_hz } => {
                buf.push(5u8);
                buf.extend_from_slice(&sample_rate_hz.to_be_bytes());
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
        let mut r = BinReader::new(data);

        let ver = r.read_u8()?;
        if ver != MEDIA_WIRE_VERSION {
            return Err(format!("unsupported media wire version {ver}"));
        }
        let media_kind = match r.read_u8()? {
            0 => EncryptedMediaKind::AudioMulaw {
                sample_rate_hz: r.read_u32()?,
            },
            1 => EncryptedMediaKind::VideoRgb {
                width: r.read_u16()?,
                height: r.read_u16()?,
            },
            2 => EncryptedMediaKind::VideoJpeg {
                width: r.read_u16()?,
                height: r.read_u16()?,
            },
            3 => EncryptedMediaKind::ScreenVideoJpeg {
                width: r.read_u16()?,
                height: r.read_u16()?,
            },
            4 => EncryptedMediaKind::ScreenVideoRgb {
                width: r.read_u16()?,
                height: r.read_u16()?,
            },
            5 => EncryptedMediaKind::ScreenAudioMulaw {
                sample_rate_hz: r.read_u32()?,
            },
            other => return Err(format!("unknown media kind tag {other}")),
        };
        let hop_count = r.read_u8()?;
        let max_hops = r.read_u8()?;
        let sequence = r.read_u64()?;
        let epoch = r.read_u64()?;
        let key_id = ContentHash::from_bytes(r.read_array::<32>()?);
        let nonce = r.read_array::<12>()?;
        let salt = r.read_array::<16>()?;

        let conv_len = r.read_u16()? as usize;
        let conv_str = std::str::from_utf8(r.read_slice(conv_len)?)
            .map_err(|_| "invalid utf8 conversation_id".to_string())?;
        let conversation_id = ConversationId::from(conv_str.to_string());

        let peer_len = r.read_u16()? as usize;
        let origin_peer_id = PeerId::from_bytes(r.read_slice(peer_len)?)
            .map_err(|_| "invalid origin_peer_id".to_string())?;

        let ct_len = r.read_u32()? as usize;
        if ct_len > MAX_MEDIA_WIRE_FRAME_BYTES {
            return Err("media frame ciphertext exceeds limit".to_string());
        }
        let ciphertext = r.read_slice(ct_len)?.to_vec();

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
    /// Whether this participant is currently sharing their screen.
    #[serde(default)]
    pub screen_sharing: bool,
    /// Whether this participant is also sharing application audio with their screen share.
    #[serde(default)]
    pub screen_share_audio: bool,
    /// Human-readable label of the shared monitor or application.
    #[serde(default)]
    pub screen_share_label: Option<String>,
    /// Device PeerIds whose screen shares this participant is actively watching.
    #[serde(default)]
    pub watching_screen_shares: Vec<PeerId>,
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
            screen_sharing: p.screen_sharing,
            screen_share_audio: p.screen_share_audio,
            screen_share_label: p.screen_share_label,
            watching_screen_shares: p.watching_screen_shares,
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
            screen_sharing: w.screen_sharing,
            screen_share_audio: w.screen_share_audio,
            screen_share_label: w.screen_share_label,
            watching_screen_shares: w.watching_screen_shares,
        }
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
        EncryptedMediaKind::ScreenVideoJpeg { width, height } => {
            format!("screen-video-jpeg:{width}x{height}")
        }
        EncryptedMediaKind::ScreenVideoRgb { width, height } => {
            format!("screen-video:{width}x{height}")
        }
        EncryptedMediaKind::ScreenAudioMulaw { sample_rate_hz } => {
            format!("screen-audio:{sample_rate_hz}")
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

#[cfg(test)]
mod tests {
    use streuen_storage::ChannelKind;

    use super::*;

    #[test]
    fn media_frame_wire_binary_codec_roundtrip() {
        let origin = PeerId::random();
        let conv = ConversationId::channel_with_kind("standup", ChannelKind::Video);
        let key_id = ContentHash::digest(b"test-media-key");

        let audio = MediaFrameWire {
            conversation_id: conv.clone(),
            origin_peer_id: origin,
            hop_count: 1,
            max_hops: DEFAULT_MEDIA_MAX_HOPS,
            media_kind: EncryptedMediaKind::AudioMulaw {
                sample_rate_hz: 16_000,
            },
            sequence: 42,
            epoch: 3,
            key_id,
            nonce: [7u8; 12],
            salt: [9u8; 16],
            ciphertext: vec![1, 2, 3, 4, 5, 6],
        };
        assert_eq!(audio.lane(), MediaLane::Audio);
        let enc_a = audio.encode_binary().unwrap();
        assert_eq!(MediaFrameWire::decode_binary(&enc_a).unwrap(), audio);

        let video = MediaFrameWire {
            conversation_id: conv.clone(),
            origin_peer_id: origin,
            hop_count: 0,
            max_hops: 2,
            media_kind: EncryptedMediaKind::VideoJpeg {
                width: 640,
                height: 360,
            },
            sequence: 99,
            epoch: 3,
            key_id,
            nonce: [3u8; 12],
            salt: [4u8; 16],
            ciphertext: vec![0xFF, 0xD8, 0xAA, 0xBB, 0xFF, 0xD9],
        };
        assert_eq!(video.lane(), MediaLane::Video);
        let enc_v = video.encode_binary().unwrap();
        assert_eq!(MediaFrameWire::decode_binary(&enc_v).unwrap(), video);

        let screen_v = MediaFrameWire {
            conversation_id: conv.clone(),
            origin_peer_id: origin,
            hop_count: 0,
            max_hops: 2,
            media_kind: EncryptedMediaKind::ScreenVideoJpeg {
                width: 1280,
                height: 720,
            },
            sequence: 101,
            epoch: 3,
            key_id,
            nonce: [5u8; 12],
            salt: [6u8; 16],
            ciphertext: vec![0xFF, 0xD8, 0x11, 0x22, 0xFF, 0xD9],
        };
        assert_eq!(screen_v.lane(), MediaLane::Screen);
        assert_eq!(screen_v.track(), MediaTrack::ScreenVideo);
        let enc_sv = screen_v.encode_binary().unwrap();
        assert_eq!(MediaFrameWire::decode_binary(&enc_sv).unwrap(), screen_v);

        let screen_a = MediaFrameWire {
            conversation_id: conv,
            origin_peer_id: origin,
            hop_count: 0,
            max_hops: 2,
            media_kind: EncryptedMediaKind::ScreenAudioMulaw {
                sample_rate_hz: 16_000,
            },
            sequence: 102,
            epoch: 3,
            key_id,
            nonce: [8u8; 12],
            salt: [9u8; 16],
            ciphertext: vec![0x10, 0x20, 0x30],
        };
        assert_eq!(screen_a.lane(), MediaLane::Audio);
        assert_eq!(screen_a.track(), MediaTrack::ScreenAudio);
        let enc_sa = screen_a.encode_binary().unwrap();
        assert_eq!(MediaFrameWire::decode_binary(&enc_sa).unwrap(), screen_a);

        // Truncated payloads fail cleanly.
        assert!(MediaFrameWire::decode_binary(&enc_v[..10]).is_err());
    }
}
