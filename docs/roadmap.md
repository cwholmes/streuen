# Roadmap & Implementation Status

This document tracks what is currently implemented in Streuen and outlines the planned milestones toward a fully decentralized, Discord-like peer-to-peer chat application.

---

## Current Status Snapshot

### What Works Today

- **Workspace & Cross-Platform Setup:** Rust `1.88.0` (Edition `2024`) workspace compiling `streuen-chat` for both native (`tokio`) and browser (`wasm32-unknown-unknown`) targets.
- **libp2p Swarm Scaffolding (`crates/chat`):**
  - Ephemeral Ed25519 identity generation (`Keypair` -> `PeerId`).
  - Native transports (TCP + Noise + Yamux, QUIC, DNS, Circuit Relay client) and WASM transports (WebRTC, WebSocket + Noise + Yamux, Circuit Relay client).
  - Behaviours wired up: `identify`, `kad` (Kademlia DHT), `gossipsub`, `request_response` (CBOR), `relay_client`, `dcutr`, `autonat`, plus native-only `mdns` and `upnp`.
  - Command dispatch channel (`ChatApp::chat_dispatch(ToChat)`) bridged via `InnerChatBehavior` for `ListenOn`, `AddBoostrapPeer`, and `Connect`.
- **Terminal Client (`crates/chat-cli`):**
  - Async Ratatui TUI with 30 FPS tick loop and file-based `tracing` logging (`streuen_chat.log`).
  - Automatic startup bootstrapping against libp2p bootstrap nodes and QUIC/TCP listening.
  - Tabbed navigation (`Home`, `Chats`, `Settings`, `Help`) with `Shift+Left` / `Shift+Right`.
  - Settings screen showing local `PeerId` with clipboard copy support and a "Dial Peer" modal layout.
- **Web Client (`crates/chat-web`):**
  - Yew CSR frontend with Discord-inspired dark layout (`Navigation`, `UsersPanel`, `ChatWindow`, `ChatMessages`, `SettingsMenu`).
  - Local `PeerId` display + clipboard copy, plus form input to dispatch `AddBoostrapPeer` (`Multiaddr`) or `Connect` (`PeerId`) to the libp2p swarm.
  - Local in-memory UI preview for adding/selecting users and posting messages in the chat window.

### Known Gaps / Work in Progress

- **Sending & Receiving Messages Over the Network:** `ToChat::SendMessage` currently logs to `tracing::debug!` without transmitting over libp2p; incoming swarm events are not yet emitted to UI frontends via `ToApp` / `AppCallback` (`ToApp` currently contains only a placeholder variant `ToApp::X`).
- **UI Wiring:** `chat-cli`'s `Chats` view shows placeholder users (`Alice`, `Bob`, `Carol`) and static text, and its "Dial Peer" popup does not yet accept text input. `chat-web`'s `ChatWindow` stores messages locally in component state without dispatching them to `ChatApp`.
- **Persistence & Storage:** `crates/storage` is currently an empty placeholder binary crate. Identities (`Keypair`) are regenerated on every app launch rather than persisted.
- **Browser Bootstrapping:** `chat-web` does not yet connect to default WebSocket/WebRTC bootstrap peers on startup.

---

## Planned Milestones

### Phase 1: Core Direct Peer-to-Peer Messaging
- [ ] Replace placeholder `ToApp` enum with real application events (peer connected/disconnected, peer discovered, message received, sync status).
- [ ] Wire `run_swarm_loop` events back to registered `AppCallback` handlers (resolving thread/async bridging cleanly for both native and WASM).
- [ ] Implement direct peer-to-peer message transmission and acknowledgments over libp2p.
- [ ] Connect `chat-cli` and `chat-web` UIs (contact list, dialing peers, sending/rendering messages) to live `ChatApp` state.

### Phase 2: Hash-Linked Message Storage & History Sync (`crates/storage`)
- [ ] Convert `crates/storage` into a library crate supporting both native disk storage and browser persistence (e.g., IndexedDB for WASM).
- [ ] Implement the two-tier identity model (Root `UserId`, per-device Ed25519 `Keypair`/`PeerId`, and signed Identity Chain) and persist it locally.
- [ ] Implement the append-only, hash-linked message block structure (content hash/CID, parent hash links, logical clock, device signature).
- [ ] Implement signature, Identity Chain, and hash-chain verification on every received block.
- [ ] Build the P2P history synchronization protocol so peers exchange conversation head hashes on connect and fetch missing blocks automatically.

### Phase 3: Multi-Device Support & Improved Peer Discovery
- [ ] Implement QR-code / Invite Link **Contact Tickets** (encoding `UserId`, address/relay hints, and one-time invite secret) for fast initial pairing.
- [ ] Implement **Private Rotating Rendezvous Topics** (via libp2p `rendezvous` / Kademlia provider records) for privacy-preserving ongoing peer discovery.
- [ ] Build **Device Pairing** ("Link New Device" QR flow) to authorize a phone or secondary computer onto a user's Identity Chain and bootstrap its local logs.
- [ ] Implement private **Self-Sync** across a user's own devices, including an encrypted **Account State** CRDT log (contacts, joined channels, mute settings, read markers).
- [ ] Add optional **Encrypted Blind Mailboxes** (store-and-forward relays) for offline 1-to-1 delivery when all of a recipient's devices are offline.

### Phase 4: Group Channels & Discord-Like Communities
- [ ] Support multi-participant conversations ("servers" / "channels") backed by per-channel Merkle DAGs replicated across channel members.
- [ ] Use Gossipsub topics (scoped per channel) for real-time broadcast of new signed message blocks.
- [ ] Add membership, invitation, and permission events directly into each channel's hash-linked log so channel state itself is verifiable and decentralized.
- [ ] Support optional decentralized human-readable handles (e.g., DNS TXT records or community-scoped petnames).

### Phase 5: Security, Privacy & Encryption
- [ ] Add end-to-end encryption (E2EE) for direct messages and group channels so payloads remain private even if relayed or stored across untrusted nodes.
- [ ] Add device revocation with automatic key rotation when a linked device is lost or removed.
- [ ] Add key verification / safety numbers / out-of-band peer verification UX.
- [ ] Support encrypted local storage for private keys and message logs at rest.

### Phase 6: Polish & Decentralized Deployment
- [ ] Configure WebRTC/WebSocket bootstrap & relay infrastructure for reliable browser-to-browser, mobile, and CLI connectivity.
- [ ] Package and publish `chat-web` build artifacts directly to IPFS.
- [ ] Add rich chat features: typing/presence indicators, message edits/deletions (represented as new signed blocks), replies, and content-addressed file/image sharing (IPFS/CIDs).
