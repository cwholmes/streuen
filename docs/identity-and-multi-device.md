# Identity & Multi-Device Synchronization

- **Scope:** Two-tier identity (`UserId` + per-device `PeerId`), `IdentityChain`, device pairing, revocation, and sibling self-sync.
- **Primary sources:** [`crates/storage/src/identity/`](../crates/storage/src/identity/), [`crates/storage/src/store/identity.rs`](../crates/storage/src/store/identity.rs), [`crates/chat/src/discovery.rs`](../crates/chat/src/discovery.rs), [`crates/chat/src/engine/`](../crates/chat/src/engine/)
- **Related docs:** [Index](./README.md) · [Data Model & Storage](./data-model-and-storage.md) · [Security & Encryption](./security-and-encryption.md)

---

## Two-Tier Identity Model

Sharing one `PeerId` across multiple devices breaks P2P routing, prevents per-device revocation, and blocks sibling-to-sibling sync. Streuen separates human identity from device transport identity:

1. **Root User Identity (`UserId`):** Derived from a long-lived root Ed25519 + ML-DSA-65 keypair (`crates/storage/src/identity/peer_id.rs`, `keys.rs`). Contacts and channels anchor trust to `UserId`.
2. **Per-Device Identity (`PeerId`):** Each device generates its own Ed25519 `SigningKeypair` (producing its `PeerId`), ML-DSA-65 `PqSigningKeypair`, and hybrid `HybridKemKeypair` (X25519 + ML-KEM-1024).

### Signed Identity Chain (`IdentityChain`)

Source: [`crates/storage/src/identity/chain.rs`](../crates/storage/src/identity/chain.rs)

Every user owns a compact, hash-linked, hybrid-signed append-only `IdentityChain`:

```mermaid
flowchart LR
    E0["Entry 0 (Genesis)\nRoot Ed25519 + ML-DSA-65\nAuthorize Desktop (PeerId_A)"]
    E1["Entry 1\nAuthorize Phone (PeerId_B)\nprev: H(E0)"]
    E2["Entry 2 (Optional)\nRevoke Phone (PeerId_B)\nprev: H(E1)"]

    E0 --> E1 --> E2
```

- **Actions (`IdentityAction`):** `Genesis`, `AuthorizeDevice`, `RevokeDevice`.
- **Verification:** `IdentityChain::verify()` validates SHA-256 content hashes, parent links, and hybrid Ed25519 + ML-DSA-65 signatures back to Genesis. `IdentityChain::authorized_device(peer_id)` performs single-pass verification + active-device lookup.
- **Convergence:** `IdentityChain::merge()` merges longer valid prefixes from peers/siblings automatically.

---

## Device Pairing Flow

Source: [`crates/chat/src/discovery.rs`](../crates/chat/src/discovery.rs), [`crates/chat/src/engine/requests.rs`](../crates/chat/src/engine/requests.rs), [`crates/chat/src/engine/responses.rs`](../crates/chat/src/engine/responses.rs)

```mermaid
sequenceDiagram
    participant Host as Existing Device
    participant New as New Device

    Note over Host: create_pairing_ticket()<br/>streuen://pair/... (5 min TTL, 256-bit secret)
    New->>Host: Dial hints + SyncRequest::PairDevice(secret, device pubkeys)
    Host->>Host: Verify secret & expiry -> append AuthorizeDevice to IdentityChain
    Host->>Host: Wrap all ConversationKeyRings to New's HybridKemPublicKey
    Host-->>New: SyncResponse::PairAccepted(IdentityChain, AccountState, WrappedKeys)
    Host<<->>New: SyncHeads / RequestBlocks for all conversations
```

1. **Ticket creation:** `ChatApp::create_pairing_ticket()` emits a `streuen://pair/...` ticket (32-byte random secret, 5-minute TTL, current listen addresses).
2. **Redemption:** The new device calls `ChatApp::pair_with_ticket(ticket)` and dials the host. On connect, `engine/commands.rs` sends `SyncRequest::PairDevice` with the new device's Ed25519, ML-DSA-65, and Hybrid KEM public keys.
3. **Adoption:** On `SyncResponse::PairAccepted`, `LocalStore::adopt_paired_identity` adopts the host's `UserId` and `IdentityChain`, unwraps all conversation keys, applies the `AccountStateLog`, and triggers full Merkle DAG head sync.

---

## Sibling Self-Sync & Device Revocation

- **Automatic sibling sync:** When two connected peers belong to the same `UserId`, `engine/sync.rs` automatically exchanges `SyncAccountHeads` (contacts, channels, display name, mute/read flags), pushes newly authored messages, and wraps new conversation keys to online sibling devices.
- **Multi-device fan-out:** Outgoing DMs and channel messages resolve all known active `PeerId`s for every target `UserId` (including the sender's own sibling devices) via `engine/sync.rs::resolve_conversation_targets`.
- **Revocation:** `ChatApp::revoke_device(peer_id)` appends a hybrid-signed `IdentityAction::RevokeDevice` entry to the `IdentityChain`, rotates every `ConversationKeyRing` to `epoch + 1`, and fans out the updated chain and newly wrapped keys to remaining authorized devices.
