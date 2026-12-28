# Screen Sharing Feature Implementation Plan

- **Status:** Implemented
- **Scope:** End-to-end encrypted screen sharing of a whole monitor or single application (with optional per-application audio) across macOS, Windows, and Linux (Wayland & X11), for both Voice and Video channels, in `chat-cli` and native `chat-gui`.
- **Related docs:** [Index](../README.md) · [Voice & Video Calls](../voice-and-video-calls.md) · [Clients](../clients.md) · [Architecture](../architecture.md) · [Development](../development.md)

---

## Architecture Overview

```mermaid
flowchart LR
    subgraph Capture["Cross-Platform Capture (crates/chat/src/media/)"]
        MAC["macOS\nScreenCaptureKit\n(macos_screen.m)\nVideo + Per-App Audio"]
        WIN["Windows\nWGC (Direct3D11)\n+ WASAPI Process Loopback"]
        LX11["Linux X11\nx11rb (XRandR + XShm)\n+ Pulse/PipeWire App Audio"]
        LWAY["Linux Wayland\nxdg-desktop-portal (ashpd)\n+ PipeWire Video & App Audio"]
        EXT["External Frame Hook\n(Tests / Future Web)"]
    end

    subgraph Encode["Off-Loop Encoding"]
        SENC["OutboundScreenEncoder\n(Latest-Frame-Wins JPEG\n+ Change Detection)"]
        SAUD["App Audio Resampler\n(20 ms G.711 μ-law,\nBypasses Mic VAD/DSP)"]
    end

    subgraph Plane["E2EE Media Plane (media_plane/)"]
        SLANE["Screen Lane\n/streuen/media-screen/0.1.0\nDropOldestQueue(2)"]
        ALANE["Audio Lane\n/streuen/media-audio/0.1.0\nDropOldestQueue(8)"]
        SUB["Subscription Filter\n(Send Only to Watchers\n& Relay Hops)"]
    end

    subgraph Rx["Receiver Pipeline"]
        SDEC["InboundVideoDecoder\nKeyed by (UserId, VideoTrack)"]
        MIX["AudioMixer\nKeyed by (PeerId, AudioTrack)\nIndependent Jitter Buffers"]
    end

    subgraph UI["Frontend Presentation"]
        CLI["chat-cli (TUI)\n[s] Picker · [w] Watch\n-> Auto Pop-Out Call Window"]
        GUI["chat-gui (Native GPUI)\nInline Tile (Like Camera)\n-> Pop-Out Window / Fullscreen"]
    end

    MAC --> SENC
    MAC -. "App Audio" .-> SAUD
    WIN --> SENC
    WIN -. "App Audio" .-> SAUD
    LX11 --> SENC
    LX11 -. "App Audio" .-> SAUD
    LWAY --> SENC
    LWAY -. "App Audio" .-> SAUD
    EXT --> SENC
    SENC --> SUB --> SLANE
    SAUD --> SUB --> ALANE
    SLANE --> SDEC
    ALANE --> MIX
    SDEC --> CLI
    SDEC --> GUI
```

---

## Key Design Decisions

