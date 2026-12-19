# Phone screen — adb + scrcpy from the desktop and phone

`src/phone.rs` adds `Screen::Phone` ("Phone" in the desktop Tools rail and the phone More sheet).
It mirrors the OG desktop phone-stack/plugin capabilities on the `platform-dev` contract.

## What the screen shows

- **Connection card**: gateway status (`Connected — <base_url>` / `Connecting…` /
  `Not connected — open Settings and connect`), phone link (selected/default device model + serial
  + adb state), target app (`ai.hermes.mobile`) and the gateway reverse port (`9120`).
- **Devices card**: `platform-dev phone devices --json` parsed into model/serial/state rows. The
  default device is marked `*`; tapping a device pins it for launch/mirror, tapping again clears
  the pin. Unauthorized/offline rows explain what to do on the phone. Empty list shows steps
  (Developer options → USB debugging → allow prompt → Refresh, or Wireless debugging pairing).
- **Hermes app & mirror card**: `Launch Hermes + mirror`, `Launch app only`, `Mirror with scrcpy`
  for a configurable app package.
- **Wireless debugging & gateway link card**: pair address (ip:pair-port), 6-digit code, connect
  address (ip:connect-port), `Pair wireless`, `Reverse tcp:9120`, `List reverse rules`.
- **Screenshot & logcat card**: PNG output path + `Screenshot`; lines/tag + `Dump logcat`.
  On desktop the saved PNG is decoded and shown inline as a **Screenshot preview** (the path is
  tilde-expanded locally); a preview error names the path without hiding the command output.
- **Android "Mirror on the PC" card**: step-by-step instructions for the PC side (USB debugging,
  `adb reverse`, scrcpy, wireless pairing, APK install) plus the gateway-side mirror commands
  (`platform-dev phone launch --app ai.hermes.mobile [--serial …]`, `phone mirror`, `phone reverse
  --port 9120`) for the selected/default serial.
- **Install APK card**: APK path + `Install APK`.
- **Result card**: red error banner, green success banner and monospace stdout/stderr output.

Every failure has a specific message: platform-dev not installed, adb not found (install
platform-tools), scrcpy not found (scrcpy 2+ in `~/.local/opt/scrcpy`; apt 1.25 fails on Android
17), no usable phone, unauthorized/offline device, blocked by gateway.

## Transport

| Platform | How actions run |
|----------|-----------------|
| Desktop | `platform-dev phone …` locally on a worker thread, fixed argv. `launch` / `mirror` spawn detached so the scrcpy window outlives the command. Quick commands (`devices`, `reverse`, `screenshot`, `logcat`, `wireless-pair`, `install-apk`) capture exit code/stdout/stderr. |
| Android | Gateway REST plugin routes `/api/plugins/phone/{devices,launch,mirror,reverse,screenshot,logcat,wireless-pair,install-apk}` (the phone-stack plugin on the PC). `launch`/`mirror` use the plugin's detached spawn; quick commands fall back to `shell.exec` running `platform-dev phone …` on the PC when the plugin route is missing. |

Not connected states:

- Android with no gateway connection: the screen shows a banner and disables actions with
  "Not connected to the gateway… connect first, then tap Refresh";
- gateway reachable but plugin absent and no shell session yet: explicit message with instructions,
  and a shell fallback once a utility gateway session exists;
- desktop without `platform-dev`: "platform-dev is not installed on this machine — install
  platform-dev-rs (or put platform-dev in ~/.local/bin / PATH)";
- no phone attached: guidance for USB debugging or wireless pairing, never a blank screen.

## Wire contract used

```
platform-dev phone devices --json
platform-dev phone launch --app <pkg> [--serial <s>] [--no-mirror]
platform-dev phone mirror [--serial <s>]
platform-dev phone reverse --port 9120 [--serial <s>] [--list]
platform-dev phone screenshot --out <png> [--serial <s>]
platform-dev phone logcat --lines <n> [--tag <t>] [--serial <s>]
platform-dev phone wireless-pair <ip:port> <code> [--connect <ip:port>]
platform-dev phone install-apk <apk> [--serial <s>]
```

Gateway plugin REST (same payloads as `phone.py` / `plugin_api.py`):

```
GET  /api/plugins/phone/devices
POST /api/plugins/phone/{launch,mirror,reverse,screenshot,logcat,wireless-pair,install-apk}
```

## Tests

`src/phone.rs` unit tests: device JSON parsing and default/selected picking (phone over headset,
unauthorized/offline), fixed argv builders, plugin paths/bodies, shell quoting fallback, plugin
reply shapes (spawn pid/argv, quick stdout/stderr, error detail), friendly error hints, tilde
expansion for the screenshot preview, PNG decode into a texture and Android mirror
instructions/commands.
