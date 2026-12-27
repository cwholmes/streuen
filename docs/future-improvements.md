# Future Improvements & Engineering Trade-Offs

- **Scope:** Evaluated candidate upgrades beyond Streuen's current implementation—explaining **why**, **what improves**, and **trade-offs**.
- **Related docs:** [Index](./README.md) · [Roadmap](./roadmap.md) · [Voice & Video Calls](./voice-and-video-calls.md) · [Networking](./networking.md)

---

## Audio Calls

### 1. Opus Audio Codec (Replacing G.711 μ-law)
- **Why:** G.711 μ-law uses fixed 8 bits/sample (128 kbps at 16 kHz, 384 kbps at 48 kHz per peer) with no compression or loss recovery.
- **Improves:** 5–10× lower voice bandwidth (24–48 kbps), higher clarity, built-in FEC, DTX, and native PLC.
- **Trade-offs:** C `libopus` complicates cross-compilation and `wasm32` builds (browser needs WebCodecs or WASM-compiled `libopus`); slightly higher CPU per frame.

### 2. Adaptive AEC & ML Noise Suppression (RNNoise)
- **Why:** `AudioCaptureDsp` ([`crates/chat/src/media/dsp.rs`](../crates/chat/src/media/dsp.rs)) uses RMS-based half-duplex ducking and a 1st-order HPF + soft gate.
- **Improves:** Full-duplex speakerphone calls without ducking and clean voice isolation against keyboard/fan noise (`nnnoiseless` / WebRTC APM).
- **Trade-offs:** `nnnoiseless` requires 48 kHz 10 ms frames (+2–5% CPU); true AEC requires tight speaker/mic clock synchronization sensitive to Bluetooth drift.

---

## Video Calls

### 3. Inter-Frame Video Codecs (H.264 / VP8 / AV1)
- **Why:** Per-frame JPEG encodes every frame as a keyframe (~15–40 KB/frame → ~1.8–4.8 Mbps at 640×360@15fps).
- **Improves:** 5–10× lower video bandwidth for smooth 720p30/1080p30 multi-party calls; hardware VideoToolbox on macOS gives near-zero CPU/battery cost.
- **Trade-offs:** Keyframe dependency (dropped packets need PLI/FIR recovery), per-platform wrappers (VideoToolbox, MediaFoundation, VA-API, WebCodecs), and H.264/HEVC licensing vs. VP8/AV1.

### 4. Adaptive Bitrate (ABR), Congestion Feedback & Simulcast
- **Why:** Resolution, FPS, and JPEG quality are currently static user preferences.
- **Improves:** Smooth video under changing bandwidth by scaling quality/FPS from queue-drop counts and receiver loss/jitter reports; simulcast serves HD to fast peers and SD to constrained peers.
- **Trade-offs:** Added congestion-control state machines to avoid oscillation; simulcast raises sender upload ~1.3×.

### 5. Native Cross-Platform Camera Capture (Linux, Windows & Browser `getUserMedia`)
- **Why:** macOS uses native AVFoundation (`macos_av.m`), while Linux spawns `ffmpeg` per frame ([`crates/chat/src/media/native_video.rs`](../crates/chat/src/media/native_video.rs)) and Windows/WASM fall back to the virtual test pattern.
- **Improves:** Smooth 15–30 FPS webcam capture across Linux (V4L2/PipeWire), Windows (MediaFoundation), and browsers without external `ffmpeg`.
- **Trade-offs:** Platform-specific capture dependencies (e.g., `nokhwa`) and extra OS driver test matrix.

---

## Networking, Streaming & Relaying

### 6. Unreliable Datagrams (QUIC RFC 9221 / WebRTC Unordered DataChannels)
- **Why:** Persistent streams isolate audio from video, but TCP/QUIC streams are still reliable and ordered—one lost IP packet can stall newer frames on that lane.
- **Improves:** Zero intra-lane head-of-line blocking and lower tail latency on lossy Wi-Fi/cellular.
- **Trade-offs:** `libp2p-quic` does not yet expose raw QUIC `DATAGRAM` frames through `NetworkBehaviour`; frames larger than ~1200 B require application-level fragmentation/reassembly.

### 7. Dynamic Peer SFU Election & Upload Relay Mode
- **Why:** Directly connected peers currently send full-mesh (`N - 1`) copies, saturating asymmetric uplinks in 6+ person HD video calls.
- **Improves:** Constrained peers upload 1 encrypted stream to an elected high-bandwidth peer that fans out ciphertext to the call.
- **Trade-offs:** Higher upload load on the elected peer, +1 hop latency (~15–50 ms), and <1s failover re-election logic.

### 8. Opt-In Circuit Relay v2 Server Mode
- **Why:** `ChatBehaviour` ([`crates/chat/src/network/libp2p/behaviour.rs`](../crates/chat/src/network/libp2p/behaviour.rs)) currently runs `relay::client::Behaviour` only.
- **Improves:** Publicly reachable Streuen nodes can act as private, contact-scoped Circuit Relay v2 servers so friends behind double-symmetric NATs connect without third-party infrastructure.
- **Trade-offs:** Consumes volunteer bandwidth/sockets; requires strict rate limiting and contact allowlists.

---

## Security, Identity & Storage

### 9. Safety Numbers / Out-of-Band Key Verification UX
- **Why:** Contact Tickets exchange root keys directly, without a visual fingerprint/QR verification screen.
- **Improves:** Confirms hybrid root identity (Ed25519 + ML-DSA-65) out-of-band with a concise safety number and verified badge.
- **Trade-offs:** Minimal code; small optional UX surface.

### 10. Continuous Asymmetric Ratcheting (Double Ratchet / PQ-MLS)
- **Why:** Messages and call packets derive per-message/per-packet keys from an epoch `ConversationKey` rotated on revocation rather than ratcheted on every turn.
- **Improves:** Stronger continuous forward secrecy and post-compromise security for DMs (Double Ratchet) and large groups (MLS / TreeKEM).
- **Trade-offs:** Complex concurrent commit reconciliation in offline/partitioned P2P groups.

### 11. Incremental Storage Engine (SQLite / Redb) & Attachment Chunking
- **Why:** `FileStorage` ([`crates/storage/src/store/backend.rs`](../crates/storage/src/store/backend.rs)) serializes the full `LocalNodeState` JSON snapshot on save.
- **Improves:** O(1) incremental writes, fast startup on huge histories, full-text search, and content-addressed file/image sharing.
- **Trade-offs:** Schema migrations and additional storage crate dependencies compared to single-file encrypted JSON.

---

## Clients & User Experience

### 12. Screen Sharing & Window Capture
- **Why:** Team channels benefit from screen/window sharing during calls.
- **Improves:** Adds a toggleable screen capture track (ScreenCaptureKit on macOS, PipeWire/Portal on Linux, DXGI on Windows).
- **Trade-offs:** Extra OS permissions and high-detail encoding (pairs best with Improvement #3).

### 13. Unread Badges, Desktop Notifications & Push-to-Talk
- **Why:** Multi-channel triage and noisy voice rooms benefit from unread indicators, OS notifications, and PTT.
- **Improves:** Faster message triage and cleaner voice channels.
- **Trade-offs:** Global PTT hotkeys on macOS require Accessibility/Input Monitoring permissions; read-cursor sync adds small CRDT entries to `AccountStateLog`.
