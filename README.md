# ICQ Clone in Rust

*[Leia em português](README.pt.md)*

A messenger in the style of the 90s/2000s classics (ICQ): every user gets a
numeric **UIN**, builds a contact list with authorization, exchanges messages
(including offline ones), switches status (Online, Away, N/A, DND,
Invisible...) and sends files. Server and clients are written in Rust.

> Independent, educational project with no affiliation to the original ICQ.
> Icons and sounds are original (drawn/synthesized in code).

## Components

| Crate | Binary | Description |
|---|---|---|
| `crates/protocol` | — | Shared protocol: length-prefixed (4-byte) JSON messages. |
| `crates/server` | `icq-server` | Tokio server with SQLite and TLS. |
| `crates/client` | — | Client library: background connection, TLS pinning, state model, file transfers, sounds. |
| `crates/gui` | `icq-gui` | Graphical client (egui). |
| `crates/tui` | `icq-tui` | Terminal client (ratatui). |

Both clients are built on the same `icq-client` library, so they behave the
same way and can talk to each other.

## Features

- **Registration** with a sequential UIN assigned by the server (starting at 100000).
- **Login** with password (Argon2 hash on the server); logging in elsewhere
  kicks the old session ("Your UIN was used to log in from another location").
- **Contact list** with **authorization**: by default you must ask permission
  to add someone, and their status only shows up after they approve. Each user
  can turn this requirement off in their profile.
- **Status**: Online, Free for Chat, Away, N/A, Occupied, DND, Invisible
  (appears offline to others), with an **away message** sent as an automatic
  reply.
- **One-to-one messages**, including to people who are not in your list.
- **Offline messages**: stored and delivered at the next login.
- **Conversation history** kept on the server and loaded in pages.
- **Typing indicator** ("so-and-so is typing...").
- **File transfer** relayed by the server (up to 2 GB), with accept/decline,
  progress and cancellation.
- **User search** by UIN, nickname, name or e-mail ("online only" option).
- **Profile** (name, e-mail, age, gender, city, country, "about") and password change.
- Notification **sounds** (new message, contact online, authorization, file).
- **TLS**: the server generates a self-signed certificate on first run and
  clients pin its fingerprint (trust on first use, like SSH's `known_hosts`).
  If the certificate changes, the connection is refused with a warning unless
  the user explicitly accepts the new one.

## Running

Requirements: stable Rust (1.82+). The server and the TUI need no system
libraries (SQLite is compiled in).

```bash
# 1. Server (classic port 5190, data in ./server-data)
cargo run --release -p icq-server

# 2. Graphical client
cargo run --release -p icq-gui

# 3. Terminal client
cargo run --release -p icq-tui
```

To try two users on the same machine, use separate profiles:

```bash
cargo run -p icq-tui -- --config-dir /tmp/alice
cargo run -p icq-tui -- --config-dir /tmp/bob
```

### Server options

```
icq-server [--listen 0.0.0.0:5190] [--data-dir server-data] [--db file.db]
           [--cert cert.pem --key key.pem] [--hostname my.server.com]
           [--no-tls] [--name "My server"] [--motd "Welcome!"]
```

- Without `--cert/--key`, a self-signed certificate is generated in
  `data-dir` (pass `--hostname` with the public name/IP). Its SHA-256
  fingerprint is printed in the startup log; compare it with the one the
  client shows on first connection.
- `--no-tls` disables encryption (clients then need `--no-tls` or the "TLS"
  box unchecked).
- Verbose logging: `RUST_LOG=debug`.

### Where client data lives

Settings and pinned certificates are stored in `~/.config/icq-clone/` (Linux),
the equivalent directory on macOS/Windows, or wherever `--config-dir` /
`ICQ_CLONE_HOME` points. Received files go to `~/Downloads/ICQ Clone` (or a
`received` folder inside the profile when there is no Downloads folder).

## Terminal client (TUI)

Keys: `Tab` switches between the contact list and the message box, `↑↓`
selects, `Enter` opens a conversation/sends, `PgUp/PgDn` scrolls (PgUp loads
older history), `F1` help, `Esc` back, `Ctrl+C` quit. On the login screen,
`F2` opens registration. In the list: `i` contact details, `a` authorization
requests, `t` transfers.

Commands:

```
/msg <uin> [text]         open a conversation (also with non-contacts)
/add <uin> [message]      add a contact (asks for authorization if needed)
/remove [uin]             remove a contact
/auth <uin> yes|no [msg]  answer an authorization request (/auths lists them)
/search [-o] <text|uin>   find users (-o: online only)
/info [uin]               user details
/status <s> [message]     online, ffc, away, na, occupied, dnd, invisible
/send <path>              send a file to the current contact
/accept|/reject [id]      answer a file offer; /cancel <id>; /transfers
/history                  load older messages
/profile [field value]    view/edit your profile (nick, first, last, email,
                          age, gender, city, country, about, auth on|off)
/passwd <current> <new>   change your password
/sound on|off · /logout · /quit
```

## Graphical client (GUI)

![Contact list, conversation and file offer](docs/gui-chat.png)

Login/registration screen, contact list grouped by status with colored icons,
floating conversation windows (Enter sends, Shift+Enter inserts a newline),
drag and drop files onto a window to send them, plus windows for search,
authorization requests, transfers with progress bars, profile and transient
notifications.

Options: `--config-dir`, `--server`, `--no-tls`, `--auto-login` (uses the saved
UIN and password) and `--open-chat <UIN>`.

On Linux the GUI needs the standard desktop windowing libraries at runtime
(X11 or Wayland, OpenGL and `libxkbcommon-x11`, present on any regular
desktop; on minimal Debian/Ubuntu: `apt install libxkbcommon-x11-0 libgl1`).

![User search](docs/gui-search.png)

## Protocol

Each frame is a big-endian `u32` length followed by JSON
(`{"type": "...", ...}`). Client → server: `ClientMsg`; server → client:
`ServerMsg` (see `crates/protocol/src/lib.rs`). File chunks are base64-encoded
(32 KB per chunk). The client sends a `ping` every 30 s; the server closes
connections idle for 120 s.

File flow: `file_offer` → the server assigns a `transfer_id`
(`file_offer_sent`) and forwards the offer → `file_respond` → `file_chunk`* →
`file_done`. Either side can send `file_cancel`; a disconnect on either side
cancels the transfer.

## Tests

```bash
cargo test
```

Includes an end-to-end test (`crates/client/tests/end_to_end.rs`) that starts
a real TLS server and two clients, covering registration, login, search,
authorization, presence, invisible mode, typing, messages with auto-reply,
file transfer (accepted and declined), offline messages, history, duplicate
session kick and refusal of a changed certificate.

## Security notes

- Passwords: salted Argon2id on the server; delay and per-connection attempt
  limit on failed logins.
- "Save password" stores the password in plain text in the client's settings
  file (mode 0600), as the old clients did. Leave it unchecked if you don't
  want that.
- Received file names are sanitized (no paths) and never overwrite existing
  files.

## Changelog and license

Changes per version are in [CHANGELOG.md](CHANGELOG.md). Released under the
MIT license; see [LICENSE](LICENSE).
