use std::collections::{HashMap, HashSet};

use streuen_storage::{ConversationId, PeerId};

use super::registry::CallParticipant;
use super::wire::MediaTrack;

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
    fn check_and_mark(&mut self, seq: u64, track: MediaTrack) -> PacketOrderDecision {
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

        // Video & screen frames are independent keyframes (JPEG/RGB): never overwrite a newer frame with a late one.
        if track.is_video() {
            PacketOrderDecision::StaleVideo
        } else {
            PacketOrderDecision::Accept
        }
    }
}

/// Loop-free deduplication and topology-aware relay router for peer-relayed encrypted call media.
#[derive(Default)]
pub struct MediaRelayRouter {
    windows: HashMap<(ConversationId, PeerId, MediaTrack), SequenceWindow>,
}

impl MediaRelayRouter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Check deduplication and ordering for `(conversation_id, origin_peer_id, track, sequence)`.
    pub fn accept_and_order(
        &mut self,
        conversation_id: &ConversationId,
        origin_peer_id: PeerId,
        track: MediaTrack,
        sequence: u64,
    ) -> PacketOrderDecision {
        self.windows
            .entry((conversation_id.clone(), origin_peer_id, track))
            .or_default()
            .check_and_mark(sequence, track)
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
                if origin_direct.contains(&pid) || candidate.direct_peers.contains(&origin_peer_id)
                {
                    return None;
                }
                Some(pid)
            })
            .collect()
    }
    /// Compute directly connected call peers that should receive locally originated screen-share
    /// packets (opt-in subscription filtering): includes every directly connected peer that is
    /// watching `local_peer`, plus any directly connected bridge peer needed to relay to an
    /// indirectly connected watcher.
    pub fn select_screen_origin_targets(
        local_peer: PeerId,
        connected_peers: &HashSet<PeerId>,
        roster: &[CallParticipant],
    ) -> Vec<PeerId> {
        let watchers: HashSet<PeerId> = roster
            .iter()
            .filter(|p| {
                p.device_peer_id != local_peer && p.watching_screen_shares.contains(&local_peer)
            })
            .map(|p| p.device_peer_id)
            .collect();

        if watchers.is_empty() {
            return Vec::new();
        }

        let mut targets = HashSet::new();
        let mut indirect_watchers = Vec::new();
        for &w in &watchers {
            if connected_peers.contains(&w) {
                targets.insert(w);
            } else {
                indirect_watchers.push(w);
            }
        }

        if !indirect_watchers.is_empty() {
            for candidate in roster {
                let pid = candidate.device_peer_id;
                if pid == local_peer || !connected_peers.contains(&pid) {
                    continue;
                }
                // Forward to any connected peer that can reach an indirect watcher (or any
                // connected peer if direct_peers metadata hasn't populated yet).
                let reaches_indirect = indirect_watchers.iter().any(|w| {
                    candidate.direct_peers.contains(w)
                        || roster
                            .iter()
                            .find(|p| p.device_peer_id == *w)
                            .is_some_and(|wp| {
                                wp.direct_peers.contains(&pid) || wp.direct_peers.is_empty()
                            })
                });
                if reaches_indirect {
                    targets.insert(pid);
                }
            }
        }

        let mut out: Vec<PeerId> = targets.into_iter().collect();
        out.sort();
        out
    }

    /// Compute relay targets for a screen-share packet: applies topology filtering and skips
    /// peers that are neither watching `origin_peer_id` nor bridging to a watching peer.
    pub fn select_screen_relay_targets(
        origin_peer_id: PeerId,
        from_peer: PeerId,
        local_peer: PeerId,
        hop_count: u8,
        max_hops: u8,
        connected_peers: &HashSet<PeerId>,
        roster: &[CallParticipant],
    ) -> Vec<PeerId> {
        let base = Self::select_relay_targets(
            origin_peer_id,
            from_peer,
            local_peer,
            hop_count,
            max_hops,
            connected_peers,
            roster,
        );
        if base.is_empty() {
            return base;
        }
        let watchers: HashSet<PeerId> = roster
            .iter()
            .filter(|p| {
                p.device_peer_id != origin_peer_id
                    && p.watching_screen_shares.contains(&origin_peer_id)
            })
            .map(|p| p.device_peer_id)
            .collect();
        if watchers.is_empty() {
            return Vec::new();
        }
        base.into_iter()
            .filter(|pid| {
                if watchers.contains(pid) {
                    return true;
                }
                // Allow another hop if hop budget remains and candidate links to a watcher.
                hop_count + 1 < max_hops
                    && roster
                        .iter()
                        .find(|p| p.device_peer_id == *pid)
                        .is_some_and(|cand| {
                            watchers.iter().any(|w| cand.direct_peers.contains(w))
                        })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use streuen_storage::{ChannelKind, SigningKeypair, UserId};

    use super::*;

    #[test]
    fn media_relay_router_dedup_ordering_and_topology_selection() {
        let mut router = MediaRelayRouter::new();
        let conv = ConversationId::channel_with_kind("relay-test", ChannelKind::Video);
        let alice = PeerId::random();
        let bob = PeerId::random();
        let carol = PeerId::random();
        let dave = PeerId::random();

        // Audio accepts out-of-order (for jitter buffer reassembly) and drops duplicates.
        assert_eq!(
            router.accept_and_order(&conv, alice, MediaTrack::VoiceAudio, 10),
            PacketOrderDecision::Accept
        );
        assert_eq!(
            router.accept_and_order(&conv, alice, MediaTrack::VoiceAudio, 12),
            PacketOrderDecision::Accept
        );
        assert_eq!(
            router.accept_and_order(&conv, alice, MediaTrack::VoiceAudio, 11),
            PacketOrderDecision::Accept
        );
        assert_eq!(
            router.accept_and_order(&conv, alice, MediaTrack::VoiceAudio, 11),
            PacketOrderDecision::Duplicate
        );

        // Screen audio maintains an independent sequence window from VoiceAudio.
        assert_eq!(
            router.accept_and_order(&conv, alice, MediaTrack::ScreenAudio, 10),
            PacketOrderDecision::Accept
        );

        // Video drops late/stale frames older than the newest sequence to prevent flicker.
        assert_eq!(
            router.accept_and_order(&conv, alice, MediaTrack::CameraVideo, 5),
            PacketOrderDecision::Accept
        );
        assert_eq!(
            router.accept_and_order(&conv, alice, MediaTrack::CameraVideo, 7),
            PacketOrderDecision::Accept
        );
        assert_eq!(
            router.accept_and_order(&conv, alice, MediaTrack::CameraVideo, 6),
            PacketOrderDecision::StaleVideo
        );
        assert_eq!(
            router.accept_and_order(&conv, alice, MediaTrack::CameraVideo, 7),
            PacketOrderDecision::Duplicate
        );

        // ScreenVideo maintains an independent sequence window from CameraVideo.
        assert_eq!(
            router.accept_and_order(&conv, alice, MediaTrack::ScreenVideo, 5),
            PacketOrderDecision::Accept
        );
        assert_eq!(
            router.accept_and_order(&conv, alice, MediaTrack::ScreenVideo, 8),
            PacketOrderDecision::Accept
        );
        assert_eq!(
            router.accept_and_order(&conv, alice, MediaTrack::ScreenVideo, 6),
            PacketOrderDecision::StaleVideo
        );

        let uid = |n: &str| {
            let kp = SigningKeypair::generate_ed25519();
            (UserId::from_root_keypair(&kp), n.to_string())
        };
        let (uid_a, name_a) = uid("Alice");
        let (uid_b, name_b) = uid("Bob");
        let (uid_c, name_c) = uid("Carol");
        let (uid_d, name_d) = uid("Dave");

        // Topology: Alice <-> Bob, Bob <-> Carol, Bob <-> Dave, Alice <-> Dave (direct!).
        // Only Carol is watching Alice's screen share.
        let roster = vec![
            CallParticipant {
                user_id: uid_a,
                device_peer_id: alice,
                display_name: name_a,
                muted: false,
                deafened: false,
                video_enabled: true,
                speaking: false,
                audio_level: 0,
                joined_at_ms: 1,
                last_seen_ms: 1,
                direct_peers: vec![bob, dave],
                screen_sharing: true,
                screen_share_audio: true,
                screen_share_label: Some("Firefox".into()),
                watching_screen_shares: Vec::new(),
            },
            CallParticipant {
                user_id: uid_b,
                device_peer_id: bob,
                display_name: name_b,
                muted: false,
                deafened: false,
                video_enabled: true,
                speaking: false,
                audio_level: 0,
                joined_at_ms: 2,
                last_seen_ms: 2,
                direct_peers: vec![alice, carol, dave],
                screen_sharing: false,
                screen_share_audio: false,
                screen_share_label: None,
                watching_screen_shares: Vec::new(),
            },
            CallParticipant {
                user_id: uid_c,
                device_peer_id: carol,
                display_name: name_c,
                muted: false,
                deafened: false,
                video_enabled: true,
                speaking: false,
                audio_level: 0,
                joined_at_ms: 3,
                last_seen_ms: 3,
                direct_peers: vec![bob],
                screen_sharing: false,
                screen_share_audio: false,
                screen_share_label: None,
                watching_screen_shares: vec![alice],
            },
            CallParticipant {
                user_id: uid_d,
                device_peer_id: dave,
                display_name: name_d,
                muted: false,
                deafened: false,
                video_enabled: true,
                speaking: false,
                audio_level: 0,
                joined_at_ms: 4,
                last_seen_ms: 4,
                direct_peers: vec![alice, bob],
                screen_sharing: false,
                screen_share_audio: false,
                screen_share_label: None,
                watching_screen_shares: Vec::new(),
            },
        ];
        let bob_connected: HashSet<PeerId> = [alice, carol, dave].into_iter().collect();
        let alice_connected: HashSet<PeerId> = [bob, dave].into_iter().collect();

        // Alice only sends screen packets to Bob (relay bridge to Carol), NOT Dave (not watching).
        let alice_screen_targets =
            MediaRelayRouter::select_screen_origin_targets(alice, &alice_connected, &roster);
        assert_eq!(alice_screen_targets, vec![bob]);

        // Bob relays Alice's screen packet ONLY to Carol.
        let bob_screen_relays = MediaRelayRouter::select_screen_relay_targets(
            alice,
            alice,
            bob,
            0,
            2,
            &bob_connected,
            &roster,
        );
        assert_eq!(bob_screen_relays, vec![carol]);

        // Bob relays Alice's regular video packet ONLY to Carol (Dave already has a direct link to Alice).
        let targets = MediaRelayRouter::select_relay_targets(
            alice,
            alice,
            bob,
            0,
            2,
            &bob_connected,
            &roster,
        );
        assert_eq!(targets, vec![carol]);

        // Hop limit reached -> no further relays.
        let capped = MediaRelayRouter::select_relay_targets(
            alice,
            alice,
            bob,
            2,
            2,
            &bob_connected,
            &roster,
        );
        assert!(capped.is_empty());
    }
}
