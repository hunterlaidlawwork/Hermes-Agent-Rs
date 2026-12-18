# Hermes-Agent-Rs v0.1.2

Rust Hermes desktop and Android client, now built for every supported platform by the
tag-triggered all-hardware release workflow.

## Downloads

| Platform | Architecture | Artifact |
|---|---|---|
| Linux | x86_64 | `Hermes-Agent-Rs-v0.1.2-linux-x86_64.tar.gz` (binary `hermes-mobile-desktop`) |
| Linux | aarch64 | `Hermes-Agent-Rs-v0.1.2-linux-aarch64.tar.gz` |
| Windows | x86_64 | `Hermes-Agent-Rs-v0.1.2-x86_64-windows.exe` |
| Windows | arm64 | `Hermes-Agent-Rs-v0.1.2-aarch64-windows.exe` |
| macOS | arm64 (Apple Silicon) | `Hermes-Agent-Rs-v0.1.2-macos-arm64.tar.gz` (`HermesAgentRs.app`, ad-hoc signed) |
| macOS | x86_64 (Intel) | `Hermes-Agent-Rs-v0.1.2-macos-x86_64.tar.gz` (`HermesAgentRs.app`, ad-hoc signed) |
| Android | arm64-v8a | `Hermes-Agent-Rs-v0.1.2-android-arm64-v8a.apk` (API 26+) |
| Android | x86_64 (emulator) | `Hermes-Agent-Rs-v0.1.2-android-x86_64.apk` |
| Android | armeabi-v7a (32-bit) | `Hermes-Agent-Rs-v0.1.2-android-armeabi-v7a.apk` |
| iOS (experimental, unsigned) | arm64 device | `Hermes-Agent-Rs-v0.1.2-ios-arm64-unsigned.ipa` (re-sign before installing) |
| iOS simulator (experimental) | arm64 simulator | `Hermes-Agent-Rs-v0.1.2-iossim-arm64.tar.gz` |

Per-platform `SHA256SUMS-*.txt` files and a combined `SHA256SUMS.txt` cover every artifact.

## Added in 0.1.2

- **Android portrait polish**: safe-area insets, a 5-tab bottom nav that fits phone widths, and a
  launcher icon (mipmaps + adaptive icon).
- **Hermes Port and Craft Studio screens** wired into the Tools rail, the phone More sheet and the
  stack hub.
- **All-hardware release pipeline**: Linux x86_64 + aarch64, Windows x64 + arm64, macOS arm64 +
  x86_64, Android arm64-v8a plus x86_64/armeabi-v7a APKs, and experimental unsigned iOS builds.
- Windows release builds hide the console window.

## Fixed in 0.1.2

- rustls `CryptoProvider` panic on Android (one ring provider per process).
- Android connection persists across app relaunch.
- Clippy clean at `-D warnings`; 294 library tests.

## Notes

- The Android APK is signed with a CI-generated keystore per build. Uninstall a previous build
  before installing a newer APK.
- macOS builds are ad-hoc signed (Gatekeeper warns on download); iOS artifacts are unsigned and
  experimental, built with `continue-on-error`. Installable on a simulator or after re-signing with
  a real Apple Developer certificate.
- The extra Android ABIs (x86_64 emulator, armeabi-v7a) are built as separate best-effort steps;
  the arm64-v8a APK is the primary Android artifact and never depends on them.
