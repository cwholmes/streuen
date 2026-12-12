# Identity & Multi-Device Synchronization

A core design goal of **Streuen** is allowing a single person to use the chat app across multiple devices—such as a desktop computer and a smartphone—while keeping the same identity, contacts, channels, and complete message history on every device, without a central server.

> **Implementation Note:** This document defines the **target architecture** for user identity and multi-device support. Currently, `crates/chat/src/app/users.rs` models each `User` with a single ephemeral `Keypair` and `PeerId`.

---

## Why a Single `PeerId` Cannot Be Shared Across Devices

In libp2p, a `PeerId` uniquely identifies a **network node**, not a human account. Copying the same `Keypair` / `PeerId` onto both a laptop and a phone introduces serious problems:

- **Network & Routing Collisions:** Two simultaneously online nodes advertising the same `PeerId` conflict in Kademlia routing tables, relay reservations, and connection deduplication.
- **No Device Revocation:** If a phone is lost or stolen, revoking its key would force the user to abandon their entire identity and re-verify with every contact and community.
- **Ambiguous Sync State:** A user's laptop and phone cannot easily connect directly to each other as peers to sync missed messages if both claim the same `PeerId`.

---

## Two-Tier Identity Model

To support multiple devices cleanly, Streuen separates **who you are** from **which device you are currently using**:

1. **Root User Identity Key (`UserId`):**
   - A long-lived cryptographic keypair representing the person/account.
   - Friends and communities anchor trust to your `UserId` (not an individual device).
   - Can be backed up offline (e.g., encrypted recovery phrase/key) and used to authorize or revoke devices.
2. **Per-Device Keys (`Device PeerId`):**
   - Each device (desktop, laptop, phone, browser session) generates its own Ed25519 keypair and gets its own distinct libp2p `PeerId` (`PeerId_Desktop`, `PeerId_Phone`, etc.).
   - Each device participates independently on the libp2p network with its own transports, NAT state, and connections.

### Personal Identity Chain (Sigchain)

Just as conversations are stored as hash-linked logs, every user maintains a compact, signed, append-only **Identity Chain** binding authorized devices to their `UserId`:

```mermaid
flowchart LR
    E0["Entry 0 (Genesis)\nRoot UserId Created\nAuthorize Desktop (PeerId_A)\nsig: Root"]
    E1["Entry 1\nAuthorize Phone (PeerId_B)\nprev: H(E0)\nsig: Root / Desktop"]
    E2["Entry 2 (Optional)\nRevoke Lost Phone (PeerId_B)\nprev: H(E1)\nsig: Root / Desktop"]

    E0 --> E1 --> E2
```

- **Verification by Peers:** When a contact connects to any of your devices, they sync and verify your Identity Chain (typically only a few kilobytes). From it, they learn the exact set of currently authorized `PeerId`s belonging to your `UserId` and can reject messages signed by revoked devices.
- **Device Revocation:** Revoking a compromised or lost device appends a signed revocation entry to the Identity Chain and triggers key rotation for encrypted group channels and future direct messages.

---

## Device Pairing Flow (Linking a New Device)

Adding a phone to an existing desktop account requires no central login server:

```mermaid
sequenceDiagram
    participant Desktop as Existing Device (Desktop)
    participant Phone as New Device (Phone)

    Note over Desktop: User clicks "Link New Device"<br/>Generates one-time pairing secret +<br/>local/relay address hints as QR code
    Phone->>Desktop: Scan QR & connect (mDNS LAN or Circuit Relay)
    Phone->>Desktop: Mutual authentication via pairing secret + send PeerId_Phone
    Desktop->>Desktop: Append signed "Authorize PeerId_Phone" to Identity Chain
    Desktop-->>Phone: Send updated Identity Chain + encrypted conversation keys
    Desktop<<->>Phone: Run Merkle DAG head-hash sync for all logs & Account State
    Note over Desktop,Phone: Both devices now share full history and active identity
```

1. **QR Code / Pairing Code:** The existing device displays a short-lived QR code containing a one-time pairing secret and connection hints (LAN address + relay address).
2. **Direct Handshake:** The new device connects directly (typically instantaneously over local Wi-Fi via mDNS, or over a Circuit Relay if on different networks) and authenticates using the pairing secret.
3. **Authorization & Bootstrap Sync:** The existing device appends a signed authorization for the new device's `PeerId` to the Identity Chain, transfers the user's conversation encryption keys, and synchronizes all local conversation logs and account metadata.

---

## Multi-Device Messaging & Synchronization

Because Streuen stores conversations as **content-addressed Merkle DAGs** (see [Data Model & Storage](./data-model-and-storage.md)), multi-device synchronization uses the exact same protocol as peer-to-peer chat sync.

### 1. Signing & Authorship
- Every outgoing message block is signed by the sending device's private key and carries both `author_user_id` and `author_device_peer_id`.
- Any recipient verifies:
  1. The signature matches `author_device_peer_id`.
  2. `author_device_peer_id` was authorized (and not revoked) in `author_user_id`'s Identity Chain at that point in history.

### 2. Self-Sync Swarm & Fan-Out Delivery
- **Private Self-Sync:** All devices belonging to the same `UserId` automatically treat one another as highest-priority peers and keep a direct/relayed sync channel open whenever reachable.
- **Direct Delivery + Deduplication:**
  - When Alice sends a message to Bob, Alice's client checks Bob's Identity Chain and delivers the message block to whichever of Bob's devices are currently online (`Desktop`, `Phone`, or both).
  - If Bob's phone is asleep while his desktop is online, the desktop receives the message immediately. When the phone wakes up, it exchanges head hashes with Bob's desktop (or Alice) and fetches the missing blocks.
  - Because every message block is content-addressed by cryptographic hash, receiving the same block from both Alice and Bob's own desktop **deduplicates automatically** with zero conflicts.
- **Desktop as a Personal Sync Node:** Mobile operating systems (iOS/Android) aggressively suspend background network sockets to preserve battery. An always-on home desktop or self-hosted node running under the same `UserId` naturally acts as a **personal sync peer / mailbox** for the user's phone, ensuring fast catch-up whenever the phone opens the app.

### 3. Syncing Account Metadata (Private Account State Log)
Beyond chat messages, multi-device users expect their contacts, joined channels, muted threads, and read status to match across devices.

Streuen models this as a **private, encrypted "Account State" log** replicated *only* among a user's own authorized devices:
- **Contents:** Contact list (`UserId` <-> petnames/nicknames), joined servers/channels, notification/mute preferences, and per-conversation read pointers (the latest read message hash).
- **Conflict Resolution:** Stored as signed, hash-linked CRDT operations (e.g., Last-Write-Wins registers for preferences/nicknames, Observed-Remove sets for contacts/channels, and causal-max hashes for read markers) so concurrent edits on phone and computer always converge to the same state.

---

## Current vs. Planned Implementation

| Capability | Current State | Planned State |
| :--- | :--- | :--- |
| **User Identity** | Ephemeral single `Keypair` / `PeerId` generated in `ChatApp::new` (`crates/chat/src/app/mod.rs`) | Persistent `UserId` (Root Key) + per-device `PeerId`s stored via `crates/storage` |
| **Device Authorization** | Not implemented | Signed hash-linked Identity Chain (`Authorize` / `Revoke` entries) synced to peers |
| **Device Pairing** | Not implemented | QR code / one-time secret handshake transferring keys and initial DAG sync |
| **Account State Sync** | Local UI state only (hardcoded/in-memory) | Encrypted private CRDT log replicated exclusively across the user's own devices |
