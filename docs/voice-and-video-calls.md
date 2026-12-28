# Real-Time Voice, Video & Screen-Sharing Calls

- **Scope:** Independent Audio/Video/Screen event loops, persistent binary media streams, peer-relayed E2EE forwarding, opt-in screen sharing (monitor or single application + per-application audio), adaptive jitter buffer, camera & screen capture/compression, and shared pop-out call & screen-share window UI.
- **Primary sources:** [`crates/chat/src/media_plane/`](../crates/chat/src/media_plane/), [`crates/chat/src/call/`](../crates/chat/src/call/), [`crates/chat/src/media/`](../crates/chat/src/media/), [`crates/chat/src/network/libp2p/media_stream.rs`](../crates/chat/src/network/libp2p/media_stream.rs), [`crates/call-ui/src/`](../crates/call-ui/src/)
- **Related docs:** [Index](./README.md) · [Architecture](./architecture.md) · [Security & Encryption](./security-and-encryption.md) · [Clients](./clients.md) · [Screen Sharing Plan](./projects/screen-sharing.md)

---

## End-to-End Media Pipeline

```mermaid
flowchart LR
    MIC["Mic (cpal, 20 ms)"] --> DSP["AudioCaptureDsp\nGain · HPF · Echo · AGC · VAD"]
    DSP --> MULAW["G.711 μ-law (50 pkt/s)"]
    CAM["Camera (AVFoundation 720p\n/ ffmpeg / test pattern)"] --> ENC["OutboundVideoEncoder\nLatest-Frame-Wins JPEG"]
    SCR["Screen Share\n(ScreenCaptureKit / WGC+WASAPI\n/ X11 x11rb / Wayland Portal)"] --> SENC["OutboundScreenEncoder\nAspect-Fit JPEG + Diff Skip"]
    SCR -. "Optional App Audio\n(Bypasses Mic VAD)" .-> ALOOP

    MULAW --> ALOOP["Audio Loop (media_plane/)\nMediaKeyCache RwLock + Relay"]
    ENC --> VLOOP["Video Loop (media_plane/)\nMediaKeyCache RwLock + Relay"]
    SENC --> SLOOP["Screen Loop (media_plane/)\nOpt-In Watch Subscription"]

    ALOOP --> JB["PeerJitterBuffer\nPer (PeerId, AudioTrack)\n40–160 ms Adaptive + PLC"]
    JB --> SPK["AudioMixer -> cpal Speaker"]
    VLOOP --> DEC["InboundVideoDecoder\nPer (UserId, VideoTrack)"]
    SLOOP --> DEC
    DEC --> UI["GPUI RenderImage / Yew Canvas\n(Inline · Call Window · Screen Window · Fullscreen)"]
```

---

## Independent Audio, Video & Screen Loops

Source: [`crates/chat/src/media_plane/`](../crates/chat/src/media_plane/) (`mod.rs`, `key_cache.rs`, `drop_oldest.rs`, `video_decoder.rs`), [`crates/chat/src/network/libp2p/media_stream.rs`](../crates/chat/src/network/libp2p/media_stream.rs)

Real-time media bypasses both `engine/` and `Mutex<LocalStore>`:

- **Substream handoff:** `MediaStreamBehaviour` negotiates `/streuen/media-audio/0.1.0`, `/streuen/media-video/0.1.0`, and `/streuen/media-screen/0.1.0` lazily (prioritizing audio, then camera video, then screen share) and hands raw `BoxedMediaStream` handles directly to `MediaPlaneHandle`.
- **Three lane loops (`run_media_lane_loop`):** Audio, Camera Video, and Screen Share each own an independent async loop, `MediaRelayRouter`, and per-peer writer/reader tasks backed by bounded drop-oldest queues (`DropOldestQueue`: **8** audio frames for concurrent voice + app audio, **2** camera frames, **2** screen frames). Large 720p/1080p screen frames never stall or evict camera video or voice audio.
- **Lock-free hot path (`MediaKeyCache`):** Active `ConversationKeyRing`s and authorized `PeerId -> UserId` mappings are cached in `Arc<RwLock<MediaKeyCache>>`, updated only on control-plane key/identity changes. Media TX/RX never blocks on `FileStorage::save()` or Argon2id disk writes.
- **Off-loop JPEG decode (`InboundVideoDecoder`):** Native inbound remote camera and screen JPEGs decode on a dedicated `streuen-video-decoder` thread keyed by `(UserId, VideoTrack)` (`Camera` vs `Screen`) so simultaneous camera + screen share from the same user never overwrite each other.

