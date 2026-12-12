# `streuen-chat-web` (`crates/chat-web`)

A browser-based peer-to-peer chat UI (branded in the UI as *Decentral Text*) built with [Yew](https://yew.rs/) and compiled to WebAssembly (`wasm32-unknown-unknown`). It is designed to run entirely client-side and be deployed as a static decentralized application on IPFS.

## Prerequisites

- [Rust](https://www.rust-lang.org/tools/install) `1.100.1` with the WASM target installed:
  ```sh
  rustup target add wasm32-unknown-unknown
  ```
- [Trunk](https://trunkrs.dev/#install) (WASM web application bundler)

> **Note:** If you manage Rust with `asdf`, run the following after installing `trunk` to add its shim to your `PATH`:
> ```sh
> asdf reshim rust
> ```

## Build & Run (Development)

> `getrandom` `0.3` requires the `getrandom_backend="wasm_js"` cfg flag when compiling for `wasm32-unknown-unknown`.

### Build WASM Binary

From the repository root:
```sh
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo build --target wasm32-unknown-unknown --bin streuen-chat-web
```

### Run Local Dev Server

From `crates/chat-web`:
```sh
cd crates/chat-web
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' trunk serve
```

### Build Static Bundle (for IPFS / Static Hosting)

From `crates/chat-web`:
```sh
cd crates/chat-web
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' trunk build --release
```

This generates static assets (`dist/`) that can be pinned and served directly via IPFS without requiring any backend server.

## UI Components (`src/chat/`)

- **`app.rs` (`App`)** — Initializes `streuen_chat::ChatApp`, logs the local `PeerId` to the browser console via `tracing-wasm`, and wires swarm callbacks.
- **`chat/mod.rs` (`Chat`)** — Main layout coordinating the navigation bar, sidebar, chat window, and settings panel.
- **`chat/navigation.rs` (`Navigation`)** — Top bar with user avatar and settings menu toggle.
- **`chat/users_panel.rs` (`UsersPanel`)** — Left sidebar to list, select, add, and remove chat contacts.
- **`chat/window.rs` & `chat/messages.rs`** — Active conversation view and message composer.
- **`chat/settings_menu.rs` (`SettingsMenu`)** — Displays the local `PeerId` (with browser clipboard copy) and an input field to dial a peer by `PeerId` or add a bootstrap peer by `Multiaddr`.

## Browser Networking Notes

When compiled to `wasm32`, `streuen-chat` uses `webrtc-websys`, `websocket-websys`, and libp2p's Circuit Relay client instead of native TCP/QUIC/mDNS/UPnP. See [`docs/networking.md`](../../docs/networking.md) for details.
