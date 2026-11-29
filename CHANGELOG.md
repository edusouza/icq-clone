# Changelog

*[Leia em português](CHANGELOG.pt.md)*

All notable changes to this project are documented here.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/)
and the project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.1.0] - 2026-11-29

First release: server, client library, graphical client and terminal client.

### Added

#### Protocol (`icq-protocol`)
- JSON frames with a 4-byte length prefix (max. 1 MB), `ClientMsg`/`ServerMsg`
  messages with a protocol version (`PROTOCOL_VERSION = 1`).
- Default port 5190; binary file data in base64, 32 KB chunks.

#### Server (`icq-server`)
- Registration with sequential UINs starting at 100000; Argon2id passwords.
- Login with attempt limit and delay on wrong passwords; a new login with the
  same UIN kicks the previous session.
- Contact list with authorization requests (also delivered offline) and a
  profile option to waive them.
- Real-time presence: Online, Free for Chat, Away, N/A, Occupied, DND and
  Invisible (seen as offline), with away message and automatic reply.
- One-to-one messages stored in SQLite, offline delivery at login and paged
  history.
- Typing indicator, user search (UIN, nickname, name, e-mail, "online only"),
  profile and password change.
- File relay up to 2 GB with accept/decline, order and size validation, and
  cancellation when either side leaves.
- TLS with rustls; self-signed certificate generated on first run and SHA-256
  fingerprint printed in the log. `--no-tls` option.
- Idle clients disconnected after 120 s.

#### Client library (`icq-client`)
- Connection on its own thread with synchronous channels, usable from
  immediate-mode and terminal UIs; priority queue for control messages and a
  bounded queue for file chunks.
- Certificate pinning on first connection (TOFU), refusing with a warning if
  it changes unless explicitly confirmed.
- Shared state model (contacts, conversations, unread counts, typing,
  transfers, notices) and signals for the UI.
- Persistent per-profile settings (`--config-dir` / `ICQ_CLONE_HOME`).
- Original notification sounds synthesized as WAV and played with the system
  player.

#### Graphical client (`icq-gui`)
- Login and registration screens, contact list grouped by status with icons
  drawn in code, floating conversation windows, drag-and-drop file sending,
  search, authorizations, transfers with progress, profile, away message and
  transient notifications.

#### Terminal client (`icq-tui`)
- Login and registration forms, contact list with status symbols and unread
  counters, conversation pane with typing indicator, and commands such as
  `/msg`, `/add`, `/auth`, `/search`, `/status`, `/send`, `/accept`,
  `/history`, `/profile` and `/passwd`.

#### Project
- End-to-end tests with a real TLS server and two clients.
- README in English and Portuguese, MIT license and GUI screenshots.

[Unreleased]: https://github.com/edusouza/icq-clone/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/edusouza/icq-clone/releases/tag/v0.1.0
