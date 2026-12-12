# Architecture

Streuen is designed as a modular Rust workspace that separates **peer-to-peer networking and chat state**, **local replicated storage**, and **user interfaces** so that multiple frontends (terminal, web/WASM, and future desktop/mobile clients) share the same decentralized core.

## High-Level System Architecture

```mermaid
flowchart TB
    subgraph Clients["Frontend Clients"]
        CLI["chat-cli (streuen-chat-cli)\nRatatui TUI + Tokio"]
        WEB["chat-web (streuen-chat-web)\nYew + WASM (IPFS)"]
    end

    subgraph Core["Core Engine — crates/chat (streuen-chat)"]
        APP["ChatApp\nUsers, Messages, Callbacks"]
        INNER["InnerChatBehavior\nCommand Queue (ToChat)"]
        SWARM["libp2p Swarm & ChatBehaviour\nDiscovery, NAT Traversal, Messaging"]
    end

    subgraph Storage["Persistence — crates/storage (Planned)"]
        LOG["Hash-Linked Message Log\nLocal Replicated History"]
    end

    CLI --> APP
    WEB --> APP
    APP -- "chat_dispatch(ToChat)" --> INNER
    INNER -- "ChatToSwarm / Dial" --> SWARM
    SWARM -. "AppCallback(ToApp)" .-> APP
    APP -. "Planned Integration" .-> LOG
    SWARM <--> PEERS(("Remote Peers\n(libp2p Network)"))
```

> **Note:** Solid arrows represent implemented links; dashed arrows represent interfaces that are currently stubbed or planned.

## Workspace Crates

### `crates/chat` (`streuen-chat`)

The core library crate shared across all clients. It encapsulates identity creation, application state, and the `libp2p` swarm loop.

- **`src/app/mod.rs` (`ChatApp`)**: Primary entry point for frontends.
  - Generates an Ed25519 `Keypair` and derives the local user's `PeerId`.
  - Spawns the background libp2p swarm via `libp2p::run_swarm`.
  - Exposes `chat_dispatch(ToChat)` to send commands to the swarm and `register_app_handler(AppCallback)` for subscribing to `ToApp` events.
- **`src/app/users.rs`**: Tracks `CurrentUser` (user profile + `Keypair`), `User` (`name`, `peer_id`), and the `Users` collection.
- **`src/app/messages.rs`**: Holds in-memory `Message` and `Messages` types (currently a placeholder for the upcoming persistent, hash-linked message log).
- **`src/app/error.rs`**: Unified `ChatAppError` enum using `thiserror`.
- **`src/libp2p/mod.rs` & `src/libp2p/behaviour.rs`**:
  - Defines `ChatBehaviour`, a composite `#[derive(NetworkBehaviour)]` combining networking protocols and the custom `InnerChatBehavior` bridge.
  - Provides target-specific swarm builders (`#[cfg(not(target_arch = "wasm32"))]` vs. `#[cfg(target_arch = "wasm32")]`).

### `crates/chat-cli` (`streuen-chat-cli`)

A native terminal UI built with `ratatui`, `crossterm`, and `tokio`.

- **Event Loop (`src/event.rs`, `src/app.rs`)**: Uses an async `EventHandler` streaming terminal input events and 30 FPS `Tick` events over a Tokio unbounded MPSC channel.
- **Startup**: Initializes `ChatApp`, dispatches default libp2p bootstrap peers, and begins listening on random OS-assigned QUIC (`/ip4/0.0.0.0/udp/0/quic-v1`) and TCP (`/ip4/0.0.0.0/tcp/0`) ports.
- **UI Modules (`src/ui/`)**: Modular Ratatui widgets (`NavBar`, `Home`, `Chats`, `Settings`) driven by a shared `Handler` trait.
- **Config & Logging (`src/config/mod.rs`, `src/main.rs`)**: Resolves a platform-standard data directory via `directories::ProjectDirs` (or `STREUEN_CHAT_DATA`) and writes `tracing` logs to `streuen_chat.log` so log output does not corrupt the terminal UI.

