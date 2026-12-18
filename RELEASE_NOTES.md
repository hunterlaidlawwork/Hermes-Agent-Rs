# Hermes-Agent-Rs v0.1.3

Rust Hermes desktop and Android client, built for every supported platform by the
tag-triggered all-hardware release workflow. This release ships the newest screens:
Spend, ErrFix (Report errors), Port and Craft Studio.

## Downloads

| Platform | Architecture | Artifact |
|---|---|---|
| Linux | x86_64 | `Hermes-Agent-Rs-v0.1.3-linux-x86_64.tar.gz` (binary `hermes-mobile-desktop`) |
| Linux | aarch64 | `Hermes-Agent-Rs-v0.1.3-linux-aarch64.tar.gz` |
| Windows | x86_64 | `Hermes-Agent-Rs-v0.1.3-x86_64-windows.exe` |
| Windows | arm64 | `Hermes-Agent-Rs-v0.1.3-aarch64-windows.exe` |
| macOS | arm64 (Apple Silicon) | `Hermes-Agent-Rs-v0.1.3-macos-arm64.tar.gz` (`HermesAgentRs.app`, ad-hoc signed) |
| macOS | x86_64 (Intel) | `Hermes-Agent-Rs-v0.1.3-macos-x86_64.tar.gz` (`HermesAgentRs.app`, ad-hoc signed) |
| Android | arm64-v8a | `Hermes-Agent-Rs-v0.1.3-android-arm64-v8a.apk` (API 26+) |
| Android | x86_64 (emulator) | `Hermes-Agent-Rs-v0.1.3-android-x86_64.apk` |
| Android | armeabi-v7a (32-bit) | `Hermes-Agent-Rs-v0.1.3-android-armeabi-v7a.apk` |
| iOS (experimental, unsigned) | arm64 device | `Hermes-Agent-Rs-v0.1.3-ios-arm64-unsigned.ipa` (re-sign before installing) |
| iOS simulator (experimental) | arm64 simulator | `Hermes-Agent-Rs-v0.1.3-iossim-arm64.tar.gz` |

Per-platform `SHA256SUMS-*.txt` files and a combined `SHA256SUMS.txt` cover every artifact.

## Added in 0.1.3

- **Spend screen** (`token-spend-rs`): costs, savings, burn rate and animated
  daily/cumulative/savings charts, wired into the Tools rail, phone More sheet and stack hub.
- **ErrFix screen** (`errfix-rs`, "Report errors"): error list with severity/occurrences, detail
  pane, Fix/Dry-run buttons and job status, wired into the Tools rail, phone More sheet and
  stack hub.
- **Dual licence**: MIT OR Apache-2.0, with `LICENSE` naming both texts.

## Changed in 0.1.3

- Repository renamed to `Hermes-cli-rs/Hermes-Agent-Rs` (remote, crate metadata, CI, docs).
- Realistic shaded portrait avatars from `bot-avatars-rs` 0.2.0.
- Hermes Powerkit guard runs once on startup/connect.
- README expanded (About, Quick start, Install, Requirements, Stack, Tests), fresh screenshots;
  host-specific `.cargo/config.toml` is untracked (example + gitignore).

## Notes

- The Android APK is signed with a CI-generated keystore per build. Uninstall a previous build
  before installing a newer APK.
- macOS builds are ad-hoc signed (Gatekeeper warns on download); iOS artifacts are unsigned and
  experimental, built with `continue-on-error`. Installable on a simulator or after re-signing with
  a real Apple Developer certificate.
- The extra Android ABIs (x86_64 emulator, armeabi-v7a) are built as separate best-effort steps;
  the arm64-v8a APK is the primary Android artifact and never depends on them.
