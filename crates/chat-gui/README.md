# `streuen-chat-gui` (`crates/chat-gui`)

GPU-accelerated peer-to-peer chat, voice, and video client built with [GPUI](https://www.gpui.rs/), compiling for both **native desktop** (Tokio + persistent `FileStorage`) and **WebAssembly** (WebGPU/WebGL2 via `gpui_platform_web`).

## Build & Run

```sh
# Native desktop
cargo run --bin streuen-chat-gui

# Check WebAssembly target (also hosted via crates/chat-web --features gpui-ui)
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo check -p streuen-chat-gui --target wasm32-unknown-unknown
```

## Module Structure

- **`src/app/`** — `StreuenApp` state & initialization (`mod.rs`), 60 Hz event/media polling (`sync.rs`), modal workflows (`modals.rs`), identity/contact/channel/theme actions (`actions.rs`), and call/media controls (`calls.rs`).
- **`src/views/`** — Root `Render` (`mod.rs`), navigation rail / global call bar / status bar (`chrome.rs`), shared Merkle DAG feed (`message_feed.rs`), styled primitives (`components.rs`), `home.rs`, `direct_messages.rs`, `channels/{mod.rs, call_stage.rs}`, `settings/{mod.rs, appearance.rs, identity.rs, media.rs}`, `modals.rs`, and `help.rs`.
- **`src/theme.rs`** — Light/Dark mode, 6 accent presets, 4 surface palettes, persisted to `gui_theme.json` (native) or `localStorage` (`wasm32`).
- **`src/text_input.rs`** — Custom GPUI text input with clipboard, selection, and IME support.
- **`src/config.rs` (native)** — Thin wrapper over `streuen_chat::runtime::{ProjectConfig, initialize_file_logging}` (`streuen_chat_gui.log`).
- **`src/web.rs` (`wasm32`)** — Browser entry point bundling SIL-OFL Inter font and using `streuen_chat::media::web`.

## Key Features & Configuration

- Full parity with `streuen-chat-cli`: PQ E2EE DMs, Text/Voice/Video channels, multi-device pairing, inline & popped-out call windows (`streuen-call-ui`), screen sharing (whole monitor or single app + optional app audio) with inline tiles, dedicated pop-out screen-share windows, and fullscreen mode, plus live mic/speaker/camera tests.
- Shares `STREUEN_CHAT_DATA`, `STREUEN_PASSPHRASE`, `RUST_LOG`, and log-rotation env vars with `chat-cli`.

See [`docs/clients.md`](../../docs/clients.md) for shortcuts and configuration.