### `crates/chat-web` (`streuen-chat-web`)

A client-side rendered (CSR) single-page application built with `yew` and compiled to `wasm32-unknown-unknown`, intended to be hosted statically on IPFS.

- **Root Component (`src/app.rs`)**: Instantiates `ChatApp`, logs the local `PeerId`, and wires Yew `Callback`s to `chat_dispatch` and `register_app_handler`.
- **UI Components (`src/chat/`)**:
  - `Navigation`: Top bar with branding and settings toggle.
  - `UsersPanel`: Sidebar for selecting, adding, and removing contacts.
  - `ChatWindow` & `ChatMessages`: Conversation header, filtered message history, and message input form.
  - `SettingsMenu`: Displays the local `PeerId` (with browser clipboard copy) and accepts a `Multiaddr` or `PeerId` to bootstrap/dial peers.

### `crates/storage` (`storage`)

Currently a placeholder crate (`fn main()`) reserved for Streuen's decentralized storage engine—responsible for persisting user identity, peer metadata, and the local copy of hash-linked conversation chains. See [Data Model & Storage](./data-model-and-storage.md) for its design.

## Command & Event Flow

Because a `libp2p::Swarm` runs inside its own asynchronous task loop (`run_swarm_loop`), UI frontends do not hold a mutable reference to the swarm directly. Instead, Streuen bridges UI threads and the network loop using a custom `NetworkBehaviour`:

```mermaid
sequenceDiagram
    participant UI as Frontend (CLI / Web)
    participant App as ChatApp
    participant Inner as InnerChatBehavior
    participant Swarm as libp2p Swarm Loop

    UI->>App: chat_dispatch(ToChat::Connect(peer_id))
    App->>Inner: push_back(event) into Arc<Mutex<VecDeque>>
    Swarm->>Inner: poll()
    Inner-->>Swarm: Poll::Ready(ToSwarm::Dial / GenerateEvent)
    Swarm->>Swarm: Execute listen_on / bootstrap / dial
    Swarm-->>App: (Planned) Emit ToApp via AppCallback
    App-->>UI: Update UI state
```

1. **UI -> Swarm (`ToChat`)**: Frontends call `ChatApp::chat_dispatch` with a `ToChat` command (`ListenOn`, `AddBoostrapPeer`, `Connect`, `SendMessage`). `InnerChatBehavior` enqueues the command in a shared `VecDeque`.
2. **Swarm Polling**: When the swarm polls `InnerChatBehavior`, it dequeues commands and converts them into `ToSwarm::Dial` or `ChatToSwarm` events handled in `run_swarm_loop`.
3. **Swarm -> UI (`ToApp`)**: `ChatApp` supports registering `AppCallback` handlers (`Rc<dyn Fn(ToApp)>`) to notify UI layers of incoming messages, peer connection changes, and sync status. *(Wiring swarm events into `ToApp` is currently in progress.)*

## Cross-Platform Compilation Strategy

Streuen targets both native OS environments and WebAssembly browsers from a single `streuen-chat` crate using `#[cfg(target_arch = "wasm32")]` conditional compilation:

| Concern | Native (`not(wasm32)`) | Browser (`wasm32`) |
| :--- | :--- | :--- |
| **Async Runtime** | `tokio` (`tokio::task::spawn`) | `wasm-bindgen-futures` (`spawn_local`) |
| **Transports** | TCP (Noise + Yamux), QUIC, DNS | WebRTC (`webrtc-websys`), WebSocket (`websocket-websys` + Noise + Yamux) |
| **Relay** | Circuit Relay v2 client | Circuit Relay v2 client |
| **Local Discovery / NAT** | mDNS, UPnP, AutoNAT, DCUtR | AutoNAT, DCUtR (no mDNS or UPnP in browser sandbox) |
| **Logging** | `tracing-subscriber` -> file (`streuen_chat.log`) | `tracing-wasm` -> browser developer console |
