# Real-Time Voice & Video Calls

> **Living Document:** Technical reference for Streuen's decentralized audio and video call architecture—covering persistent binary streaming, peer-relayed E2EE forwarding, adaptive audio jitter buffering, and HD video capture/compression.

## Quick Lookup

- [End-to-End Media Pipeline](#end-to-end-media-pipeline)
- [Persistent Binary Media Streams](#persistent-binary-media-streams)
- [Peer-Relayed Encrypted Call Forwarding](#peer-relayed-encrypted-call-forwarding)
- [Adaptive Audio Jitter Buffer & 20 ms Framing](#adaptive-audio-jitter-buffer--20-ms-framing)
- [Video Capture, Scaling & Compression](#video-capture-scaling--compression)
- [End-to-End Security & Authentication](#end-to-end-security--authentication)
- [Key Source Files & Test Coverage](#key-source-files--test-coverage)

---

## End-to-End Media Pipeline

```mermaid
flowchart LR
    MIC["Mic (cpal)\n20 ms PCM"] --> DSP["AudioCaptureDsp\nGain · HPF · Echo · AGC · VAD"]
    DSP --> MULAW["G.711 μ-law\n(50 pkt/s)"]
    CAM["Camera (AVFoundation 720p)\nBilinear Crop+Scale"] --> JPEG["JPEG Encoder\n(Quality 55–88)"]

    MULAW --> ENC["AES-256-GCM + HKDF-SHA512\nAAD bound to origin_peer_id"]
    JPEG --> ENC

    ENC --> STREAM["MediaStreamBehaviour\n/media-audio/0.1.0 (queue=4)\n/media-video/0.1.0 (queue=2)"]
    STREAM --> RELAY["Peer-Relayed E2EE Forwarder\n(MediaRelayRouter: dedup + hop <= 2)"]
    RELAY --> DEC["AES-256-GCM Decrypt"]

    DEC --> JB["PeerJitterBuffer\n40–160 ms Adaptive + PLC"]
    JB --> SPK["Speaker Mixer (cpal)\ntanh soft limiter"]
    DEC --> RENDER["Video Frame Renderer\nGPUI RenderImage / TUI Half-Block"]
```

---

## Persistent Binary Media Streams

Source: [`crates/chat/src/libp2p/media_stream.rs`](../crates/chat/src/libp2p/media_stream.rs), [`crates/chat/src/call.rs`](../crates/chat/src/call.rs)

Instead of opening a new request-response substream per packet, calls stream over **two persistent libp2p substreams per connected peer**:

| Protocol | Lane | Outbound Queue Cap | Overflow Policy |
| :--- | :--- | :--- | :--- |
| `/streuen/media-audio/0.1.0` | `MediaLane::Audio` | 4 frames (~80 ms) | Drop oldest |
| `/streuen/media-video/0.1.0` | `MediaLane::Video` | 2 frames | Drop oldest |

### Why Two Separate Lanes?
- **No per-packet handshake or ACK:** Each lane negotiates its substream lazily on the first frame and stays open for the duration of the call, removing multistream-select, CBOR encoding, and `MediaAck` round-trip overhead.
- **No audio/video head-of-line blocking:** Large JPEG video frames never delay 20 ms voice packets; `MediaStreamHandler::poll` always drains the audio lane before video.
- **Bounded latency:** Drop-oldest queues ensure slow links shed stale frames immediately rather than building multi-second delay. If a substream breaks, the handler drops stale backlog and reopens cleanly on the next frame.

### Binary Wire Format (`MediaFrameWire`)

Each frame on the stream is preceded by a 4-byte big-endian `u32` payload length (capped at `2 MiB` to guard against malformed inputs):

| Field | Size | Encoding |
| :--- | :--- | :--- |
| `version` | 1 B | `1u8` |
| `media_kind` | 5 B | Tag `0` = `AudioMulaw(u32 sample_rate)`, `1` = `VideoRgb(u16 w, u16 h)`, `2` = `VideoJpeg(u16 w, u16 h)` |
| `hop_count`, `max_hops` | 2 B | `u8`, `u8` (default `max_hops = 2`) |
| `sequence`, `epoch` | 16 B | Big-endian `u64`, `u64` |
| `key_id` | 32 B | Conversation key `ContentHash` |
| `nonce`, `salt` | 28 B | `12 B` AES-GCM nonce + `16 B` HKDF salt |
| `conversation_id` | `2 + N` B | Big-endian `u16` length + UTF-8 bytes |
| `origin_peer_id` | `2 + M` B | Big-endian `u16` length + multihash `PeerId` bytes |
| `ciphertext` | `4 + C` B | Big-endian `u32` length + AES-256-GCM ciphertext |

*(Legacy `SyncRequest::EncryptedMediaPacket` remains supported on receive for backward compatibility.)*

---

## Peer-Relayed Encrypted Call Forwarding

Source: [`crates/chat/src/call.rs`](../crates/chat/src/call.rs) (`MediaRelayRouter`), [`crates/chat/src/libp2p/mod.rs`](../crates/chat/src/libp2p/mod.rs) (`handle_incoming_media_frame`)

In decentralized networks, two call participants (A and C) often cannot connect directly due to strict/symmetric NATs or firewalls, even when both can reach a mutual call member (B).

```mermaid
flowchart LR
    A["Alice (NAT)\ndirect_peers: [Bob]"] -- "hop 0 (E2EE)" --> B["Bob (Relay)\ndirect_peers: [Alice, Carol]"]
    B -- "hop 1 (same E2EE ciphertext)" --> C["Carol (NAT)\ndirect_peers: [Bob]"]
```

### How Topology-Aware Relaying Works
1. **Direct-peer advertisement:** In `CallSignalAction::Join` and `StateUpdate`, each participant advertises `direct_peers` (the peers it currently connects to directly).
2. **Roster propagation (`RosterSync`):** When Bob receives a join/leave/state update from Alice or Carol, Bob pushes a `CallSignalAction::RosterSync` to other connected call peers so Alice and Carol discover each other in the call roster.
3. **Zero-decryption forwarding:** When Bob receives Alice's `MediaFrameWire`:
   - `MediaRelayRouter::select_relay_targets` checks every connected call member in the roster and skips anyone already in `Alice.direct_peers` (or whose own `direct_peers` contains Alice).
   - In a **full mesh** (`A ↔ B ↔ C ↔ A`), **zero redundant relays** occur.
   - In a **partial mesh / NAT chain** (`A ↔ B ↔ C`), Bob increments `hop_count` (`0 → 1`) and forwards Alice's exact encrypted bytes over Bob→Carol's persistent media stream—without decrypting or re-encoding the media.
4. **Loop & replay protection (`SequenceWindow`):**
   - Each `(conversation_id, origin_peer_id, MediaLane)` tracks a 128-packet sliding bitmap (`highest_seq`, `seen_mask: u128`).
   - Duplicate packets arriving over multiple paths are dropped in O(1) time before forwarding or playback.
   - Late/out-of-order **video** frames (`seq < highest_seq`) are dropped as `StaleVideo` so an older frame never overwrites a newer frame on screen.
5. **Authorization & hop limits:** Packets are only forwarded when `origin_peer_id` is a verified member of that call's roster and `hop_count < max_hops` (default `2`), preventing open-relay abuse.
6. **Live telemetry:** `ActiveCallSnapshot` exposes `relayed_tx_packets` and `relayed_rx_packets`, displayed in both `chat-gui` and `chat-cli` call stages whenever relaying is active.

---

## Adaptive Audio Jitter Buffer & 20 ms Framing

Source: [`crates/chat/src/media.rs`](../crates/chat/src/media.rs) (`AudioMixer`, `PeerJitterBuffer`, `AudioCaptureDsp`)

- **20 ms voice frames (`AUDIO_FRAME_DURATION_MS = 20`):** Mic capture emits 50 packets/sec (e.g., 320 samples at 16 kHz), cutting 20 ms off capture latency compared to 40 ms frames. VAD hangover uses 16 frames (~320 ms) to preserve natural speech tails.
- **Per-peer sequence-ordered reassembly:** Remote packets are inserted via `AudioMixer::push_peer_audio_sequenced(origin_peer_id, sequence, &pcm, sample_rate)` into a `BTreeMap<u64, Vec<f32>>` so out-of-order arrivals (`1, 3, 2`) play in strict sequence (`1, 2, 3`).
- **RFC 3550 EWMA adaptive priming:**
  - Measures inter-arrival transit variation on continuous speech (ignoring VAD silence gaps > 250 ms) and adjusts target playout delay smoothly between **`40 ms` (min)** and **`160 ms` (max)**.
  - Holds playout in `priming` until `target_delay_ms` is buffered, eliminating initial stutter.
- **Smooth Packet Loss Concealment (PLC):**
  - If a small gap (1–3 missing packets) occurs while newer frames wait behind it, `synthesize_plc_frame` emits an attenuated decaying continuation of the previous frame instead of hard zero silence—preventing audible clicks/pops.
  - On buffer underrun (end of talkspurt), a short ramp-down tail fades smoothly to zero before re-entering priming.
- **Drift catch-up:** Total buffered audio per peer is capped at **`260 ms`** (`DEFAULT_JITTER_MAX_BUFFER_MS`); excess oldest frames are dropped so clock skew never accumulates latency over long calls.
- **Zero-delay local loopback:** `AudioMixer::push_peer_audio` disables adaptive priming for local microphone loopback testing in Settings.

---

## Video Capture, Scaling & Compression

Source: [`crates/chat/native/macos_av.m`](../crates/chat/native/macos_av.m), [`crates/storage/src/media.rs`](../crates/storage/src/media.rs), [`crates/chat/src/media.rs`](../crates/chat/src/media.rs), [`crates/chat-gui/src/video.rs`](../crates/chat-gui/src/video.rs)

- **macOS AVFoundation Capture:** Opens the camera at `1280×720` (falling back to `640×480` → `352×288`) and runs an **aspect-ratio-preserving center crop + bilinear BGRA→RGB24 scaler** to the selected resolution preset (`160×120`, `320×240`, `640×360` default, or `1280×720`) with zero face stretching. The capture loop paces frames against an `Instant` deadline (sleeping only the remaining interval) and polls AVFoundation every 8 ms to minimize frame-timing jitter.
- **Live Settings Updates:** Adjusting resolution, FPS, or mirror updates `NativeCameraTestHandle` and `NativeCallMediaHandle` in place without restarting the camera session.
- **Off-Thread Latest-Frame-Wins JPEG Compression:** Local self-preview updates immediately with zero encoding delay, while outbound network encoding runs on a dedicated latest-frame-wins background worker thread (`streuen-video-encoder`)—and is skipped completely when no other connected call peers are present. Outbound frames use pure-Rust `JpegEncoder` (`150–2000 kbps` maps to JPEG quality `55–88`), reducing a `640×360` frame from ~691 KB raw RGB24 to ~15–35 KB.
- **GPU Rendering (`chat-gui`):** `chat-gui` tracks lightweight monotonic frame generation counters (`active_call_light`, `camera_test_status_if_changed`) on a 60 Hz fast-path poll so it never re-decrypts chat history or clones unchanged RGB buffers; changed frames convert RGB24→BGRA `RenderImage` and explicitly drop superseded textures via `window.drop_image` to prevent GPU atlas leaks.

---

## End-to-End Security & Authentication

- Every audio and video frame is encrypted with **AES-256-GCM** using a per-packet key derived via **HKDF-SHA512** from the channel's post-quantum `ConversationKey` (exchanged via **X25519 + ML-KEM-1024**) and a random 16-byte per-packet `salt`.
- **Authenticated Associated Data (`media_packet_aad`):**
  ```text
  streuen-media-v1|<conversation_id>|<origin_peer_id>|<media_kind>|<sequence>
  ```
- Because `origin_peer_id` is bound into the AAD and `hop_count` is outside the AAD, a relay peer can increment `hop_count` to forward a packet without being able to forge the sender, alter the sequence, or inspect/modify the audio or video payload.
- If a receiver lacks the packet's `key_id` (e.g., after epoch rotation or via relay), it requests the wrapped key from the delivering peer (`from_peer`) via `SyncRequest::RequestConversationKey`.

---

## Key Source Files & Test Coverage

| Component | File | Automated Tests |
| :--- | :--- | :--- |
| Binary wire codec & relay router | [`crates/chat/src/call.rs`](../crates/chat/src/call.rs) | `media_frame_wire_binary_codec_roundtrip`, `media_relay_router_dedup_ordering_and_topology_selection` |
| Persistent media streams | [`crates/chat/src/libp2p/media_stream.rs`](../crates/chat/src/libp2p/media_stream.rs) | `end_to_end_voice_video_channel_invite_join_e2ee_media_and_drop`, `end_to_end_three_peer_relayed_encrypted_call_over_persistent_streams` |
| Adaptive jitter buffer & JPEG codec | [`crates/chat/src/media.rs`](../crates/chat/src/media.rs) | `adaptive_audio_jitter_buffer_reorders_and_conceals_loss`, `mulaw_codec_dsp_audio_mixer_and_video_pattern_roundtrip` |
| macOS HD camera capture | [`crates/chat/native/macos_av.m`](../crates/chat/native/macos_av.m) | Compiled via `crates/chat/build.rs` on macOS |
| GPUI video texture bridge | [`crates/chat-gui/src/video.rs`](../crates/chat-gui/src/video.rs) | `converts_valid_rgb_frame_to_render_image`, `rejects_invalid_rgb_frame` |
