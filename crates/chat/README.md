# `streuen-chat` (`crates/chat`)

`streuen-chat` is the core library crate for Streuen. It implements the peer-to-peer networking stack (using `libp2p`) and shared chat application state, targeting both native platforms (Tokio) and web browsers (`wasm32-unknown-unknown`).

## Module Structure

- **`src/lib.rs`** — Re-exports `ChatApp` and the `app` module.
- **`src/app/mod.rs`** — Defines `ChatApp`, `AppCallback`, and `ToApp`. Creates the local Ed25519 identity, spawns the background libp2p swarm, and provides `chat_dispatch(ToChat)` and `register_app_handler(AppCallback)`.
- **`src/app/users.rs`** — `User`, `CurrentUser` (with `Keypair`), and `Users` state models.
- **`src/app/messages.rs`** — In-memory `Message` and `Messages` structs (to be backed by `crates/storage`).
- **`src/app/error.rs`** — `ChatAppError` error type (`thiserror`).
- **`src/libp2p/mod.rs`** — Platform-specific `SwarmBuilder` setup (native vs. `wasm32`) and the async `run_swarm_loop`.
- **`src/libp2p/behaviour.rs`** — Composite `ChatBehaviour` (`request_response`, `relay_client`, `kad`, `gossipsub`, `identify`, `dcutr`, `autonat`, plus native-only `upnp` and `mdns`) and `InnerChatBehavior` command bridge (`ToChat`, `ChatToSwarm`).

## Public API Overview

```rust
use streuen_chat::{ChatApp, app::ToChat};

// Initialize a new node with an ephemeral Ed25519 keypair and start the swarm loop
let mut chat_app = ChatApp::new("Me".to_string())?;

// Read the local user's PeerId
let peer_id = chat_app.current_user().peer_id();

// Dispatch commands to the libp2p swarm
chat_app.chat_dispatch(ToChat::ListenOn("/ip4/0.0.0.0/tcp/0".parse()?));
chat_app.chat_dispatch(ToChat::AddBoostrapPeer(bootstrap_multiaddr));
chat_app.chat_dispatch(ToChat::Connect(remote_peer_id));
```

## Building & Checking

Native check:
```sh
cargo check -p streuen-chat
```

WASM check (requires `rustup target add wasm32-unknown-unknown`):
```sh
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo check -p streuen-chat --target wasm32-unknown-unknown
```

For architectural details, see [`docs/architecture.md`](../../docs/architecture.md) and [`docs/networking.md`](../../docs/networking.md).
