# Data Model & Decentralized Storage

In a centralized chat platform like Discord, a central database acts as the single source of truth for all messages, user accounts, and channels. In **Streuen**, there is no central database or server storing your conversations.

Instead, every participant in a conversation maintains their own local copy of the messages exchanged. To guarantee integrity, authenticity, and consistent synchronization across peers without a central authority, Streuen's storage model is designed around **hash-linked, cryptographically signed append-only logs**—similar in structure to a blockchain or Merkle DAG.

> **Implementation Note:** This document describes both the **target architecture** for Streuen's decentralized storage layer (`crates/storage`) and the **current implementation state** in the repository. See [Current Implementation Status](#current-implementation-status) below.

---

## Core Design Principles

1. **Local Ownership & Replication:** Each participant in a direct message (or group channel) stores a full local copy of that conversation's message chain. You do not need to trust a third-party server to retain or serve your history.
2. **Content Addressing & Tamper Evidence:** Every message entry contains the cryptographic hash of the previous entry (or entries) in the conversation, forming an immutable chain. Modifying any historical message changes its hash and breaks every subsequent link.
3. **Cryptographic Authorship:** Every entry is signed with the sender's Ed25519 private key. Any peer can independently verify that a message was authored by the claimed `PeerId` and has not been altered in transit or at rest.
4. **No Global Consensus Required:** Unlike a cryptocurrency blockchain, Streuen does not need global proof-of-work or proof-of-stake across the entire internet. Each conversation (direct chat or channel) has its own independent hash-linked log replicated only among its participants.

---

## Hash-Linked Message Structure (Merkle DAG)

A strictly linear blockchain assumes a single block producer at a time. In peer-to-peer chat, two friends may send messages simultaneously—or send messages while temporarily disconnected from each other.

To handle concurrent messages cleanly without losing history, a conversation log generalizes a linear hash chain into a **Merkle DAG (Directed Acyclic Graph)**:

```mermaid
flowchart RL
    M0["Block 0 (Genesis)\nChannel / DM Created\nhash: H0"]
    M1["Block 1 (Alice)\nprev: [H0]\nsig: Alice\nhash: H1"]
    M2["Block 2 (Bob)\nprev: [H1]\nsig: Bob\nhash: H2"]
    M3A["Block 3a (Alice - offline)\nprev: [H2]\nsig: Alice\nhash: H3a"]
    M3B["Block 3b (Bob - offline)\nprev: [H2]\nsig: Bob\nhash: H3b"]
    M4["Block 4 (Alice - merged)\nprev: [H3a, H3b]\nsig: Alice\nhash: H4"]

    M1 --> M0
    M2 --> M1
    M3A --> M2
    M3B --> M2
    M4 --> M3A
    M4 --> M3B
```

- When peers are online and taking turns, each block points to the single previous head (`prev: [H_n]`), forming a linear chain.
- When peers send messages concurrently or while offline, the chain temporarily branches (`H3a` and `H3b`).
- Once the peers reconnect and synchronize, the next message references **both** branch heads (`prev: [H3a, H3b]`), deterministically merging the history back together.

### Planned Message Block Schema

Each persisted entry in a conversation log includes:

| Field | Purpose |
| :--- | :--- |
| **`id` (Content Hash / CID)** | Cryptographic hash (e.g., SHA-256 / Multihash) of the canonical serialized block header and payload. Uniquely identifies the message. |
| **`conversation_id`** | Identifier for the direct message thread or group channel. |
| **`parents`** | One or more content hashes of the preceding message block(s) known to the author when writing this message (empty for the genesis block). |
| **`author`** | Sender's libp2p `PeerId` (derived from their Ed25519 public key). |
| **`lamport_clock` / `timestamp`** | Logical clock (for deterministic causal ordering across peers) plus wall-clock timestamp for display. |
| **`payload`** | Message content (text, edits, reactions, membership events, or references to attachments)—encrypted in transit and planned for end-to-end encryption at rest/in-log. |
| **`signature`** | Ed25519 signature over the block contents, verifiable against `author`'s public key. |

---

## Peer-to-Peer History Synchronization

Because both participants store copies of the conversation chain, reconnecting after being offline does not require a central "missed messages" queue:

```mermaid
sequenceDiagram
    participant Alice as Peer A (Alice)
    participant Bob as Peer B (Bob)

    Alice->>Bob: SyncHeads(conversation_id, heads: [H3a])
    Bob->>Alice: SyncHeads(conversation_id, heads: [H3b])
    Note over Alice,Bob: Each peer compares remote heads against its local block store
    Alice->>Bob: RequestBlocks(want: [H3b])
    Bob->>Alice: RequestBlocks(want: [H3a])
    Bob-->>Alice: SendBlocks([Block 3b])
    Alice-->>Bob: SendBlocks([Block 3a])
    Note over Alice,Bob: Verify hashes, parent links, and Ed25519 signatures.<br/>Walk backwards if any ancestor blocks are still missing.
```

1. **Exchange Heads:** Upon connecting, peers exchange the latest head hash(es) they hold for each shared conversation.
2. **Identify Missing Subgraphs:** If a peer sees a head hash it does not have locally, it requests that block (and recursively walks `parents` until reaching a hash already present in its local store).
3. **Validate & Append:** Every received block is verified before being stored:
   - Recompute content hash and confirm it matches `id`.
   - Verify the Ed25519 `signature` against `author`.
   - Verify parent references exist (or queue until ancestors arrive).
4. **Deterministic Ordering:** Messages are ordered topologically by parent links, using logical clocks and content hashes as deterministic tie-breakers so all peers render the same conversation order.

### Scaling from Direct Messages to Discord-Style Channels

- **Direct Messages (1-to-1):** Both peers replicate the conversation chain. Whenever either peer is online together, they sync directly.
- **Group Channels / Servers (Many-to-Many):** All members of a channel replicate the channel's hash-linked log. Even if the original author of a message goes offline, any other online member who already received that block can sync it to peers who were offline—providing natural resilience without a central server.

---

## Identity & Key Persistence

In Streuen, identity is rooted in an **Ed25519 keypair**:
- The public key deterministically produces the user's `PeerId`.
- **Current behavior:** `ChatApp::new` in `crates/chat/src/app/mod.rs` generates a fresh ephemeral keypair (`Keypair::generate_ed25519()`) on every launch.
- **Planned behavior:** `crates/storage` will securely persist the local user's keypair, display name, contact list (peer nicknames mapped to `PeerId`s), and conversation logs inside the platform data directory (native) or IndexedDB/browser storage (WASM).

---

## Current Implementation Status

| Component | Location | Current State |
| :--- | :--- | :--- |
| **In-Memory Users** | `crates/chat/src/app/users.rs` | `User` (`name`, `peer_id`), `CurrentUser` (`user`, `keypair`), and `Users` list stored in memory. |
| **In-Memory Messages** | `crates/chat/src/app/messages.rs` | Minimal `Message { message_id: u32, to, from, text }` and `Vec<Message>` container; not yet hash-linked or persisted. |
| **Wire Payloads** | `crates/chat/src/libp2p/behaviour.rs` | Placeholder CBOR structs `ChatSendMessage { message_id: u8, message: String }` and `ChatMessageReceived { message_id: u8 }`. |
| **Storage Crate** | `crates/storage/` | Empty binary crate scaffold (`Hello, world!`); ready to be converted into a library crate implementing the local hash-linked block store. |
| **Workspace Hashing Deps** | `Cargo.toml` | `multihash` (`0.19.1`) and `multiaddr` (`0.18.1`) are already declared at the workspace level for content addressing and peer addressing. |