---

## Binary Wire Format (`MediaFrameWire`)

Source: [`crates/chat/src/call/wire.rs`](../crates/chat/src/call/wire.rs)

Frames are length-prefixed with a 4-byte big-endian `u32` (max `2 MiB`):

| Field | Size | Encoding |
| :--- | :--- | :--- |
| `version` | 1 B | `1u8` |
| `media_kind` | 5 B | `0` = `AudioMulaw(u32 rate)`, `1` = `VideoRgb(u16 w, u16 h)`, `2` = `VideoJpeg(u16 w, u16 h)`, `3` = `ScreenVideoJpeg(u16 w, u16 h)`, `4` = `ScreenVideoRgb(u16 w, u16 h)`, `5` = `ScreenAudioMulaw(u32 rate)` |
| `hop_count`, `max_hops` | 2 B | `u8`, `u8` (default `max_hops = 2`) |
| `sequence`, `epoch` | 16 B | Big-endian `u64`, `u64` |
| `key_id` | 32 B | Conversation key `ContentHash` |
| `nonce`, `salt` | 28 B | 12 B AES-GCM nonce + 16 B HKDF salt |
| `conversation_id`, `origin_peer_id` | `2+N`, `2+M` B | `u16` length-prefixed UTF-8 / multihash bytes |
| `ciphertext` | `4+C` B | `u32` length-prefixed AES-256-GCM ciphertext |

---

## Peer-Relayed E2EE Forwarding & Opt-In Screen Subscriptions

Source: [`crates/chat/src/call/router.rs`](../crates/chat/src/call/router.rs) (`MediaRelayRouter`), [`crates/chat/src/call/registry.rs`](../crates/chat/src/call/registry.rs)

When two call members (A and C) cannot connect directly due to NAT, a mutually connected member (B) forwards A's already-encrypted frames to C without decrypting them:

1. Call signaling (`Join`, `StateUpdate`, `CallAck`, `RosterSync`) advertises each peer's `direct_peers`, screen-sharing state (`screen_sharing`, `screen_share_audio`, `screen_share_label`), and opt-in `watching_screen_shares`.
2. `MediaRelayRouter::select_relay_targets` skips peers already directly connected to `origin_peer_id` (zero redundant relays in a full mesh). For screen-share tracks (`ScreenVideo` and `ScreenAudio`), `select_screen_origin_targets` and `select_screen_relay_targets` send frames **only** to peers actively watching that sharer (or intermediate relays bridging to an indirect watcher); when zero peers are watching, screen frames are not encoded or transmitted.
3. `SequenceWindow` (128-packet sliding bitmap per `(conv, origin, MediaTrack)`) isolates sequencing across `VoiceAudio`, `ScreenAudio`, `CameraVideo`, and `ScreenVideo`, dropping duplicates in O(1) time and stale out-of-order video/screen frames (`StaleVideo`).
4. Forwarding requires `origin_peer_id` to be in the call roster and `hop_count < max_hops`. Because `origin_peer_id` and `media_kind` are inside the AEAD AAD and `hop_count` is outside, relays cannot forge sender/track/sequence or read payloads.

---

## Audio Capture, DSP & Adaptive Jitter Buffer

Source: [`crates/chat/src/media/`](../crates/chat/src/media/) (`codec.rs`, `dsp.rs`, `mixer.rs`, `native_audio.rs`, `native_call.rs`, `web.rs`)

- **20 ms framing (`AUDIO_FRAME_DURATION_MS = 20`):** 50 pkt/s with pre-allocated scratch buffers in `cpal` audio callbacks (zero real-time thread heap allocations) and defensive device-name lookup (`device_name`) to avoid CoreAudio `Display` panics.
- **DSP (`dsp.rs`):** Gain, 1st-order high-pass noise suppression, playback-RMS acoustic echo ducking, AGC, and VAD with 16-frame (~320 ms) speech-tail hangover. Shared application audio bypasses mic VAD/DSP so continuous media audio is never chopped.
- **Dual-track adaptive jitter buffer (`mixer.rs`):** Keyed by `(PeerId, AudioTrack)` (`Voice` vs `ScreenAudio`), with per-track `BTreeMap<u64, Vec<f32>>` sequence reassembly, RFC 3550 EWMA delay targeting **40–160 ms**, decaying PLC on 1–3 packet gaps, smooth underrun fade-out, **260 ms** drift cap, per-stream screen audio mute (`remove_peer_track`), and `tanh` multi-speaker soft limiting.
- **Browser audio (`media/web.rs`):** Shared `enumerate_browser_devices` and `play_mulaw_audio_frame` (`WebAudio`) used by both `chat-gui` (WASM) and `chat-web` (Yew).

