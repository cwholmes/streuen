# `streuen-storage` (`crates/storage`)

`streuen-storage` is Streuen's decentralized local persistence and cryptographic data-model library.

## Modules

- **`src/hash.rs` (`ContentHash`)** — 32-byte SHA-256 content hashes with hex serialization.
- **`src/identity.rs` (`UserId`, `IdentityChain`, `IdentityEntry`, `IdentityAction`, `AuthorizedDevice`)** — Two-tier identity model separating a persistent Root `UserId` from per-device Ed25519 `PeerId`s via a cryptographically verified append-only Identity Chain (Genesis, AuthorizeDevice, RevokeDevice, and chain merge).
- **`src/dag.rs` (`ConversationId`, `MessageBlock`, `MessagePayload`, `ConversationLog`)** — Content-addressed, signed Merkle DAG conversation logs with automatic concurrent-fork merging, head-hash diffing, missing-ancestor queries, and deterministic topological ordering.
- **`src/account_state.rs` (`AccountStateLog`, `AccountStateOp`, `AccountStateView`, `ContactRecord`, `EncryptedAccountEntry`)** — Private CRDT log synced across a user's own devices (contacts, nicknames, channels, mute flags, read markers) with AES-256-GCM entry encryption.
- **`src/mailbox.rs` (`MailboxEnvelope`, `MailboxStore`)** — End-to-end encrypted AES-256-GCM envelopes and in-memory queue for untrusted Blind Mailbox store-and-forward relays.
- **`src/store.rs` (`StorageBackend`, `MemoryStorage`, `FileStorage`, `LocalStore`)** — Pluggable persistence (`FileStorage` atomic JSON writes on native; `MemoryStorage` for WASM and tests) managing local identity, known peer chains, conversation logs, and account state.

## Running Tests

```sh
cargo test -p streuen-storage
```

See [`docs/data-model-and-storage.md`](../../docs/data-model-and-storage.md) and [`docs/identity-and-multi-device.md`](../../docs/identity-and-multi-device.md) for the full architecture.
