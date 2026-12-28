# System Architecture

- **Scope:** Workspace crate boundaries, dependency graph, control vs. media data flow, and native/`wasm32` compilation model.
- **Primary sources:** [`Cargo.toml`](../Cargo.toml), [`crates/chat/src/`](../crates/chat/src/), [`crates/storage/src/`](../crates/storage/src/), [`crates/call-ui/src/`](../crates/call-ui/src/)
- **Related docs:** [Index](./README.md) · [Networking](./networking.md) · [Voice & Video Calls](./voice-and-video-calls.md) · [Clients](./clients.md) · [Development](./development.md)

---

## Layering & Crate Dependency Graph

Streuen separates **cryptographic storage**, **networking & media**, **shared call window UI**, and **frontend clients** so desktop, terminal, and browser apps share one engine with zero `libp2p` leakage outside `streuen-chat`.

```mermaid
flowchart TB
    subgraph Frontends["Frontend Clients"]
        GUI["streuen-chat-gui\nGPUI Desktop + WASM"]
        CLI["streuen-chat-cli\nRatatui TUI"]
        WEB["streuen-chat-web\nYew DOM / GPUI WASM"]
    end

    CALLUI["streuen-call-ui\nPop-out Call Window Controller\n(GPUI Native · GPUI Overlay · Yew)"]

    subgraph Core["streuen-chat (crates/chat)"]
        APP["ChatApp (app/)\nContacts · Channels · Calls"]
        ENGINE["Sync Engine (engine/)\nDAG · Pairing · Signaling"]
        MPLANE["Media Plane (media_plane/)\nAudio & Video Loops · KeyCache"]
        MEDIA["Media I/O (media/)\ncpal · AVFoundation · WebAudio"]
        NET["NetworkBackend (network/)\nDefault: Libp2pBackend"]
        RUNTIME["Client Runtime (runtime.rs)\nProjectConfig · Rotating Log"]
    end

    STORAGE["streuen-storage (crates/storage)\nZero libp2p · PeerId · PQ Crypto\nIdentityChain · Merkle DAG · CRDT"]

    WEB --> GUI
    WEB --> CALLUI
    GUI --> CALLUI
    CLI --> CALLUI
    GUI --> APP
    CLI --> APP
    WEB --> APP
    GUI -. "client-runtime / web-media" .-> RUNTIME
    CLI -. "client-runtime" .-> RUNTIME
    CALLUI --> APP
    APP <--> MEDIA
    APP <--> STORAGE
    APP --> ENGINE
    ENGINE <--> NET
    MEDIA <--> MPLANE
    NET -- "BoxedMediaStream handoff" --> MPLANE
    ENGINE --> STORAGE
```

## Workspace Crates

| Crate | Package | Key Feature Flags | Responsibilities |
| :--- | :--- | :--- | :--- |
| [`crates/storage`](../crates/storage/) | `streuen-storage` | *(none)* | Backend-agnostic `PeerId`/`SigningKeypair`, `IdentityChain`, hybrid PQ crypto (`crypto/`), Merkle DAG (`dag.rs`), `AccountStateLog`, blind `mailbox.rs`, `MediaSettings`, `LocalStore` (`store/`) |
| [`crates/chat`](../crates/chat/) | `streuen-chat` | `libp2p-backend` *(default)*, `client-runtime`, `web-media` | `ChatApp` (`app/`), transport-agnostic sync engine (`engine/`) & E2EE media plane (`media_plane/`), `CallRegistry`/`MediaRelayRouter` (`call/`), pluggable `NetworkBackend` (`network/`), audio/video capture & DSP (`media/`), tickets (`discovery.rs`), native config/log rotation (`runtime.rs`) |
| [`crates/call-ui`](../crates/call-ui/) | `streuen-call-ui` | `gpui`, `yew` | `CallWindowController`, `CallDataSource` / `CallCommandSink`, `GpuiEmbeddedBackend`, `GpuiStandaloneHost`, `GpuiOverlayBackend`, `YewCallWindowBackend`, `GpuiVideoTextureCache`, `blit_rgb_to_canvas` |
| [`crates/chat-gui`](../crates/chat-gui/) | `streuen-chat-gui` | *(none)* | GPUI desktop & WASM app (`app/`, `views/`, `text_input.rs`, `theme.rs`, `web.rs`) |
| [`crates/chat-cli`](../crates/chat-cli/) | `streuen-chat-cli` | *(none)* | Ratatui TUI (`app.rs`, `event.rs`, `ui/`) with lazy standalone GPUI call window host |
| [`crates/chat-web`](../crates/chat-web/) | `streuen-chat-web` | `yew-ui` *(default)*, `gpui-ui` | WASM entrypoint hosting either Yew DOM UI (`app.rs`, `chat/`) or `streuen-chat-gui::web` |

