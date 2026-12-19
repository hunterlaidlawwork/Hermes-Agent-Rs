# Android setup — install, connect, USB and wireless debugging

Hermes-Agent-Rs on an Android phone: the release APK, the gateway connection, developer options,
`adb` over USB and over Wi-Fi, screenshots and logs, and the fixes for the usual failures.
Same procedure as `hermes-stack/PHONE-WALKTHROUGH.md`; this copy carries the app's own package
names and release asset names.

Verified on a Samsung Galaxy S25 Ultra (Android 17, 1080×2340) against a gateway served at
`https://<host>.<tailnet>.ts.net` through `tailscale serve`.

Placeholders: `<GATEWAY_HOST>` = the gateway URL (`https://mybox.tailnet-name.ts.net`),
`<APK>` = `Hermes-Agent-Rs-v<X>-android-arm64-v8a.apk`, `<ip>` = the phone's Wi-Fi IP.

---

## 0. What you need

- Android 11+ for wireless debugging (10 and below: USB, or `adb tcpip 5555`).
- `adb` on the computer (`adb version`); Android SDK platform-tools or `apt install android-tools-adb`.
- A gateway reachable from the phone: same Wi-Fi/LAN, or Tailscale on both with
  `tailscale serve` publishing `https://<GATEWAY_HOST>`.
- The phone's token: `~/.hermes/webapp/deployment-token` on the gateway host.
- **One Hermes per device**: uninstall the official app (`ai.nousresearch.hermes.mobile`) before
  installing this one (`ai.hermes.mobile`) — both are labelled **Hermes**.

## 1. Get the APK

