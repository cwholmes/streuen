# `streuen-chat` (`crates/chat`)

`streuen-chat` is the core library crate for Streuen. It implements the peer-to-peer networking stack (using `libp2p`), two-tier multi-device identity integration, peer discovery tickets, private rotating rendezvous topics, and Merkle DAG history synchronization across both native platforms (Tokio) and web browsers (`wasm32-unknown-unknown`).

## Module Structure

- **`src/lib.rs`** — Re-exports `ChatApp`, `ContactTicket`, `PairingTicket`, and `streuen_storage` (as `storage`).
- **`src/discovery.rs`** — Shareable `ContactTicket` (`streuen://contact/...`), short-lived `PairingTicket` (`streuen://pair/...`), shared-secret derivation, and privacy-preserving rotating Rendezvous/Kademlia discovery keys (`derive_rendezvous_namespace`, `derive_kad_provider_key`).
- **`src/app/mod.rs`** — Defines `ChatApp`, `AppCallback`, and `ToApp` events (`ListeningOn`, `PeerConnected`, `PeerDisconnected`, `IdentitySynced`, `MessageReceived`, `HistorySynced`, `AccountStateSynced`, `DevicePaired`, `MailboxEnvelopesReceived`, `Error`). Backed by `streuen_storage::LocalStore`.
- **`src/app/users.rs` & `src/app/messages.rs`** — Lightweight `User` view and re-exports of Merkle DAG conversation types.
- **`src/app/error.rs`** — Unified `ChatAppError` enum (`thiserror`).
- **`src/libp2p/protocol.rs`** — Wire-level CBOR protocol (`/streuen/sync/0.1.0`) defining `SyncRequest` and `SyncResponse` (`ExchangeIdentity`, `PushBlocks`, `SyncHeads`, `RequestBlocks`, `SyncAccountHeads`, `RequestAccountEntries`, `PushAccountEntries`, `PairDevice`, `CallSignal`, `StoreMailboxEnvelope`, `FetchMailboxEnvelopes`).
- **`src/libp2p/media_stream.rs` & `src/libp2p/media_plane.rs`** — Thin substream negotiation & handoff behaviour (`MediaStreamBehaviour`, `MediaStreamOpener`) for `/streuen/media-audio/0.1.0` and `/streuen/media-video/0.1.0`, paired with independent Audio and Video async event loops (`MediaPlaneHandle`), per-peer bounded drop-oldest writer/reader tasks, read-optimized `MediaKeyCache` (`RwLock`), and off-loop `InboundVideoDecoder` (`streuen-video-decoder`).
- **`src/libp2p/behaviour.rs` & `src/libp2p/mod.rs`** — Composite `ChatBehaviour` (`request_response`, `media_stream`, `relay_client`, `kad`, `rendezvous`, `gossipsub`, `identify`, `dcutr`, `autonat`, plus native-only `upnp` and `mdns`), waker-aware `InnerChatBehavior` command queue (`ToChat`), and the async control-plane `run_swarm_loop` handling automatic identity sync, multi-device pairing, self-sync fan-out, call signaling, and Merkle DAG reconciliation.

## Public API Overview

```rust
use streuen_chat::{ChatApp, ContactTicket, PairingTicket, app::ToChat};
use streuen_storage::{ConversationId, MemoryStorage};

// Initialize with persistent or in-memory storage
let mut app = ChatApp::with_storage(
    "Bob".into(),
    "Desktop".into(),
    Box::new(MemoryStorage::new()),
)?;

// Generate a Contact Ticket for friends or a Pairing Ticket for a phone
let contact_link = app.create_contact_ticket()?.encode()?;
let pairing_link = app.create_pairing_ticket()?.encode()?;

// Author, sign, persist, and fan out a message block
let conv = ConversationId::channel("general");
app.send_text_message(conv, "Hello P2P!".into(), None)?;
```

## Building & Testing

```sh
# Run unit and multi-device P2P integration tests
cargo test -p streuen-chat

# Check WASM compilation
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo check -p streuen-chat --target wasm32-unknown-unknown
```

For architectural details, see [`docs/architecture.md`](../../docs/architecture.md), [`docs/identity-and-multi-device.md`](../../docs/identity-and-multi-device.md), and [`docs/networking.md`](../../docs/networking.md).
