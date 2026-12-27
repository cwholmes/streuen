# Real-Time Voice & Video Calls

- **Scope:** Independent Audio/Video event loops, persistent binary media streams, peer-relayed E2EE forwarding, adaptive jitter buffer, video capture/compression, and shared pop-out call window UI.
- **Primary sources:** [`crates/chat/src/media_plane/`](../crates/chat/src/media_plane/), [`crates/chat/src/call/`](../crates/chat/src/call/), [`crates/chat/src/media/`](../crates/chat/src/media/), [`crates/chat/src/network/libp2p/media_stream.rs`](../crates/chat/src/network/libp2p/media_stream.rs), [`crates/call-ui/src/`](../crates/call-ui/src/)
- **Related docs:** [Index](./README.md) · [Architecture](./architecture.md) · [Security & Encryption](./security-and-encryption.md) · [Clients](./clients.md)

---

## End-to-End Media Pipeline

```mermaid
flowchart LR
    MIC["Mic (cpal, 20 ms)"] --> DSP["AudioCaptureDsp\nGain · HPF · Echo · AGC · VAD"]
    DSP --> MULAW["G.711 μ-law (50 pkt/s)"]
    CAM["Camera (AVFoundation 720p\n/ ffmpeg / test pattern)"] --> ENC["OutboundVideoEncoder\nLatest-Frame-Wins JPEG"]

    MULAW --> ALOOP["Audio Loop (media_plane/)\nMediaKeyCache RwLock + Relay"]
    ENC --> VLOOP["Video Loop (media_plane/)\nMediaKeyCache RwLock + Relay"]

    ALOOP --> JB["PeerJitterBuffer\n40–160 ms Adaptive + PLC"]
    JB --> SPK["AudioMixer -> cpal Speaker"]
    VLOOP --> DEC["InboundVideoDecoder\nPer-Sender Latest-Frame JPEG"]
    DEC --> UI["GPUI RenderImage / Yew Canvas\n(Inline or Pop-Out via call-ui)"]
```

---

## Independent Audio & Video Loops

Source: [`crates/chat/src/media_plane/`](../crates/chat/src/media_plane/) (`mod.rs`, `key_cache.rs`, `drop_oldest.rs`, `video_decoder.rs`), [`crates/chat/src/network/libp2p/media_stream.rs`](../crates/chat/src/network/libp2p/media_stream.rs)

Real-time media bypasses both `engine/` and `Mutex<LocalStore>`:

- **Substream handoff:** `MediaStreamBehaviour` negotiates `/streuen/media-audio/0.1.0` and `/streuen/media-video/0.1.0` lazily (prioritizing audio) and hands raw `BoxedMediaStream` handles directly to `MediaPlaneHandle`.
- **Two lane loops (`run_media_lane_loop`):** Audio and Video each own an independent async loop, `MediaRelayRouter`, and per-peer writer/reader tasks backed by bounded drop-oldest queues (`DropOldestQueue`: **4** audio frames / **2** video frames). A slow link to one peer never stalls other peers or the other lane.
- **Lock-free hot path (`MediaKeyCache`):** Active `ConversationKeyRing`s and authorized `PeerId -> UserId` mappings are cached in `Arc<RwLock<MediaKeyCache>>`, updated only on control-plane key/identity changes. Media TX/RX never blocks on `FileStorage::save()` or Argon2id disk writes.
- **Off-loop JPEG decode (`InboundVideoDecoder`):** Native inbound remote JPEGs decode on a dedicated `streuen-video-decoder` thread with per-sender latest-frame-wins slots and round-robin fairness.

---

## Binary Wire Format (`MediaFrameWire`)

Source: [`crates/chat/src/call/wire.rs`](../crates/chat/src/call/wire.rs)

Frames are length-prefixed with a 4-byte big-endian `u32` (max `2 MiB`):

| Field | Size | Encoding |
| :--- | :--- | :--- |
| `version` | 1 B | `1u8` |
| `media_kind` | 5 B | `0` = `AudioMulaw(u32 rate)`, `1` = `VideoRgb(u16 w, u16 h)`, `2` = `VideoJpeg(u16 w, u16 h)` |
| `hop_count`, `max_hops` | 2 B | `u8`, `u8` (default `max_hops = 2`) |
| `sequence`, `epoch` | 16 B | Big-endian `u64`, `u64` |
| `key_id` | 32 B | Conversation key `ContentHash` |
| `nonce`, `salt` | 28 B | 12 B AES-GCM nonce + 16 B HKDF salt |
| `conversation_id`, `origin_peer_id` | `2+N`, `2+M` B | `u16` length-prefixed UTF-8 / multihash bytes |
| `ciphertext` | `4+C` B | `u32` length-prefixed AES-256-GCM ciphertext |

