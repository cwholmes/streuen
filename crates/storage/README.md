# `storage` (`crates/storage`)

`crates/storage` is reserved for Streuen's decentralized local persistence layer.

> **Status:** Currently an empty placeholder crate (`fn main()`) awaiting implementation.

## Planned Responsibilities

Because Streuen has no central server storing chat history, each peer maintains its own verified local copy of every conversation it participates in:

1. **Hash-Linked Message Store (Merkle DAG / Blockchain-Style Log):**
   - Persist signed, content-addressed message blocks linked by parent hashes (`multihash`).
   - Support fast head-hash lookup, ancestor traversal, and missing-block queries for peer-to-peer synchronization.
2. **Identity & Contact Persistence:**
   - Store the local user's Ed25519 `Keypair`, profile metadata, and known peers (`PeerId` <-> display names and last-known `Multiaddr`s).
3. **Cross-Platform Backends:**
   - Native filesystem-backed storage for `streuen-chat-cli` (and future desktop clients).
   - Browser-compatible storage (e.g., IndexedDB) for `streuen-chat-web` (`wasm32-unknown-unknown`).

See [`docs/data-model-and-storage.md`](../../docs/data-model-and-storage.md) for the full design specification.
