# Changelog

All notable changes to Hermes-Agent-Rs.

## [Unreleased]

## [0.1.2] - 2026-12-18

### Added

- Android portrait safe-area insets, a 5-tab bottom nav that fits phone widths, and a launcher
  icon (mipmaps plus adaptive-icon XML in `android/res`).
- Hermes Port (`hermes-port-rs`) and Craft Studio (`craft-bridge`) screens wired into the Tools
  rail, the phone More sheet and the stack hub.
- All-hardware release matrix: Linux x86_64 + aarch64, Windows x64 + arm64, macOS arm64 + x86_64,
  Android arm64-v8a (+ x86_64 emulator and armeabi-v7a APKs), experimental unsigned iOS
  device/simulator builds.
- Windows release builds hide the console window (`windows_subsystem = "windows"`).

### Fixed

- rustls CryptoProvider panic on Android: one ring provider per process, no aws-lc-rs.
- Android connection persists across relaunch.

### Changed

- `cargo clippy -D warnings` clean; 294 library tests.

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