---

## Peer-Relayed E2EE Forwarding

Source: [`crates/chat/src/call/router.rs`](../crates/chat/src/call/router.rs) (`MediaRelayRouter`), [`crates/chat/src/call/registry.rs`](../crates/chat/src/call/registry.rs)

When two call members (A and C) cannot connect directly due to NAT, a mutually connected member (B) forwards A's already-encrypted frames to C without decrypting them:

1. Call signaling (`Join`, `StateUpdate`, `CallAck`, `RosterSync`) advertises each peer's `direct_peers`.
2. `MediaRelayRouter::select_relay_targets` skips peers already directly connected to `origin_peer_id` (zero redundant relays in a full mesh).
3. `SequenceWindow` (128-packet sliding bitmap per `(conv, origin, lane)`) drops duplicates in O(1) time and drops stale out-of-order video frames (`StaleVideo`).
4. Forwarding requires `origin_peer_id` to be in the call roster and `hop_count < max_hops`. Because `origin_peer_id` is inside the AEAD AAD and `hop_count` is outside, relays cannot forge sender/sequence or read payloads.

---

## Audio Capture, DSP & Adaptive Jitter Buffer

Source: [`crates/chat/src/media/`](../crates/chat/src/media/) (`codec.rs`, `dsp.rs`, `mixer.rs`, `native_audio.rs`, `native_call.rs`, `web.rs`)

- **20 ms framing (`AUDIO_FRAME_DURATION_MS = 20`):** 50 pkt/s with pre-allocated scratch buffers in `cpal` audio callbacks (zero real-time thread heap allocations) and defensive device-name lookup (`device_name`) to avoid CoreAudio `Display` panics.
- **DSP (`dsp.rs`):** Gain, 1st-order high-pass noise suppression, playback-RMS acoustic echo ducking, AGC, and VAD with 16-frame (~320 ms) speech-tail hangover.
- **Adaptive jitter buffer (`mixer.rs`):** Per-peer `BTreeMap<u64, Vec<f32>>` sequence reassembly, RFC 3550 EWMA delay targeting **40–160 ms**, decaying PLC on 1–3 packet gaps, smooth underrun fade-out, **260 ms** drift cap, and `tanh` multi-speaker soft limiting.
- **Browser audio (`media/web.rs`):** Shared `enumerate_browser_devices` and `play_mulaw_audio_frame` (`WebAudio`) used by both `chat-gui` (WASM) and `chat-web` (Yew).

---

## Video Capture, Compression & Pop-Out Call Windows

Source: [`crates/chat/native/macos_av.m`](../crates/chat/native/macos_av.m), [`crates/chat/src/media/native_video.rs`](../crates/chat/src/media/native_video.rs), [`crates/chat/src/app/calls.rs`](../crates/chat/src/app/calls.rs), [`crates/call-ui/src/`](../crates/call-ui/src/)

- **Capture & scaling:** macOS AVFoundation captures at `1280×720` with aspect-preserving center-crop bilinear scaling down to the configured preset (`160×120` to `1280×720`); Linux uses `ffmpeg` with test-pattern fallback; WASM emits test patterns.
- **Encoding (`OutboundVideoEncoder`):** Local preview updates immediately while JPEG encoding (`150–2000 kbps` → quality `55–88`) runs on a dedicated latest-frame-wins worker thread and is skipped when no remote call peers are connected.
- **Shared Pop-Out Call Window (`streuen-call-ui`):**
  - `CallWindowController` manages open/focus/theme/auto-dock lifecycles against any `CallWindowBackend`.
  - **Native `chat-gui`:** `GpuiEmbeddedBackend` opens a second OS GPUI window on the existing app.
  - **Native `chat-cli`:** `GpuiStandaloneHost` runs on the OS main thread and lazily boots a native GPUI call window on `[o]` / `Ctrl+O` (video is never drawn inside the terminal during active calls).
  - **WASM GPUI (`chat-gui` / `chat-web --features gpui-ui`):** `GpuiOverlayBackend` renders a floating modal overlay inside the single WebGPU/WebGL2 canvas.
  - **WASM Yew (`chat-web`):** `YewCallWindowBackend` + `<YewCallWindow>` renders a floating DOM modal with 2D canvas blitting (`blit_rgb_to_canvas`).
  - **Zero-leak GPU textures:** `GpuiVideoTextureCache` tracks monotonic frame generations (`active_call_light`) and releases superseded `RenderImage`s via `window.drop_image`.
