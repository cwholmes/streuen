# Networking & Connectivity

- **Scope:** Pluggable `NetworkBackend` abstraction, default `Libp2pBackend`, sync protocol, connection limits/dedup, discovery tickets, and NAT/offline delivery.
- **Primary sources:** [`crates/chat/src/network/`](../crates/chat/src/network/), [`crates/chat/src/engine/`](../crates/chat/src/engine/), [`crates/chat/src/protocol.rs`](../crates/chat/src/protocol.rs), [`crates/chat/src/discovery.rs`](../crates/chat/src/discovery.rs)
- **Related docs:** [Index](./README.md) · [Architecture](./architecture.md) · [Voice & Video Calls](./voice-and-video-calls.md)

---

## Pluggable `NetworkBackend` Architecture

Source: [`crates/chat/src/network/mod.rs`](../crates/chat/src/network/mod.rs), [`crates/chat/src/engine/`](../crates/chat/src/engine/)

Streuen decouples its sync protocol (`engine/`) and real-time media plane (`media_plane/`) from any specific P2P library:

- **Zero `libp2p` leakage:** `streuen-storage` and all frontend crates (`chat-gui`, `chat-cli`, `chat-web`, `call-ui`) interact only with `PeerId`, `NetworkAddr`, `ToChat`, and `ToApp`.
- **Swapping transports:** Implement `NetworkBackend` and `NetworkHandle` (accepting `TransportCommand`s, emitting `TransportEvent`s, and handing off `BoxedMediaStream`s into `MediaStreamSinks`) and pass it to `ChatApp::with_storage_and_backend(...)`. Building `streuen-chat` with `--no-default-features` strips `libp2p` completely (verified by [`crates/chat/tests/custom_backend.rs`](../crates/chat/tests/custom_backend.rs)).

---

## Default Backend: `Libp2pBackend`

Source: [`crates/chat/src/network/libp2p/`](../crates/chat/src/network/libp2p/) (`mod.rs`, `behaviour.rs`, `media_stream.rs`, `waker_queue.rs`)

Enabled by `streuen-chat`'s default `libp2p-backend` feature:

| Platform | Transports | Discovery & NAT |
| :--- | :--- | :--- |
| **Native** (`chat-gui`, `chat-cli`) | QUIC v1, TCP + Noise + Yamux, DNS, Circuit Relay v2 client | mDNS, UPnP, AutoNAT, DCUtR, Kademlia DHT, Rendezvous |
| **Browser** (`wasm32`) | WebRTC (`webrtc-websys`), WebSocket + Noise + Yamux, Circuit Relay v2 client | AutoNAT, DCUtR, Kademlia DHT, Rendezvous |

On native startup, `ChatApp::start_default_networking()` listens on `/ip4/0.0.0.0/udp/0/quic-v1` and `/ip4/0.0.0.0/tcp/0` and dispatches default bootstrap peers in a single `ToChat::AddBootstrapPeers` batch (so Kademlia bootstraps once).

### Composed Behaviours (`behaviour.rs`)

- **`connection_limits`** — Hard caps on pending, inbound, outbound, total, and per-peer connections.
- **`request_response` (CBOR `/streuen/sync/0.1.0`)** — Control & sync protocol (`protocol.rs`, max 256 concurrent streams): `ExchangeIdentity`, `PushBlocks`, `SyncHeads`, `RequestBlocks`, `SyncAccountHeads`, `RequestAccountEntries`, `PushAccountEntries`, `PairDevice`, `InviteToChannel`, `DeliverConversationKey`, `RequestConversationKey`, `CallSignal`, `StoreMailboxEnvelope`, `FetchMailboxEnvelopes`.
- **`media_stream` (`media_stream.rs`)** — Lazily negotiates persistent binary `/streuen/media-audio/0.1.0` and `/streuen/media-video/0.1.0` substreams and hands raw streams directly to `media_plane/` (max 8 inbound streams per peer per lane).
- **`commands` (`TransportCommandBridge`)** — Waker-backed (`waker_queue.rs`) bridge from `NetworkHandle` into the swarm loop with zero lost wakeups.
- **`identify`, `kad`, `rendezvous`, `autonat`, `relay_client`, `dcutr`, `gossipsub`**, plus native-only **`mdns`** and **`upnp`**.

---

## Connection Limits & Deduplication

| Safeguard | Setting / Mechanism | Purpose |
| :--- | :--- | :--- |
| **Pending inbound per source** | `4` | Stops handshake floods from one source |
| **Pending outgoing total** | `16` | Bounds concurrent dial storms |
| **Established inbound / outbound** | `32` / `32` | Prevents eclipse attacks and unbounded DHT growth |
| **Established total / per peer** | `48` / `2` | Allows brief DCUtR upgrade overlap while blocking duplicates |
| **Deduplicated dialing** | `PeerCondition::DisconnectedAndNotDialing` (`dial_peer_dedup`) | Ignores redundant dials; preserves relay `/p2p-circuit` prefixes |
| **First-connection handshake** | `num_established.get() == 1` | Avoids duplicate `ExchangeIdentity` handshakes on transient second links |
| **Idle connection timeout** | `30s` (`IDLE_CONNECTION_TIMEOUT`) | Prunes inactive DHT peers while active calls stay open |

---

## Peer Discovery & Offline Delivery

1. **Contact Tickets (`streuen://contact/...`, `discovery.rs`):** Compact URL-safe base64 CBOR ticket carrying Root `UserId`, `PeerId`, display name, current `NetworkAddr` hints, and invite secret.
2. **LAN Discovery (Native):** mDNS groups addresses per `PeerId` and dials once via `dial_peer_dedup`.
3. **Private Rotating Rendezvous & Kademlia:** Contacts derive daily-rotating opaque tokens (`derive_rendezvous_namespace`, `derive_kad_provider_key`) from their shared secret so peers relocate each other across IP changes without leaking social graphs.
4. **NAT Traversal & Offline Sync:** `Circuit Relay v2` + `DCUtR` upgrade relayed paths; call media supports peer-relayed E2EE forwarding (`call/router.rs`); sibling devices & channel members replicate missed DAG blocks automatically; untrusted relays can buffer encrypted `MailboxEnvelope`s.