1. **Voice & Video Channels:** Screen sharing is enabled in both `ChannelKind::Voice` and `ChannelKind::Video` calls. In a Voice channel, starting or watching a screen share dynamically activates the screen-share stage in `chat-gui` and switches `GpuiCallWindowView` from the voice avatar stage to the media stage.
2. **Simultaneous Camera + Screen Share & Multi-Sharer Support:** Screen-share video and application audio use distinct tracks from camera video and mic audio, so users can share their screen while keeping their camera on, and multiple call members can share simultaneously.
3. **Opt-In Viewer Subscription:** Sharers advertise `screen_sharing`, `screen_share_audio`, and `screen_share_label` in call signaling. Viewers opt in via `watching_screen_shares`; sharers skip encoding/sending screen video and app audio when nobody is watching, and only transmit to watching peers (plus required relay hops). Receivers also gate `ScreenAudioMulaw` playback on `watched_screen_shares` and per-stream audio mute.
4. **Full Cross-Platform Native Support:** Targets **macOS**, **Windows**, and **Linux (both Wayland and X11)** behind a unified platform abstraction in [`crates/chat/src/media/screen.rs`](../../crates/chat/src/media/screen.rs).
5. **Fullscreen & Pop-Out in Native App:** Watched screen shares appear inline alongside camera tiles with per-tile **Pop Out** (dedicated OS window) and **Fullscreen** (inline theater mode + OS fullscreen in main window, or OS fullscreen inside the popped-out screen-share window; `Esc` exits cleanly).
6. **Dedicated Screen Lane & Track Isolation:**
   - Dedicated `/streuen/media-screen/0.1.0` (`MediaLane::Screen`) substream prevents large 720p/1080p screen frames from blocking or evicting camera frames or voice packets.
   - `ScreenAudioMulaw` shares `MediaLane::Audio` (with `MAX_AUDIO_QUEUE_FRAMES` raised from `4` to `8`).
   - `MediaRelayRouter::SequenceWindow` is keyed by `(ConversationId, PeerId, MediaTrack)` (`VoiceAudio`, `ScreenAudio`, `CameraVideo`, `ScreenVideo`), `AudioMixer` is keyed by `(PeerId, AudioTrack)` (`Voice`, `ScreenAudio`), and `InboundVideoDecoder` is keyed by `(UserId, VideoTrack)` (`Camera`, `Screen`).

---

## Phased Implementation Breakdown

### Phase 1: Settings, Wire Protocol & Call Registry (`streuen-storage`, `streuen-chat`)
- **Storage Settings ([`crates/storage/src/media.rs`](../../crates/storage/src/media.rs)):** `ScreenShareResolution` (`Hd720p` 1280×720 default, `FullHd1080p` 1920×1080) and backward-compatible `#[serde(default)]` screen-share fields on `MediaSettings` (`screen_share_resolution`, `screen_share_fps`, `screen_share_bitrate_kbps`, `screen_share_audio_default`).
- **Wire Format & Signaling ([`crates/chat/src/call/wire.rs`](../../crates/chat/src/call/wire.rs)):**
  - `MediaLane::{Audio, Video, Screen}` and `MediaTrack::{VoiceAudio, ScreenAudio, CameraVideo, ScreenVideo}`.
  - `EncryptedMediaKind` tags `3` (`ScreenVideoJpeg`), `4` (`ScreenVideoRgb`), `5` (`ScreenAudioMulaw`) with distinct AAD tags.
  - `#[serde(default)]` signaling fields on `CallSignalAction::Join`, `CallSignalAction::StateUpdate`, `CallParticipant`, and `CallParticipantWire`: `screen_sharing`, `screen_share_audio`, `screen_share_label`, `watching_screen_shares`.
- **Relay Router & Substreams ([`crates/chat/src/call/router.rs`](../../crates/chat/src/call/router.rs), [`crates/chat/src/network/libp2p/media_stream.rs`](../../crates/chat/src/network/libp2p/media_stream.rs)):**
  - `SequenceWindow` keyed by `(ConversationId, PeerId, MediaTrack)`.
  - Subscription-aware routing (`select_screen_targets`) targeting watchers and relay hops needed to reach indirect watchers.
  - `/streuen/media-screen/0.1.0` persistent binary substream & `MediaStreamSinks::screen_tx`.
- **Registry, Mixer, Decoder & Media Plane ([`crates/chat/src/call/registry.rs`](../../crates/chat/src/call/registry.rs), [`crates/chat/src/media/mixer.rs`](../../crates/chat/src/media/mixer.rs), [`crates/chat/src/media_plane/`](../../crates/chat/src/media_plane/)):**
  - `LocalCallSession`, `ActiveCallSnapshot`, and `CallReadHandle` extended with screen share metadata, watched/muted sets, frames, and monotonic generation counters.
  - `AudioMixer` keyed by `(PeerId, AudioTrack)`; `InboundVideoDecoder` keyed by `(UserId, VideoTrack)`; 3rd independent `MediaLane::Screen` loop.

