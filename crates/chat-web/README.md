# `streuen-chat-web` (`crates/chat-web`)

A browser-based peer-to-peer chat UI compiled to WebAssembly (`wasm32-unknown-unknown`) that can be built with **either**:

- **Yew WASM UI (`yew-ui`, default)** — DOM-based web frontend built with [Yew](https://yew.rs/) and `streuen-call-ui`'s Yew call window backend.
- **GPUI WASM UI (`gpui-ui`)** — GPU-accelerated web frontend built with `streuen-chat-gui` on GPUI 0.3 (`gpui_platform_web`, WebGPU with automatic WebGL2 fallback) and `streuen-call-ui`'s GPUI overlay backend.

Both frontends run 100% client-side and can be deployed as static decentralized applications (e.g., on IPFS).

## Prerequisites

- [Rust](https://www.rust-lang.org/tools/install) `1.100.1` with the WASM target installed:
  ```sh
  rustup target add wasm32-unknown-unknown
  ```
- [Trunk](https://trunkrs.dev/#install) (WASM web application bundler)

> **Note:** If you manage Rust with `asdf`, run `asdf reshim rust` after installing `trunk`.

## Build & Run

> `getrandom` requires `--cfg getrandom_backend="wasm_js"` when targeting `wasm32-unknown-unknown`.

### 1. Yew WASM UI (`yew-ui`, default)

Build the WASM binary from the repository root:
```sh
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo build --target wasm32-unknown-unknown -p streuen-chat-web
```

Run local dev server from `crates/chat-web`:
```sh
cd crates/chat-web
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' trunk serve index.html
```

Build static release bundle:
```sh
cd crates/chat-web
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' trunk build --release index.html
```

### 2. GPUI WASM UI (`gpui-ui`)

Build the WASM binary from the repository root:
```sh
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo build --target wasm32-unknown-unknown -p streuen-chat-web --no-default-features --features gpui-ui
```

Run local dev server from `crates/chat-web`:
```sh
cd crates/chat-web
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' trunk serve index-gpui.html
```

Build static release bundle:
```sh
cd crates/chat-web
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' trunk build --release index-gpui.html
```

*(You can also build `streuen-chat-gui` directly for `wasm32-unknown-unknown` with `RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo build --target wasm32-unknown-unknown -p streuen-chat-gui`.)*

## Architecture

- **`src/app.rs` & `src/chat/` (`yew-ui`)** — DOM-based Yew components wired to `streuen-chat` and `streuen-call-ui`'s `YewCallWindowBackend` / `YewCallWindow`.
- **`src/gpui_app.rs` (`gpui-ui`)** — Boots `streuen_chat_gui::web::run_web_app()` using `gpui_platform::single_threaded_web()`, bundling the SIL-OFL Inter UI font (`crates/chat-gui/assets/Inter-Regular.ttf`) and browser `localStorage` theme persistence.

## Browser Networking Notes

When compiled to `wasm32`, `streuen-chat` uses `webrtc-websys`, `websocket-websys`, and libp2p's Circuit Relay client instead of native TCP/QUIC/mDNS/UPnP. See [`docs/networking.md`](../../docs/networking.md) for details.
