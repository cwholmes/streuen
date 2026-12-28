# Development, Testing & Code Conventions

- **Scope:** Build, lint, and test commands across native, `--no-default-features`, and `wasm32`; test suite organization; and codebase conventions.
- **Primary sources:** [`Cargo.toml`](../Cargo.toml), [`.tool-versions`](../.tool-versions), [`crates/*/tests/`](../crates/)
- **Related docs:** [Index](./README.md) · [Architecture](./architecture.md) · [Clients](./clients.md)

---

## Verification Command Matrix

Run these checks before merging changes:

```sh
# 1. Native workspace lint (zero warnings allowed)
cargo clippy --workspace --all-targets -- -D warnings

# 2. Backend-agnostic core lint (zero libp2p dependency)
cargo clippy -p streuen-chat --no-default-features --all-targets -- -D warnings

# 3. Native test suite
cargo test --workspace

# 4. WASM targets (requires `rustup target add wasm32-unknown-unknown`)
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo clippy -p streuen-storage --target wasm32-unknown-unknown -- -D warnings
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo clippy -p streuen-chat --target wasm32-unknown-unknown --features web-media -- -D warnings
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo clippy -p streuen-call-ui --target wasm32-unknown-unknown --features yew -- -D warnings
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo clippy -p streuen-call-ui --target wasm32-unknown-unknown --features gpui -- -D warnings
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo clippy -p streuen-chat-gui --target wasm32-unknown-unknown -- -D warnings
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo clippy -p streuen-chat-web --target wasm32-unknown-unknown -- -D warnings
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo clippy -p streuen-chat-web --target wasm32-unknown-unknown --no-default-features --features gpui-ui -- -D warnings
```

---

## Test Suite Organization

Unit tests live in `#[cfg(test)]` blocks inside their owning modules; multi-node and workflow integration tests live under `crates/*/tests/`:

| Test Target | Scope | Network Requirement |
| :--- | :--- | :--- |
| `streuen-storage` unit + `tests/integration.rs` | PQ crypto, `IdentityChain`, Merkle DAG, CRDT, mailboxes, `FileStorage` | Offline |
| `streuen-chat` unit (`--lib`) | Wire codec, relay router, jitter buffer, DSP, tickets, `MediaKeyCache`, `InboundVideoDecoder`, `RotatingFileWriter` | Offline |
| `streuen-chat --test custom_backend` | Full E2EE chat + voice/video/screen-share call (with opt-in subscription & app audio) over an in-memory custom `NetworkBackend` (`--no-default-features`) | Offline |
| `streuen-chat --test p2p_sync` | Live multi-node `Libp2pBackend` DM/channel sync, PQ E2EE, pairing, revocation | Local TCP/QUIC loopback |
| `streuen-chat --test p2p_calls` | Live 2-peer and 3-peer relayed E2EE calls over persistent media streams | Local TCP/QUIC loopback |
| `streuen-call-ui --features gpui` | `CallWindowController` + `ScreenShareWindowController` lifecycle + `RenderImage` conversion | Offline (`NoopNetworkBackend`) |
| `streuen-chat-gui` | Theme persistence + palette contrast | Offline |
| `streuen-chat-cli --test ui_workflows` | Full TUI navigation, modals, call & screen-share picker controls, pop-out window routing, half-block guard | Offline (`NoopNetworkBackend`) |

---

## Native Screen Sharing Runtime Notes

- **macOS (12.3+ video, 13.0+ per-app audio):** Uses `ScreenCaptureKit` compiled from `crates/chat/native/macos_screen.m` via `build.rs`. Requires **Screen & System Audio Recording** permission in System Settings.
- **Windows (10 20348+ / 11 for per-app audio):** Uses `Windows.Graphics.Capture` (D3D11) and WASAPI Process Loopback via the `windows` crate.
- **Linux X11:** Pure-Rust `x11rb` (`XRandR` + EWMH) with PulseAudio/PipeWire-Pulse (`pactl` + `parec` from `pulseaudio-utils`) for per-application audio.
- **Linux Wayland:** Pure-Rust `ashpd` (`org.freedesktop.portal.ScreenCast`) + PipeWire via `gst-launch-1.0` (`gstreamer1.0-pipewire` / `gstreamer1.0-plugins-base`), plus `pactl` + `parec` for per-application audio.

---

## Codebase Conventions

- **Module boundaries:** Keep individual source files focused (< ~450–600 lines where practical) by splitting cohesive subsystems into module directories (`store/`, `crypto/`, `identity/`, `engine/`, `media/`, `media_plane/`, `call/`, `views/`, `ui/`).
- **No `libp2p` leakage:** Never add `libp2p` to `streuen-storage`, `streuen-call-ui`, or any frontend crate. Transport-specific code belongs strictly inside `crates/chat/src/network/libp2p/`.
- **Shared helpers over copy-paste:**
  - Native config & rotating logs → `streuen_chat::runtime` (`client-runtime` feature)
  - Browser device enumeration & WebAudio playback → `streuen_chat::media::web` (`web-media` feature)
  - Call telemetry/badge formatting, GPU texture caching, canvas blitting → `streuen_call_ui`
- **Secret hygiene:** Any type holding private keys, passphrases, or shared secrets must redact secrets in `Debug` and zeroize on drop (`ZeroizeOnDrop` / `Zeroizing`).
- **Lock ordering:** Always maintain `store` → `calls` → `audio_mixer` (see [`architecture.md`](./architecture.md#lock-ordering-invariant)).
- **Audio callback safety:** Never allocate inside `cpal` real-time audio callbacks and never call `.to_string()` on `cpal::Device` (use `native_audio::device_name`).
