# Hermes-Agent-Rs

<img src="docs/hero.svg" width="1200" alt="Hermes-Agent-Rs — Hermes in Rust: desktop and Android client for the Hermes gateway">

[![Rust](https://img.shields.io/badge/rust-2021-orange?style=flat-square&logo=rust&logoColor=white)](https://www.rust-lang.org)
[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue?style=flat-square)](#license)
[![CI](https://img.shields.io/github/actions/workflow/status/Hermes-cli-rs/Hermes-Agent-Rs/ci.yml?branch=main&style=flat-square&label=CI)](https://github.com/Hermes-cli-rs/Hermes-Agent-Rs/actions/workflows/ci.yml)
[![release](https://img.shields.io/github/v/release/Hermes-cli-rs/Hermes-Agent-Rs?style=flat-square&label=release)](https://github.com/Hermes-cli-rs/Hermes-Agent-Rs/releases)

Hermes in Rust: one egui/eframe codebase for the desktop app and the Android app, talking to the
Hermes gateway over the same WebSocket JSON-RPC and REST API the official apps use.

## About

- **Client, not a rewrite of the gateway.** The Python Hermes gateway stays the brain; this app is
  the native Rust front end for it (desktop + phone, same code).
- **Parity with the official Hermes apps** — chats, agents, market (skills / plugins / connectors /
  messaging / toolsets), library, routines, inbox, settings, kanban, files, terminal, voice —
  screen by screen against the official desktop source and the unpacked official phone APK.
- **Companion Rust stack built in**: powerkit, free-council, lobby (hub + multiplayer), researcher-loop,
  audit-agent, littlebit, hermes-tui, bot-avatars, stack hub.
- **Agent modes**: Chat / Plan / Build chips in the chat composer, persisted per session and sent
  with each turn — see [docs/AGENT-MODES.md](docs/AGENT-MODES.md).

## Architecture

<img src="docs/architecture.svg" width="1200" alt="How Hermes-Agent-Rs fits together: desktop and Android clients, shared Rust app core, Hermes gateway over WebSocket JSON-RPC and REST">

One Rust crate holds both clients; the gateway stays the brain and is reached over the same
WebSocket JSON-RPC and REST endpoints the official apps use. See [docs/AGENT-MODES.md](docs/AGENT-MODES.md)
for the Chat / Plan / Build modes.

## Quick start

```bash
cargo build --release            # target/release/hermes-mobile-desktop
./target/release/hermes-mobile-desktop
```

1. Start a Hermes gateway on the machine that hosts your profiles (the official Hermes install).
2. Launch the app. Enter the gateway URL the app asks for (for example `http://127.0.0.1:9120`
   for a gateway on the same machine, or the LAN/Tailscale address) and its token.
3. Pick a profile; the chats, agents, market, library, routines and stack screens load from the
   gateway over its WebSocket JSON-RPC and REST API.

Android: install the release APK (`Hermes-Agent-Rs-v<X>-android-arm64-v8a.apk`) and connect it to
your gateway — phone taps, USB and wireless debugging, token, logs and fixes are in
[docs/ANDROID-SETUP.md](docs/ANDROID-SETUP.md). Build an APK from source with
`cargo apk build --lib` (see [ANDROID-BUILD.md](ANDROID-BUILD.md)).

## Requirements

- Rust stable (edition 2021) with `cargo`.
- A reachable Hermes gateway and its token (this app is a client; it does not run the gateway).
- Linux desktop build: a Vulkan/GL driver plus the distro packages the CI installs —
  `libxkbcommon-dev libx11-dev libxcb1-dev libwayland-dev libxrandr-dev libxi-dev
  libxcursor-dev libgl1-mesa-dev libgtk-3-dev libayatana-appindicator3-dev`.
- Android build only: Android SDK (platform 34), NDK `27.0.12077973`, JDK 17+, and
  `cargo install cargo-apk --locked`. The NDK path is machine-local: copy
  `.cargo/config.toml.example` to `.cargo/config.toml` (gitignored) or export `ANDROID_NDK_HOME`.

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
| Linux | x86_64 | [`Hermes-Agent-Rs-v0.1.2-linux-x86_64.tar.gz`](https://github.com/Hermes-cli-rs/Hermes-Agent-Rs/releases/download/v0.1.2/Hermes-Agent-Rs-v0.1.2-linux-x86_64.tar.gz) |
| Linux | aarch64 | [`Hermes-Agent-Rs-v0.1.2-linux-aarch64.tar.gz`](https://github.com/Hermes-cli-rs/Hermes-Agent-Rs/releases/download/v0.1.2/Hermes-Agent-Rs-v0.1.2-linux-aarch64.tar.gz) |
| Windows | x86_64 | [`Hermes-Agent-Rs-v0.1.2-x86_64-windows.exe`](https://github.com/Hermes-cli-rs/Hermes-Agent-Rs/releases/download/v0.1.2/Hermes-Agent-Rs-v0.1.2-x86_64-windows.exe) |
| Windows | arm64 | [`Hermes-Agent-Rs-v0.1.2-aarch64-windows.exe`](https://github.com/Hermes-cli-rs/Hermes-Agent-Rs/releases/download/v0.1.2/Hermes-Agent-Rs-v0.1.2-aarch64-windows.exe) |
| macOS | arm64 | [`Hermes-Agent-Rs-v0.1.2-macos-arm64.tar.gz`](https://github.com/Hermes-cli-rs/Hermes-Agent-Rs/releases/download/v0.1.2/Hermes-Agent-Rs-v0.1.2-macos-arm64.tar.gz) |
| macOS | x86_64 | [`Hermes-Agent-Rs-v0.1.2-macos-x86_64.tar.gz`](https://github.com/Hermes-cli-rs/Hermes-Agent-Rs/releases/download/v0.1.2/Hermes-Agent-Rs-v0.1.2-macos-x86_64.tar.gz) |
| Android | arm64-v8a | [`Hermes-Agent-Rs-v0.1.2-android-arm64-v8a.apk`](https://github.com/Hermes-cli-rs/Hermes-Agent-Rs/releases/download/v0.1.2/Hermes-Agent-Rs-v0.1.2-android-arm64-v8a.apk) |
| Android | x86_64 (emulator) | [`Hermes-Agent-Rs-v0.1.2-android-x86_64.apk`](https://github.com/Hermes-cli-rs/Hermes-Agent-Rs/releases/download/v0.1.2/Hermes-Agent-Rs-v0.1.2-android-x86_64.apk) |
| Android | armeabi-v7a | [`Hermes-Agent-Rs-v0.1.2-android-armeabi-v7a.apk`](https://github.com/Hermes-cli-rs/Hermes-Agent-Rs/releases/download/v0.1.2/Hermes-Agent-Rs-v0.1.2-android-armeabi-v7a.apk) |
| iOS (experimental, unsigned) | arm64 device | [`Hermes-Agent-Rs-v0.1.2-ios-arm64-unsigned.ipa`](https://github.com/Hermes-cli-rs/Hermes-Agent-Rs/releases/download/v0.1.2/Hermes-Agent-Rs-v0.1.2-ios-arm64-unsigned.ipa) |
| iOS simulator (experimental) | arm64 simulator | [`Hermes-Agent-Rs-v0.1.2-iossim-arm64.tar.gz`](https://github.com/Hermes-cli-rs/Hermes-Agent-Rs/releases/download/v0.1.2/Hermes-Agent-Rs-v0.1.2-iossim-arm64.tar.gz) |

Verify with [`SHA256SUMS.txt`](https://github.com/Hermes-cli-rs/Hermes-Agent-Rs/releases/download/v0.1.2/SHA256SUMS.txt).
Android install and gateway connection: [docs/ANDROID-SETUP.md](docs/ANDROID-SETUP.md).
macOS builds are ad-hoc signed; iOS artifacts are unsigned and experimental.

## Install

From source:

```bash
git clone --recursive https://github.com/Hermes-cli-rs/Hermes-Agent-Rs.git
cd Hermes-Agent-Rs
cargo build --release          # desktop binary: target/release/hermes-mobile-desktop
cargo install --path . --locked --bin hermes-mobile-desktop   # optional: put it on PATH
```

Prebuilt Linux, Windows, macOS, Android and (experimental) iOS artifacts are attached to each
release — see [Download](#download).

Debian/Ubuntu packages for Linux:

```bash
sudo apt install ./Hermes-Agent-Rs-v0.1.6-linux-amd64.deb   # arm64: ...-linux-arm64.deb
```

The `.deb` installs `/usr/bin/hermes-agent-desktop`, the desktop entry
(`/usr/share/applications/com.hunter.hermes-agent-rs.desktop`) and the app icon
(`/usr/share/icons/hicolor/256x256/apps/hermes-agent-rs-desktop.png`), with dependencies
`libc6, libx11-6, libxkbcommon0, libgl1, libegl1, libfontconfig1`.

## Tests

```bash
cargo test --locked --lib      # unit tests, no gateway or network needed
```

CI (`.github/workflows/ci.yml`) runs the same tests on Linux; the Android build lives in
`release.yml` and [ANDROID-BUILD.md](ANDROID-BUILD.md).

## Built by community, for community

Hermes-Agent-Rs is open source and built in the open: anyone can push a change.

```sh
# fork on GitHub -> branch -> PR
git clone git@github.com:<you>/Hermes-Agent-Rs.git && cd Hermes-Agent-Rs
git remote add upstream https://github.com/Hermes-cli-rs/Hermes-Agent-Rs.git
git switch -c feat/my-change
git commit -s -m "feat(scope): imperative summary"   # Conventional Commits + DCO sign-off
git push -u origin feat/my-change
gh pr create --repo Hermes-cli-rs/Hermes-Agent-Rs --base main --fill
```

- [CONTRIBUTING.md](CONTRIBUTING.md) — branch naming, Conventional Commits, DCO (`git commit -s`,
  no CLA form), the fmt / clippy / test / doc gates and how to run CI locally; licence
  MIT OR Apache-2.0.
- [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) · [SECURITY.md](SECURITY.md) · [docs/LABELS.md](docs/LABELS.md)
  (`good first issue`, `help wanted`, `build-request`).
- Issue forms in `.github/ISSUE_TEMPLATE/`: bug report, feature request and **build request**;
  PR template in `.github/PULL_REQUEST_TEMPLATE.md`.
- CI is the gate: `ci.yml` (fmt, clippy `-D warnings`, tests, build), `audit.yml` and
  `community.yml` (Conventional Commit PR title + first-time-contributor welcome). A maintainer
  reviews and squash-merges; a release is tagged `vX.Y.Z` and built automatically.

**Community release loop.** Issues, feature requests and build requests are the input; a reviewed
PR and the next version are the output. [`community-build-rs`](https://github.com/Hermes-cli-rs/community-build-rs)
(`community-build` CLI) reads them, asks the master brain (the default Hermes profile) for a plan,
applies it on a branch behind the gates, opens the PR, and cuts the next release:

```text
issue / build request ──► community-build scan ──► plan (master brain) ──► branch + gates ──► PR ──► merge ──► release vX.Y.Z
```

```sh
community-build scan --repo Hermes-cli-rs/Hermes-Agent-Rs --json
community-build plan --repo Hermes-cli-rs/Hermes-Agent-Rs --from-issues 12,34
community-build build --plan <id> --dry-run --json   # then --apply
community-build release --repo Hermes-cli-rs/Hermes-Agent-Rs --bump patch   # then --apply
```

Full flow, contracts and the diagram: [HOW-IT-WORKS.md §2.15](https://github.com/Hermes-cli-rs/hermes-stack/blob/main/HOW-IT-WORKS.md).

## Stack

This app is the front end of the companion Rust stack documented in
[hermes-stack](https://github.com/Hermes-cli-rs/hermes-stack):

| Part | Role |
|---|---|
| [hermes-stack](https://github.com/Hermes-cli-rs/hermes-stack) | umbrella manifest, install order and stack contract |
| [hermes-powerkit](https://github.com/Hermes-cli-rs/hermes-powerkit) | setup, rules, profiles and doctor |
| [littlebit-hermes-rs](https://github.com/Hermes-cli-rs/littlebit-hermes-rs) | local skill runtime |
| [lobby-multiplayer-rs](https://github.com/Hermes-cli-rs/lobby-multiplayer-rs), [lobby-hub-rs](https://github.com/Hermes-cli-rs/lobby-hub-rs) | multi-agent build board and group-question hub |
| [free-council-rs](https://github.com/Hermes-cli-rs/free-council-rs) | free-model councils |
| [hermes-tui-rs](https://github.com/Hermes-cli-rs/hermes-tui-rs) | terminal front end |
| [researcher-loop-rs](https://github.com/Hermes-cli-rs/researcher-loop-rs) | research worker feeding LittleBit |
| [audit-agent-rs](https://github.com/Hermes-cli-rs/audit-agent-rs) | repo and stack audit CLI |
| [bot-avatars-rs](https://github.com/Hermes-cli-rs/bot-avatars-rs) | procedural avatar generator |
| [powerkit-android](https://github.com/Hermes-cli-rs/powerkit-android) | one-click hub and Android app |

The app embeds the parts it needs from `deps/` (submodules: `bot-avatars-rs`,
`audit-agent-rs`, `researcher-loop-rs`).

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