### Phase 2: Cross-Platform Native Capture (`crates/chat/src/media/`)
- **macOS (`macos_screen.m` + `macos_screen.rs`):** `ScreenCaptureKit` (`SCShareableContent`, `SCContentFilter`, `SCStream`) for monitors, single running applications, hardware aspect-fit scaling, and per-application audio (`capturesAudio = YES`, `excludesCurrentProcessAudio = YES`).
- **Windows (`windows_screen.rs`):** `Windows.Graphics.Capture` (`Direct3D11CaptureFramePool`) for monitors (`HMONITOR`) and application windows (`HWND`), plus **WASAPI Process Loopback** (`PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE`) for multi-process per-application audio.
- **Linux X11 (`linux_x11.rs`):** Pure-Rust `x11rb` (`XRandR` + EWMH + `XShmGetImage`) for monitors and application windows.
- **Linux Wayland (`linux_wayland.rs`):** `xdg-desktop-portal` ScreenCast (`ashpd`) + PipeWire (`pipewire-rs`, default-on Linux feature `linux-wayland-pipewire`) for compositor-consented monitor/window capture.
- **Linux Per-App Audio (`linux_audio.rs`):** Shared across Wayland & X11 via PulseAudio / PipeWire-Pulse (`pactl` + `parec --monitor-stream` with `/proc` process-tree matching and `pactl subscribe` auto-reattach).
- **`ChatApp` API & Encoder ([`crates/chat/src/app/calls.rs`](../../crates/chat/src/app/calls.rs)):** `enumerate_screen_share_sources`, `enumerate_app_audio_sources`, `start_screen_share`, `stop_screen_share`, `watch_screen_share`, `stop_watching_screen_share`, `toggle_screen_share_audio_mute`, external test hooks, and `OutboundScreenEncoder` (latest-frame-wins JPEG with frame-diff skip).

### Phase 3: Shared Call & Dedicated Screen-Share Windows (`streuen-call-ui`)
- Extended `CallDataSource`, `CallCommand`, `GpuiVideoTextureCache`, and `GpuiCallWindowView` to render watched screen shares prominently in both Voice and Video calls, with roster Watch/Viewing controls and Share Screen controls.
- New dedicated `GpuiScreenShareWindowView` & `ScreenShareWindowController` (`crates/call-ui/src/gpui/screen_window.rs`) for independent OS screen-share windows with fullscreen toggle (`window.toggle_fullscreen()`), stream audio mute, dock, and stop-watching controls.
- Updated `YewCallWindow` for WASM compatibility.

### Phase 4: CLI Experience (`streuen-chat-cli`)
- `[s]` / `[Ctrl+E]` opens TUI Screen Share Picker modal (Monitors vs Applications, with `[Space]` per-app audio toggle on Applications; Wayland portal mode + audio stream selector on Wayland) or stops active sharing.
- `[w]` watches a remote screen share (with selector modal when 2+ peers are sharing) and automatically pops out / focuses the native GPUI call window.
- `[W]` stops watching screen shares.

### Phase 5: Native GUI Experience (`streuen-chat-gui`)
- `"🖥 Share Screen"` / `"🖥 Stop Sharing"` button (`Ctrl+Shift+S`) opens `ActiveModal::StartScreenShare` (Applications vs Monitors tabs, conditional application audio checkbox, macOS Screen Recording permission guidance).
- Call roster displays `🖥 Sharing: <Label>` badges (`🔊` if app audio) with interactive **Watch / Stop Watching** buttons.
- Watched screen shares render inline in the call stage grid alongside cameras with per-tile **Mute Stream Audio**, **↗ Pop Out** (dedicated OS window), **⛶ Fullscreen** (full-viewport theater overlay + OS fullscreen, `Esc` to exit), and **✕ Stop** controls.
- Media Settings subsection for screen-share resolution, FPS, bitrate, and default app-audio preference.

---

## Verification Plan

- Unit tests: `MediaFrameWire` binary round-trip, `MediaRelayRouter` 4-track sequencing & subscription routing, `AudioMixer` dual-track mixing, aspect-fit scaler, `GpuiVideoTextureCache`, `ScreenShareWindowController`.
- Integration tests: 2-node direct & 3-node relayed E2EE screen share + app audio + simultaneous camera in Voice & Video channels (`crates/chat/tests/p2p_calls.rs`), custom backend (`custom_backend.rs`), and CLI workflow tests (`crates/chat-cli/tests/ui_workflows.rs`).
- Full lint & build verification per [Development Command Matrix](../development.md#verification-command-matrix).
