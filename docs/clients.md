# Frontend Clients & Configuration

- **Scope:** Desktop GUI (`chat-gui`), Terminal TUI (`chat-cli`), Browser Web (`chat-web`), shared `call-ui`, shared native runtime configuration, themes, and keyboard shortcuts.
- **Primary sources:** [`crates/chat/src/runtime.rs`](../crates/chat/src/runtime.rs), [`crates/call-ui/src/`](../crates/call-ui/src/), [`crates/chat-gui/src/`](../crates/chat-gui/src/), [`crates/chat-cli/src/`](../crates/chat-cli/src/), [`crates/chat-web/src/`](../crates/chat-web/src/)
- **Related docs:** [Index](./README.md) · [Architecture](./architecture.md) · [Voice & Video Calls](./voice-and-video-calls.md)

---

## Shared Native Configuration (`streuen_chat::runtime`)

`chat-gui` and `chat-cli` both enable `streuen-chat/client-runtime` and share the exact same data directory (`streuen_state.json`), identity, contacts, channels, and message history:

| Environment Variable | Default | Purpose |
| :--- | :--- | :--- |
| `STREUEN_CHAT_DATA` | Platform app data dir (`streuen-chat`) | State & log directory (set distinct paths to run multiple local nodes side-by-side) |
| `STREUEN_PASSPHRASE` | *(unset)* | Encrypts `streuen_state.json` at rest with Argon2id + AES-256-GCM |
| `RUST_LOG` | `INFO` | Controls `tracing` log verbosity |
| `STREUEN_LOG_MAX_BYTES` | `5242880` (5 MiB) | Per-file log rotation threshold |
| `STREUEN_LOG_MAX_FILES` | `5` | Max total rotated log files retained (`streuen_chat_gui.log` / `streuen_chat.log`) |

---

## Client Comparison Matrix

| Feature | `chat-gui` (Native) | `chat-gui` / `chat-web` (`gpui-ui` WASM) | `chat-cli` (Native TUI) | `chat-web` (`yew-ui` WASM) |
| :--- | :---: | :---: | :---: | :---: |
| Direct Messages & Channels (Text / Voice / Video) | Yes | Yes | Yes | Yes |
| Contact Tickets & Multi-Device Pairing | Yes | Yes | Yes | Yes |
| Persistent Storage (`FileStorage`) | Yes (`streuen_state.json`) | In-memory (`MemoryStorage`) | Yes (`streuen_state.json`) | In-memory (`MemoryStorage`) |
| Light / Dark + Accent + Surface Themes | Yes (`gui_theme.json`) | Yes (`localStorage`) | Terminal palette | Dark CSS |
| Live Audio / Video Calls | Native `cpal` + AVFoundation/`ffmpeg` | WebAudio + test pattern | Native `cpal` + AVFoundation/`ffmpeg` | WebAudio + test pattern |
| Screen Share (Monitor / App + Per-App Audio) | Inline + Dedicated Window + Fullscreen | — | TUI picker + Auto Pop-Out into Call Window | — |
| Pop-Out Call Window (`call-ui`) | Native OS GPUI window | Floating GPUI overlay | Lazy native OS GPUI window | Floating Yew modal |
| Mic Loopback / Speaker Chime / Camera Test | Yes (GPU preview) | Device enumeration | Yes (half-block preview) | Device enumeration |

---

## Key Shortcuts

### Desktop & WASM GPUI (`chat-gui`)
- **Tabs:** `Cmd/Ctrl + 1..5` (Home, Messages, Channels, Settings, Help)
- **Theme toggle:** `Cmd/Ctrl + Shift + T`
- **Global call controls:** `Ctrl + U` (Mute), `Ctrl + F` (Deafen), `Ctrl + Shift + V` (Camera), `Cmd/Ctrl + Shift + S` (Share Screen / Stop Share), `Ctrl + O` / `Cmd + Shift + O` (Pop Out Call), `Ctrl + Shift + O` (Dock), `Ctrl + X` (Drop)
- **Screen share window:** `F` / `Ctrl + Shift + F` / `Cmd + Ctrl + F` (Fullscreen), `Esc` (Exit Fullscreen / Dock), `Cmd/Ctrl + W` (Dock to App)
- **Modals / Fullscreen / Quit:** `Esc` (Exit inline fullscreen or close modal), `Cmd/Ctrl + Q` (Quit)

### Terminal TUI (`chat-cli`)
- **Tabs:** `1..5` (Normal mode), `Alt + 1..5` / `F1..F5` / `Shift + ←/→` (Global)
- **Global call controls:** `Ctrl + U/F/V/E/O/X` (Mute, Deafen, Cam, Share Screen, Pop Out, Drop — works anywhere, even while typing), or `u/f/v/s/w/W/o/x` + `Shift + O` (Dock) in Normal mode (`s` = Share/Stop Screen, `w` = Watch Screen in Call Window, `W` = Stop Watching)
- **DMs (`[2]`):** `j/k` select, `Enter/Tab` type, `a` add contact, `i` invite to channel, `d` remove, `c` copy ticket
- **Channels (`[3]`):** `j/k` select, `Enter/Tab` type, `n` new channel, `i` invite DM contact, `c` join call, `m` members, `d` leave
- **Settings (`[4]`):** `Tab` switch Identity / Audio & Video Devices, `←/→/Enter` adjust, `t` mic test, `s` speaker chime, `p` camera preview, `r` refresh devices
- **Quit:** `Ctrl + C` (or `q` on Home/Help)
