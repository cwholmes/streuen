# Streuen Architecture & Living System Handbook

> **Living Document:** This document describes how Streuen works today—its workspace crates, protocols, security model, storage engine, real-time call pipeline, and clients—with direct pointers to the source files for each subsystem.

## Quick Lookup Index

| Looking for... | Section / Document | Key Source Files |
| :--- | :--- | :--- |
| Crate layout & responsibilities | [Workspace Crates](#workspace-crates) | [`Cargo.toml`](../Cargo.toml) |
| Two-tier identity & device pairing | [Identity & Multi-Device](#identity--multi-device) · [Deep Dive](./identity-and-multi-device.md) | [`crates/storage/src/identity.rs`](../crates/storage/src/identity.rs) |
| Message logs, Merkle DAG & CRDT state | [Storage & Data Model](#storage--data-model) · [Deep Dive](./data-model-and-storage.md) | [`crates/storage/src/dag.rs`](../crates/storage/src/dag.rs), [`store.rs`](../crates/storage/src/store.rs) |
| Post-quantum E2EE & at-rest encryption | [Cryptography & Security](#cryptography--security) · [Deep Dive](./security-and-encryption.md) | [`crates/storage/src/crypto.rs`](../crates/storage/src/crypto.rs) |
| Pluggable networking, libp2p backend, tickets & discovery | [Networking & Protocols](#networking--protocols) · [Deep Dive](./networking.md) | [`crates/chat/src/network/mod.rs`](../crates/chat/src/network/mod.rs), [`network/libp2p/mod.rs`](../crates/chat/src/network/libp2p/mod.rs), [`engine.rs`](../crates/chat/src/engine.rs), [`discovery.rs`](../crates/chat/src/discovery.rs) |
| Persistent media streams, independent media loops & jitter buffer | [Voice & Video Calls](#real-time-voice--video-calls) · [Deep Dive](./voice-and-video-calls.md) | [`crates/chat/src/media_plane.rs`](../crates/chat/src/media_plane.rs), [`network/libp2p/media_stream.rs`](../crates/chat/src/network/libp2p/media_stream.rs), [`call.rs`](../crates/chat/src/call.rs), [`media.rs`](../crates/chat/src/media.rs) |
| Native Desktop UI (GPUI + Light/Dark themes) | [Frontend Clients](#frontend-clients) | [`crates/chat-gui/src/`](../crates/chat-gui/src/) |
| Terminal UI (Ratatui) & Web UI (Yew/WASM) | [Frontend Clients](#frontend-clients) | [`crates/chat-cli/src/`](../crates/chat-cli/src/), [`crates/chat-web/src/`](../crates/chat-web/src/) |
| Future upgrades, rationale & trade-offs | [Future Improvements](./future-improvements.md) | [`docs/future-improvements.md`](./future-improvements.md) |

---

## System Overview

Streuen separates **cryptographic storage**, **peer-to-peer networking & media**, and **user interfaces** so desktop, terminal, and browser clients share the same decentralized engine without any central server.

```mermaid
flowchart TB
    subgraph Clients["Frontend Clients"]
        GUI["chat-gui (streuen-chat-gui)\nNative GPUI Desktop + Themes"]
        CLI["chat-cli (streuen-chat-cli)\nRatatui TUI"]
        WEB["chat-web (streuen-chat-web)\nYew + WASM (IPFS)"]
    end

    subgraph Core["Core Engine — crates/chat (streuen-chat)"]
        APP["ChatApp\nContacts, Channels, Calls, Media"]
        MEDIA["Native Media Engine\ncpal Audio + Jitter Buffer + AVFoundation Video\nstreuen-video-encoder / streuen-video-decoder"]
        ENGINE["Transport-Agnostic Node Protocol Engine (engine.rs)\nSyncRequest/SyncResponse · Merkle DAG · Pairing · Call Signaling"]
        MPLANE["Transport-Agnostic Audio & Video Loops (media_plane.rs)\nPer-Peer Stream Writers/Readers + MediaKeyCache RwLock\nLoop-Free E2EE MediaRelayRouter"]
        NET["Pluggable NetworkBackend Trait (network/mod.rs)\nDefault Backend: Libp2pBackend (network/libp2p/)\n/streuen/sync/0.1.0 · /media-audio/0.1.0 · /media-video/0.1.0"]
    end

    subgraph Storage["Persistence — crates/storage (streuen-storage)"]
        STORE["LocalStore + FileStorage / MemoryStorage (zero libp2p dependency)\nPeerId · SigningKeypair · IdentityChain · Merkle DAG · Account CRDT · PQ Keys"]
    end

    GUI --> APP
    CLI --> APP
    WEB --> APP
    APP <--> MEDIA
    APP <--> STORE
    APP -- "ToChat commands" --> ENGINE
    ENGINE <--> NET
    MEDIA <--> MPLANE
    NET -- "Handed-off BoxedMediaStream" --> MPLANE
    ENGINE -- "ToApp events" --> APP
    MPLANE -- "AudioMixer / CallRegistry / ToApp" --> APP
    NET <--> PEERS(("Remote Peers\n(P2P Network)"))
    MPLANE <--> PEERS
```

---

## Workspace Crates

| Crate | Package | Role | Target |
| :--- | :--- | :--- | :--- |
| [`crates/storage`](../crates/storage/) | `streuen-storage` | Backend-agnostic `PeerId` & `SigningKeypair`, two-tier `IdentityChain`, hybrid PQ crypto (X25519 + ML-KEM-1024, Ed25519 + ML-DSA-65, AES-256-GCM, Argon2id), signed Merkle DAG logs, CRDT `AccountStateLog`, blind mailboxes, `FileStorage` / `MemoryStorage` (zero `libp2p` dependency) | Native + WASM |
| [`crates/chat`](../crates/chat/) | `streuen-chat` | `ChatApp` facade, transport-agnostic sync engine (`engine.rs`) & E2EE media plane (`media_plane.rs`), pluggable `NetworkBackend` trait (`network/mod.rs`) with default `Libp2pBackend` (`network/libp2p/`, gated by default feature `libp2p-backend`), Contact/Pairing tickets, native audio/video capture & adaptive jitter buffer | Native + WASM |
| [`crates/chat-gui`](../crates/chat-gui/) | `streuen-chat-gui` | Native GPU-accelerated desktop app built with GPUI, customizable Light/Dark + accent + surface themes, GPU video call & camera preview rendering | Native |
| [`crates/chat-cli`](../crates/chat-cli/) | `streuen-chat-cli` | Terminal UI (TUI) built with Ratatui & Crossterm, including Unicode half-block webcam/call preview | Native |
| [`crates/chat-web`](../crates/chat-web/) | `streuen-chat-web` | Browser client built with Yew for static/IPFS hosting | `wasm32` |

---

## Identity & Multi-Device

*Full specification: [`docs/identity-and-multi-device.md`](./identity-and-multi-device.md)*

- **Two-tier identity:** Each user owns a stable root `UserId` backed by a root Ed25519 + ML-DSA-65 keypair, and authorizes individual devices (each with its own `PeerId`, Ed25519/ML-DSA-65 signing keys, and X25519/ML-KEM-1024 encryption keys) inside a signed append-only `IdentityChain`.
- **Multi-device pairing:** An existing device generates a time-limited `PairingTicket` (`streuen://pair/...`, 5 min TTL). A new device redeems it via `SyncRequest::PairDevice` to join the same `UserId`, receive wrapped conversation keys, and replicate contacts, channels, and history automatically.
- **Sibling self-sync:** Connected devices belonging to the same `UserId` automatically replicate `AccountStateLog` entries, newly authored messages, and conversation keys.

---

## Storage & Data Model

*Full specification: [`docs/data-model-and-storage.md`](./data-model-and-storage.md)*

- **Merkle DAG conversation logs (`ConversationLog`):** Every DM and channel is a content-addressed DAG of signed `MessageBlock`s (`Genesis`, `Text`, `Edit`, `Reaction`, `InviteMember`, or `Encrypted` envelopes). Peers synchronize offline forks by comparing frontier head hashes (`SyncHeads`) and fetching only missing blocks (`RequestBlocks`).
- **Account State CRDT (`AccountStateLog`):** Contacts, joined channels (Text, Voice, Video), and profile display names are stored as an append-only causal log so multiple devices converge without conflicts.
- **Pluggable persistence (`StorageBackend`):** Native clients (`chat-gui` and `chat-cli`) share `FileStorage` (`streuen_state.json` inside the data directory); tests and WASM use `MemoryStorage`.

---

## Cryptography & Security

*Full specification: [`docs/security-and-encryption.md`](./security-and-encryption.md)*

| Layer | Primitives | Purpose |
| :--- | :--- | :--- |
| **Signatures** | Ed25519 + ML-DSA-65 (`fips204`) | Hybrid post-quantum authentication on `IdentityChain` and `MessageBlock`s |
| **Key Exchange** | X25519 + ML-KEM-1024 (`fips203`) + HKDF-SHA512 | Wrapping per-conversation symmetric epoch keys for each recipient device |
| **Message & Media Encryption** | AES-256-GCM + per-packet HKDF-SHA512 subkeys + AAD | End-to-end encryption for chat messages and real-time audio/video packets |
| **Local Storage At Rest** | Argon2id + AES-256-GCM (when `STREUEN_PASSPHRASE` is set) | Protects local private keys, contacts, and history on disk (with `0600` file permissions) |

---

## Networking & Protocols

*Full specification: [`docs/networking.md`](./networking.md)*

Streuen decouples its **application protocol & sync engine** (`crates/chat/src/engine.rs`) and **real-time E2EE media plane** (`crates/chat/src/media_plane.rs`) from the underlying transport stack through the pluggable [`NetworkBackend`](../crates/chat/src/network/mod.rs) trait (`NetworkHandle`, `TransportCommand`, `TransportEvent`, `NetworkAddr`, and `BoxedMediaStream`). Neither `streuen-storage` nor any frontend crate (`chat-gui`, `chat-cli`, `chat-web`, `call-ui`) depends on `libp2p`.

The default (and currently only) production backend is [`Libp2pBackend`](../crates/chat/src/network/libp2p/mod.rs) (enabled via the default `libp2p-backend` Cargo feature on `streuen-chat`), running a single libp2p swarm per node combining:

- **Control & Sync Protocol (`/streuen/sync/0.1.0`):** CBOR `request_response` for identity exchange, Merkle DAG head/block sync, PQ key delivery, device pairing, channel invites, blind mailboxes, and call signaling (`CallSignal`).
- **Real-Time Media Protocols (`/streuen/media-audio/0.1.0` & `/streuen/media-video/0.1.0`):** Dedicated persistent binary streams with length-prefixed framing, separate voice/video lanes, and bounded drop-oldest queues.
- **Connection Limits & Deduplication:** `libp2p::connection_limits::Behaviour` enforces total (`48`), inbound (`32`), outbound (`32`), pending, and per-peer (`2`) connection caps; all peer dials use `PeerCondition::DisconnectedAndNotDialing`; duplicate connection handshakes are skipped when `num_established > 1`; bootstrap peers are batched into a single Kademlia bootstrap; and idle non-active connections are pruned after `30s`.
- **Discovery & NAT Traversal:** `ContactTicket` (`streuen://contact/...`), private daily-rotating rendezvous namespaces & Kademlia provider records, plus native mDNS, UPnP, AutoNAT, Circuit Relay v2 client, and DCUtR hole-punching.

---

## Real-Time Voice & Video Calls

*Full specification: [`docs/voice-and-video-calls.md`](./voice-and-video-calls.md)*

- **Independent Audio & Video Loops (`media_plane.rs`):** `MediaStreamBehaviour` negotiates persistent `/streuen/media-audio/0.1.0` and `/streuen/media-video/0.1.0` substreams lazily and hands the raw `libp2p::Stream` handles directly to dedicated Audio and Video async loops with per-peer writer/reader tasks and bounded drop-oldest queues (`4` audio / `2` video frames). Hot-path E2EE encryption, decryption, and device authorization use a read-optimized `MediaKeyCache` (`RwLock`) so real-time media never stalls behind `run_swarm_loop` sync bursts or `LocalStore` disk persistence.
- **Peer-Relayed E2EE Forwarding:** Call members advertise their directly connected peers (`direct_peers`). When two participants cannot connect directly (e.g., behind strict NATs), a mutually connected call member forwards their already-encrypted `MediaFrameWire` packets untouched (`hop_count < max_hops`) inside the matching lane loop while `MediaRelayRouter` deduplicates packets in O(1) time and drops stale video frames.
- **20 ms Audio & Adaptive Jitter Buffer:** Audio is captured in 20 ms frames (50 pkt/s), processed through DSP (gain, high-pass noise suppression, acoustic echo ducking, AGC, VAD), and mixed per remote peer through a sequence-ordered adaptive jitter buffer (`40–160 ms` target delay, RFC 3550 EWMA estimation, smooth PLC fade-out, and `260 ms` drift cap).
- **HD Video Capture & Off-Loop JPEG Compression/Decoding:** macOS AVFoundation captures at `1280×720` with aspect-preserving center-crop bilinear scaling down to the chosen preset (`160×120` to `1280×720`), compresses outbound frames on a dedicated latest-frame-wins `streuen-video-encoder` thread, and decodes inbound remote JPEGs on a dedicated per-sender latest-frame-wins `streuen-video-decoder` thread.

---

## Command & Event Flow

UI frontends never lock or mutate the transport backend directly. Control-plane actions flow through `ChatApp` to the transport-agnostic `engine.rs` loop (which translates them into `TransportCommand`s on the active `NetworkBackend`), while live call audio and video bypass both the sync engine and the transport control loop via `MediaPlaneHandle` and handed-off `BoxedMediaStream` tasks:

```mermaid
sequenceDiagram
    participant UI as Frontend (GUI / CLI / Web)
    participant App as ChatApp / Capture
    participant Engine as Sync Engine (engine.rs)
    participant Net as NetworkBackend (Libp2pBackend)
    participant Media as Audio & Video Loops (media_plane.rs)

    UI->>App: send_text_message / join_call
    App->>Engine: chat_dispatch(ToChat::...)
    Engine->>Net: TransportCommand::SendRequest / DialPeerAddrs
    Net-->>Media: Hand off opened BoxedMediaStream (once per peer/lane)
    App->>Media: send_audio / send_video (bypasses Engine & LocalStore)
    Media->>Media: Encrypt (MediaKeyCache) / Relay / Decrypt / AudioMixer / VideoDecoder
    Net-->>Engine: TransportEvent::RequestReceived / ResponseReceived
    Engine-->>App: emit(ToApp::...) via unbounded channel
    Media-->>App: emit(ToApp::CallMediaUpdated / AudioFrameReceived)
    UI->>App: drain_events() & active_call_light() (60 Hz in chat-gui)
```

---

## Frontend Clients

### Shared Configuration & Persistence

Both native clients (`chat-gui` and `chat-cli`) share the same identity, contacts, channels, and message history:

| Environment Variable | Default | Purpose |
| :--- | :--- | :--- |
| `STREUEN_CHAT_DATA` | Platform app data dir (`streuen-chat`) | Local state & logs directory (override to run multiple local nodes side-by-side) |
| `STREUEN_PASSPHRASE` | *(unset)* | Enables Argon2id + AES-256-GCM encryption for `streuen_state.json` |
| `RUST_LOG` | `INFO` | Controls `tracing` log verbosity |
| `STREUEN_LOG_MAX_BYTES` | `5242880` (5 MiB) | Size threshold for log file rotation |
| `STREUEN_LOG_MAX_FILES` | `5` | Maximum rotated log files retained |

### Client Highlights

- **`streuen-chat-gui` (`crates/chat-gui`):** Native GPUI desktop app with full CLI feature parity, persistent Light/Dark + 6 accent colors + 4 surface palettes (`gui_theme.json`), custom IME-capable `TextInput`, GPU-textured `RenderImage` video calls & camera preview, and rotating logs in `streuen_chat_gui.log`.
- **`streuen-chat-cli` (`crates/chat-cli`):** Keyboard-driven Ratatui TUI with Vim-style navigation, modal dialogs, truecolor half-block video preview, and rotating logs in `streuen_chat.log`.
- **`streuen-chat-web` (`crates/chat-web`):** Yew/WASM browser client designed for static IPFS deployment.

---

## Cross-Platform Compilation Strategy

| Concern | Native (`not(wasm32)`) | Browser (`wasm32`) |
| :--- | :--- | :--- |
| **Async Runtime** | `tokio` multi-thread runtime | `wasm-bindgen-futures` (`spawn_local`) |
| **Transports** | QUIC, TCP (Noise + Yamux), DNS, Relay Client | WebRTC (`webrtc-websys`), WebSocket + Noise + Yamux, Relay Client |
| **Local Discovery / NAT** | mDNS, UPnP, AutoNAT, DCUtR | AutoNAT, DCUtR |
| **Audio / Video I/O** | `cpal` + macOS AVFoundation FFI (`macos_av.m`) / Linux `ffmpeg` | Browser Web Audio / `getUserMedia` |
| **Logging** | Size-bounded rotating file writer | `tracing-wasm` (browser console) |

---

## Future Improvements

See [`docs/future-improvements.md`](./future-improvements.md) for a curated catalog of potential next upgrades (Opus audio, hardware H.264/VP8 video, QUIC datagrams, RNNoise/WebRTC AEC, Circuit Relay v2 server mode, SFU election, and cross-platform native camera backends) with explicit rationale, benefits, and trade-offs.
