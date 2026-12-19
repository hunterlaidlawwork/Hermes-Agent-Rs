# Hermes-Agent-Rs v0.1.6

Rust Hermes desktop and Android client, built for every supported platform by the
tag-triggered all-hardware release workflow. This release adds the Phone screen, Debian
packages for Linux, composer dropdowns and composer assistance.

## Downloads

| Platform | Architecture | Artifact |
|---|---|---|
| Linux | x86_64 | `Hermes-Agent-Rs-v0.1.6-linux-x86_64.tar.gz` (binary `hermes-mobile-desktop`) |
| Linux | x86_64 (Debian/Ubuntu) | `Hermes-Agent-Rs-v0.1.6-linux-amd64.deb` (`sudo apt install ./Hermes-Agent-Rs-v0.1.6-linux-amd64.deb`) |
| Linux | aarch64 | `Hermes-Agent-Rs-v0.1.6-linux-aarch64.tar.gz` |
| Linux | arm64 (Debian/Ubuntu) | `Hermes-Agent-Rs-v0.1.6-linux-arm64.deb` |
| Windows | x86_64 | `Hermes-Agent-Rs-v0.1.6-x86_64-windows.exe` |
| Windows | arm64 | `Hermes-Agent-Rs-v0.1.6-aarch64-windows.exe` |
| macOS | arm64 (Apple Silicon) | `Hermes-Agent-Rs-v0.1.6-macos-arm64.tar.gz` (`HermesAgentRs.app`, ad-hoc signed) |
| macOS | x86_64 (Intel) | `Hermes-Agent-Rs-v0.1.6-macos-x86_64.tar.gz` (`HermesAgentRs.app`, ad-hoc signed) |
| Android | arm64-v8a | `Hermes-Agent-Rs-v0.1.6-android-arm64-v8a.apk` (API 26+, signed) |
| Android | x86_64 (emulator) | `Hermes-Agent-Rs-v0.1.6-android-x86_64.apk` |
| Android | armeabi-v7a (32-bit) | `Hermes-Agent-Rs-v0.1.6-android-armeabi-v7a.apk` |
| iOS (experimental, unsigned) | arm64 device | `Hermes-Agent-Rs-v0.1.6-ios-arm64-unsigned.ipa` (re-sign before installing) |
| iOS simulator (experimental) | arm64 simulator | `Hermes-Agent-Rs-v0.1.6-iossim-arm64.tar.gz` |

Per-platform `SHA256SUMS-*.txt` files and a combined `SHA256SUMS.txt` cover every artifact,
including both `.deb` packages.

## Added in 0.1.6

- **Phone screen** (`src/phone.rs`, desktop Tools rail and Android More sheet): connected devices
  from `platform-dev phone devices --json`, Launch Hermes + mirror (`platform-dev phone launch`),
  Launch app only, Mirror with scrcpy, Reverse tcp:9120 / list reverse rules, Screenshot with an
  inline image preview on desktop, Logcat dump (lines/tag), Wireless pair fields (ip:pair-port +
  6-digit code + connect port) and Install APK (path). Android shows a "Mirror on the PC" card
  with numbered steps and the gateway-side `platform-dev phone launch|mirror|reverse` commands.
  See [`docs/PHONE-SCREEN.md`](docs/PHONE-SCREEN.md).
- **Debian packages** for Linux amd64/arm64: `Package: hermes-agent-rs`, `/usr/bin/hermes-agent-desktop`,
  desktop entry `com.hunter.hermes-agent-rs.desktop`, icon at
  `/usr/share/icons/hicolor/256x256/apps/hermes-agent-rs-desktop.png`, dependencies
  `libc6, libx11-6, libxkbcommon0, libgl1, libegl1, libfontconfig1`.
- **Composer dropdowns**: Mode (Chat / Plan / Build) and Style (Concise, Balanced, Creative,
  Formal, Technical, Academic, Playful, Persuasive, Custom) plus a capability-filtered model
  picker (`docs/COMPOSER-DROPDOWNS.md`).
- **Composer assistance**: Fix spelling / Undo fix and Next suggestion chips
  (`src/composer_assist.rs`).
- Community docs and issue/PR templates, architecture diagram, CONTRIBUTING, CODE_OF_CONDUCT,
  SECURITY, docs/LABELS.md.

## Changed in 0.1.6

- Release workflow builds and uploads `.deb` assets from both Linux desktop jobs (amd64 and
  arm64); the release job includes them in `SHA256SUMS.txt`.
- Composer mode control is a dropdown instead of inline chips; prompt send no longer re-enters
  composer state while the composer lock is held.

## Notes

- The Android APK is signed in CI with the repo keystore, so `adb install -r` updates in place.
- macOS builds are ad-hoc signed (Gatekeeper warns on download); iOS artifacts are unsigned and
  experimental, built with `continue-on-error`.
