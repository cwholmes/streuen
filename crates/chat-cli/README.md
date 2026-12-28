# `streuen-chat-cli` (`crates/chat-cli`)

Keyboard-driven terminal user interface (TUI) client built with [Ratatui](https://ratatui.rs/), [Crossterm](https://docs.rs/crossterm), and [Tokio](https://tokio.rs/), paired with a lazy native GPUI pop-out call window host (`streuen-call-ui`) for video calls.

## Build & Run

```sh
cargo run --bin streuen-chat-cli
cargo test -p streuen-chat-cli
```

## Module Structure

- **`src/main.rs`** — Runs `streuen_call_ui::gpui::create_standalone_host()` on the OS main thread (lazily initialized on call pop-out) while running the Ratatui + Tokio TUI on a worker thread.
- **`src/app.rs` & `src/event.rs`** — `App` event loop, domain event handlers, and 30 FPS `EventHandler`.
- **`src/config.rs` & `src/logging.rs`** — Thin wrappers over `streuen_chat::runtime` (`ProjectConfig` + size-bounded rotating `streuen_chat.log`).
- **`src/ui/`** — Root `State` (`mod.rs`), global active call bar (`call_bar.rs`), shared widgets (`widgets.rs`), `nav.rs`, `home.rs`, `direct_messages.rs`, `channels/{mod.rs, call_stage.rs, modals.rs}`, `settings/{mod.rs, media.rs}`, `chat_view.rs`, `input.rs`, and `help.rs`.
- **`tests/ui_workflows.rs`** — Offline TUI workflow, call control, pop-out window, and terminal render tests.

## Highlights & Configuration

- **5 tabs:** `[1] Home`, `[2] Direct Messages`, `[3] Channels` (Text `#`, Voice `🔊`, Video `📹`), `[4] Settings` (Identity & Network + 18 Audio/Video/DSP controls + live Mic/Speaker/Camera tests), `[5] Help`.
- **Pop-out call windows & screen sharing:** Active call video/screen shares are never rendered inside the terminal—press `s` / `Ctrl+E` to share a monitor or application (with optional per-app audio), `w` to watch a remote screen share (automatically popping it into the native GPUI call window), `o` / `Ctrl+O` to pop out or focus the call window, and `Shift+O` to close/dock it while keeping the call live.
- Shares `STREUEN_CHAT_DATA`, `STREUEN_PASSPHRASE`, `RUST_LOG`, `STREUEN_LOG_MAX_BYTES`, and `STREUEN_LOG_MAX_FILES` with `chat-gui`.

See [`docs/clients.md`](../../docs/clients.md) for the full shortcut and environment variable reference.
