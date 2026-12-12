# `streuen-chat-cli` (`crates/chat-cli`)

Terminal user interface (TUI) peer-to-peer chat client for Streuen, built with [Ratatui](https://ratatui.rs/), [Crossterm](https://docs.rs/crossterm), and [Tokio](https://tokio.rs/).

## Build & Run

From the repository root:

```sh
# Build
cargo build --bin streuen-chat-cli

# Run
cargo run --bin streuen-chat-cli
```

## Tabs & Features

1. **`[1] Home`** — Node dashboard showing your Display Name, Root `UserId`, Device `PeerId`, linked device count, connected peers, DM/channel counts, and quick actions.
2. **`[2] Direct Messages`** — Contact list with live online/offline indicators (`●`/`○`), scrollable signed message history, Add DM Contact modal (Contact Ticket, `Multiaddr`, `PeerId`, or `UserId`), and quick channel invitation picker.
3. **`[3] Channels`** — Channel list, scrollable Merkle DAG message feed (including Genesis & Invite events), toggleable Members sidebar, Create New Channel modal, and Invite DM User picker (sends verified P2P channel invitations + history).
4. **`[4] Settings`** — Copy Contact Ticket, copy Device `PeerId`, generate/copy Device Pairing Ticket, connect/pair modal, and Display Name editor.
5. **`[5] Help`** — Built-in keyboard shortcut reference.

## Keyboard Shortcuts

### Global Navigation
| Shortcut | Action |
| :--- | :--- |
| `1` – `5` (Normal mode) | Jump directly to Home, Direct Messages, Channels, Settings, or Help |
| `Alt + 1..5` / `F1`–`F5` | Jump directly to a tab from anywhere (even while typing) |
| `Shift + Left` / `Right` | Cycle previous / next tab |
| `Ctrl + C` | Quit immediately |

### Direct Messages (`[2]`)
| Shortcut | Action |
| :--- | :--- |
| `j` / `k` or `Up` / `Down` | Select a DM contact |
| `Enter` or `Tab` | Focus message composer (`TYPING` mode) |
| `a` (or `Ctrl + A`) | Open **Add Direct Message User** modal |
| `i` (or `Ctrl + I`) | Invite the selected DM user to a channel |
| `d` | Remove selected DM contact |
| `c` | Copy your Contact Ticket to the clipboard |
| `PgUp` / `PgDn` | Scroll message history |

### Channels (`[3]`)
| Shortcut | Action |
| :--- | :--- |
| `j` / `k` or `Up` / `Down` | Select a channel |
| `Enter` or `Tab` | Focus message composer (`TYPING` mode) |
| `n` (or `Ctrl + N`) | Open **Create New Channel** modal |
| `i` (or `Ctrl + I`) | Open **Invite DM User to Channel** picker |
| `m` | Toggle the right-hand Members sidebar |
| `d` | Leave the selected channel |
| `PgUp` / `PgDn` | Scroll channel history |

### Message Composer (`TYPING` Mode)
| Shortcut | Action |
| :--- | :--- |
| `Enter` | Sign, persist, and send message block |
| `Esc` or `Tab` | Return focus to the sidebar (`NORMAL` mode) |
| `Left` / `Right` / `Home` / `End` | Move text cursor |

## Configuration & Logging

Because `chat-cli` owns the terminal screen, diagnostic logs are written to `streuen_chat.log` with automatic **size-based log rotation**, and persistent state (keys, Identity Chain, contacts, channels, and Merkle DAG message logs) is stored in `streuen_state.json` inside the data directory.

- **Log Rotation Defaults:** Rotates `streuen_chat.log` -> `streuen_chat.log.1` .. `.4` at **5 MiB** per file, keeping up to **5 files** total (~25 MiB max disk usage).
- **Tune Rotation Limits:**
  - `STREUEN_LOG_MAX_BYTES` — max bytes per log file before rotating (default: `5242880`)
  - `STREUEN_LOG_MAX_FILES` — total files to retain including the active log (default: `5`; set `1` to truncate in place)
- **Encrypt Local State at Rest (Recommended):** Set `STREUEN_PASSPHRASE` to encrypt `streuen_state.json` (private keys, conversation keys, contacts, and message history) with **Argon2id + AES-256-GCM**:
  ```sh
  STREUEN_PASSPHRASE="your-strong-passphrase" cargo run --bin streuen-chat-cli
  ```
- **Data Directory:** Resolved via `directories::ProjectDirs::from("com", "github", "streuen-chat")`, falling back to `./.data/streuen-chat`.
- **Override Data Directory (great for running two local nodes side-by-side!):**
  ```sh
  STREUEN_CHAT_DATA=/tmp/streuen-node-1 cargo run --bin streuen-chat-cli
  STREUEN_CHAT_DATA=/tmp/streuen-node-2 cargo run --bin streuen-chat-cli
  ```
- **Log Level:** Controlled via `RUST_LOG` (defaults to `INFO`):
  ```sh
  RUST_LOG=debug cargo run --bin streuen-chat-cli
  ```
