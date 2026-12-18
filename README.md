# Hermes-Agent-Rs

[![Rust](https://img.shields.io/badge/rust-2021-orange?style=flat-square&logo=rust&logoColor=white)](https://www.rust-lang.org)
[![license](https://img.shields.io/badge/license-MIT-blue?style=flat-square)](LICENSE)
[![CI](https://img.shields.io/github/actions/workflow/status/hunterlaidlawwork/Hermes-Agent-Rs/ci.yml?branch=main&style=flat-square&label=CI)](https://github.com/hunterlaidlawwork/Hermes-Agent-Rs/actions/workflows/ci.yml)
[![release](https://img.shields.io/github/v/release/hunterlaidlawwork/Hermes-Agent-Rs?style=flat-square&label=release)](https://github.com/hunterlaidlawwork/Hermes-Agent-Rs/releases)

Hermes in Rust: one egui/eframe codebase for the desktop app and the Android app, talking to the
Hermes gateway over the same WebSocket JSON-RPC and REST API the official apps use.

## What it is

- **Client, not a rewrite of the gateway.** The Python Hermes gateway stays the brain; this app is
  the native Rust front end for it (desktop + phone, same code).
- **Parity with the official Hermes apps** — chats, agents, market (skills / plugins / connectors /
  messaging / toolsets), library, routines, inbox, settings, kanban, files, terminal, voice —
  screen by screen against the official desktop source and the unpacked official phone APK.
- **Companion Rust stack built in**: powerkit, free-council, lobby (hub + multiplayer), researcher-loop,
  audit-agent, littlebit, hermes-tui, bot-avatars, stack hub.

## Build

```bash
cargo check --lib
cargo test --lib
cargo build            # desktop binary: target/debug/hermes-mobile-desktop
```

Android: see `Cargo.toml` `[package.metadata.android]` (cargo-apk, aarch64-linux-android).

## Layout

- `src/lib.rs` — app shell, state, gateway client wiring
- `src/shell.rs`, `src/chatlist.rs` — desktop rail / phone bottom nav, chats panel, tabs
- `src/composer.rs`, `src/transcript.rs`, `src/markdown.rs`, `src/toolcards.rs` — chat surface
- `src/agents.rs`, `src/avatars.rs`, `src/market.rs`, `src/library.rs`, `src/routines.rs`,
  `src/inbox.rs`, `src/prefs.rs`, `src/center.rs`, `src/messaging.rs` — official screens
- `src/council.rs`, `src/lobby.rs`, `src/powerkit.rs`, `src/research.rs`, `src/audit.rs`,
  `src/littlebit.rs`, `src/terminal.rs`, `src/stackhub.rs` — stack screens
- `src/android.rs`, `src/voice.rs` — Android JNI helpers (no-ops on desktop)
- `src/rpc.rs` — WebSocket JSON-RPC client

## Credits

Every repo and crate this project uses, with thanks to its creators, is listed in
[CREDITS.md](CREDITS.md).