---

## Camera, Screen Sharing & Pop-Out Windows

Source: [`crates/chat/native/macos_av.m`](../crates/chat/native/macos_av.m), [`crates/chat/native/macos_screen.m`](../crates/chat/native/macos_screen.m), [`crates/chat/src/media/`](../crates/chat/src/media/) (`native_video.rs`, `screen.rs`, `macos_screen.rs`, `windows_screen.rs`, `linux_screen.rs`, `linux_x11.rs`, `linux_wayland.rs`, `linux_audio.rs`), [`crates/chat/src/app/calls.rs`](../crates/chat/src/app/calls.rs), [`crates/call-ui/src/`](../crates/call-ui/src/)

- **Camera capture & scaling:** macOS AVFoundation captures at `1280×720` with aspect-preserving center-crop bilinear scaling down to the configured preset (`160×120` to `1280×720`); Linux uses `ffmpeg` with test-pattern fallback; WASM emits test patterns.
- **Cross-platform screen sharing (Voice & Video channels):**
  - Supports sharing either a **whole monitor** (video only) or a **single application** (with optional isolated **per-application audio**), using aspect-preserving fit scaling (`720p` default, up to `1080p`, zero cropping) and `OutboundScreenEncoder` (JPEG quality `78–90` + fast pixel-fingerprint skip with 2 s keepalive).
  - **macOS:** `ScreenCaptureKit` (`macos_screen.m` / `macos_screen.rs`) enumerates `SCDisplay`s and visible `SCRunningApplication`s, captures hardware-scaled frames via `SCStream`, and isolates application audio (`capturesAudio = YES`, `excludesCurrentProcessAudio = YES`).
  - **Windows:** `Windows.Graphics.Capture` (`Direct3D11CaptureFramePool`, `windows_screen.rs`) captures monitors (`HMONITOR`) and application windows (`HWND`), paired with **WASAPI Process Loopback** (`PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE`, Windows 10 20348+ / Windows 11) for multi-process application audio.
  - **Linux X11:** Pure-Rust `x11rb` (`linux_x11.rs`) enumerates `XRandR` monitors and EWMH application windows and captures frames via `GetImage`, paired with PulseAudio/PipeWire-Pulse per-application audio (`linux_audio.rs`).
  - **Linux Wayland:** `xdg-desktop-portal` ScreenCast (`ashpd`, `linux_wayland.rs`) negotiates compositor-consented Monitor/Window capture over PipeWire (`gst-launch-1.0 pipewiresrc` inheriting the portal FD), paired with selectable PipeWire-Pulse per-application audio (`linux_audio.rs`, with `/proc` process-tree matching and automatic re-attach).
- **Shared Call & Dedicated Screen-Share Windows (`streuen-call-ui`):**
  - `CallWindowController` manages open/focus/theme/auto-dock lifecycles against any `CallWindowBackend`; `GpuiCallWindowView` displays watched screen shares prominently alongside cameras in both Voice and Video calls.
  - `ScreenShareWindowController` + `GpuiScreenShareWindowView` (`gpui/screen_window.rs`) allows native `chat-gui` users to pop any watched (or local) screen share into its own dedicated OS window (`↗ Window`) or toggle OS fullscreen (`⛶ Fullscreen` inline theater overlay or dedicated window fullscreen, `Esc` to exit).
  - **Native `chat-cli`:** Watching a remote screen share (`[w]`) automatically pops the screen share into the lazy standalone native GPUI call window (`GpuiStandaloneHost`).
  - **Zero-leak GPU textures:** `GpuiVideoTextureCache` tracks monotonic camera and screen generation counters (`ActiveCallLight`) and releases superseded `RenderImage`s via `window.drop_image`.
