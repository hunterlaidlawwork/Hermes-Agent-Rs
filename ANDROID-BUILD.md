# Android build (aarch64 / arm64-v8a)

The app is a single Rust crate (`cdylib` `hermes-mobile` + desktop bin `hermes-mobile-desktop`).
Android is built by **cargo-apk** (`0.10.0`), driven by `[package.metadata.android]` in
`Cargo.toml`. No Gradle project is checked in; `cargo apk` generates the manifest and APK.

## Prerequisites (on this host, already installed)

- Rust target: `rustup target add aarch64-linux-android` (installed)
- Android SDK at `~/Android/Sdk` with:
  - build-tools (32.0.0 / 33.0.1 / 34.0.0 / 35.0.0 / 36.1.0)
  - platforms `android-34` (targetSdk 34; minSdk 26)
- Android NDK `27.0.12077973` at `~/Android/Sdk/ndk/27.0.12077973`
- JDK 17+ (`java` on PATH; here Temurin 21.0.13 — CI uses Temurin 17)
- `cargo-apk`: `cargo install cargo-apk --locked`
- Debug signing uses `~/.android/debug.keystore` (auto-created by cargo-apk)

A machine-local cargo config pins the NDK 27 clang linker plus `CC_aarch64_linux_android` /
`AR_aarch64_linux_android` and `ANDROID_NDK_HOME`. `.cargo/config.toml` is gitignored (it carries
host paths): copy `.cargo/config.toml.example` to `.cargo/config.toml` and replace `<NDK>` with your
NDK 27 path, or put the same `[target.aarch64-linux-android]` + `[env]` block in
`~/.cargo/config.toml`. Cargo does not expand `~` or `$HOME` there, so use an absolute path.

## Local build commands

```bash
export ANDROID_HOME="$HOME/Android/Sdk"
export ANDROID_NDK_HOME="$HOME/Android/Sdk/ndk/27.0.12077973"

# 1. Fast compile check of every module (all screens live in src/lib.rs mod list)
cargo check --lib --target aarch64-linux-android

# 2. Release shared library only (what ships inside the APK)
CARGO_TARGET_DIR="$PWD/target-workers" cargo build --release --lib --target aarch64-linux-android

# 3. Debug APK (unsigned by CI key; signed with ~/.android/debug.keystore)
cargo apk build --lib
# -> target/debug/apk/hermes-mobile.apk
```

`cargo apk build --lib` without `--release` is the debug build; pass `--release` for a release APK.
For a release build outside CI, cargo-apk expects `CARGO_APK_RELEASE_KEYSTORE` and
`CARGO_APK_RELEASE_KEYSTORE_PASSWORD`; the GitHub workflow generates a throwaway keystore per tag.

## CI release

`.github/workflows/release.yml` (job `android`) runs on `v*` tags:

- Temurin Java 17, `aarch64-linux-android` target, `ndk;27.0.12077973` via sdkmanager
- generates a CI keystore into `$RUNNER_TEMP/hermes-release.keystore` and sets
  `CARGO_APK_RELEASE_KEYSTORE[_PASSWORD]`
- `cargo install cargo-apk --locked`
- `cargo apk build --lib --release`
- copies `target/release/apk/*.apk` to
  `dist/Hermes-Agent-Rs-<tag>-android-arm64-v8a.apk` and uploads it; the `release` job publishes it
  with `SHA256SUMS.txt`.

## Notes

- Package id `ai.hermes.mobile`, label `Hermes`, `NativeActivity`, permissions `INTERNET` and
  `POST_NOTIFICATIONS`, `usesCleartextTraffic=true`.
- Debug APKs are huge (~275 MB) because the debug `.so` carries full DWARF; the release `.so` is
  ~24 MB.
- `portable-pty`, `vte`, `keyring`, `rfd` are gated behind `cfg(not(target_os = "android"))`, so the
  terminal/PTY and OS keychain fall back on Android.
