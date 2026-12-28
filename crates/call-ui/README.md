# `streuen-call-ui` (`crates/call-ui`)

Shared pop-out voice & video call window controller, telemetry/badge formatters, and cross-platform UI backends for `chat-gui`, `chat-cli`, and `chat-web`.

## Cargo Features

| Feature | Purpose |
| :--- | :--- |
| `gpui` | Enables GPUI call window views (`GpuiEmbeddedBackend` + `GpuiStandaloneHost` on native, `GpuiOverlayBackend` on `wasm32`) and `GpuiVideoTextureCache`. |
| `yew` | Enables Yew floating modal call window (`YewCallWindowBackend`, `<YewCallWindow>`, and `blit_rgb_to_canvas`) on `wasm32`. |

## Module Structure

- **`src/lib.rs`** — Backend-agnostic `CallWindowController`, `ScreenShareWindowController`, `CallDataSource` (implemented for `streuen_chat::CallReadHandle`), `CallCommandSink`, `CallWindowTheme`, `CallWindowConfig`, `ScreenShareWindowConfig`, `MockCallWindowBackend`, and shared `format_call_telemetry` / `format_participant_badges`.
- **`src/gpui/`** — `mod.rs` (native `GpuiEmbeddedBackend` & `GpuiStandaloneHost`, `wasm32` `GpuiOverlayBackend`), `view.rs`, `stage.rs`, `chrome.rs`, `screen_window.rs` (`GpuiScreenShareEmbeddedBackend` + `GpuiScreenShareWindowView` dedicated OS window with fullscreen toggle), and `video.rs` (`video_frame_to_render_image`, `GpuiVideoTextureCache`).
- **`src/yew/mod.rs`** — `YewCallWindowBackend`, `<YewCallWindow>`, and `blit_rgb_to_canvas` (RGB24 → HTML 2D canvas).

## Commands

```sh
cargo test -p streuen-call-ui --features gpui
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo clippy -p streuen-call-ui --target wasm32-unknown-unknown --features yew -- -D warnings
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo clippy -p streuen-call-ui --target wasm32-unknown-unknown --features gpui -- -D warnings
```

See [`docs/voice-and-video-calls.md`](../../docs/voice-and-video-calls.md) and [`docs/clients.md`](../../docs/clients.md).
