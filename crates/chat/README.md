# `streuen-chat` (`crates/chat`)

Core cross-platform P2P chat, voice/video call, and synchronization library (`native` + `wasm32`).

## Cargo Features

| Feature | Default | Purpose |
| :--- | :---: | :--- |
| `libp2p-backend` | Yes | Enables `Libp2pBackend` (`src/network/libp2p/`). Disable with `--no-default-features` to build with a custom `NetworkBackend` and zero `libp2p` dependencies. |
| `client-runtime` | No | Native-only `runtime` module (`ProjectConfig`, `RotatingFileWriter`, `initialize_file_logging`) shared by `chat-gui` and `chat-cli`. |
| `web-media` | No | `wasm32`-only `media::web` module (`enumerate_browser_devices`, `play_mulaw_audio_frame`) shared by `chat-gui` (WASM) and `chat-web`. |

## Module Structure

- **`src/app/`** — `ChatApp` facade (`mod.rs`), call & video encoder lifecycle (`calls.rs`), `User`/`CurrentUser` (`users.rs`), `ChatAppError` (`error.rs`), and `ToChat`/`ToApp` events.
- **`src/engine/`** — Transport-agnostic protocol engine (`mod.rs`, `sync.rs`, `commands.rs`, `requests.rs`, `responses.rs`) for identity sync, Merkle DAG reconciliation, PQ key delivery, pairing, invites, mailboxes, and call signaling.
- **`src/network/`** — Pluggable `NetworkBackend` / `NetworkHandle` trait (`mod.rs`) and default `Libp2pBackend` (`libp2p/{mod.rs, behaviour.rs, media_stream.rs, waker_queue.rs}`).
- **`src/media_plane/`** — Independent Audio, Video & Screen async loops (`mod.rs`), `MediaKeyCache` (`key_cache.rs`), `DropOldestQueue` (`drop_oldest.rs`), and off-loop `InboundVideoDecoder` (`video_decoder.rs`).
- **`src/call/`** — `MediaFrameWire` binary codec (`wire.rs`), loop-free 4-track & subscription-aware `MediaRelayRouter` (`router.rs`), and `CallRegistry` (`registry.rs`).
- **`src/media/`** — G.711 μ-law & JPEG codecs (`codec.rs`), `AudioCaptureDsp` (`dsp.rs`), dual-track adaptive jitter buffer `AudioMixer` (`mixer.rs`), native `cpal`/AVFoundation/`ffmpeg` capture (`native_audio.rs`, `native_video.rs`, `native_call.rs`, `macos_av.rs`), cross-platform screen & per-app audio capture (`screen.rs`, `macos_screen.rs` / `native/macos_screen.m`, `windows_screen.rs`, `linux_screen.rs`, `linux_x11.rs`, `linux_wayland.rs`, `linux_audio.rs`), and browser WebAudio/MediaDevices (`web.rs`).
- **`src/protocol.rs` & `src/discovery.rs`** — CBOR `/streuen/sync/0.1.0` messages, `ContactTicket` / `PairingTicket`, and daily-rotating private rendezvous/Kademlia keys.
- **`src/runtime.rs`** — Native `ProjectConfig` and size-bounded `RotatingFileWriter` (`client-runtime`).

## Commands

```sh
cargo test -p streuen-chat
cargo test -p streuen-chat --no-default-features --test custom_backend
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo check -p streuen-chat --target wasm32-unknown-unknown --features web-media
```

See [`docs/architecture.md`](../../docs/architecture.md), [`docs/networking.md`](../../docs/networking.md), and [`docs/voice-and-video-calls.md`](../../docs/voice-and-video-calls.md).