From the [Releases](https://github.com/Hermes-cli-rs/Hermes-Agent-Rs/releases/latest) page:

| Asset | Use |
|---|---|
| `Hermes-Agent-Rs-v<X>-android-arm64-v8a.apk` | every current phone (arm64) |
| `Hermes-Agent-Rs-v<X>-android-x86_64.apk` | x86_64 emulators |
| `Hermes-Agent-Rs-v<X>-android-armeabi-v7a.apk` | older 32-bit devices |
| `SHA256SUMS.txt` | checksums for every asset |

```sh
sha256sum -c SHA256SUMS.txt --ignore-missing
```

Building from source instead: [ANDROID-BUILD.md](../ANDROID-BUILD.md).

## 2. Phone taps

1. **Developer options**: Settings → About phone → Software information → tap **Build number**
   7 times → PIN.
2. **USB debugging**: Settings → Developer options → **USB debugging** → ON.
3. **Wireless debugging** (11+): Developer options → **Wireless debugging** → ON. For pairing:
   **Pair device with pairing code** shows `IP:port` + a 6-digit code. The pairing port differs
   from the connect port on the Wireless debugging screen.
4. **Plug in USB** → **Allow USB debugging?** → **Always allow from this computer** → **Allow**.
5. **Uninstall the official app**: `adb uninstall ai.nousresearch.hermes.mobile`
   (Settings → Apps → Hermes → Uninstall). Destructive to that app's local data only; gateway
   sessions and profiles are untouched.

## 3. USB install

```sh
adb devices
#   List of devices attached
#   ABCD1234EFGH            device        <- serial is an example
adb install -r Hermes-Agent-Rs-v<X>-android-arm64-v8a.apk
#   Performing Streamed Install
#   Success
adb shell monkey -p ai.hermes.mobile -c android.intent.category.LAUNCHER 1
adb shell am start -n ai.hermes.mobile/android.app.NativeActivity      # equivalent, explicit
adb shell dumpsys window | grep -E 'mCurrentFocus'                     # optional: what is in front
```

- `unauthorized` → accept the RSA prompt on the phone (unlock first). No prompt: Developer
  options → **Revoke USB debugging authorizations**, replug.
- `offline` → `adb kill-server && adb start-server`, replug.
- nothing listed → charge-only cable or bad port.
- `INSTALL_FAILED_UPDATE_INCOMPATIBLE` → a build with another signing key is installed (debug
  APK, release APK, or the official app): `adb uninstall ai.hermes.mobile`, install again.
- `INSTALL_FAILED_VERSION_DOWNGRADE` → `adb install -r -d <APK>`.
- `INSTALL_FAILED_INSUFFICIENT_STORAGE` → free space (release APK ~25 MB, debug ~275 MB).

## 4. Wireless debugging

Android 11+ — pair with a code, same Wi-Fi, no guest/isolated network:

```sh
adb pair <ip>:<pair-port> <6-digit-code>
#   Successfully paired to <ip>:<pair-port> [guid=...]
adb connect <ip>:<port>          # port from the Wireless debugging screen, not the pairing port
adb devices
#   <ip>:<port>            device
```

The pairing dialog closes after pairing; the pairing port dies, the connect port stays. Toggle
Wireless debugging off/on and the connect port changes — read it again.

Android 10 and below, or USB already attached:

```sh
adb tcpip 5555                   # phone on USB, authorized
adb connect <ip>:5555
adb devices
adb usb                          # back to USB
```

- Port 5555 not listening: `adb tcpip 5555` never ran, or the phone rebooted (it reverts to
  USB) — run it again. `adb connect <ip>:5555` then answers `unable to connect` / `Connection refused`.
- A phone VPN can hide the Wi-Fi IP; use the phone's tailnet IP instead.

## 5. Connect to the gateway

Gateway host, `~/.hermes/config.yaml`:

```yaml
webapp:
  enabled: true
  public_url: https://<GATEWAY_HOST>
gateway:
  multiplex_profiles: true          # /p/<profile>/... routes
```

```sh
tailscale serve status              # https://<GATEWAY_HOST> -> http://127.0.0.1:9120
tailscale serve --bg 9120           # if not served yet (tailnet only)
curl -s -o /dev/null -w '%{http_code}\n' https://<GATEWAY_HOST>/api/status     # 200
TOK=$(cat ~/.hermes/webapp/deployment-token)
curl -s -o /dev/null -w '%{http_code}\n' -H "Authorization: Bearer $TOK" https://<GATEWAY_HOST>/api/sessions   # 200
```

In the app: **Settings → Connection**:

| Field | Value |
|---|---|
| Hermes address | `https://<GATEWAY_HOST>` |
| Session token | `~/.hermes/webapp/deployment-token` (42 chars, mode 0600), **Paste token**, or **Scan QR** |

- **Scan QR** reads `{"url": "<GATEWAY_HOST>", "session_token": "<token>"}` or URL + token.
- Tap **Connect** → state **Connected** → **Chats** lists the gateway's sessions. Address and
  token persist across relaunch (app-private files).
- The token is the deployment/session token. `~/.hermes/webapp/session-token` answers 401 on
  `/api/sessions`, and `API_SERVER_KEY` is the separate OpenAI-compatible provider key.

## 6. Screenshots and logs

```sh
adb exec-out screencap -p > screen.png
adb shell screencap -p /sdcard/s.png && adb pull /sdcard/s.png
adb logcat -d -t 300 | grep -i -E 'hermes|panic|eframe|rustls'
adb logcat -d -b crash
adb logcat -c
adb shell dumpsys window | grep mCurrentFocus
```

Activity `ai.hermes.mobile/android.app.NativeActivity`, process `ai.hermes.mobile`, no
`panicked at` lines. `Could not automatically determine the process-level CryptoProvider` in
logcat means an APK older than the rustls fix — install the current release. eframe logging
`Saving disabled: Failed to find path to data_dir` means an APK older than the persistence
fix — the address and token would reset on relaunch.

## 7. Optional — Quest / Jarvis

Not needed for the phone. The Jarvis WebXR cockpit (`jarvis serve --port 7777 --web`, see the
jarvis-vr-rs repo) opens in the Meta Quest browser as an installable PWA; Quest over adb uses
Developer Mode in the Meta Horizon app, then `adb devices` / `adb install -r` as on a phone.
PCVR streaming is a separate WiVRn setup.

## 8. Troubleshooting

| Symptom | Cause | Fix |
|---|---|---|
| `adb devices` shows `unauthorized` | RSA prompt not accepted | unlock, replug, **Always allow**; else revoke authorizations |
| `adb devices` shows `offline` | stale daemon / cable | `adb kill-server && adb start-server`, replug |
| no device over USB | charge-only cable, bad port, udev | other cable/port; udev rule on Linux |
| `adb pair` → `Failed: Wrong password or connection was dropped` | expired code, wrong port | reopen **Pair device with pairing code** |
| `adb connect` → `unable to connect` / `Connection refused` | wrong port, wireless off, different network, AP isolation | port from the Wireless debugging screen; same Wi-Fi; VPN off |
| `adb connect <ip>:5555` refused | `adb tcpip 5555` not run or phone rebooted | USB, `adb tcpip 5555`, connect |
| `adb install -r` → `INSTALL_FAILED_UPDATE_INCOMPATIBLE` | different signing key installed | uninstall, install again |
| stuck on **Connecting…** | gateway unreachable, wrong token, old APK | browser `https://<GATEWAY_HOST>/api/status` → 200; bearer curl in §5; `adb logcat` |
| 401 / 403 from the gateway | wrong token | use `~/.hermes/webapp/deployment-token` |
| browser `/` → 302, `/api/status` → 200 | normal: `/` redirects to the dashboard login | the app uses the token |
| two Hermes icons | official app still installed | uninstall `ai.nousresearch.hermes.mobile` |
| sessions missing | multiplexing off or wrong profile | `gateway.multiplex_profiles: true`, restart gateway, reconnect |

## 9. Uninstall

```sh
adb uninstall ai.hermes.mobile
```

The gateway keeps every session, profile and setting.
