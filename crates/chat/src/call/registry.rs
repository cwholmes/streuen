use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use streuen_storage::{ChannelKind, ConversationId, LocalStore, PeerId, UserId};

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
    pub screen_sharing: bool,
    pub screen_share_audio: bool,
    pub screen_share_label: Option<String>,
    pub watching_screen_shares: Vec<PeerId>,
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
    pub local_screen_sharing: bool,
    pub local_screen_share_audio: bool,
    pub local_screen_share_label: Option<String>,
    pub screen_share_status: String,
    pub watched_screen_shares: BTreeSet<UserId>,
    pub muted_screen_audio: BTreeSet<UserId>,
    pub participants: Vec<CallParticipant>,
    pub local_video_frame: Option<VideoFrame>,
    pub remote_video_frames: BTreeMap<UserId, VideoFrame>,
    pub local_screen_frame: Option<VideoFrame>,
    pub remote_screen_frames: BTreeMap<UserId, VideoFrame>,
    pub audio_engine_status: String,
    pub video_engine_status: String,
    pub tx_audio_packets: u64,
    pub rx_audio_packets: u64,
    pub tx_video_frames: u64,
    pub rx_video_frames: u64,
    pub tx_screen_frames: u64,
    pub rx_screen_frames: u64,
    /// Encrypted packets forwarded by this node on behalf of other call members.
    pub relayed_tx_packets: u64,
    /// Encrypted packets received via an intermediate call-member relay (`hop_count > 0`).
    pub relayed_rx_packets: u64,
}

/// Lightweight active call metadata paired with monotonic video & screen frame generation counters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveCallLight {
    pub snapshot: ActiveCallSnapshot,
    pub local_video_gen: u64,
    pub remote_video_gens: BTreeMap<UserId, u64>,
    pub local_screen_gen: u64,
    pub remote_screen_gens: BTreeMap<UserId, u64>,
}

/// Local active call session metadata stored inside [`CallRegistry`].
#[derive(Clone, Debug)]
pub struct LocalCallSession {
    pub conversation_id: ConversationId,
    pub channel_name: String,
    pub channel_kind: ChannelKind,
    pub muted: bool,
    pub deafened: bool,
    pub video_enabled: bool,
    /// When `true`, video frames are supplied externally (e.g. WASM or tests) via
    /// `push_external_video_frame` and background native capture frames are ignored.
    pub external_video_override: bool,
    pub speaking: bool,
    pub audio_level: u8,
    pub screen_sharing: bool,
    pub screen_share_audio: bool,
    pub screen_share_label: Option<String>,
    pub screen_share_status: String,
    pub watched_screen_shares: BTreeSet<UserId>,
    pub muted_screen_audio: BTreeSet<UserId>,
    pub audio_engine_status: String,
    pub video_engine_status: String,
    pub local_video_frame: Option<VideoFrame>,
    pub remote_video_frames: BTreeMap<UserId, VideoFrame>,
    pub local_screen_frame: Option<VideoFrame>,
    pub remote_screen_frames: BTreeMap<UserId, VideoFrame>,
    pub tx_audio_packets: u64,
    pub rx_audio_packets: u64,
    pub tx_video_frames: u64,
    pub rx_video_frames: u64,
    pub tx_screen_frames: u64,
    pub rx_screen_frames: u64,
    pub relayed_tx_packets: u64,
    pub relayed_rx_packets: u64,
    pub audio_seq: u64,
    pub screen_audio_seq: u64,
    pub video_seq: u64,
    pub screen_video_seq: u64,
    /// Monotonic generation counter incremented whenever `local_video_frame` changes.
    pub local_video_gen: u64,
    /// Per-user monotonic generation counters incremented whenever `remote_video_frames[uid]` changes.
    pub remote_video_gens: BTreeMap<UserId, u64>,
    /// Monotonic generation counter incremented whenever `local_screen_frame` changes.
    pub local_screen_gen: u64,
    /// Per-user monotonic generation counters incremented whenever `remote_screen_frames[uid]` changes.
    pub remote_screen_gens: BTreeMap<UserId, u64>,
}

