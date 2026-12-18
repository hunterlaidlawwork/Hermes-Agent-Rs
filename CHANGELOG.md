# Changelog

All notable changes to Hermes-Agent-Rs.

## [Unreleased]

## [0.1.0] - 2026-12-18

### Added

- Hermes in Rust: one egui/eframe codebase for the desktop app and the Android app,
  talking to the Hermes gateway over the same WebSocket JSON-RPC and REST API as the
  official apps.
- Parity screens: chats, agents, market (skills/plugins/connectors/messaging/toolsets),
  library, routines, inbox, settings, kanban, files, terminal, voice.
- Hunter's stack built in: powerkit, free-council, lobby (hub + multiplayer),
  researcher-loop, audit-agent, littlebit, hermes-tui, bot-avatars, stack hub.
- Secrets stored in the OS keychain (0600 file fallback on Linux).
- Release workflow: Linux/Windows/macOS desktop builds plus the Android APK.
