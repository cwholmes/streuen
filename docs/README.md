# Streuen Living Documentation Index

> **How to use this directory:** Each document covers one logical subsystem, stays concise, and links directly to exact source files and related docs for fast human and AI traversal.

## Topic Traversal Map

| If you need to understand or change... | Read this doc | Primary source paths |
| :--- | :--- | :--- |
| System overview, crate boundaries, runtime flow, platform matrix | [architecture.md](./architecture.md) | [`Cargo.toml`](../Cargo.toml), [`crates/*/Cargo.toml`](../crates/) |
| Root `UserId`, device `PeerId`, `IdentityChain`, pairing, revocation | [identity-and-multi-device.md](./identity-and-multi-device.md) | [`crates/storage/src/identity/`](../crates/storage/src/identity/), [`crates/chat/src/engine/`](../crates/chat/src/engine/) |
| Merkle DAG message logs, Account CRDT, blind mailboxes, `LocalStore` | [data-model-and-storage.md](./data-model-and-storage.md) | [`crates/storage/src/dag.rs`](../crates/storage/src/dag.rs), [`crates/storage/src/account_state.rs`](../crates/storage/src/account_state.rs), [`crates/storage/src/store/`](../crates/storage/src/store/) |
| Hybrid PQ KEM/signatures, AEAD framing, Argon2id at-rest, threat model | [security-and-encryption.md](./security-and-encryption.md) | [`crates/storage/src/crypto/`](../crates/storage/src/crypto/), [`crates/storage/src/mailbox.rs`](../crates/storage/src/mailbox.rs) |
| Pluggable `NetworkBackend`, `Libp2pBackend`, CBOR sync, discovery, limits | [networking.md](./networking.md) | [`crates/chat/src/network/`](../crates/chat/src/network/), [`crates/chat/src/protocol.rs`](../crates/chat/src/protocol.rs), [`crates/chat/src/discovery.rs`](../crates/chat/src/discovery.rs) |
| Voice/video streams, peer relaying, jitter buffer, DSP, camera, pop-out UI | [voice-and-video-calls.md](./voice-and-video-calls.md) | [`crates/chat/src/media_plane/`](../crates/chat/src/media_plane/), [`crates/chat/src/media/`](../crates/chat/src/media/), [`crates/chat/src/call/`](../crates/chat/src/call/), [`crates/call-ui/src/`](../crates/call-ui/src/) |
| Desktop GUI, CLI TUI, Web (Yew & GPUI), env vars, themes, shortcuts | [clients.md](./clients.md) | [`crates/chat-gui/src/`](../crates/chat-gui/src/), [`crates/chat-cli/src/`](../crates/chat-cli/src/), [`crates/chat-web/src/`](../crates/chat-web/src/), [`crates/chat/src/runtime.rs`](../crates/chat/src/runtime.rs) |
| Build/lint/test commands, feature flags, lock ordering, module conventions | [development.md](./development.md) | [`Cargo.toml`](../Cargo.toml), [`crates/*/tests/`](../crates/) |
| Completed milestones & remaining product work | [roadmap.md](./roadmap.md) | — |
| Evaluated candidate upgrades (Opus, H.264, QUIC datagrams, SFU, etc.) | [future-improvements.md](./future-improvements.md) | — |
| Feature design & implementation plans | [projects/screen-sharing.md](./projects/screen-sharing.md) | [`docs/projects/`](./projects/) |

## Crate READMEs

- [`crates/storage/README.md`](../crates/storage/README.md) — `streuen-storage` module guide
- [`crates/chat/README.md`](../crates/chat/README.md) — `streuen-chat` engine, features, and API
- [`crates/call-ui/README.md`](../crates/call-ui/README.md) — `streuen-call-ui` pop-out call window backends
- [`crates/chat-gui/README.md`](../crates/chat-gui/README.md) — `streuen-chat-gui` GPUI desktop & WASM client
- [`crates/chat-cli/README.md`](../crates/chat-cli/README.md) — `streuen-chat-cli` Ratatui terminal client
- [`crates/chat-web/README.md`](../crates/chat-web/README.md) — `streuen-chat-web` Yew & GPUI browser builds

## Living Documentation Rules

When changing code in Streuen, keep these docs accurate in the same PR/commit:
1. **Update paths immediately** whenever a module is split, renamed, or moved.
2. **Document current behavior, not aspirations** — put unbuilt ideas in [`roadmap.md`](./roadmap.md) or [`future-improvements.md`](./future-improvements.md), never mixed into architecture specs.
3. **Keep each file scoped** — link across docs rather than duplicating tables or diagrams.
