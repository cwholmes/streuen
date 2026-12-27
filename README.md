# Streuen

**Streuen** (*"scatter"*) is a decentralized, peer-to-peer chat, voice, and video application built in Rust—with no central servers, hybrid post-quantum end-to-end encryption, Merkle DAG message history, and multi-device sync across desktop, terminal, and browser clients.

## Workspace Overview

Cargo workspace targeting **Rust `1.100.1`** (Edition `2024`):

| Crate | Package | Role | Targets |
| :--- | :--- | :--- | :--- |
| [`crates/storage`](./crates/storage/) | `streuen-storage` | Backend-agnostic `PeerId`/`SigningKeypair`, two-tier `IdentityChain`, hybrid PQ crypto, Merkle DAG logs, Account CRDT, blind mailboxes, and `FileStorage`/`MemoryStorage` | Native + WASM |
| [`crates/chat`](./crates/chat/) | `streuen-chat` | `ChatApp` facade, transport-agnostic sync engine & E2EE media plane, pluggable `NetworkBackend` (default `Libp2pBackend`), tickets, native/web media I/O, shared client runtime | Native + WASM |
| [`crates/call-ui`](./crates/call-ui/) | `streuen-call-ui` | Shared pop-out call window controller & UI backends (native GPUI, WASM GPUI overlay, WASM Yew modal) + GPU texture cache | Native + WASM |
| [`crates/chat-gui`](./crates/chat-gui/) | `streuen-chat-gui` | GPU-accelerated desktop & WASM client built with GPUI, Light/Dark + accent/surface themes, and inline/pop-out video calls | Native + WASM |
| [`crates/chat-cli`](./crates/chat-cli/) | `streuen-chat-cli` | Keyboard-driven Ratatui TUI client with voice/video calls and lazy native GPUI pop-out call windows | Native |
| [`crates/chat-web`](./crates/chat-web/) | `streuen-chat-web` | Static browser/IPFS client supporting both Yew DOM (`yew-ui`, default) and GPUI WebGPU/WebGL2 (`gpui-ui`) frontends | `wasm32` |

## Documentation

Start at the [**Living Documentation Index (`docs/README.md`)**](./docs/README.md) for topic-to-code traversal, or jump directly to a section:

- [**Architecture**](./docs/architecture.md) — System diagram, crate boundaries, runtime control/media flow, and platform matrix
- [**Identity & Multi-Device**](./docs/identity-and-multi-device.md) — Root `UserId`, per-device `PeerId`s, `IdentityChain`, pairing, revocation, and self-sync
- [**Data Model & Storage**](./docs/data-model-and-storage.md) — Merkle DAG conversation logs, Account State CRDT, blind mailboxes, and persistence
- [**Security & Post-Quantum E2EE**](./docs/security-and-encryption.md) — Hybrid X25519+ML-KEM-1024, Ed25519+ML-DSA-65, AES-256-GCM, Argon2id at-rest, threat model
- [**Networking & Connectivity**](./docs/networking.md) — Pluggable `NetworkBackend`, `Libp2pBackend`, sync protocol, connection limits, discovery, NAT traversal
- [**Voice & Video Calls**](./docs/voice-and-video-calls.md) — Persistent media streams, peer relaying, adaptive jitter buffer, video pipeline, pop-out call windows
- [**Clients & Configuration**](./docs/clients.md) — Desktop GUI, CLI TUI, Web (Yew & GPUI), shared env vars, logging, themes, and shortcuts
- [**Development & Testing**](./docs/development.md) — Build/lint/test commands across native and `wasm32`, lock ordering, and module conventions
- [**Roadmap**](./docs/roadmap.md) & [**Future Improvements**](./docs/future-improvements.md) — Current status and evaluated next upgrades

## Quick Start

**Prerequisites:** Rust `1.100.1` (see [`.tool-versions`](./.tool-versions)). For web builds, also install `rustup target add wasm32-unknown-unknown` and [Trunk](https://trunkrs.dev/).

```sh
# Desktop GUI (GPUI)
cargo run --bin streuen-chat-gui

# Terminal TUI (Ratatui + pop-out GPUI call window)
cargo run --bin streuen-chat-cli

# Browser Web UI — Yew (default)
(cd crates/chat-web && RUSTFLAGS='--cfg getrandom_backend="wasm_js"' trunk serve index.html)

# Browser Web UI — GPUI (WebGPU / WebGL2)
(cd crates/chat-web && RUSTFLAGS='--cfg getrandom_backend="wasm_js"' trunk serve index-gpui.html)
```

Desktop GUI and CLI share the same local identity and storage (`STREUEN_CHAT_DATA`, optional `STREUEN_PASSPHRASE` for Argon2id + AES-256-GCM at-rest encryption). See [`docs/clients.md`](./docs/clients.md) for full configuration.
