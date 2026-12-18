# Changelog

All notable changes to Hermes-Agent-Rs.

## [Unreleased]

## [0.1.1] - 2026-12-18

### Fixed

- Release workflow builds the Android APK: cargo-apk now gets a CI-generated release
  keystore (`CARGO_APK_RELEASE_KEYSTORE` / `_PASSWORD`) instead of failing with
  `Configure a release keystore`.
- Release matrix restricted to the targets this account's runners can build today:
  Linux x86_64 desktop and the Android arm64-v8a APK. Windows/macOS jobs are removed
  until those runners are available (macOS job was cancelled with an unsupported
  runner configuration; Windows stayed queued).
- Added `.github/workflows/audit.yml` (cargo audit on main, dependency PRs and weekly).

## [0.1.0] - 2026-12-18

### Added

- Hermes in Rust: one egui/eframe codebase for the desktop app and the Android app,
  talking to the Hermes gateway over the same WebSocket JSON-RPC and REST API as the
  official apps.
- Parity screens: chats, agents, market (skills/plugins/connectors/messaging/toolsets),
  library, routines, inbox, settings, kanban, files, terminal, voice.
- Companion Rust stack built in: powerkit, free-council, lobby (hub + multiplayer),
  researcher-loop, audit-agent, littlebit, hermes-tui, bot-avatars, stack hub.
- Secrets stored in the OS keychain (0600 file fallback on Linux).
- Release workflow: Linux/Windows/macOS desktop builds plus the Android APK.
