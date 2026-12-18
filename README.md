# Hermes-Agent-Rs

<img src="docs/hero.svg" width="1200" alt="Hermes-Agent-Rs — Hermes in Rust: desktop and Android client for the Hermes gateway">

[![Rust](https://img.shields.io/badge/rust-2021-orange?style=flat-square&logo=rust&logoColor=white)](https://www.rust-lang.org)
[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue?style=flat-square)](#license)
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

## Screenshots

<img src="docs/img/showcase.png" width="1200" alt="Hermes Agent: egui desktop chats pane, Android chats list and Android launcher icon">

| Desktop | Android: chats | Android: launcher |
|:---:|:---:|:---:|
| <img src="docs/img/desktop.png" width="420" alt="Hermes Agent desktop app: chats pane with the gateway connected"> | <img src="docs/img/phone-chats.png" width="150" alt="Hermes Android app: chats list"> | <img src="docs/img/phone-launcher.png" width="150" alt="Hermes Android app icon in the launcher"> |

From real builds of this repo: the desktop release (`v0.1.1`) connected to a local Hermes gateway, and the Android debug APK on a Galaxy S25 (1080×2340).

## Download

Prebuilt binaries are attached to each tag's GitHub Release. The `v0.1.2` artifacts:

| Platform | Architecture | Artifact |
|---|---|---|
| Linux | x86_64 | [`Hermes-Agent-Rs-v0.1.2-linux-x86_64.tar.gz`](https://github.com/hunterlaidlawwork/Hermes-Agent-Rs/releases/download/v0.1.2/Hermes-Agent-Rs-v0.1.2-linux-x86_64.tar.gz) |
| Linux | aarch64 | [`Hermes-Agent-Rs-v0.1.2-linux-aarch64.tar.gz`](https://github.com/hunterlaidlawwork/Hermes-Agent-Rs/releases/download/v0.1.2/Hermes-Agent-Rs-v0.1.2-linux-aarch64.tar.gz) |
| Windows | x86_64 | [`Hermes-Agent-Rs-v0.1.2-x86_64-windows.exe`](https://github.com/hunterlaidlawwork/Hermes-Agent-Rs/releases/download/v0.1.2/Hermes-Agent-Rs-v0.1.2-x86_64-windows.exe) |
| Windows | arm64 | [`Hermes-Agent-Rs-v0.1.2-aarch64-windows.exe`](https://github.com/hunterlaidlawwork/Hermes-Agent-Rs/releases/download/v0.1.2/Hermes-Agent-Rs-v0.1.2-aarch64-windows.exe) |
| macOS | arm64 | [`Hermes-Agent-Rs-v0.1.2-macos-arm64.tar.gz`](https://github.com/hunterlaidlawwork/Hermes-Agent-Rs/releases/download/v0.1.2/Hermes-Agent-Rs-v0.1.2-macos-arm64.tar.gz) |
| macOS | x86_64 | [`Hermes-Agent-Rs-v0.1.2-macos-x86_64.tar.gz`](https://github.com/hunterlaidlawwork/Hermes-Agent-Rs/releases/download/v0.1.2/Hermes-Agent-Rs-v0.1.2-macos-x86_64.tar.gz) |
| Android | arm64-v8a | [`Hermes-Agent-Rs-v0.1.2-android-arm64-v8a.apk`](https://github.com/hunterlaidlawwork/Hermes-Agent-Rs/releases/download/v0.1.2/Hermes-Agent-Rs-v0.1.2-android-arm64-v8a.apk) |
| Android | x86_64 (emulator) | [`Hermes-Agent-Rs-v0.1.2-android-x86_64.apk`](https://github.com/hunterlaidlawwork/Hermes-Agent-Rs/releases/download/v0.1.2/Hermes-Agent-Rs-v0.1.2-android-x86_64.apk) |
| Android | armeabi-v7a | [`Hermes-Agent-Rs-v0.1.2-android-armeabi-v7a.apk`](https://github.com/hunterlaidlawwork/Hermes-Agent-Rs/releases/download/v0.1.2/Hermes-Agent-Rs-v0.1.2-android-armeabi-v7a.apk) |
| iOS (experimental, unsigned) | arm64 device | [`Hermes-Agent-Rs-v0.1.2-ios-arm64-unsigned.ipa`](https://github.com/hunterlaidlawwork/Hermes-Agent-Rs/releases/download/v0.1.2/Hermes-Agent-Rs-v0.1.2-ios-arm64-unsigned.ipa) |
| iOS simulator (experimental) | arm64 simulator | [`Hermes-Agent-Rs-v0.1.2-iossim-arm64.tar.gz`](https://github.com/hunterlaidlawwork/Hermes-Agent-Rs/releases/download/v0.1.2/Hermes-Agent-Rs-v0.1.2-iossim-arm64.tar.gz) |

Verify with [`SHA256SUMS.txt`](https://github.com/hunterlaidlawwork/Hermes-Agent-Rs/releases/download/v0.1.2/SHA256SUMS.txt).
macOS builds are ad-hoc signed; iOS artifacts are unsigned and experimental.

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

Original code in this repository is dual-licensed MIT OR Apache-2.0 — see LICENSE-MIT and LICENSE-APACHE; third-party work keeps its own licence.

## License

MIT OR Apache-2.0 — see [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE).