/// Thread-safe call roster and active call session state shared between `ChatApp`,
/// the background protocol engine, and the media capture/playback engine.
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
        let uid = participant.user_id.clone();
        let video_enabled = participant.video_enabled;
        let screen_sharing = participant.screen_sharing;
        let map = self.rosters.entry(conversation_id.clone()).or_default();
        map.insert(participant.device_peer_id, participant);

        // If a remote user disabled their camera across all their devices in this call,
        // prune their cached camera frame & generation entry so their last frame never freezes on screen.
        if !video_enabled
            && let Some(session) = &mut self.active_session
            && &session.conversation_id == conversation_id
        {
            let still_has_video = map
                .values()
                .any(|p| p.user_id == uid && p.video_enabled);
            if !still_has_video {
                session.remote_video_frames.remove(&uid);
                session.remote_video_gens.remove(&uid);
            }
        }

        // If a remote user stopped screen sharing across all their devices in this call,
        // prune stale cached screen frames & watch/mute entries cleanly.
        if !screen_sharing
            && let Some(session) = &mut self.active_session
            && &session.conversation_id == conversation_id
        {
            let still_sharing = map
                .values()
                .any(|p| p.user_id == uid && p.screen_sharing);
            if !still_sharing {
                session.remote_screen_frames.remove(&uid);
                session.remote_screen_gens.remove(&uid);
                session.watched_screen_shares.remove(&uid);
                session.muted_screen_audio.remove(&uid);
            }
        }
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
                if let Some(session) = &mut self.active_session
                    && &session.conversation_id == conversation_id
                {
                    let still_present = map.values().any(|p| p.user_id == prev.user_id);
                    if !still_present {
                        session.remote_video_frames.remove(&prev.user_id);
                        session.remote_video_gens.remove(&prev.user_id);
                        session.remote_screen_frames.remove(&prev.user_id);
                        session.remote_screen_gens.remove(&prev.user_id);
                        session.watched_screen_shares.remove(&prev.user_id);
                        session.muted_screen_audio.remove(&prev.user_id);
                    } else {
                        if !map
                            .values()
                            .any(|p| p.user_id == prev.user_id && p.video_enabled)
                        {
                            session.remote_video_frames.remove(&prev.user_id);
                            session.remote_video_gens.remove(&prev.user_id);
                        }
                        if !map
                            .values()
                            .any(|p| p.user_id == prev.user_id && p.screen_sharing)
                        {
                            session.remote_screen_frames.remove(&prev.user_id);
                            session.remote_screen_gens.remove(&prev.user_id);
                            session.watched_screen_shares.remove(&prev.user_id);
                            session.muted_screen_audio.remove(&prev.user_id);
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

    /// Resolve all device PeerIds for `watched_screen_shares` in the active call roster.
    pub fn watched_screen_peer_ids(&self, conversation_id: &ConversationId) -> Vec<PeerId> {
        let Some(session) = self.active_session.as_ref() else {
            return Vec::new();
        };
        if &session.conversation_id != conversation_id || session.watched_screen_shares.is_empty() {
            return Vec::new();
        }
        let Some(roster) = self.rosters.get(conversation_id) else {
            return Vec::new();
        };
        let mut peers: Vec<PeerId> = roster
            .values()
            .filter(|p| p.screen_sharing && session.watched_screen_shares.contains(&p.user_id))
            .map(|p| p.device_peer_id)
            .collect();
        peers.sort();
        peers.dedup();
        peers
    }

    fn build_snapshot(&self, session: &LocalCallSession, include_frames: bool) -> ActiveCallSnapshot {
        ActiveCallSnapshot {
            conversation_id: session.conversation_id.clone(),
            channel_name: session.channel_name.clone(),
            channel_kind: session.channel_kind,
            local_muted: session.muted,
            local_deafened: session.deafened,
            local_video_enabled: session.video_enabled,
            local_speaking: session.speaking,
            local_audio_level: session.audio_level,
            local_screen_sharing: session.screen_sharing,
            local_screen_share_audio: session.screen_share_audio,
            local_screen_share_label: session.screen_share_label.clone(),
            screen_share_status: session.screen_share_status.clone(),
            watched_screen_shares: session.watched_screen_shares.clone(),
            muted_screen_audio: session.muted_screen_audio.clone(),
            participants: self.participants_for(&session.conversation_id),
            local_video_frame: include_frames
                .then(|| session.local_video_frame.clone())
                .flatten(),
            remote_video_frames: if include_frames {
                session.remote_video_frames.clone()
            } else {
                BTreeMap::new()
            },
            local_screen_frame: include_frames
                .then(|| session.local_screen_frame.clone())
                .flatten(),
            remote_screen_frames: if include_frames {
                session.remote_screen_frames.clone()
            } else {
                BTreeMap::new()
            },
            audio_engine_status: session.audio_engine_status.clone(),
            video_engine_status: session.video_engine_status.clone(),
            tx_audio_packets: session.tx_audio_packets,
            rx_audio_packets: session.rx_audio_packets,
            tx_video_frames: session.tx_video_frames,
            rx_video_frames: session.rx_video_frames,
            tx_screen_frames: session.tx_screen_frames,
            rx_screen_frames: session.rx_screen_frames,
            relayed_tx_packets: session.relayed_tx_packets,
            relayed_rx_packets: session.relayed_rx_packets,
        }
    }

    pub fn snapshot(&self) -> Option<ActiveCallSnapshot> {
        let session = self.active_session.as_ref()?;
        Some(self.build_snapshot(session, true))
    }

    /// Lightweight snapshot of the active call WITHOUT cloning large RGB video/screen buffers,
    /// paired with monotonic frame generation counters so UIs only fetch changed frames.
    pub fn snapshot_without_frames(&self) -> Option<ActiveCallLight> {
        let session = self.active_session.as_ref()?;
        Some(ActiveCallLight {
            snapshot: self.build_snapshot(session, false),
            local_video_gen: session.local_video_gen,
            remote_video_gens: session.remote_video_gens.clone(),
            local_screen_gen: session.local_screen_gen,
            remote_screen_gens: session.remote_screen_gens.clone(),
        })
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

    pub fn local_screen_frame(&self) -> Option<VideoFrame> {
        self.active_session
            .as_ref()
            .and_then(|s| s.local_screen_frame.clone())
    }

    pub fn remote_screen_frame(&self, user_id: &UserId) -> Option<VideoFrame> {
        self.active_session
            .as_ref()
            .and_then(|s| s.remote_screen_frames.get(user_id).cloned())
    }

    pub fn active_conversation_id(&self) -> Option<ConversationId> {
        self.active_session
            .as_ref()
            .map(|s| s.conversation_id.clone())
    }
}

/// Thread-safe, read-only handle to active call state, video/screen frames, and participant names.
///
/// Designed to be shared with out-of-band call window UIs (e.g., popped-out call or screen-share
/// windows from `streuen-chat-cli` or `streuen-chat-gui`) without holding a reference to `ChatApp`
/// or locking `LocalStore` on the 60 Hz frame polling hot path.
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
    /// monotonic camera and screen-share generation counters. Locks only `CallRegistry`.
    pub fn active_call_light(&self) -> Option<ActiveCallLight> {
        self.calls.lock().unwrap().snapshot_without_frames()
    }

    /// Fetch the latest local camera video frame for the active call.
    pub fn local_video_frame(&self) -> Option<VideoFrame> {
        self.calls.lock().unwrap().local_video_frame()
    }

    /// Fetch the latest remote camera video frame for `user_id`.
    pub fn remote_video_frame(&self, user_id: &UserId) -> Option<VideoFrame> {
        self.calls.lock().unwrap().remote_video_frame(user_id)
    }

    /// Fetch the latest local screen-share preview frame for the active call.
    pub fn local_screen_frame(&self) -> Option<VideoFrame> {
        self.calls.lock().unwrap().local_screen_frame()
    }

    /// Fetch the latest remote screen-share frame for `user_id`.
    pub fn remote_screen_frame(&self, user_id: &UserId) -> Option<VideoFrame> {
        self.calls.lock().unwrap().remote_screen_frame(user_id)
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
