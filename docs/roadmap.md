# Roadmap & Implementation Status

- **Scope:** Completed milestones vs. remaining work. For evaluated protocol/codec upgrades and trade-offs, see [`future-improvements.md`](./future-improvements.md).
- **Related docs:** [Index](./README.md) · [Architecture](./architecture.md) · [Future Improvements](./future-improvements.md)

---

## Completed Milestones

### Phase 1 — Core P2P Messaging & Pluggable Networking
- [x] Real `ToChat` / `ToApp` command and event channels with non-blocking drain (`ChatApp::drain_events`).
- [x] Pluggable `NetworkBackend` / `NetworkHandle` trait (`crates/chat/src/network/`) with zero `libp2p` leakage into storage or frontends.
- [x] Default `Libp2pBackend` across native (QUIC, TCP+Noise+Yamux, DNS, mDNS, UPnP, AutoNAT, Relay, DCUtR) and `wasm32` (WebRTC, WebSocket+Noise+Yamux, AutoNAT, Relay, DCUtR).
- [x] Swarm connection limits (`48` total, `2` per peer), deduplicated dialing, single Kademlia bootstrap, and `30s` idle pruning.

### Phase 2 — Storage, Identity Chain & Hybrid PQ E2EE
- [x] `streuen-storage` library crate with backend-agnostic `PeerId`, `SigningKeypair`, `MemoryStorage`, and atomic `0600` `FileStorage`.
- [x] Two-tier identity (`UserId` + per-device `PeerId`) with hybrid-signed append-only `IdentityChain` (`Genesis`, `AuthorizeDevice`, `RevokeDevice`, `merge`).
- [x] Hybrid Post-Quantum E2EE: X25519 + ML-KEM-1024 key wrapping, Ed25519 + ML-DSA-65 signatures, AES-256-GCM per-message/per-packet encryption with AAD, and Argon2id + AES-256-GCM at-rest encryption (`STREUEN_PASSPHRASE`).
- [x] Signed Merkle DAG `ConversationLog` with automatic head-hash sync (`SyncHeads` / `RequestBlocks`) and deterministic topological ordering.
- [x] Private `AccountStateLog` CRDT (contacts, channels, display name, mute/read flags) and encrypted blind `MailboxStore`.

### Phase 3 — Discovery, Multi-Device & Channels
- [x] Shareable `ContactTicket` (`streuen://contact/...`) and 5-minute `PairingTicket` (`streuen://pair/...`) with full account & key transfer.
- [x] Private daily-rotating Rendezvous namespaces and Kademlia provider keys.
- [x] Unified decentralized Text (`#`), Voice (`🔊`), and Video (`📹`) channels with signed `InviteMember` blocks and automatic sibling self-sync.

### Phase 4 — Real-Time Voice/Video Calls & Multi-Platform Clients
- [x] Persistent binary media streams (`/streuen/media-audio/0.1.0`, `/streuen/media-video/0.1.0`) with independent Audio/Video event loops, `MediaKeyCache`, and bounded drop-oldest queues.
- [x] Topology-aware, zero-decryption peer-relayed E2EE call forwarding (`MediaRelayRouter`) with O(1) dedup and stale-video dropping.
- [x] 20 ms `cpal` audio capture/playback, DSP (gain, HPF, echo ducking, AGC, VAD), RFC 3550 adaptive jitter buffer (40–160 ms + PLC), and macOS AVFoundation HD camera capture + off-thread JPEG encode/decode.
- [x] Shared pop-out call window library (`streuen-call-ui`) across GPUI native, GPUI WASM overlay, CLI lazy GPUI host, and Yew WASM modal.
- [x] End-to-end encrypted screen sharing of whole monitors or single applications (with optional isolated per-application audio) across macOS (`ScreenCaptureKit`), Windows (WGC + WASAPI process loopback), and Linux (X11 `x11rb` & Wayland `xdg-desktop-portal` + PipeWire) in both Voice and Video channels, with opt-in viewer subscriptions, auto pop-out into the CLI call window, and inline / dedicated-window / fullscreen viewing in native `chat-gui`.
- [x] Four client targets: native desktop `chat-gui` (with customizable Light/Dark + accent/surface themes), terminal `chat-cli`, and `chat-web` (both Yew DOM and GPUI WebGPU/WebGL2 WASM).

---

## Remaining Work

### Storage & Browser Persistence
- [ ] IndexedDB `StorageBackend` for `wasm32` so browser sessions persist identity, contacts, channels, and history across reloads.
- [ ] Incremental storage engine (e.g., SQLite / Redb) and content-addressed file/image attachment chunking.

### Connectivity & Deployment
- [ ] Default WebRTC/WebSocket bootstrap & relay configuration for browser clients on startup.
- [ ] Automated static IPFS build & publish workflow for `chat-web` (`yew-ui` and `gpui-ui`).
- [ ] Opt-in Circuit Relay v2 server mode for publicly reachable nodes.

### Rich Chat, Media & Security UX
- [ ] Safety-number / QR key verification UI for out-of-band contact verification.
- [ ] Unread message badges, desktop notifications, message edit/reaction UI actions, and Push-to-Talk.
- [ ] Native Linux (V4L2/PipeWire) and Windows (MediaFoundation) camera capture + browser `getUserMedia` capture.
- [ ] Upgraded codecs & transport: Opus audio, inter-frame video (H.264/VP8/AV1), WebRTC APM / RNNoise, and dynamic peer SFU / QUIC datagrams (see [`future-improvements.md`](./future-improvements.md)).
