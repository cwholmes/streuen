# Data Model & Decentralized Storage

- **Scope:** Content-addressed Merkle DAG conversation logs, Account State CRDT, blind mailboxes, media preferences, and `LocalStore` persistence in `streuen-storage`.
- **Primary sources:** [`crates/storage/src/dag.rs`](../crates/storage/src/dag.rs), [`crates/storage/src/dag_util.rs`](../crates/storage/src/dag_util.rs), [`crates/storage/src/account_state.rs`](../crates/storage/src/account_state.rs), [`crates/storage/src/mailbox.rs`](../crates/storage/src/mailbox.rs), [`crates/storage/src/store/`](../crates/storage/src/store/)
- **Related docs:** [Index](./README.md) · [Identity & Multi-Device](./identity-and-multi-device.md) · [Security & Encryption](./security-and-encryption.md)

---

## Merkle DAG Conversation Logs (`ConversationLog`)

Source: [`crates/storage/src/dag.rs`](../crates/storage/src/dag.rs), [`crates/storage/src/dag_util.rs`](../crates/storage/src/dag_util.rs)

Every direct message thread (`ConversationId::direct(u1, u2)`) and channel (`ConversationId::channel_with_kind(name, kind)`) is an independent, content-addressed Merkle DAG replicated among its participants:

```mermaid
flowchart RL
    M0["Genesis (H0)"]
    M1["Alice (H1)\nparents: [H0]"]
    M2["Bob (H2)\nparents: [H1]"]
    M3A["Alice offline (H3a)\nparents: [H2]"]
    M3B["Bob offline (H3b)\nparents: [H2]"]
    M4["Alice merge (H4)\nparents: [H3a, H3b]"]

    M1 --> M0
    M2 --> M1
    M3A --> M2
    M3B --> M2
    M4 --> M3A
    M4 --> M3B
```

### `MessageBlock` Fields

| Field | Type | Purpose |
| :--- | :--- | :--- |
| `id` | `ContentHash` (SHA-256) | Canonical hash of block metadata + payload |
| `conversation_id` | `ConversationId` | DM (`dm:<min>:<max>`) or Channel (`ch:<name>`, `vc:<name>`, `vid:<name>`) |
| `parents` | `Vec<ContentHash>` | Current frontier head hashes at authoring time (empty for `Genesis`) |
| `author_user_id` / `author_device` | `UserId` / `PeerId` | Verified against `author_user_id`'s `IdentityChain` |
| `lamport_clock` / `timestamp_ms` | `u64` | Causal logical clock + wall-clock ms |
| `payload` | `MessagePayload` | `Genesis`, `Text`, `Edit`, `Reaction`, `InviteMember`, or `Encrypted` (AES-256-GCM) |
| `signature` / `pq_signature` | `Vec<u8>` | Hybrid Ed25519 + ML-DSA-65 signature over canonical block bytes |

### Sync & Deterministic Ordering

- **Head diffing:** On connect, peers exchange `SyncRequest::SyncHeads` carrying their local frontier `heads()` and request only missing hashes (`RequestBlocks`), recursively fetching missing parent hashes via `missing_parents()`.
- **Topological ordering:** `ConversationLog::ordered_blocks()` sorts by `(lamport_clock, timestamp_ms, id)` after verifying parent dependencies, so every replica renders the same history order.

---

## Account State CRDT (`AccountStateLog`)

Source: [`crates/storage/src/account_state.rs`](../crates/storage/src/account_state.rs)

User metadata replicated privately across a user's own devices is modeled as a signed, hash-linked CRDT log (`AccountStateLog`) sharing DAG traversal utilities (`dag_util.rs`) with `ConversationLog`. Materializing the log yields `AccountStateView`:

| Operation (`AccountStateOp`) | Conflict Resolution |
| :--- | :--- |
| `SetDisplayName` | LWW register (`lamport_clock`, `timestamp_ms`, `entry.id`) |
| `UpsertContact` / `RemoveContact` | Causal LWW per `UserId` (`ContactRecord` stores nickname, address hints, shared secret) |
| `JoinChannel` / `LeaveChannel` | Causal LWW per `ConversationId` (`ChannelInfo` stores name + `ChannelKind`: `Text`, `Voice`, `Video`) |
| `SetMuted` | LWW per `ConversationId` |
| `UpdateReadMarker` | Causal read pointer per `ConversationId` |

---

## Blind Mailboxes (`MailboxStore`)

Source: [`crates/storage/src/mailbox.rs`](../crates/storage/src/mailbox.rs)

For asynchronous offline delivery when all recipient devices are disconnected, senders wrap encrypted payloads in `MailboxEnvelope`s (`AES-256-GCM` with opaque `mailbox_tag` + expiry). Relay/mailbox nodes store and serve envelopes (`StoreMailboxEnvelope` / `FetchMailboxEnvelopes`) without knowing sender, recipient, or contents.

---

## Local Persistence (`LocalStore` & `StorageBackend`)

Source: [`crates/storage/src/store/`](../crates/storage/src/store/)

`LocalStore` wraps `LocalNodeState` and is split into focused submodules:
- `store/backend.rs` — `StorageBackend` trait, `MemoryStorage` (WASM/tests), and `FileStorage` (native atomic temp+rename writes to `streuen_state.json`, Unix `0600` perms, optional `STREUEN_PASSPHRASE` Argon2id + AES-256-GCM encryption, `ZeroizeOnDrop`).
- `store/identity.rs` — Local identity initialization, legacy PQ key migration, peer chain verification/merge, pairing adoption, device revocation.
- `store/keys.rs` — Per-conversation `ConversationKeyRing` generation, hybrid PQ wrapping/unwrapping, epoch rotation, and media frame encrypt/decrypt.
- `store/channels.rs` — Message authoring/decryption, remote block ingestion, channel creation & invite acceptance.
- `store/account.rs` — Contacts, display name, account state entry application, and `MediaSettings` persistence (`crates/storage/src/media.rs`).
