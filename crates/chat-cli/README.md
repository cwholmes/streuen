# `streuen-chat-cli` (`crates/chat-cli`)

Terminal user interface (TUI) peer-to-peer chat client for Streuen, built with [Ratatui](https://ratatui.rs/), [Crossterm](https://docs.rs/crossterm), and [Tokio](https://tokio.rs/) (bootstrapped from the Ratatui [event-driven async template](https://github.com/ratatui/templates/tree/main/event-driven-async)).

## Build & Run

From the repository root:

```sh
# Build
cargo build --bin streuen-chat-cli

# Run
cargo run --bin streuen-chat-cli
```

## Controls

| Shortcut | Action |
| :--- | :--- |
| `Shift + Right` / `Shift + Left` | Switch between tabs (`Home`, `Chats`, `Settings`, `Help`) |
| `1` / `Enter` (in `Settings`) | Copy your local `PeerId` (base58) to the system clipboard |
| `2` (in `Settings`) | Open the "Enter Peer To Be Dialed" popup *(input wiring WIP)* |
| `Esc` | Close active popup, or quit the application |
| `Ctrl + C` | Quit the application |

## Configuration & Logging

Because `chat-cli` owns the terminal screen, diagnostic logs are written to a file (`streuen_chat.log`) rather than `stdout`.

- **Data Directory:** Resolved automatically via `directories::ProjectDirs::from("com", "github", "streuen-chat")`, falling back to `./.data/streuen-chat`.
- **Override Data Directory:** Set the `STREUEN_CHAT_DATA` environment variable:
  ```sh
  STREUEN_CHAT_DATA=/tmp/streuen-node-1 cargo run --bin streuen-chat-cli
  ```
- **Log Level:** Controlled via `RUST_LOG` (defaults to `INFO`):
  ```sh
  RUST_LOG=debug cargo run --bin streuen-chat-cli
  ```

## Networking Startup Behavior

On startup (`src/app.rs`), `streuen-chat-cli` automatically:
1. Seeds Kademlia with public libp2p bootstrap peers (`/dnsaddr/bootstrap.libp2p.io/p2p/...`).
2. Listens on OS-assigned ports over QUIC (`/ip4/0.0.0.0/udp/0/quic-v1`) and TCP (`/ip4/0.0.0.0/tcp/0`).
3. Enables local LAN discovery via mDNS and NAT traversal via UPnP, AutoNAT, Circuit Relay v2, and DCUtR (provided by `streuen-chat`).
