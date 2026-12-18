# Hermes-Agent-Rs v0.1.0

First tagged release of the Rust Hermes desktop and Android client.

## Added

- **Desktop app** (Linux x86_64, Windows x86_64, macOS arm64 and x86_64): egui/eframe
  client for the Hermes gateway over WebSocket JSON-RPC + REST.
- **Android APK** (arm64-v8a, API 26+): the same codebase with the native Android
  activity backend.
- Screens: chats, agents, market (skills/plugins/connectors/messaging/toolsets),
  library, routines, inbox, settings, kanban, files, terminal, voice.
- Hunter's stack built in: powerkit, free-council, lobby, researcher-loop, audit-agent,
  littlebit, hermes-tui, bot-avatars, stack hub.
- Gateway token and provider keys in the OS keychain with a 0600 file fallback.

## Artifacts

- `Hermes-Agent-Rs-v0.1.0-linux-x86_64.tar.gz`
- `Hermes-Agent-Rs-v0.1.0-windows-x86_64.zip`
- `Hermes-Agent-Rs-v0.1.0-macos-arm64.tar.gz`
- `Hermes-Agent-Rs-v0.1.0-macos-x86_64.tar.gz`
- `Hermes-Agent-Rs-v0.1.0-android-arm64-v8a.apk`
- `SHA256SUMS.txt`
