# Changelog

All notable changes to Hermes-Agent-Rs.

## [Unreleased]

### Added

- Settings > **Delegation** (desktop + Android): `delegation.*` subagent model and provider (empty =
  inherit the parent), reasoning effort, iterations per child (unlimited = `null`), parallel children,
  inactivity timeout (30 s floor when set), spawn depth and orchestrator children. Reads
  `config.get full`, saves with one `PUT /api/config`.

- Settings > **Security** safety extras (desktop + Android): `approvals.timeout`, `approvals.mcp_reload_confirm`,
  `approvals.destructive_slash_confirm`, an editable `command_allowlist`, `checkpoints.*` (enabled, max
  snapshots, size cap) and `security.redact_secrets` / `redact_phone_numbers` / `allow_private_urls`.
  Reads `config.get full`, saves with one `PUT /api/config`.

- Settings > **Memory & context** (desktop + Android): `memory.*` (agent memory, user profile, write
  approval, char limits, review nudge, provider), `context.engine` and `compression.*` (enabled,
  threshold, target ratio, protected tail, tail mode). Reads `config.get full`, saves with one
  `PUT /api/config` (deep-merged by the gateway, so only these keys change).

## [0.1.6] - 2026-12-19

### Added

- Debian packages for Linux (`Hermes-Agent-Rs-v0.1.6-linux-amd64.deb` and `...-linux-arm64.deb`):
  `/usr/bin/hermes-agent-desktop`, `/usr/share/applications/com.hunter.hermes-agent-rs.desktop`,
  `/usr/share/icons/hicolor/256x256/apps/hermes-agent-rs-desktop.png`, `Package: hermes-agent-rs`
  with dependencies `libc6, libx11-6, libxkbcommon0, libgl1, libegl1, libfontconfig1`.
  Install with `sudo apt install ./Hermes-Agent-Rs-v0.1.6-linux-amd64.deb`.

- Composer dropdowns (desktop + Android, same control row): **Mode** dropdown (Chat / Plan /
  Build, replacing the three chips) and **Style** dropdown (Concise, Balanced, Creative, Formal,
  Technical, Academic, Playful, Persuasive, Custom with free-text `custom_style`). Per-session
  style persists through gateway RPC `session.style` (GET `{session_id}` / SET `{session_id,
  style}`), syncs from `session.resume` / `session.info`, and rides `prompt.submit` as `style`
  (+ `custom_style` for Custom); a missing RPC keeps the local choice.
- Model dropdown capability filter: reads `model.options` capabilities/modalities and shows
  All / Chat / Vision / Image / Video / Audio / Embeddings / Code chips only for capabilities
  present in the catalog (name-family fallback covers Gemini, Imagen, Veo, Whisper/TTS,
  embeddings and code models until the gateway emits modality flags).
- Media tool glyphs for `generate_video`, `media.*`, `transcribe`, `tts` and related tool names.
- `docs/COMPOSER-DROPDOWNS.md` with the wire contract, media-tool inventory and gaps.

- Phone screen (`src/phone.rs`): device list from `platform-dev phone devices --json` / gateway
  phone plugin, gateway + phone link status, Launch Hermes (with/without scrcpy), Mirror with
  scrcpy, wireless pairing, adb reverse, screenshot, logcat and APK install. Desktop runs
  `platform-dev phone …` locally (launch/mirror detached); Android uses gateway
  `/api/plugins/phone/*` with a `shell.exec` fallback for quick commands. Explicit "not connected"
  and "no phone connected" guidance instead of a blank panel (`docs/PHONE-SCREEN.md`). The
  Screenshot action decodes the saved PNG into an inline preview on desktop, and Android shows a
  "Mirror on the PC" card with numbered steps and the gateway-side
  `platform-dev phone launch|mirror|reverse` commands.
- Composer assistance (`src/composer_assist.rs`): **Fix spelling** + **Undo fix** on the draft
  (local typo map + edit-distance dictionary, code/URL/identifier safe) and **Next** suggestion
  chips under the input (`composer.suggest {session_id, draft}` with local message-based
  heuristics fallback; click fills the draft).

### Changed

- Composer mode control is a dropdown list instead of inline Chat/Plan/Build chips; prompt send
  no longer re-enters composer state while the composer lock is held.

## [0.1.5] - 2026-12-18

### Added

- Agent modes Chat / Plan / Build: Chat/Plan/Build chips above the chat composer, persisted per
  session and sent as the `mode` field on `prompt.submit`; the picker syncs from
  `session.info.agent_mode` and sets the mode through the gateway `session.mode` RPC
  (`docs/AGENT-MODES.md`).

### Changed

- Desktop window title is "Hermes Agent (Rust)" and carries the app icon (`_NET_WM_ICON`).
- Release job waits for the experimental `ios` artifacts (iossim tarball/device ipa) so they
  ship with the release.

### Fixed

- Android SIGABRT on activity recreate: `set_activity` keeps its own leaked JNI global ref so
  the cached activity pointer never goes stale in `window_insets`.
- Dropped gateway sockets auto-reconnect with backoff (2/4/8/16/30s) instead of sticking on
  "disconnected"; manual Connect resets the backoff.
- Settings persist on Android/iOS: `config_dir` uses Application Support on iOS, creates the
  config dir at boot, and eframe's `persistence_path` points at `config_dir()/app.ron` (no more
  "Saving disabled: Failed to find path to data_dir").
- iOS reserves the status-bar/home-indicator safe area so the header title clears the clock.

## [0.1.4] - 2026-12-18

### Added

- `docs/ANDROID-SETUP.md` (linked from the README): install the release APK, connect to the
  gateway (URL + deployment token), developer options and USB debugging, wireless debugging
  (`adb pair` / `adb connect`, `adb tcpip 5555`), one Hermes per device, screencap/logcat,
  optional Quest/Jarvis, troubleshooting.

### Changed

- App icon set regenerated from the reference drawing (assets, ICO/ICNS, Android mipmaps,
  adaptive foreground keeps the art tile inside the 72/108 safe zone).
- Agent/chat portraits from `bot-avatars-rs` 0.4.0 realistic-anime style.
- iOS simulator builds: borrow adapter limits from the adapter (max inter-stage shader
  variables 15) and surface wgpu/eframe console errors.

### Fixed

- Android release APKs are zipaligned and signed in CI with the repo keystore secrets
  (`ANDROID_KEYSTORE_B64` / `ANDROID_KEYSTORE_PASSWORD` / `ANDROID_KEY_ALIAS` /
  `ANDROID_KEY_PASSWORD`), verified with `apksigner verify`; installs update in place.

## [0.1.3] - 2026-12-18

### Added

- Spend screen (`token-spend-rs`): costs, savings, burn rate and animated daily/cumulative/savings
  charts; wired into the Tools rail, phone More sheet and stack hub.
- ErrFix screen (`errfix-rs`): error list with severity/occurrences, detail pane, Fix/Dry-run
  buttons and job status; wired into the Tools rail, phone More sheet and stack hub mapping.
- Dual licence under MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`, `LICENSE` naming both).

### Changed

- Repository renamed `hunterlaidlawwork/Hermes-Agent-Rs` → `Hermes-cli-rs/Hermes-Agent-Rs`
  (git remote, crate repository URL, CI, docs).
- Realistic shaded portrait avatars from `bot-avatars-rs` 0.2.0.
- Hermes Powerkit guard runs once on startup/connect.
- README: About/Quick start/Install/Requirements/Stack/Tests sections, hero banner, clean
  screenshots; host-specific `.cargo/config.toml` untracked (example + gitignore).
- Tests no longer reference a real tailnet hostname.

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
