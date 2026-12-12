# Networking & Connectivity

Streuen uses [libp2p](https://libp2p.io/) (`libp2p` `0.56.0`) to establish direct, authenticated, encrypted peer-to-peer connections across both native machines and web browsers.

All networking logic lives inside `crates/chat/src/libp2p/`.

## Identity & Addressing

- **Peer Identity:** Every node has an Ed25519 cryptographic keypair. Its public key hashes to a unique `PeerId` (displayed in base58 format in both `chat-cli` and `chat-web` settings).
- **Multiaddresses:** Peers are addressed using `Multiaddr` strings that encode transport layers and peer identity—for example:
  - QUIC: `/ip4/0.0.0.0/udp/0/quic-v1`
  - TCP: `/ip4/0.0.0.0/tcp/0`
  - Bootstrap DNS address: `/dnsaddr/bootstrap.libp2p.io/p2p/<PeerId>`

## Transports & Security

All peer connections are authenticated and encrypted at the transport layer (Noise / TLS / QUIC / WebRTC DTLS) before application data is exchanged.

### Native (`crates/chat-cli`)

Configured in `crates/chat/src/libp2p/mod.rs`:
- **TCP** upgraded with **Noise** encryption and **Yamux** stream multiplexing
- **QUIC v1** (built-in encryption and multiplexing over UDP)
- **DNS** resolution for `/dnsaddr/...` multiaddresses
- **Circuit Relay v2 client** (Noise + Yamux) for reaching peers behind restrictive NATs

On startup, `streuen-chat-cli` listens on OS-assigned ports on all IPv4 interfaces:
- `/ip4/0.0.0.0/udp/0/quic-v1`
- `/ip4/0.0.0.0/tcp/0`

### Browser / WASM (`crates/chat-web`)

Configured in `crates/chat/src/libp2p/mod.rs` under `#[cfg(target_arch = "wasm32")]`:
- **WebRTC (`webrtc-websys`)** for direct browser-to-browser and browser-to-native connections
- **WebSocket (`websocket-websys`)** upgraded with **Noise** and **Yamux**
- **Circuit Relay v2 client** for signaling and relayed fallback connectivity

Because browsers cannot open arbitrary raw TCP/UDP listening sockets or send local mDNS multicast packets, browser nodes rely on WebRTC, WebSockets, and relay/bootstrap peers to establish connections.

## Network Behaviours (`ChatBehaviour`)

`ChatBehaviour` (in `crates/chat/src/libp2p/behaviour.rs`) composes the following libp2p protocols:

| Behaviour | Availability | Role in Streuen |
| :--- | :--- | :--- |
| **`identify`** | Native + WASM | Exchanges peer metadata, public keys, and observed external addresses under protocol `streuen/chat/0.1.0`. |
| **`kad` (Kademlia DHT)** | Native + WASM | Distributed Hash Table (`MemoryStore`) used to bootstrap into the network and discover peer addresses by `PeerId`. |
| **`mdns`** | Native only | Zero-configuration peer discovery on the local network (LAN). Discovered peers are dialed automatically; expired peers are disconnected. |
| **`autonat`** | Native + WASM | Detects whether the local node is publicly reachable or behind a NAT. |
| **`upnp`** | Native only | Requests automatic port forwarding from UPnP-enabled home routers. |
| **`relay_client`** | Native + WASM | Connects via Circuit Relay v2 nodes when a direct connection cannot be established immediately. |
| **`dcutr`** | Native + WASM | Direct Connection Upgrade through Relay—performs NAT hole punching to upgrade relayed connections into direct peer-to-peer connections. |
| **`gossipsub`** | Native + WASM | Signed pub/sub messaging (`MessageAuthenticity::Signed`). Currently subscribes to a test topic (`streuen-topic-123`). |
| **`request_response` (CBOR)** | Native + WASM | Direct peer-to-peer request/response over `/streuen/chat/0.1.0`. Currently scaffolded and slated to be replaced or complemented by pub/sub and a custom history-sync protocol. |
| **`inner` (`InnerChatBehavior`)** | Native + WASM | Custom `NetworkBehaviour` acting as the command bridge between `ChatApp` and the swarm loop. |

## Peer Discovery & Bootstrapping

1. **Local LAN (Native):** `mDNS` automatically discovers other Streuen nodes on the same local network and dials them without user configuration.
2. **Global Network Bootstrapping:** `chat-cli` currently seeds Kademlia with public libp2p bootstrap peers (`/dnsaddr/bootstrap.libp2p.io/p2p/...`) on startup and runs `kad.bootstrap()`.
3. **Manual Connection:** Both `chat-cli` (Settings -> Dial Peer, UI scaffolded) and `chat-web` (Settings -> Connect) allow entering a `Multiaddr` (dispatched as `ToChat::AddBoostrapPeer`) or a `PeerId` (dispatched as `ToChat::Connect`).

## Messaging Protocols: Current vs. Planned

- **Current State:**
  - `request_response` registers `/streuen/chat/0.1.0` with CBOR encoding (`ChatSendMessage` / `ChatMessageReceived`), and incoming messages are logged via `tracing::debug!`.
  - `gossipsub` is initialized with signed messages and subscribed to `"streuen-topic-123"`.
  - `ToChat::SendMessage` currently logs a debug message rather than transmitting over the wire (an inline comment in `crates/chat/src/libp2p/behaviour.rs` notes that the simple request/response model will be replaced by pub/sub or a custom protocol).
- **Planned Protocol Split:**
  - **Live Message Delivery:** Use Gossipsub (for multi-user channels/topics) or direct streams for low-latency delivery of newly created signed message blocks.
  - **History Synchronization Protocol:** Use a dedicated request/response (or custom stream) protocol to exchange conversation head hashes and fetch missing blocks in the hash-linked message log when peers connect or detect gaps.
  - **Rendezvous / Private Discovery:** Use libp2p's `rendezvous` (already enabled in `Cargo.toml` features) or Kademlia provider records to help peers in a shared community find one another without relying on a central directory.
