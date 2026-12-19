# `streuen-chat-gui` (`crates/chat-gui`)

Native desktop peer-to-peer chat application for Streuen, built with [GPUI](https://www.gpui.rs/) (GPU-accelerated Rust UI framework) and [Tokio](https://tokio.rs/).

`streuen-chat-gui` provides full feature parity with [`streuen-chat-cli`](../chat-cli/) — including post-quantum end-to-end encrypted direct messages, decentralized Text/Voice/Video channels, multi-device pairing, live audio/video device testing, and Merkle DAG history sync — inside a clean native desktop experience with customizable **Light** and **Dark** themes.

## Build & Run

From the repository root:

```sh
# Build
cargo build --bin streuen-chat-gui

# Run
cargo run --bin streuen-chat-gui
```

## Features

- **Customizable Theme & Colors:**
  - Instant **Light / Dark** toggle right in the navigation rail (or `Cmd/Ctrl + Shift + T`).
  - **Settings → Appearance & Theme**: pick **Light** or **Dark** mode, 6 accent color presets (*Ocean*, *Indigo*, *Emerald*, *Amber*, *Rose*, *Violet*), and 4 surface palettes (*Neutral*, *Warm*, *Cool*, *High Contrast*). Preferences are persisted automatically in `gui_theme.json`.
- **Home (`Cmd/Ctrl + 1`):** Node dashboard displaying Display Name, Root `UserId`, Device `PeerId`, linked devices, connected peers, DM/channel counts, encryption status, and quick actions.
- **Direct Messages (`Cmd/Ctrl + 2`):** Contact sidebar with live online/offline indicators, scrollable Merkle DAG message feed, Add Contact modal (Contact Ticket, `Multiaddr`, `PeerId`, or `UserId`), Channel Invite picker, and contact removal.
- **Channels & Calls (`Cmd/Ctrl + 3`):** Unified Text (`#`), Voice (`🔊`), and Video (`📹`) channels, Create Channel modal, Invite DM Contact picker, toggleable Members sidebar, and live **Call Stage** with GPU-rendered video feeds, per-participant VU level meters, and Mute/Deafen/Camera/Drop controls.
- **Global Active Call Bar:** Persistent top call bar visible across every tab when in a call, with global controls (`Ctrl+U` Mute, `Ctrl+F` Deafen, `Ctrl+Shift+V` Camera, `Ctrl+X` Drop).
- **Settings (`Cmd/Ctrl + 4`):**
  - **Appearance & Theme** — Light/Dark mode, accent colors, and surface palettes.
  - **Identity & Network** — Copy Contact Ticket / PeerId / UserId, generate & copy Device Pairing Ticket, Connect/Pair modal, and Display Name editor.
  - **Audio & Video Devices** — OS device enumeration, live Mic + Loopback VU meter test, Speaker test chime, live GPU Camera preview, and full configuration of all 18 audio/video/DSP parameters.
- **Help (`Cmd/Ctrl + 5`):** Built-in reference for keyboard shortcuts and environment configuration.

## Shared Data Directory & Configuration

`streuen-chat-gui` uses the same data directory and `FileStorage` state (`streuen_state.json`) as `streuen-chat-cli`:

- **Override Data Directory (run multiple local nodes side-by-side):**
  ```sh
  STREUEN_CHAT_DATA=/tmp/streuen-node-1 cargo run --bin streuen-chat-gui
  ```
- **Encrypt Local State at Rest (Argon2id + AES-256-GCM):**
  ```sh
  STREUEN_PASSPHRASE="your-strong-passphrase" cargo run --bin streuen-chat-gui
  ```
- **Logs:** Written with automatic size-based rotation to `streuen_chat_gui.log` inside the data directory (controlled via `RUST_LOG`, `STREUEN_LOG_MAX_BYTES`, and `STREUEN_LOG_MAX_FILES`).
