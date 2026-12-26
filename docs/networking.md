# Networking & Connectivity

Streuen separates its **application sync protocol** (`crates/chat/src/engine.rs`, `crates/chat/src/protocol.rs`) and **real-time E2EE media plane** (`crates/chat/src/media_plane.rs`) from the underlying peer-to-peer transport stack through a pluggable [`NetworkBackend`](../crates/chat/src/network/mod.rs) abstraction.

By default (and currently as the sole production backend), Streuen uses [libp2p](https://libp2p.io/) via [`Libp2pBackend`](../crates/chat/src/network/libp2p/mod.rs) (enabled by `streuen-chat`'s default `libp2p-backend` Cargo feature) to establish direct, authenticated, encrypted peer-to-peer connections across native desktop/CLI clients and web browsers (both Yew WASM and GPUI WASM).

## Pluggable Backend Architecture

- **Zero `libp2p` leakage:** `streuen-storage` defines backend-agnostic `PeerId`, `SigningKeypair`, and `SigningPublicKey` (wire- and disk-compatible with libp2p Ed25519 protobuf and multihash `PeerId`s). Frontend crates (`chat-gui`, `chat-cli`, `chat-web`, `call-ui`) interact only with `PeerId`, `NetworkAddr`, `ToChat`, and `ToApp`—none depend on `libp2p`.
- **Swapping the backend:** Implement [`NetworkBackend`](../crates/chat/src/network/mod.rs) and [`NetworkHandle`](../crates/chat/src/network/mod.rs) (handling `TransportCommand`s, emitting control-plane `TransportEvent`s, and handing off `BoxedMediaStream`s into `MediaStreamSinks`), then construct `ChatApp::with_storage_and_backend(...)`. Compiling `streuen-chat` with `--no-default-features` removes `libp2p` from the dependency graph entirely.

## Identity & Addressing

- **Device Peer Identity:** Every device has an Ed25519 cryptographic keypair (`streuen_storage::SigningKeypair`) whose public key hashes to a unique `streuen_storage::PeerId`, authorized under the user's root `UserId` inside a signed `IdentityChain` (see [Identity & Multi-Device Synchronization](./identity-and-multi-device.md)).
- **Network Addresses (`NetworkAddr`):** Peers are addressed using backend-agnostic `NetworkAddr` strings. Under `Libp2pBackend`, these are standard multiaddresses encoding transport layers and peer identity—for example:
  - QUIC: `/ip4/0.0.0.0/udp/0/quic-v1`
  - TCP: `/ip4/0.0.0.0/tcp/0`
  - Bootstrap DNS address: `/dnsaddr/bootstrap.libp2p.io/p2p/<PeerId>`
  - Relayed address: `/ip4/<relay-ip>/tcp/<port>/p2p/<RelayPeerId>/p2p-circuit/p2p/<TargetPeerId>`

## Transports & Security (Default `Libp2pBackend`)

All peer connections are authenticated and encrypted at the transport layer (Noise / TLS / QUIC / WebRTC DTLS) before application data is exchanged, with post-quantum hybrid E2EE (X25519 + ML-KEM-1024, Ed25519 + ML-DSA-65, AES-256-GCM) layered above.

### Native (`crates/chat-cli`, `crates/chat-gui`)

Configured in `crates/chat/src/network/libp2p/mod.rs`:
- **TCP** upgraded with **Noise** encryption and **Yamux** stream multiplexing
- **QUIC v1** (built-in encryption and multiplexing over UDP)
- **DNS** resolution for `/dnsaddr/...` multiaddresses
- **Circuit Relay v2 client** (Noise + Yamux) for reaching peers behind restrictive NATs

On startup, native clients call `ChatApp::start_default_networking()`, which dispatches the active backend's default bootstrap peers and listen addresses (for `Libp2pBackend` on native: `/ip4/0.0.0.0/udp/0/quic-v1` and `/ip4/0.0.0.0/tcp/0`).

### Browser / WASM (`crates/chat-web`, `crates/chat-gui` on `wasm32`)

Configured in `crates/chat/src/network/libp2p/mod.rs` under `#[cfg(target_arch = "wasm32")]`:
- **WebRTC (`webrtc-websys`)** for direct browser-to-browser and browser-to-native connections
- **WebSocket (`websocket-websys`)** upgraded with **Noise** and **Yamux**
- **Circuit Relay v2 client** for signaling and relayed fallback connectivity

Because browsers cannot open arbitrary raw TCP/UDP listening sockets or send local mDNS multicast packets, browser nodes rely on WebRTC, WebSockets, and relay/bootstrap peers to establish connections.

## Network Behaviours (`ChatBehaviour`)

`ChatBehaviour` (in `crates/chat/src/network/libp2p/behaviour.rs`) composes the following libp2p protocols:

| Behaviour | Availability | Role in Streuen |
| :--- | :--- | :--- |
| **`connection_limits`** | Native + WASM | Enforces hard caps on total, incoming, outgoing, pending, and per-peer connections to prevent connection floods and duplicate peer links. |
| **`request_response` (CBOR)** | Native + WASM | Control & sync protocol over `/streuen/sync/0.1.0` (max 256 concurrent streams) for identity exchange, Merkle DAG head/block sync, PQ key delivery, pairing, channel invites, blind mailboxes, and call signaling. |
| **`media_stream` (`MediaStreamBehaviour`)** | Native + WASM | Lazily negotiates persistent binary `/streuen/media-audio/0.1.0` and `/streuen/media-video/0.1.0` substreams and hands raw `libp2p::Stream` handles to independent audio/video loops (capped at 8 inbound streams per peer per lane). |
| **`identify`** | Native + WASM | Exchanges peer metadata, public keys, and observed external addresses under protocol `streuen/chat/0.1.0`. |
| **`kad` (Kademlia DHT)** | Native + WASM | Distributed Hash Table (`MemoryStore`) used to bootstrap into the network and discover peer addresses/provider records. |
| **`rendezvous`** | Native + WASM | Private daily-rotating namespace registration and discovery between contacts. |
| **`mdns`** | Native only | Zero-configuration peer discovery on the local network (LAN). Discovered peer addresses are grouped per `PeerId` and dialed with deduplication. |
| **`autonat`** | Native + WASM | Detects whether the local node is publicly reachable or behind a NAT. |
| **`upnp`** | Native only | Requests automatic port forwarding from UPnP-enabled home routers. |
| **`relay_client`** | Native + WASM | Connects via Circuit Relay v2 nodes when a direct connection cannot be established immediately. |
| **`dcutr`** | Native + WASM | Direct Connection Upgrade through Relay—performs NAT hole punching to upgrade relayed connections into direct peer-to-peer connections. |
| **`gossipsub`** | Native + WASM | Signed pub/sub messaging (`MessageAuthenticity::Signed`). |
| **`commands` (`TransportCommandBridge`)** | Native + WASM | Custom `NetworkBehaviour` acting as the command bridge delivering `TransportCommand`s from `NetworkHandle` into the libp2p swarm loop. |

## Connection Limits & Deduplication

To prevent connection storms, duplicate TCP/QUIC connections between the same peers, and unbounded growth from public DHT crawls, `crates/chat/src/network/libp2p/` enforces four safeguards:

1. **Swarm Connection Limits (`libp2p::connection_limits::Behaviour`):** Configured in `behaviour::default_connection_limits()`:

   | Limit | Constant | Default | Purpose |
   | :--- | :--- | :---: | :--- |
   | Pending inbound per source | `MAX_PENDING_INCOMING_PER_SOURCE` | `4` | Stops a single remote IP/relay source from exhausting pending handshakes |
   | Pending outgoing total | `MAX_PENDING_OUTGOING_CONNECTIONS` | `16` | Bounds concurrent outbound dial storms |
   | Established inbound total | `MAX_ESTABLISHED_INCOMING_CONNECTIONS` | `32` | Prevents eclipse attacks where inbound connections consume all slots |
   | Established outbound total | `MAX_ESTABLISHED_OUTGOING_CONNECTIONS` | `32` | Bounds outbound DHT/discovery connections |
   | Established total | `MAX_ESTABLISHED_CONNECTIONS_TOTAL` | `48` | Caps total active peer connections across the swarm |
   | Established per peer | `MAX_ESTABLISHED_CONNECTIONS_PER_PEER` | `2` | Allows brief DCUtR/transport-upgrade overlap while rejecting extra duplicate connections to the same peer |

2. **Deduplicated Peer Dialing (`dial_peer_dedup`):** All peer-addressed dials (`Connect`, `DialAddr` with `/p2p/<PeerId>`, `DialPeerAddrs`, `ConnectContactTicket`, `RedeemPairingTicket`, mDNS, and Rendezvous) seed peer addresses (preserving intermediate `/p2p/<relay>/p2p-circuit` prefixes) and dial via `DialOpts::peer_id(...).condition(PeerCondition::DisconnectedAndNotDialing)`. Benign `DialPeerConditionFalse` outcomes are ignored rather than surfaced as errors.
3. **First-Connection-Only Handshakes & Single Kademlia Bootstrap:**
   - `SwarmEvent::ConnectionEstablished` checks `num_established.get() == 1` before emitting `ToApp::PeerConnected` or initiating `SyncRequest::ExchangeIdentity`, avoiding redundant handshakes when a second transient connection opens during an upgrade.
   - Native clients dispatch all bootstrap peers in a single `ToChat::AddBootstrapPeers` batch so `kad.bootstrap()` executes once rather than once per bootstrap peer.
4. **Explicit Idle Connection Timeout (`IDLE_CONNECTION_TIMEOUT = 30s`):** Configured on `SwarmBuilder::with_swarm_config` for both native and WASM swarms so transient DHT peers with no active substreams are pruned automatically, while active calls (persistent media substreams) and active sync sessions stay alive.

## Peer Discovery & Offline Delivery

1. **Initial Introduction — Contact Tickets (`streuen://contact/...`):**
   - Users share a compact `ContactTicket` containing their **Root `UserId`**, device `PeerId`, display name, current connection hints (`Multiaddr`s), and an invite secret for near-instant first-time connection.
2. **Local LAN Discovery (Native):** `mDNS` discovers Streuen nodes on the same LAN, groups all advertised TCP/QUIC addresses per `PeerId`, and dials once with `PeerCondition::DisconnectedAndNotDialing`.
3. **Ongoing Discovery — Private Rotating Rendezvous & Kademlia:**
   - Contacts derive an opaque, daily-rotating discovery token (`derive_rendezvous_namespace` / `derive_kad_provider_key`) from their shared secret so peers can locate each other across IP changes without revealing their social graph.
4. **NAT Traversal & Offline Delivery:**
   - **Direct When Possible:** `Circuit Relay v2` + `DCUtR` upgrades relayed sessions into direct connections when possible; call media also supports peer-relayed E2EE forwarding (`MediaRelayRouter`).
   - **Multi-Device & Group Caching:** Online sibling devices and channel members automatically replicate missing Merkle DAG blocks (`SyncHeads` / `RequestBlocks`).
   - **Encrypted Blind Mailboxes:** Peers can store and fetch end-to-end encrypted `MailboxEnvelope`s (`StoreMailboxEnvelope` / `FetchMailboxEnvelopes`) when all recipient devices are offline.