---

## Runtime Control & Media Flow

Frontends never lock the transport backend directly. Control-plane actions flow through `ChatApp` → `engine/` → `NetworkBackend`, while real-time call audio and video bypass both `engine/` and `LocalStore` via `MediaPlaneHandle` and handed-off `BoxedMediaStream` tasks:

```mermaid
sequenceDiagram
    participant UI as Frontend (GUI / CLI / Web)
    participant App as ChatApp & Capture
    participant Engine as Sync Engine (engine/)
    participant Net as NetworkBackend (Libp2pBackend)
    participant Media as Media Plane (media_plane/)

    UI->>App: send_text_message / join_call
    App->>Engine: chat_dispatch(ToChat)
    Engine->>Net: TransportCommand (SendRequest / DialPeerAddrs)
    Net-->>Media: Hand off opened BoxedMediaStream (once per peer/lane)
    App->>Media: send_audio / send_video (bypasses Engine & LocalStore)
    Media->>Media: Encrypt (MediaKeyCache) · Relay · Decrypt · AudioMixer · VideoDecoder
    Net-->>Engine: TransportEvent (RequestReceived / ResponseReceived)
    Engine-->>App: emit ToApp via unbounded channel
    Media-->>App: emit ToApp::CallMediaUpdated / AudioFrameReceived
    UI->>App: drain_events() + active_call_light()
```

### Lock Ordering Invariant

To guarantee deadlock-free concurrency between `ChatApp`, `engine/`, `media_plane/`, and OS audio callbacks, mutexes are acquired in strict order (never reversed, and preferably released before acquiring the next):

1. `store` (`Mutex<LocalStore>`)
2. `calls` (`Mutex<CallRegistry>`)
3. `audio_mixer` (`Mutex<AudioMixer>`)

Hot-path media encryption/decryption uses `RwLock<MediaKeyCache>` and never acquires `store`.

---

## Cross-Platform Compilation Strategy

| Concern | Native (`not(wasm32)`) | Browser (`wasm32-unknown-unknown`) |
| :--- | :--- | :--- |
| **Async runtime** | `tokio` multi-thread | `wasm-bindgen-futures` (`spawn_local`) + `futures-timer` |
| **Wall clock (`now_ms`)** | `std::time::SystemTime` | `js_sys::Date::now()` |
| **Transports (`Libp2pBackend`)** | QUIC v1, TCP + Noise + Yamux, DNS, Relay Client | WebRTC (`webrtc-websys`), WebSocket + Noise + Yamux, Relay Client |
| **Discovery / NAT** | mDNS, UPnP, AutoNAT, DCUtR, Kademlia, Rendezvous | AutoNAT, DCUtR, Kademlia, Rendezvous |
| **Persistence** | `FileStorage` (`streuen_state.json`, optional Argon2id+AES-256-GCM) | `MemoryStorage` (ephemeral session; GPUI theme in `localStorage`) |
| **Audio / Video / Screen I/O** | `cpal` + AVFoundation (`macos_av.m`) / `ffmpeg`; Screen: `ScreenCaptureKit` (`macos_screen.m`), WGC + WASAPI (`windows_screen.rs`), X11 `x11rb` / Wayland `ashpd` + PipeWire (`linux_*.rs`) | `media/web.rs` (`WebAudio` playback + `navigator.mediaDevices`) |
| **Pop-out call & screen UI** | Separate OS GPUI windows (`GpuiEmbeddedBackend` / `GpuiScreenShareEmbeddedBackend` / `GpuiStandaloneHost`) | Floating overlay (`GpuiOverlayBackend` / `YewCallWindowBackend`) |
| **Logging** | Rotating file writer (`runtime.rs`) | `tracing-wasm` (browser console) |
