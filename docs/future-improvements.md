# Future Improvements & Engineering Trade-Offs

> **Living Document:** Candidate upgrades beyond Streuen's current implementation. Each entry explains **why** to make the change, **what it improves**, and **the trade-offs** to weigh before building it.

## Quick Lookup

- [Audio Calls](#audio-calls)
- [Video Calls](#video-calls)
- [Networking, Streaming & Relaying](#networking-streaming--relaying)
- [Security, Identity & Storage](#security-identity--storage)
- [Clients & User Experience](#clients--user-experience)

---

## Audio Calls

### 1. Opus Audio Codec (Replacing G.711 μ-law)
- **Why:** G.711 μ-law uses a fixed 8 bits/sample—consuming **128 kbps** at 16 kHz and **384 kbps** at 48 kHz per peer with no compression or loss recovery.
- **What it improves:** Cuts voice bandwidth by **5–10×** (24–48 kbps for fullband/wideband speech), dramatically improves vocal clarity, and adds built-in In-Band Forward Error Correction (FEC), Discontinuous Transmission (DTX), and native Packet Loss Concealment (PLC).
- **Trade-offs:**
  - Most Rust Opus bindings (`audiopus` / `opus`) link against C `libopus`, complicating cross-compilation and `wasm32` builds (browser WASM would need WebCodecs / WASM-compiled `libopus` or a dual-codec negotiation path).
  - Higher CPU cost per frame than μ-law (still negligible on modern desktops, worth measuring on low-power devices).

### 2. Adaptive Acoustic Echo Cancellation (AEC) & ML Noise Suppression (RNNoise)
- **Why:** Today's `AudioCaptureDsp` uses RMS-based half-duplex ducking for echo reduction and a 1st-order high-pass filter + soft gate for noise suppression. On laptop speakers without headphones, double-talk can sound ducked or echo slightly, and keyboard/fan noise passes through.
- **What it improves:** Full-duplex speakerphone conversations with zero echo (via linear/nonlinear adaptive AEC like WebRTC APM or SpeexDSP) and crisp voice isolation against background noise (via pure-Rust `nnnoiseless` / RNNoise).
- **Trade-offs:**
  - `nnnoiseless` operates at 48 kHz in 10 ms frames, requiring resampling when users select 16/24 kHz and adding ~2–5% CPU per active speaker.
  - Real AEC requires tight synchronization between speaker playback timestamps and microphone capture buffers (sensitive to OS audio buffer drift and Bluetooth latency).

---

## Video Calls

### 3. Inter-Frame Video Codecs (H.264 / VP8 / AV1)
- **Why:** Per-frame JPEG (MJPEG) encodes every frame independently as a full keyframe (~15–40 KB/frame → ~1.8–4.8 Mbps at 640×360@15fps).
- **What it improves:** Temporal compression cuts video bandwidth by **5–10×** for equal or better visual quality, making smooth **720p30** and **1080p30** multi-party calls practical over home Wi-Fi and cellular links. On macOS, **VideoToolbox** provides hardware H.264/HEVC encode and decode at near-zero CPU/battery cost.
- **Trade-offs:**
  - Inter-frame codecs introduce **keyframe dependency**: dropping a single packet corrupts subsequent delta frames until a new keyframe (IDR) is requested via a PLI/FIR control message.
  - Platform fragmentation: VideoToolbox (macOS), MediaFoundation (Windows), VA-API/NVENC (Linux), and WebCodecs (browser) require per-platform wrappers or software fallback (`openh264` / `rav1e` / `vpx`), increasing build complexity and binary size.
  - Patent/licensing considerations for H.264/HEVC vs. royalty-free VP8/VP9/AV1.

### 4. Adaptive Bitrate (ABR), Congestion Feedback & Simulcast
- **Why:** Capture resolution, FPS, and JPEG quality are currently static user preferences. If one participant has a weak uplink or downlink, dropped frames spike without slowing the sender.
- **What it improves:** Smoother video under fluctuating bandwidth by automatically scaling quality/FPS/resolution based on outbound queue drop counts and lightweight receiver RTCP-like feedback (loss rate + jitter). With simulcast (sending a low-res + high-res layer), fast peers receive HD while slow peers receive SD.
- **Trade-offs:**
  - Adds feedback signaling and state machines to avoid oscillation (quality flapping up and down).
  - Simulcast increases sender CPU and upload bandwidth (~1.3×) in exchange for better heterogeneous multi-party quality.

### 5. Native Cross-Platform Camera Capture (Linux & Windows)
- **Why:** macOS uses native AVFoundation (`macos_av.m`), whereas Linux currently spawns a fresh `ffmpeg` subprocess per frame (`capture_single_ffmpeg_frame`) and Windows falls back to the virtual test pattern.
- **What it improves:** Smooth 15–30 FPS native webcam capture across macOS, Linux (V4L2 / PipeWire), and Windows (MediaFoundation) with lower CPU and no external `ffmpeg` binary dependency.
- **Trade-offs:**
  - Adds platform-specific crates (e.g., `nokhwa`) or OS C/FFI shims and extra CI testing across OS drivers.

---

## Networking, Streaming & Relaying

### 6. Unreliable Datagrams (QUIC RFC 9221 / WebRTC Unordered DataChannels)
- **Why:** Persistent libp2p streams eliminate per-packet substream overhead and isolate audio from video, but individual TCP/QUIC streams are still **reliable and ordered**—a single lost IP packet triggers transport retransmission and stalls newer packets on that same lane until recovered.
- **What it improves:** True zero head-of-line blocking within each media lane; lost audio/video packets are never retransmitted past their usefulness window, slashing tail latency on lossy Wi-Fi and cellular networks.
- **Trade-offs:**
  - `libp2p-quic` does not yet expose raw QUIC `DATAGRAM` frames through `NetworkBehaviour` / `ConnectionHandler`, requiring either an upstream libp2p extension or a parallel direct UDP/WebRTC side-channel.
  - Frames larger than the path MTU (~1200 bytes, e.g., video keyframes) require application-level fragmentation and reassembly (RTP-style).

### 7. Bandwidth-Saving Peer SFU Election & Upload Relay Mode
- **Why:** Today's peer relaying handles unreachable peers (NAT fallback), while directly connected peers still send full-mesh (`N - 1`) copies. In a 6+ person HD video call, a mobile/asymmetric-DSL user uploading 5 copies quickly saturates their uplink.
- **What it improves:** Allows bandwidth-constrained peers to mark themselves as "relay-upload" and transmit **1 copy** of their encrypted stream to an elected high-bandwidth peer ("dynamic peer SFU"), which fans out the ciphertext to everyone else.
- **Trade-offs:**
  - Increases load on the elected relay peer's upload link and adds 1 hop of latency (~15–50 ms) for relayed recipients.
  - Needs graceful failover (re-electing a new relay peer within <1 second if the current relay drops out of the call).

### 8. Opt-In Transport-Level Circuit Relay v2 Server Mode
- **Why:** `ChatBehaviour` currently runs `relay::client::Behaviour` only; peers without a public bootstrap relay cannot punch through double-symmetric NATs before joining a call.
- **What it improves:** Publicly reachable Streuen nodes (detected automatically via `autonat` / UPnP) can act as private, contact-scoped Circuit Relay v2 servers so friends behind strict NATs can connect and attempt DCUtR hole-punching without relying on third-party infrastructure.
- **Trade-offs:**
  - Uses the volunteer node's bandwidth and open sockets; requires strict rate limiting, reservation caps, and contact/channel allowlisting to prevent third-party relay abuse.

---

## Security, Identity & Storage

### 9. Safety Numbers / Out-of-Band Key Verification UX
- **Why:** Contact Tickets exchange root keys directly, but users have no visual fingerprint/QR comparison screen to confirm no MITM occurred when adding via untrusted channels.
- **What it improves:** Lets contacts verify each other's hybrid root identity (Ed25519 + ML-DSA-65) out-of-band with a concise safety number / emoji fingerprint and verified badge.
- **Trade-offs:**
  - Minimal code complexity; slight UX onboarding surface (kept optional so casual onboarding stays frictionless).

### 10. Automatic Per-Call Ephemeral Ratchet / Forward Secrecy (MLS / Sender Keys)
- **Why:** Call media currently derives per-packet keys from the channel's epoch `ConversationKey` via HKDF + salt. If a member leaves a channel without a key rotation, an old epoch key remains valid until rotated.
- **What it improves:** Tighter forward secrecy and post-compromise security for large channels by automatically rotating keys on member removal/device revocation (e.g., TreeKEM / MLS-style group key agreement).
- **Trade-offs:**
  - Significant protocol complexity for offline/partitioned P2P groups where concurrent commits can fork the key schedule.

### 11. Incremental Storage Engine (SQLite / Redb) & Attachment Chunking
- **Why:** `FileStorage` currently serializes the entire `LocalNodeState` JSON snapshot (`streuen_state.json`) on save. This is simple and reliable for thousands of messages, but grows slower with tens of thousands of messages or large binary attachments.
- **What it improves:** O(1) incremental writes, instant startup on huge histories, full-text search, and content-addressed file/image sharing without bloating memory.
- **Trade-offs:**
  - Adds database migration management and schema versioning compared to the single-file encrypted JSON snapshot.

---

## Clients & User Experience

### 12. Screen Sharing & Window Capture
- **Why:** Discord-style team channels frequently need screen or window sharing during voice/video calls.
- **What it improves:** Adds a second video track (or toggleable capture source) using OS screen capture APIs (ScreenCaptureKit on macOS, PipeWire/XDG Portal on Linux, DXGI on Windows).
- **Trade-offs:**
  - Requires additional OS privacy permissions and high-resolution/sharp-text encoding (benefits strongly from pairing with Improvement #3, inter-frame video codecs).

### 13. Unread Badges, Desktop Notifications & Push-to-Talk
- **Why:** Users in multi-channel environments benefit from knowing which DMs/channels have unread messages and having Push-to-Talk (PTT) in noisy rooms.
- **What it improves:** Faster triage across conversations, native OS notifications on incoming DMs/mentions, and cleaner voice channels via global PTT hotkey.
- **Trade-offs:**
  - Global PTT hotkeys on macOS require Accessibility/Input Monitoring permissions; read-cursor tracking adds small CRDT entries to `AccountStateLog`.
