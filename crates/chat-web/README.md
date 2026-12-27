# `streuen-chat-web` (`crates/chat-web`)

Static WebAssembly (`wasm32-unknown-unknown`) browser frontend for Streuen (IPFS-ready), supporting two mutually exclusive UI features:

- **`yew-ui` (default):** DOM-based [Yew](https://yew.rs/) frontend using `streuen-call-ui/yew` (`<YewCallWindow>`) and `streuen-chat/web-media`.
- **`gpui-ui`:** GPU-accelerated [GPUI](https://www.gpui.rs/) WebGPU/WebGL2 frontend delegating to `streuen_chat_gui::web::run_web_app()`.

## Build & Run

Requires `rustup target add wasm32-unknown-unknown` and [Trunk](https://trunkrs.dev/). All `wasm32` commands require `RUSTFLAGS='--cfg getrandom_backend="wasm_js"'`.

```sh
# 1. Yew UI (default)
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo build --target wasm32-unknown-unknown -p streuen-chat-web
(cd crates/chat-web && RUSTFLAGS='--cfg getrandom_backend="wasm_js"' trunk serve index.html)

# 2. GPUI UI (WebGPU / WebGL2)
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo build --target wasm32-unknown-unknown -p streuen-chat-web --no-default-features --features gpui-ui
(cd crates/chat-web && RUSTFLAGS='--cfg getrandom_backend="wasm_js"' trunk serve index-gpui.html)
```

## Module Structure

- **`src/lib.rs` & `src/main.rs`** — Feature gate (`yew-ui` vs. `gpui-ui`) and inline `gpui_app::run()` launcher.
- **`src/app.rs` (`yew-ui`)** — Top-level Yew `App` component driving `ChatApp`, browser device enumeration, WebAudio playback, and `CallWindowController<YewCallWindowBackend>`.
- **`src/chat/` (`yew-ui`)** — `mod.rs` (`Chat`, `CallCallbacks`), `navigation.rs`, `users_panel.rs`, `window.rs`, `messages.rs`, and `settings_menu.rs`.

See [`docs/clients.md`](../../docs/clients.md) and [`docs/networking.md`](../../docs/networking.md).
