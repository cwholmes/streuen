# Streuen

**Streuen** (German for *"scatter"*) is a decentralized, peer-to-peer chat application inspired by platforms like Discord — built without centralized servers or central message management.

Instead of routing messages through a company-owned backend, peers connect directly to the people they want to talk with using [libp2p](https://libp2p.io/). Each participant stores and verifies a local copy of their conversation history using a hash-linked, append-only data structure (similar to how a blockchain or Merkle DAG stores immutable records), enabling tamper-evident history and direct peer-to-peer synchronization.

> **Project Status:** Streuen is currently in early active development. Core libp2p swarm scaffolding, a terminal UI (`chat-cli`), and a WebAssembly browser UI (`chat-web`) are underway, while persistent blockchain-style storage and end-to-end message synchronization are in the design and implementation phase. See the [Roadmap](./docs/roadmap.md) for current progress.

## Key Concepts

- **Direct Peer-to-Peer Messaging:** No central server owns your conversations, identity, or social graph. Peers discover and connect to one another directly over libp2p (using TCP, QUIC, WebRTC, WebSockets, and NAT traversal).
- **Cryptographic Identity:** Every user is identified by an Ed25519 keypair and its corresponding libp2p `PeerId` rather than a centralized account database.
- **Distributed, Hash-Linked Message History:** Every participant in a conversation keeps a local replica of the shared message log. Messages are cryptographically signed and linked to previous messages by content hash—similar to a blockchain—so peers can verify message authenticity, detect tampering, and synchronize missed history directly with one another.
- **Multi-Platform Clients:** A shared core library (`streuen-chat`) compiles to both native binaries (for the terminal UI) and WebAssembly (`wasm32-unknown-unknown`) for a browser client intended to be hosted on IPFS.

## Workspace Overview

Streuen is organized as a Cargo workspace (Rust `1.100.1`, Edition `2024`):

| Crate | Package Name | Description | Status |
| :--- | :--- | :--- | :--- |
| [`crates/chat`](./crates/chat/) | `streuen-chat` | Core chat engine, discovery tickets, multi-device pairing, Merkle DAG sync, and cross-platform libp2p swarm (`native` + `wasm32`) | Active |
| [`crates/chat-cli`](./crates/chat-cli/) | `streuen-chat-cli` | Terminal UI (TUI) chat client built with [Ratatui](https://ratatui.rs/), Tokio, and persistent `FileStorage` | Active |
| [`crates/chat-gui`](./crates/chat-gui/) | `streuen-chat-gui` | Native desktop UI chat client built with [GPUI](https://www.gpui.rs/), Tokio, customizable Light/Dark themes, and persistent `FileStorage` | Active |
| [`crates/chat-web`](./crates/chat-web/) | `streuen-chat-web` | Browser UI built with [Yew](https://yew.rs/) (Rust/WASM), designed for IPFS deployment | Active |
| [`crates/storage`](./crates/storage/) | `streuen-storage` | Two-tier Identity Chain, signed Merkle DAG message logs, CRDT Account State, Blind Mailboxes, and pluggable persistence | Active |

## Documentation

- [**Architecture & System Handbook**](./docs/architecture.md) — Comprehensive living guide to workspace crates, protocols, storage, security, clients, and configuration.
- [**Real-Time Voice & Video Calls**](./docs/voice-and-video-calls.md) — Persistent binary media streams, peer-relayed E2EE call forwarding, 20 ms adaptive jitter buffering, and HD video capture/compression.
- [**Future Improvements & Trade-Offs**](./docs/future-improvements.md) — Candidate upgrades (Opus, H.264/VP8, QUIC datagrams, RNNoise/AEC, SFU election, etc.) with reasons, benefits, and trade-offs.
- [**Data Model & Storage**](./docs/data-model-and-storage.md) — Hash-linked (blockchain-like) message logs, cryptographic verification, and peer-to-peer history synchronization.
- [**Identity & Multi-Device Sync**](./docs/identity-and-multi-device.md) — Two-tier identity (Root `UserId` + per-device `PeerId`s), device pairing, revocation, and computer/phone history synchronization.
- [**Security & Post-Quantum E2EE**](./docs/security-and-encryption.md) — Hybrid X25519 + ML-KEM-1024 key encapsulation, Ed25519 + ML-DSA-65 signatures, AES-256-GCM message encryption, Argon2id at-rest storage, and threat model.
- [**Networking & Connectivity**](./docs/networking.md) — libp2p transports, contact tickets, private rendezvous discovery, NAT traversal, and offline delivery.
- [**Roadmap & Status**](./docs/roadmap.md) — Project milestones and history.

Crate-specific documentation:
- [`crates/chat/README.md`](./crates/chat/README.md)
- [`crates/chat-cli/README.md`](./crates/chat-cli/README.md)
- [`crates/chat-gui/README.md`](./crates/chat-gui/README.md)
- [`crates/chat-web/README.md`](./crates/chat-web/README.md)
- [`crates/storage/README.md`](./crates/storage/README.md)

## Quick Start

### Prerequisites

- [Rust](https://www.rust-lang.org/tools/install) `1.100.1` (tracked in [`.tool-versions`](./.tool-versions) if you use [asdf](https://asdf-vm.com/guide/getting-started.html) / [mise](https://mise.jdx.dev/))
- For the web client only:
  - WASM target: `rustup target add wasm32-unknown-unknown`
  - [Trunk](https://trunkrs.dev/#install) (`asdf reshim rust` after installing if using `asdf`)

### Run the Native Desktop Client (`chat-gui`)

```sh
cargo run --bin streuen-chat-gui
```

Shares local identity and encrypted storage with `chat-cli` (configurable via `STREUEN_CHAT_DATA` and `STREUEN_PASSPHRASE`), and includes Light/Dark mode and customizable accent/surface color themes. See [`crates/chat-gui/README.md`](./crates/chat-gui/README.md) for details.

### Run the Terminal Client (`chat-cli`)

```sh
cargo run --bin streuen-chat-cli
```

Logs are written to `streuen_chat.log` inside your local application data directory (configurable via `STREUEN_CHAT_DATA`). See [`crates/chat-cli/README.md`](./crates/chat-cli/README.md) for controls and configuration details.

### Run the Web Client (`chat-web`)

```sh
cd crates/chat-web
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' trunk serve
```

See [`crates/chat-web/README.md`](./crates/chat-web/README.md) for full build and deployment instructions.
