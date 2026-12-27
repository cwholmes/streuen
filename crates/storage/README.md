# `streuen-storage` (`crates/storage`)

Decentralized local persistence, backend-agnostic identity, hybrid post-quantum cryptography, and Merkle DAG data-model library with zero `libp2p` dependency.

## Module Structure

- **`src/hash.rs`** — 32-byte SHA-256 `ContentHash` with hex serialization.
- **`src/error.rs`** — Unified `StorageError` enum.
- **`src/crypto/`** — Hybrid PQ cryptography (`kem.rs` X25519 + ML-KEM-1024, `pq_sig.rs` ML-DSA-65, `conversation.rs` AES-256-GCM + HKDF-SHA512 rings, `at_rest.rs` Argon2id + AES-256-GCM envelopes).
- **`src/identity/`** — Backend-agnostic `PeerId` & `UserId` (`peer_id.rs`), Ed25519 `SigningKeypair`/`SigningPublicKey` (`keys.rs`), and hybrid-signed `IdentityChain` (`chain.rs`).
- **`src/dag.rs` & `src/dag_util.rs`** — Content-addressed, signed Merkle DAG `ConversationLog` (`ConversationId`, `MessageBlock`, `MessagePayload`) and shared DAG traversal helpers.
- **`src/account_state.rs`** — Private CRDT `AccountStateLog` & `AccountStateView` (contacts, channels, display name, mute/read flags).
- **`src/mailbox.rs`** — End-to-end encrypted `MailboxEnvelope` and `MailboxStore`.
- **`src/media.rs`** — `ChannelKind`, `VideoResolution`, and persisted `MediaSettings`.
- **`src/store/`** — `LocalStore` and `StorageBackend` (`backend.rs` `MemoryStorage`/`FileStorage`, `identity.rs`, `keys.rs`, `channels.rs`, `account.rs`).

## Commands

```sh
cargo test -p streuen-storage
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo check -p streuen-storage --target wasm32-unknown-unknown
```

See [`docs/data-model-and-storage.md`](../../docs/data-model-and-storage.md), [`docs/identity-and-multi-device.md`](../../docs/identity-and-multi-device.md), and [`docs/security-and-encryption.md`](../../docs/security-and-encryption.md).
