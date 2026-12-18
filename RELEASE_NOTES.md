# Hermes-Agent-Rs v0.1.1

First published release of the Rust Hermes desktop and Android client. Desktop Linux x86_64 and
Android arm64-v8a artifacts are built and published by the tag-triggered release workflow.

## Added

- **Desktop app** (Linux x86_64): egui/eframe client for the Hermes gateway over WebSocket
  JSON-RPC + REST.
- **Android APK** (arm64-v8a, API 26+): the same codebase with the native Android activity backend.
- Screens: chats, agents, market (skills/plugins/connectors/messaging/toolsets), library, routines,
  inbox, settings, kanban, files, terminal, voice.
- Companion Rust stack built in: powerkit, free-council, lobby, researcher-loop, audit-agent, littlebit,
  hermes-tui, bot-avatars, stack hub.
- Gateway token and provider keys in the OS keychain with a 0600 file fallback.

## Changed in 0.1.1

- Release workflow generates a CI release keystore for `cargo apk build --release`, so the APK
  build no longer fails on missing `[package.metadata.android.signing.release]`.
- Release ships Linux desktop + Android APK; Windows and macOS desktop jobs are paused until
  those GitHub runners are available in this account. Build from source for those targets.
- Added `audit.yml` (cargo audit weekly and on dependency changes).

## Artifacts

- `Hermes-Agent-Rs-v0.1.1-linux-x86_64.tar.gz`
- `Hermes-Agent-Rs-v0.1.1-android-arm64-v8a.apk`
- `SHA256SUMS.txt`

## Notes

- The APK is signed with a CI-generated keystore per build. Uninstall a previous build before
  installing a newer APK. A persistent release keystore can be added via repo secrets later.
