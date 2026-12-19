//! Phone screen — use a real Android phone from the desktop (adb + scrcpy), mirroring the
//! phone-stack capabilities:
//!   platform-dev phone devices|launch|mirror|reverse|screenshot|logcat|wireless-pair|install-apk
//!
//! Desktop: runs `platform-dev phone …` locally (fixed argv, background thread). `launch` and
//! `mirror` spawn scrcpy detached. Android: the same actions run on the PC through the gateway
//! phone plugin (`/api/plugins/phone/*`) with a `shell.exec` fallback for quick commands when the
//! plugin is not installed. Every screen has explicit "not connected" guidance instead of a blank
//! panel.
use super::*;

use serde_json::Value;

const BIN: &str = "platform-dev";
const DEFAULT_APP: &str = "ai.hermes.mobile";
const DEFAULT_PORT: &str = "9120";
const GATEWAY_PORT: u16 = 9120;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Op {
    Devices,
    Launch,
    LaunchOnly,
    Mirror,
    Reverse,
    ReverseList,
    Screenshot,
    Logcat,
    WirelessPair,
    InstallApk,
}

impl Op {
    fn title(self) -> &'static str {
        match self {
            Op::Devices => "Devices",
            Op::Launch => "Launch + mirror",
            Op::LaunchOnly => "Launch app",
            Op::Mirror => "Mirror",
            Op::Reverse => "Reverse gateway port",
            Op::ReverseList => "Reverse rules",
            Op::Screenshot => "Screenshot",
            Op::Logcat => "Logcat",
            Op::WirelessPair => "Wireless pair",
            Op::InstallApk => "Install APK",
        }
    }

    /// Actions that keep running after they start (scrcpy window): gateway plugin spawns them
    /// detached, desktop spawns the CLI detached.
    fn is_detached(self) -> bool {
        matches!(self, Op::Launch | Op::LaunchOnly | Op::Mirror)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Dev {
    serial: String,
    state: String,
    model: String,
    product: String,
    device: String,
}

impl Dev {
    fn usable(&self) -> bool {
        self.state == "device"
    }

    fn label(&self) -> String {
        if !self.model.is_empty() {
            format!("{} ({})", self.model, self.serial)
        } else if !self.product.is_empty() {
            format!("{} ({})", self.product, self.serial)
        } else if !self.device.is_empty() {
            format!("{} ({})", self.device, self.serial)
        } else {
            self.serial.clone()
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct DevList {
    adb: String,
    devices: Vec<Dev>,
    default: Option<String>,
}

impl DevList {
    fn default_dev(&self) -> Option<&Dev> {
        if let Some(d) = self
            .default
            .as_deref()
            .and_then(|s| self.devices.iter().find(|d| d.serial == s))
        {
            if d.usable() {
                return Some(d);
            }
        }
        self.devices.iter().find(|d| d.usable())
    }

    fn selected(&self, serial: &str) -> Option<&Dev> {
        if !serial.trim().is_empty() {
            if let Some(d) = self.devices.iter().find(|d| d.serial == serial.trim()) {
                return Some(d);
            }
        }
        self.default_dev()
    }
}

fn parse_devices(v: &Value) -> DevList {
    let devices = v["devices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|d| {
            let serial = d["serial"].as_str()?.trim().to_string();
            if serial.is_empty() {
                return None;
            }
            Some(Dev {
                serial,
                state: d["state"].as_str().unwrap_or("").to_string(),
                model: d["model"].as_str().unwrap_or("").to_string(),
                product: d["product"].as_str().unwrap_or("").to_string(),
                device: d["device"].as_str().unwrap_or("").to_string(),
            })
        })
        .collect();
    DevList {
        adb: v["adb"].as_str().unwrap_or("").to_string(),
        devices,
        default: v["default"].as_str().map(str::to_string),
    }
}

/// Parse stdout of `platform-dev phone devices --json`.
fn parse_devices_text(stdout: &str) -> Result<DevList, String> {
    let v: Value = serde_json::from_str(stdout.trim())
        .map_err(|e| format!("platform-dev returned invalid JSON: {e}"))?;
    Ok(parse_devices(&v))
}

// ── fixed argv builders (desktop CLI and shell fallback) ─────────────────────────────────────

fn devices_argv() -> Vec<String> {
    vec!["phone".into(), "devices".into(), "--json".into()]
}

fn launch_argv(app: &str, serial: &str, mirror: bool) -> Vec<String> {
    let app = if app.trim().is_empty() {
        DEFAULT_APP
    } else {
        app.trim()
    };
    let mut v = vec!["phone".into(), "launch".into(), "--app".into(), app.into()];
    if !serial.trim().is_empty() {
        v.push("--serial".into());
        v.push(serial.trim().into());
    }
    if !mirror {
        v.push("--no-mirror".into());
    }
    v
}

fn mirror_argv(serial: &str) -> Vec<String> {
    let mut v = vec!["phone".into(), "mirror".into()];
    if !serial.trim().is_empty() {
        v.push("--serial".into());
        v.push(serial.trim().into());
    }
    v
}

fn reverse_argv(serial: &str, port: u16, list: bool) -> Vec<String> {
    let mut v = vec![
        "phone".into(),
        "reverse".into(),
        "--port".into(),
        port.to_string(),
    ];
    if !serial.trim().is_empty() {
        v.push("--serial".into());
        v.push(serial.trim().into());
    }
    if list {
        v.push("--list".into());
    }
    v
}

fn screenshot_argv(out: &str, serial: &str) -> Vec<String> {
    let out = if out.trim().is_empty() {
        "~/phone.png"
    } else {
        out.trim()
    };
    let mut v = vec![
        "phone".into(),
        "screenshot".into(),
        "--out".into(),
        out.into(),
    ];
    if !serial.trim().is_empty() {
        v.push("--serial".into());
        v.push(serial.trim().into());
    }
    v
}

fn logcat_argv(serial: &str, lines: &str, tag: &str) -> Vec<String> {
    let lines = lines.trim().parse::<u64>().unwrap_or(200);
    let mut v = vec![
        "phone".into(),
        "logcat".into(),
        "--lines".into(),
        lines.to_string(),
    ];
    if !serial.trim().is_empty() {
        v.push("--serial".into());
        v.push(serial.trim().into());
    }
    if !tag.trim().is_empty() {
        v.push("--tag".into());
        v.push(tag.trim().into());
    }
    v
}

fn wireless_pair_argv(address: &str, code: &str, connect: &str) -> Vec<String> {
    let mut v = vec![
        "phone".into(),
        "wireless-pair".into(),
        address.trim().into(),
        code.trim().into(),
    ];
    if !connect.trim().is_empty() {
        v.push("--connect".into());
        v.push(connect.trim().into());
    }
    v
}

fn install_apk_argv(apk: &str, serial: &str) -> Vec<String> {
    let mut v = vec!["phone".into(), "install-apk".into(), apk.trim().into()];
    if !serial.trim().is_empty() {
        v.push("--serial".into());
        v.push(serial.trim().into());
    }
    v
}

fn argv_for(op: Op, s: &State) -> Vec<String> {
    match op {
        Op::Devices => devices_argv(),
        Op::Launch => launch_argv(&s.app, &s.serial, true),
        Op::LaunchOnly => launch_argv(&s.app, &s.serial, false),
        Op::Mirror => mirror_argv(&s.serial),
        Op::Reverse => reverse_argv(&s.serial, GATEWAY_PORT, false),
        Op::ReverseList => reverse_argv(&s.serial, GATEWAY_PORT, true),
        Op::Screenshot => screenshot_argv(&s.shot_out, &s.serial),
        Op::Logcat => logcat_argv(&s.serial, &s.log_lines, &s.log_tag),
        Op::WirelessPair => wireless_pair_argv(&s.pair_addr, &s.pair_code, &s.pair_connect),
        Op::InstallApk => install_apk_argv(&s.apk, &s.serial),
    }
}

/// Plugin REST path for one action (the phone plugin's documented contract).
fn plugin_path(op: Op) -> &'static str {
    match op {
        Op::Devices => "/api/plugins/phone/devices",
        Op::Launch | Op::LaunchOnly => "/api/plugins/phone/launch",
        Op::Mirror => "/api/plugins/phone/mirror",
        Op::Reverse | Op::ReverseList => "/api/plugins/phone/reverse",
        Op::Screenshot => "/api/plugins/phone/screenshot",
        Op::Logcat => "/api/plugins/phone/logcat",
        Op::WirelessPair => "/api/plugins/phone/wireless-pair",
        Op::InstallApk => "/api/plugins/phone/install-apk",
    }
}

/// JSON body for the plugin POST routes.
fn plugin_body(op: Op, s: &State) -> Value {
    let mut b = serde_json::Map::new();
    let serial = s.serial.trim();
    if !serial.is_empty() {
        b.insert("serial".into(), json!(serial));
    }
    match op {
        Op::Devices => {}
        Op::Launch | Op::LaunchOnly => {
            b.insert(
                "app".into(),
                json!(if s.app.trim().is_empty() {
                    DEFAULT_APP
                } else {
                    s.app.trim()
                }),
            );
            if op == Op::LaunchOnly {
                b.insert("no_mirror".into(), json!(true));
            }
        }
        Op::Mirror => {}
        Op::Reverse => {
            b.insert("port".into(), json!(GATEWAY_PORT));
        }
        Op::ReverseList => {
            b.insert("port".into(), json!(GATEWAY_PORT));
            b.insert("list".into(), json!(true));
        }
        Op::Screenshot => {
            let out = if s.shot_out.trim().is_empty() {
                "~/phone.png"
            } else {
                s.shot_out.trim()
            };
            b.insert("out".into(), json!(out));
        }
        Op::Logcat => {
            let lines = s.log_lines.trim().parse::<u64>().unwrap_or(200);
            b.insert("lines".into(), json!(lines));
            if !s.log_tag.trim().is_empty() {
                b.insert("tag".into(), json!(s.log_tag.trim()));
            }
        }
        Op::WirelessPair => {
            b.insert("address".into(), json!(s.pair_addr.trim()));
            b.insert("code".into(), json!(s.pair_code.trim()));
            if !s.pair_connect.trim().is_empty() {
                b.insert("connect".into(), json!(s.pair_connect.trim()));
            }
        }
        Op::InstallApk => {
            b.insert("apk".into(), json!(s.apk.trim()));
        }
    }
    Value::Object(b)
}

fn shell_sq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn shell_arg(t: &str) -> String {
    let t = t.trim();
    if t.is_empty() {
        return "''".into();
    }
    if t.starts_with('~') {
        if let Some(rest) = t.strip_prefix("~/") {
            return format!("\"$HOME\"/{}", shell_sq(rest));
        }
        if t == "~" {
            return "\"$HOME\"".into();
        }
    }
    if t.chars().all(|c| {
        c.is_ascii_alphanumeric()
            || matches!(c, '-' | '_' | '.' | '/' | '=' | ':' | ',' | '+' | '@')
    }) {
        t.to_string()
    } else {
        shell_sq(t)
    }
}

/// Shell command that runs `platform-dev` on the PC (prefers ~/.local/bin), merging stderr.
fn pc_command(args: &[String]) -> String {
    let joined = args
        .iter()
        .map(|a| shell_arg(a))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "if [ -x \"$HOME/.local/bin/{BIN}\" ]; then P=\"$HOME/.local/bin/{BIN}\"; else P={BIN}; fi; \"$P\" {joined} 2>&1"
    )
}

fn friendly(msg: &str) -> String {
    let m = msg.to_ascii_lowercase();
    if m.contains("adb not found") {
        return format!(
            "{msg}\nInstall Android platform-tools (adb) or the scrcpy 2+ bundle in ~/.local/opt/scrcpy."
        );
    }
    if m.contains("scrcpy not found") {
        return format!(
            "{msg}\nInstall scrcpy 2+ in ~/.local/opt/scrcpy (apt 1.25 fails on Android 17)."
        );
    }
    if m.contains("platform-dev is not installed") || m.contains("no such file") {
        return format!(
            "{msg}\nInstall platform-dev-rs (or put platform-dev in ~/.local/bin / PATH)."
        );
    }
    if m.contains("no usable phone attached") {
        return format!(
            "{msg}\nEnable Developer options → USB debugging, plug in USB and accept the prompt on the phone, or pair wireless below."
        );
    }
    msg.to_string()
}

/// Expand a leading `~/` against `home` (pure: tests pass a fixed home).
fn expand_tilde(path: &str, home: Option<&std::path::Path>) -> std::path::PathBuf {
    let p = path.trim();
    if p == "~" {
        if let Some(h) = home {
            return h.to_path_buf();
        }
    } else if let Some(rest) = p.strip_prefix("~/") {
        if let Some(h) = home {
            return h.join(rest);
        }
    }
    std::path::PathBuf::from(p)
}

/// Expand `~/…` path arguments before handing them to a local CLI (`platform-dev` does not
/// expand `~` itself when spawned without a shell).
fn expand_local_argv(argv: Vec<String>, home: Option<&std::path::Path>) -> Vec<String> {
    argv.into_iter()
        .map(|a| {
            if a.starts_with("~/") || a == "~" {
                expand_tilde(&a, home).to_string_lossy().into_owned()
            } else {
                a
            }
        })
        .collect()
}

/// Commands the gateway/PC must run to mirror the phone (shown on Android, where adb/scrcpy
/// belong to the PC). Empty serial means the default phone chosen by `platform-dev`.
fn gateway_mirror_commands(serial: &str) -> Vec<String> {
    let serial = serial.trim();
    let suffix = if serial.is_empty() {
        String::new()
    } else {
        format!(" --serial {serial}")
    };
    vec![
        format!("platform-dev phone launch --app {DEFAULT_APP}{suffix}"),
        format!("platform-dev phone mirror{suffix}"),
        format!("platform-dev phone reverse --port {GATEWAY_PORT}{suffix}"),
    ]
}

/// Step-by-step Android instructions for running the Phone stack from the PC.
fn android_mirror_steps() -> Vec<&'static str> {
    vec![
        "1. Plug the phone into the PC over USB (Developer options → USB debugging → Allow on the phone), or pair wirelessly below.",
        "2. On the PC run the gateway-side command below — it starts Hermes, sets adb reverse tcp:9120 and opens scrcpy.",
        "3. Or connect this app to the gateway and use the buttons below: they call /api/plugins/phone/* on the PC.",
        "4. Wireless: Developer options → Wireless debugging → Pair device with pairing code; enter ip:pair-port and the 6-digit code below.",
        "5. Install an APK: put the file on the PC and press Install APK (adb install -r on the selected phone).",
    ]
}

/// Decode PNG bytes into an egui texture for the Screenshot preview.
fn shot_texture(ctx: &egui::Context, bytes: &[u8]) -> Result<egui::TextureHandle, String> {
    let img = image::load_from_memory(bytes).map_err(|e| format!("image: {e}"))?;
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
    Ok(ctx.load_texture("phone-screenshot", color, egui::TextureOptions::LINEAR))
}

fn combined_failure(op: Op, code: i32, stdout: &str, stderr: &str) -> String {
    let detail = if !stderr.trim().is_empty() {
        stderr.trim()
    } else {
        stdout.trim()
    };
    let mut text = format!("{} failed (exit {code})", op.title());
    if !detail.is_empty() {
        let tail: String = detail
            .chars()
            .rev()
            .take(400)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        text.push_str(": ");
        text.push_str(tail.trim());
    }
    friendly(&text)
}

/// Result of one local `platform-dev phone …` run: exit code, stdout, stderr.
type LocalResult = Result<(i32, String, String), String>;
type LocalRx = Receiver<LocalResult>;

#[derive(Default)]
pub(crate) struct State {
    init: bool,
    dev: Option<DevList>,
    dev_err: String,
    dev_local_rx: Option<LocalRx>,
    dev_rest_rx: Option<Answer>,
    /// Gateway shell fallback for devices when the phone plugin route is missing.
    dev_sh_rx: Option<Answer>,
    // forms
    serial: String,
    app: String,
    apk: String,
    shot_out: String,
    log_lines: String,
    log_tag: String,
    pair_addr: String,
    pair_code: String,
    pair_connect: String,
    // action state
    op_rx: Option<(Op, Answer)>,
    local_rx: Option<(Op, LocalRx)>,
    op_sh_fallback: Option<(Op, Answer)>,
    info: String,
    error: String,
    output: String,
    output_title: String,
    /// Last phone screenshot decoded for the preview card (desktop).
    shot_tex: Option<egui::TextureHandle>,
    shot_preview_err: String,
    last_on: bool,
}

// ── local process helpers (desktop) ──────────────────────────────────────────────────────────

fn run_local(argv: &[String]) -> LocalResult {
    let out = match std::process::Command::new(BIN).args(argv).output() {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let alt = home_dir()
                .map(|h| h.join(".local/bin").join(BIN))
                .ok_or_else(|| format!("{BIN} is not installed on this machine ({e})"))?;
            std::process::Command::new(&alt)
                .args(argv)
                .output()
                .map_err(|e2| format!("{BIN} is not installed on this machine ({e2})"))?
        }
        Err(e) => return Err(format!("{BIN}: {e}")),
    };
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

/// Spawns the CLI detached (scrcpy stays open independently); returns the previewed command.
fn spawn_detached(argv: &[String]) -> Result<String, String> {
    let preview = format!("{BIN} {}", argv.join(" "));
    let mut cmd = std::process::Command::new(BIN);
    let spawned = cmd
        .args(argv)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    match spawned {
        Ok(_) => Ok(preview),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let alt = home_dir()
                .map(|h| h.join(".local/bin").join(BIN))
                .ok_or_else(|| format!("{BIN} is not installed on this machine ({e})"))?;
            std::process::Command::new(&alt)
                .args(argv)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map(|_| preview)
                .map_err(|e2| format!("{BIN} is not installed on this machine ({e2})"))
        }
        Err(e) => Err(format!("{BIN}: {e}")),
    }
}

// ── app side ─────────────────────────────────────────────────────────────────────────────────

impl HermesApp {
    fn phone_busy(&self) -> bool {
        self.phone.dev_local_rx.is_some()
            || self.phone.dev_rest_rx.is_some()
            || self.phone.dev_sh_rx.is_some()
            || self.phone.local_rx.is_some()
            || self.phone.op_rx.is_some()
            || self.phone.op_sh_fallback.is_some()
    }

    pub(crate) fn phone_open(&mut self) {
        if !self.phone.init {
            self.phone.init = true;
            if self.phone.app.trim().is_empty() {
                self.phone.app = DEFAULT_APP.into();
            }
            if self.phone.shot_out.trim().is_empty() {
                self.phone.shot_out = if cfg!(target_os = "android") {
                    "~/phone.png".into()
                } else {
                    expand_tilde("~/phone.png", home_dir().as_deref())
                        .to_string_lossy()
                        .into_owned()
                };
            }
            if self.phone.log_lines.trim().is_empty() {
                self.phone.log_lines = "200".into();
            }
            if self.phone.log_tag.trim().is_empty() {
                self.phone.log_tag = "Hermes".into();
            }
        }
        self.phone_refresh_devices();
    }

    fn phone_refresh_devices(&mut self) {
        if self.phone_busy() {
            return;
        }
        self.phone.dev_err.clear();
        if cfg!(target_os = "android") {
            let Some(_) = &self.client else {
                self.phone.dev = None;
                self.phone.dev_err =
                    "Not connected to the gateway — open Settings, connect, then Refresh.".into();
                return;
            };
            if self.conn != Conn::On {
                self.phone.dev = None;
                self.phone.dev_err =
                    "Not connected to the gateway — open Settings, connect, then Refresh.".into();
                return;
            }
            self.phone.dev_rest_rx = Some(self.rest("GET", plugin_path(Op::Devices).into(), None));
            return;
        }
        // Desktop: local platform-dev on a worker thread.
        self.phone_spawn_local(Op::Devices, devices_argv());
    }

    fn phone_spawn_local(&mut self, op: Op, argv: Vec<String>) {
        let argv = expand_local_argv(argv, home_dir().as_deref());
        let (tx, rx) = channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let res = if op.is_detached() {
                spawn_detached(&argv).map(|preview| (0, preview, String::new()))
            } else {
                run_local(&argv)
            };
            let _ = tx.send(res);
            ctx.request_repaint();
        });
        if op == Op::Devices {
            self.phone.dev_local_rx = Some(rx);
        } else {
            self.phone.local_rx = Some((op, rx));
        }
    }

    /// Android fallback: run the command on the PC through the gateway `shell.exec` (utility
    /// session, same pattern as the Platform Dev screen).
    fn phone_shell_fallback(&mut self, op: Op, argv: &[String]) -> bool {
        let (Some(c), Some(sid)) = (&self.client, self.util_sid.clone()) else {
            return false;
        };
        let cmd = pc_command(argv);
        let answer = c.call("shell.exec", json!({"session_id": sid, "command": cmd}));
        if op == Op::Devices {
            self.phone.dev_sh_rx = Some(answer);
        } else {
            self.phone.op_sh_fallback = Some((op, answer));
        }
        true
    }

    fn phone_ensure_util_session(&mut self) -> bool {
        if self.util_sid.is_some() {
            return true;
        }
        if self.util_rx.is_none() {
            if let Some(c) = &self.client {
                self.util_rx = Some(c.call("session.create", json!({})));
            }
        }
        false
    }

    /// Run one Phone action: desktop local CLI, Android gateway REST plugin (shell fallback for
    /// quick commands; spawns stay plugin-only because they must detach from shell.exec).
    fn phone_run(&mut self, op: Op) {
        if self.phone_busy() {
            self.phone.error = "Failed: a phone command is still running — wait for it.".into();
            return;
        }
        if op == Op::WirelessPair
            && (self.phone.pair_addr.trim().is_empty() || self.phone.pair_code.trim().is_empty())
        {
            self.phone.error =
                "Failed: enter the pairing address (ip:port) and the 6-digit code from the phone's Wireless debugging screen."
                    .into();
            return;
        }
        if op == Op::InstallApk && self.phone.apk.trim().is_empty() {
            self.phone.error = "Failed: enter the APK path (on the PC when using Android).".into();
            return;
        }
        self.phone.error.clear();
        self.phone.info.clear();
        if op == Op::Screenshot {
            self.phone.shot_tex = None;
            self.phone.shot_preview_err.clear();
        }
        let argv = argv_for(op, &self.phone);

        if cfg!(target_os = "android") {
            if self.conn != Conn::On {
                self.phone.error =
                    "Failed: not connected to the gateway — open Settings and connect first."
                        .into();
                return;
            }
            if self.client.is_none() {
                self.phone.error = "Failed: not connected to the gateway.".into();
                return;
            }
            let path = plugin_path(op).to_string();
            let body = if op == Op::Devices {
                None
            } else {
                Some(plugin_body(op, &self.phone))
            };
            let method = if op == Op::Devices { "GET" } else { "POST" };
            self.phone.op_rx = Some((op, self.rest(method, path, body)));
            return;
        }

        self.phone_spawn_local(op, argv);
    }

    fn phone_apply_devices(&mut self, res: LocalResult) {
        match res {
            Ok((code, so, se)) => {
                if code == 0 {
                    match parse_devices_text(&so) {
                        Ok(list) => {
                            self.phone.dev = Some(list);
                            self.phone.dev_err.clear();
                        }
                        Err(e) => {
                            self.phone.dev = None;
                            self.phone.dev_err = friendly(&format!("Failed: {e}"));
                        }
                    }
                } else {
                    self.phone.dev = None;
                    self.phone.dev_err = combined_failure(Op::Devices, code, &so, &se);
                }
            }
            Err(e) => {
                self.phone.dev = None;
                self.phone.dev_err = friendly(&format!("Failed: {e}"));
            }
        }
    }

    fn phone_apply_op(&mut self, op: Op, res: LocalResult) {
        match res {
            Ok((code, so, se)) => {
                if code == 0 {
                    self.phone.error.clear();
                    self.phone.output_title = op.title().into();
                    let text = match (so.trim().is_empty(), se.trim().is_empty()) {
                        (false, _) => so.trim().to_string(),
                        (_, false) => se.trim().to_string(),
                        _ => String::new(),
                    };
                    self.phone.output = text;
                    self.phone.info = if op.is_detached() {
                        if so.trim().is_empty() {
                            format!("{} started on the phone.", op.title())
                        } else {
                            format!("{} started: {}", op.title(), so.trim())
                        }
                    } else {
                        format!("{} ok.", op.title())
                    };
                    if op == Op::Screenshot {
                        self.phone_load_screenshot();
                    }
                } else {
                    self.phone.output_title = op.title().into();
                    let detail = if !se.trim().is_empty() {
                        se.trim().to_string()
                    } else {
                        so.trim().to_string()
                    };
                    self.phone.output = detail.clone();
                    self.phone.error = combined_failure(op, code, &so, &se);
                }
            }
            Err(e) => self.phone.error = friendly(&format!("Failed: {e}")),
        }
    }

    /// Load the PNG written by the last Screenshot action into an egui texture (desktop; on
    /// Android the file lives on the PC and the preview stays there).
    fn phone_load_screenshot(&mut self) {
        self.phone.shot_tex = None;
        self.phone.shot_preview_err.clear();
        if cfg!(target_os = "android") {
            return;
        }
        let path = expand_tilde(&self.phone.shot_out, home_dir().as_deref());
        match std::fs::read(&path) {
            Ok(bytes) => match shot_texture(&self.ctx, &bytes) {
                Ok(tex) => self.phone.shot_tex = Some(tex),
                Err(e) => {
                    self.phone.shot_preview_err = format!(
                        "Screenshot saved to {} (preview failed: {e})",
                        path.display()
                    );
                }
            },
            Err(e) => {
                self.phone.shot_preview_err = format!(
                    "Screenshot saved to {} (preview unavailable: {e})",
                    path.display()
                );
            }
        }
    }

    /// Convert a plugin `_run` JSON result into the (code, stdout, stderr) shape.
    fn plugin_reply(op: Op, v: &Value) -> LocalResult {
        if op.is_detached() && v["started"].as_bool() == Some(true) {
            let pid = v["pid"].as_i64().unwrap_or(0);
            let argv = v["argv"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" ");
            let note = if argv.is_empty() {
                format!("started (pid {pid})")
            } else {
                format!("started (pid {pid}): {argv}")
            };
            return Ok((0, note, String::new()));
        }
        if v["ok"].as_bool() == Some(false) && v["exit_code"].is_null() {
            return Err(text_of(&v["detail"]));
        }
        let code = v["exit_code"].as_i64().unwrap_or_else(|| {
            if v["ok"].as_bool() == Some(false) {
                1
            } else {
                0
            }
        }) as i32;
        Ok((code, text_of(&v["stdout"]), text_of(&v["stderr"])))
    }

    fn phone_poll(&mut self) {
        let mut refresh_after = false;

        // Desktop devices.
        if let Some(rx) = &self.phone.dev_local_rx {
            if let Ok(r) = rx.try_recv() {
                self.phone.dev_local_rx = None;
                self.phone_apply_devices(r);
            }
        }
        // Android devices via plugin REST.
        if let Some(rx) = &self.phone.dev_rest_rx {
            if let Ok(r) = rx.try_recv() {
                self.phone.dev_rest_rx = None;
                match r {
                    Ok(v) => {
                        self.phone.dev = Some(parse_devices(&v));
                        self.phone.dev_err.clear();
                    }
                    Err(e) => {
                        // Plugin route missing/unavailable: fall back to shell.exec on the PC.
                        let argv = devices_argv();
                        let has_session = self.phone_ensure_util_session();
                        if has_session && self.phone_shell_fallback(Op::Devices, &argv) {
                            self.phone.dev_err =
                                "Phone plugin route unavailable — using platform-dev on the PC via shell.exec…"
                                    .into();
                        } else {
                            self.phone.dev = None;
                            self.phone.dev_err = format!(
                                "Failed: gateway phone plugin unavailable ({e}). Connect to a gateway with the phone plugin enabled, or install platform-dev on the PC (shell fallback needs a gateway session — tap Refresh again)."
                            );
                        }
                    }
                }
            }
        }
        // Android devices via shell fallback.
        if let Some(rx) = &self.phone.dev_sh_rx {
            if let Ok(r) = rx.try_recv() {
                self.phone.dev_sh_rx = None;
                match r {
                    Ok(v) => {
                        if v["blocked"].as_bool() == Some(true) {
                            self.phone.dev = None;
                            self.phone.dev_err =
                                format!("Failed: blocked by the gateway: {}", text_of(&v["hint"]));
                        } else {
                            let code = v["code"].as_i64().unwrap_or(-1) as i32;
                            let so = text_of(&v["stdout"]);
                            let se = text_of(&v["stderr"]);
                            self.phone_apply_devices(Ok((code, so, se)));
                        }
                    }
                    Err(e) => {
                        self.phone.dev = None;
                        self.phone.dev_err = friendly(&format!("Failed: shell.exec: {e}"));
                    }
                }
            }
        }

        // Desktop quick / detached ops.
        if let Some((op, rx)) = &self.phone.local_rx {
            if let Ok(r) = rx.try_recv() {
                let op = *op;
                self.phone.local_rx = None;
                self.phone_apply_op(op, r);
                if !op.is_detached() {
                    refresh_after = true;
                }
            }
        }
        // Android REST plugin ops.
        if let Some((op, rx)) = &self.phone.op_rx {
            if let Ok(r) = rx.try_recv() {
                let op = *op;
                self.phone.op_rx = None;
                match r {
                    Ok(v) => match Self::plugin_reply(op, &v) {
                        Ok((code, so, se)) => {
                            if op.is_detached() && v["started"].as_bool() == Some(true) {
                                self.phone_apply_op(op, Ok((0, so, se)));
                            } else {
                                self.phone_apply_op(op, Ok((code, so, se)));
                                refresh_after = true;
                            }
                        }
                        Err(e) => self.phone.error = friendly(&format!("Failed: {e}")),
                    },
                    Err(e) => {
                        if op.is_detached() {
                            self.phone.error = format!(
                                "Failed: gateway phone plugin unavailable ({e}). Enable the phone plugin on the gateway, or run `platform-dev phone {}` on the PC.",
                                match op {
                                    Op::Launch | Op::LaunchOnly => "launch",
                                    _ => "mirror",
                                }
                            );
                        } else if self.phone_ensure_util_session()
                            && self.phone_shell_fallback(op, &argv_for(op, &self.phone))
                        {
                            self.phone.info =
                                "Phone plugin route unavailable — running platform-dev on the PC via shell.exec…"
                                    .into();
                        } else {
                            self.phone.error = format!(
                                "Failed: gateway phone plugin unavailable ({e}). Install platform-dev on the PC and make sure a gateway session exists, then try again."
                            );
                        }
                    }
                }
            }
        }
        // Android shell fallback quick ops.
        if let Some((op, rx)) = &self.phone.op_sh_fallback {
            if let Ok(r) = rx.try_recv() {
                let op = *op;
                self.phone.op_sh_fallback = None;
                match r {
                    Ok(v) => {
                        if v["blocked"].as_bool() == Some(true) {
                            self.phone.error =
                                format!("Failed: blocked by the gateway: {}", text_of(&v["hint"]));
                        } else {
                            let code = v["code"].as_i64().unwrap_or(-1) as i32;
                            let so = text_of(&v["stdout"]);
                            let se = text_of(&v["stderr"]);
                            self.phone_apply_op(op, Ok((code, so, se)));
                            refresh_after = true;
                        }
                    }
                    Err(e) => self.phone.error = friendly(&format!("Failed: shell.exec: {e}")),
                }
            }
        }

        if refresh_after && !self.phone_busy() {
            self.phone_refresh_devices();
        }

        // Android: refresh automatically once the gateway connection comes up.
        if cfg!(target_os = "android") {
            let on = self.conn == Conn::On;
            if on && !self.phone.last_on && !self.phone_busy() {
                self.phone_refresh_devices();
            }
            self.phone.last_on = on;
        }

        if self.phone_busy() {
            self.ctx.request_repaint_after(Duration::from_millis(200));
        }
    }

    pub(crate) fn phone_ui(&mut self, ui: &mut egui::Ui) {
        if self.header(ui, "Phone") {
            return;
        }
        self.phone_poll();
        let phone = cfg!(target_os = "android");
        let wide = self.wide;
        self.status_line(ui);

        let card_bg = if wide { D_CARD } else { CARD };
        let fg = if wide {
            D_FG
        } else {
            Color32::from_rgb(236, 236, 238)
        };
        let sub = if wide { D_SUB } else { MUTED };
        let accent = if wide { D_PRIMARY } else { ACCENT };
        let border = if wide {
            D_BORDER
        } else {
            Color32::from_gray(52)
        };
        let ready = !phone || self.conn == Conn::On;
        let dev_ready = self
            .phone
            .dev
            .as_ref()
            .and_then(|d| d.selected(&self.phone.serial))
            .is_some_and(|d| d.usable());
        let busy = self.phone_busy();
        let selected_serial = {
            let s = self.phone.serial.trim();
            if !s.is_empty() {
                s.to_string()
            } else {
                self.phone
                    .dev
                    .as_ref()
                    .and_then(|d| d.selected("").map(|dev| dev.serial.clone()))
                    .unwrap_or_default()
            }
        };
        let gateway_cmds = gateway_mirror_commands(&selected_serial);

        egui::ScrollArea::vertical().id_salt("phone-scroll").show(ui, |ui| {
            // ── Android: the phone cannot run adb/scrcpy itself — show the PC steps ──
            if phone {
                card(ui, card_bg, border, |ui| {
                    heading(ui, fg, "Mirror on the PC", wide);
                    for step in android_mirror_steps() {
                        ui.add(egui::Label::new(RichText::new(step).small().color(fg)).wrap());
                    }
                    ui.add_space(4.0);
                    heading(ui, fg, "Gateway-side mirror command", wide);
                    for cmd in &gateway_cmds {
                        ui.add(
                            egui::Label::new(
                                RichText::new(cmd).monospace().size(12.5).color(fg),
                            )
                            .wrap(),
                        );
                    }
                    ui.label(
                        RichText::new("Run these on the PC that has the phone attached (or press the buttons below to call the gateway phone plugin).")
                            .small()
                            .color(sub),
                    );
                });
            }
            // ── connection status ──
            let (gw_col, gw_text) = match self.conn {
                Conn::On => (
                    Color32::from_rgb(63, 185, 80),
                    format!("Connected — {}", self.settings.base_url),
                ),
                Conn::Connecting => (Color32::from_rgb(210, 153, 34), "Connecting…".into()),
                Conn::Off => (
                    Color32::from_rgb(248, 81, 73),
                    "Not connected — open Settings and connect to the gateway".into(),
                ),
            };
            let (dev_col, dev_text) = match &self.phone.dev {
                Some(d) => match d.selected(&self.phone.serial) {
                    Some(dev) if dev.usable() => {
                        (Color32::from_rgb(63, 185, 80), format!("Phone link: {}", dev.label()))
                    }
                    Some(dev) => (
                        Color32::from_rgb(210, 153, 34),
                        format!("Phone link: {} — {}", dev.label(), dev.state),
                    ),
                    None if d.devices.is_empty() => (
                        Color32::from_rgb(248, 81, 73),
                        "Phone link: no phone connected".into(),
                    ),
                    None => (
                        Color32::from_rgb(248, 81, 73),
                        "Phone link: no usable phone (check the USB debugging prompt)".into(),
                    ),
                },
                None => (
                    Color32::from_rgb(210, 153, 34),
                    if self.phone.dev_err.is_empty() {
                        "Phone link: reading device state…".into()
                    } else {
                        "Phone link: unavailable (see below)".into()
                    },
                ),
            };
            card(ui, card_bg, border, |ui| {
                heading(ui, fg, "Connection", wide);
                kv_dot(ui, "Gateway", &gw_text, gw_col, fg, sub);
                kv_dot(ui, "Phone", &dev_text, dev_col, fg, sub);
                kv(ui, "Target app", DEFAULT_APP, sub, fg);
                kv(ui, "Gateway reverse port", DEFAULT_PORT, sub, fg);
                if !ready {
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(
                                "Not connected to the gateway. On Android this screen drives the phone attached to the PC through the gateway (phone plugin) — connect first, then tap Refresh.",
                            )
                            .color(Color32::from_rgb(210, 153, 34)),
                        )
                        .wrap(),
                    );
                }
            });

            // ── devices ──
            card(ui, card_bg, border, |ui| {
                ui.horizontal_wrapped(|ui| {
                    heading(ui, fg, "Devices", wide);
                    if action_btn(ui, "Refresh", phone, true, accent, card_bg, busy || !ready) {
                        self.phone_refresh_devices();
                    }
                });
                if !self.phone.dev_err.is_empty() {
                    ui.add(
                        egui::Label::new(RichText::new(&self.phone.dev_err).color(Color32::from_rgb(248, 81, 73)))
                            .wrap(),
                    );
                }
                match &self.phone.dev {
                    None => {
                        if self.phone.dev_err.is_empty() {
                            ui.label(RichText::new("Reading adb devices…").small().color(sub));
                        }
                    }
                    Some(list) if list.devices.is_empty() => {
                        ui.add(
                            egui::Label::new(
                                RichText::new(
                                    "No phone connected. Plug in the phone over USB with Developer options → USB debugging enabled and tap Allow on the phone, then Refresh. Or use Wireless debugging → Pair device with pairing code (fields below).",
                                )
                                .color(fg),
                            )
                            .wrap(),
                        );
                    }
                    Some(list) => {
                        let selected = self.phone.serial.clone();
                        let default_serial = list.default.clone().or_else(|| list.default_dev().map(|d| d.serial.clone()));
                        for dev in &list.devices {
                            let is_sel = if selected.trim().is_empty() {
                                default_serial.as_deref() == Some(dev.serial.as_str())
                            } else {
                                selected.trim() == dev.serial
                            };
                            let state_col = if dev.usable() {
                                Color32::from_rgb(63, 185, 80)
                            } else if dev.state == "unauthorized" {
                                Color32::from_rgb(210, 153, 34)
                            } else {
                                Color32::from_rgb(248, 81, 73)
                            };
                            let star = if default_serial.as_deref() == Some(dev.serial.as_str()) { "*" } else { " " };
                            let label = format!("{star} {}  [{}]", dev.label(), dev.state);
                            if chip_btn(ui, &label, phone, is_sel, accent, card_bg, border, fg) {
                                self.phone.serial = if dev.serial == selected { String::new() } else { dev.serial.clone() };
                            }
                            if !dev.usable() {
                                ui.label(
                                    RichText::new(if dev.state == "unauthorized" {
                                        "  Unauthorized: accept the USB debugging prompt on the phone."
                                    } else {
                                        "  Not ready: reconnect USB or re-enable Wireless debugging."
                                    })
                                    .small()
                                    .color(state_col),
                                );
                            }
                        }
                        if !list.adb.is_empty() {
                            ui.label(RichText::new(format!("adb: {}", list.adb)).small().color(sub));
                        }
                        ui.label(
                            RichText::new("Tap a device to pin it for launch/mirror; tap again to use the default (*).")
                                .small()
                                .color(sub),
                        );
                    }
                }
            });

            // ── launch / mirror ──
            let can_device = ready && dev_ready && !busy;
            card(ui, card_bg, border, |ui| {
                heading(ui, fg, "Hermes app & mirror", wide);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("App").small().color(sub));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.phone.app)
                            .desired_width(if wide { 260.0 } else { 190.0 })
                            .hint_text(DEFAULT_APP),
                    );
                });
                ui.horizontal_wrapped(|ui| {
                    if action_btn(ui, "Launch Hermes + mirror", phone, true, accent, card_bg, !can_device) {
                        self.phone_run(Op::Launch);
                    }
                    if action_btn(ui, "Launch app only", phone, false, accent, card_bg, !can_device) {
                        self.phone_run(Op::LaunchOnly);
                    }
                    if action_btn(ui, "Mirror with scrcpy", phone, false, accent, card_bg, !can_device) {
                        self.phone_run(Op::Mirror);
                    }
                });
                if !ready {
                    ui.label(
                        RichText::new("Not connected to the gateway — launch/mirror run on the PC through it.")
                            .small()
                            .color(Color32::from_rgb(210, 153, 34)),
                    );
                } else if !dev_ready {
                    ui.label(
                        RichText::new("No usable phone attached — connect one first, then launch or mirror.")
                            .small()
                            .color(Color32::from_rgb(210, 153, 34)),
                    );
                } else {
                    ui.label(
                        RichText::new(
                            "Launch sets adb reverse tcp:9120 (USB gateway fallback), starts the app and opens scrcpy. scrcpy 2+ in ~/.local/opt/scrcpy (apt 1.25 breaks on Android 17).",
                        )
                        .small()
                        .color(sub),
                    );
                }
                if phone {
                    ui.label(
                        RichText::new(
                            "On Android this runs on the PC through the gateway phone plugin (spawns scrcpy detached).",
                        )
                        .small()
                        .color(sub),
                    );
                }
            });

            // ── wireless pairing + reverse ──
            card(ui, card_bg, border, |ui| {
                heading(ui, fg, "Wireless debugging & gateway link", wide);
                if phone {
                    ui.add(
                        egui::Label::new(
                            RichText::new(
                                "On the phone itself adb is not available inside this app; pairing and reverse run on your PC via the gateway. Use the address, pairing code and connect port shown on the Android device's Wireless debugging screen.",
                            )
                            .small()
                            .color(sub),
                        )
                        .wrap(),
                    );
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Pair address").small().color(sub));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.phone.pair_addr)
                            .desired_width(if wide { 170.0 } else { 140.0 })
                            .hint_text("ip:pair-port"),
                    );
                    ui.label(RichText::new("Code").small().color(sub));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.phone.pair_code)
                            .desired_width(70.0)
                            .hint_text("6 digits"),
                    );
                    ui.label(RichText::new("Connect").small().color(sub));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.phone.pair_connect)
                            .desired_width(if wide { 170.0 } else { 140.0 })
                            .hint_text("ip:connect-port"),
                    );
                    if action_btn(ui, "Pair wireless", phone, false, accent, card_bg, !ready || busy) {
                        self.phone_run(Op::WirelessPair);
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    if action_btn(ui, "Reverse tcp:9120", phone, false, accent, card_bg, !can_device) {
                        self.phone_run(Op::Reverse);
                    }
                    if action_btn(ui, "List reverse rules", phone, false, accent, card_bg, !can_device) {
                        self.phone_run(Op::ReverseList);
                    }
                });
                ui.label(
                    RichText::new("On the phone: Settings → Developer options → Wireless debugging → Pair device with pairing code.")
                        .small()
                        .color(sub),
                );
            });

            // ── screenshot / logcat ──
            card(ui, card_bg, border, |ui| {
                heading(ui, fg, "Screenshot & logcat", wide);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("PNG out").small().color(sub));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.phone.shot_out)
                            .desired_width(if wide { 260.0 } else { 190.0 })
                            .hint_text("~/phone.png"),
                    );
                    if action_btn(ui, "Screenshot", phone, false, accent, card_bg, !can_device) {
                        self.phone_run(Op::Screenshot);
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Lines").small().color(sub));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.phone.log_lines)
                            .desired_width(64.0)
                            .hint_text("200"),
                    );
                    ui.label(RichText::new("Tag").small().color(sub));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.phone.log_tag)
                            .desired_width(120.0)
                            .hint_text("Hermes"),
                    );
                    if action_btn(ui, "Dump logcat", phone, false, accent, card_bg, !can_device) {
                        self.phone_run(Op::Logcat);
                    }
                });
                if let Some(tex) = &self.phone.shot_tex {
                    let sz = tex.resolution_vec2();
                    let max_w = ui.available_width().min(if wide { 520.0 } else { 300.0 });
                    let scale = (max_w / sz.x.max(1.0)).min(1.0);
                    let draw = egui::vec2((sz.x * scale).max(1.0), (sz.y * scale).max(1.0));
                    ui.add_space(4.0);
                    ui.add(
                        egui::Image::new(egui::load::SizedTexture::new(tex.id(), draw))
                            .fit_to_exact_size(draw),
                    );
                    ui.label(RichText::new("Screenshot preview").small().color(sub));
                } else if !self.phone.shot_preview_err.is_empty() {
                    ui.label(
                        RichText::new(&self.phone.shot_preview_err).small().color(sub),
                    );
                } else if phone {
                    ui.label(
                        RichText::new(
                            "Screenshot is saved on the PC; the preview shows in the desktop app.",
                        )
                        .small()
                        .color(sub),
                    );
                }
            });

            // ── install APK ──
            card(ui, card_bg, border, |ui| {
                heading(ui, fg, "Install APK", wide);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("APK path").small().color(sub));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.phone.apk)
                            .desired_width(if wide { 340.0 } else { 210.0 })
                            .hint_text(if phone { "/path/on/the/PC/app.apk" } else { "~/path/app.apk" }),
                    );
                    if action_btn(ui, "Install APK", phone, false, accent, card_bg, !can_device) {
                        self.phone_run(Op::InstallApk);
                    }
                });
                ui.label(RichText::new("adb install -r on the selected phone.").small().color(sub));
            });

            // ── result ──
            if !self.phone.error.is_empty() {
                card_bg_colored(ui, Color32::from_rgb(58, 26, 30), border, |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(&self.phone.error).color(Color32::from_rgb(248, 81, 73)))
                            .wrap(),
                    );
                });
            }
            if !self.phone.info.is_empty() {
                card_bg_colored(ui, Color32::from_rgb(24, 46, 32), border, |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(&self.phone.info).color(Color32::from_rgb(126, 211, 133)))
                            .wrap(),
                    );
                });
            }
            if !self.phone.output.is_empty() {
                card(ui, card_bg, border, |ui| {
                    heading(ui, fg, &format!("Output: {}", self.phone.output_title), wide);
                    egui::ScrollArea::both().id_salt("phone-output").max_height(240.0).show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&self.phone.output)
                                    .monospace()
                                    .size(12.5)
                                    .color(fg),
                            )
                            .wrap(),
                        );
                    });
                });
            }
            ui.add_space(8.0);
        });
    }
}

// ── small UI helpers (same look as the Platform Dev screen) ─────────────────────────────────

fn card(ui: &mut egui::Ui, bg: Color32, border: Color32, add: impl FnOnce(&mut egui::Ui)) {
    card_bg_colored(ui, bg, border, add);
    ui.add_space(6.0);
}

fn card_bg_colored(
    ui: &mut egui::Ui,
    bg: Color32,
    border: Color32,
    add: impl FnOnce(&mut egui::Ui),
) {
    egui::Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0, border))
        .corner_radius(12)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

fn heading(ui: &mut egui::Ui, fg: Color32, text: &str, wide: bool) {
    ui.label(
        RichText::new(text)
            .strong()
            .size(if wide { 16.0 } else { 18.0 })
            .color(fg),
    );
}

fn kv(ui: &mut egui::Ui, k: &str, v: &str, sub: Color32, fg: Color32) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(format!("{k}:")).small().color(sub));
        ui.label(RichText::new(v).color(fg));
    });
}

fn kv_dot(ui: &mut egui::Ui, k: &str, v: &str, dot: Color32, fg: Color32, sub: Color32) {
    ui.horizontal_wrapped(|ui| {
        let (r, p) = ui.allocate_painter(egui::vec2(10.0, 16.0), Sense::hover());
        p.circle_filled(r.rect.center(), 4.0, dot);
        ui.label(RichText::new(format!("{k}:")).small().color(sub));
        ui.label(RichText::new(v).color(fg));
    });
}

fn action_btn(
    ui: &mut egui::Ui,
    label: &str,
    phone: bool,
    primary: bool,
    accent: Color32,
    card_bg: Color32,
    disabled: bool,
) -> bool {
    let fill = if primary { accent } else { card_bg };
    let text = RichText::new(label)
        .size(if phone { 16.0 } else { 14.0 })
        .color(Color32::WHITE);
    let b = egui::Button::new(text)
        .fill(fill)
        .stroke(Stroke::new(
            1.0,
            if primary {
                accent
            } else {
                Color32::from_gray(58)
            },
        ))
        .corner_radius(if phone { 18 } else { 8 })
        .min_size(egui::vec2(0.0, if phone { 42.0 } else { 30.0 }));
    ui.add_enabled(!disabled, b).clicked()
}

#[allow(clippy::too_many_arguments)]
fn chip_btn(
    ui: &mut egui::Ui,
    label: &str,
    phone: bool,
    selected: bool,
    accent: Color32,
    card_bg: Color32,
    border: Color32,
    fg: Color32,
) -> bool {
    let fill = if selected { accent } else { card_bg };
    let b = egui::Button::new(
        RichText::new(label)
            .size(if phone { 15.0 } else { 13.0 })
            .color(fg),
    )
    .fill(fill)
    .stroke(Stroke::new(1.0, if selected { accent } else { border }))
    .corner_radius(if phone { 16 } else { 8 })
    .min_size(egui::vec2(0.0, if phone { 40.0 } else { 28.0 }));
    ui.add(b).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_json_parses_and_selects_default() {
        let v = json!({
            "adb": "/home/x/Android/Sdk/platform-tools/adb",
            "default": "R5CY",
            "devices": [
                {"serial": "192.0.2.10:5555", "state": "device", "model": "SM_S938W"},
                {"serial": "R5CY", "state": "device", "model": "Pixel_8", "product": "shiba"}
            ]
        });
        let list = parse_devices(&v);
        assert_eq!(list.devices.len(), 2);
        assert_eq!(list.default.as_deref(), Some("R5CY"));
        assert!(list.adb.ends_with("adb"));
        assert_eq!(list.default_dev().unwrap().serial, "R5CY");
        assert_eq!(list.selected("").unwrap().serial, "R5CY");
        assert_eq!(
            list.selected("192.0.2.10:5555").unwrap().serial,
            "192.0.2.10:5555"
        );
        assert_eq!(list.selected("missing").unwrap().serial, "R5CY");
    }

    #[test]
    fn devices_parsing_handles_empty_and_unusable() {
        let list = parse_devices(&json!({"devices": []}));
        assert!(list.devices.is_empty());
        assert!(list.default_dev().is_none());

        let v = json!({"devices": [
            {"serial": "A", "state": "unauthorized", "model": "Pixel_7"},
            {"serial": "B", "state": "device", "model": "Pixel_8"}
        ]});
        let list = parse_devices(&v);
        assert_eq!(list.default_dev().unwrap().serial, "B");

        let v = json!({"devices": [{"serial": "A", "state": "unauthorized"}]});
        let list = parse_devices(&v);
        assert!(list.default_dev().is_none());
        assert_eq!(list.devices[0].label(), "A");

        assert!(parse_devices_text("not json").is_err());
        let ok = parse_devices_text(
            r#"{"adb":"/usr/bin/adb","devices":[{"serial":"S","state":"device"}],"default":"S"}"#,
        )
        .unwrap();
        assert_eq!(ok.selected("").unwrap().serial, "S");
    }

    fn sv(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn argv_builders_are_fixed() {
        assert_eq!(devices_argv(), sv(&["phone", "devices", "--json"]));
        assert_eq!(
            launch_argv("ai.hermes.mobile", "R5CY", true),
            sv(&[
                "phone",
                "launch",
                "--app",
                "ai.hermes.mobile",
                "--serial",
                "R5CY"
            ])
        );
        let only = launch_argv("", "", false);
        assert_eq!(
            only[0..3],
            [
                "phone".to_string(),
                "launch".to_string(),
                "--app".to_string()
            ]
        );
        assert_eq!(only[3], DEFAULT_APP);
        assert!(only.contains(&"--no-mirror".to_string()));
        assert!(!only.contains(&"--serial".to_string()));
        assert_eq!(
            mirror_argv("S1"),
            sv(&["phone", "mirror", "--serial", "S1"])
        );
        assert_eq!(
            reverse_argv("S1", 9120, true),
            sv(&["phone", "reverse", "--port", "9120", "--serial", "S1", "--list"])
        );
        let shot = screenshot_argv("", "");
        assert_eq!(
            shot[0..3],
            [
                "phone".to_string(),
                "screenshot".to_string(),
                "--out".to_string()
            ]
        );
        assert_eq!(shot[3], "~/phone.png");
        let log = logcat_argv("S1", "abc", "Hermes");
        assert!(log.contains(&"--lines".to_string()));
        assert!(log.contains(&"200".to_string()));
        assert!(log.contains(&"--tag".to_string()));
        let pair = wireless_pair_argv(" 192.0.2.5:37000 ", "123456", "");
        assert_eq!(&pair[2], "192.0.2.5:37000");
        assert!(!pair.contains(&"--connect".to_string()));
        assert!(wireless_pair_argv("a:1", "123456", "a:2").contains(&"--connect".to_string()));
        let apk = install_apk_argv("/tmp/app.apk", "S1");
        assert_eq!(
            apk[0..3],
            [
                "phone".to_string(),
                "install-apk".to_string(),
                "/tmp/app.apk".to_string()
            ]
        );
    }

    #[test]
    fn plugin_paths_and_bodies() {
        assert_eq!(plugin_path(Op::Devices), "/api/plugins/phone/devices");
        assert_eq!(plugin_path(Op::Launch), "/api/plugins/phone/launch");
        assert_eq!(plugin_path(Op::Mirror), "/api/plugins/phone/mirror");
        assert_eq!(plugin_path(Op::ReverseList), "/api/plugins/phone/reverse");
        assert_eq!(
            plugin_path(Op::WirelessPair),
            "/api/plugins/phone/wireless-pair"
        );
        assert_eq!(
            plugin_path(Op::InstallApk),
            "/api/plugins/phone/install-apk"
        );

        let mut s = State {
            serial: " S1 ".into(),
            ..State::default()
        };
        let b = plugin_body(Op::LaunchOnly, &s);
        assert_eq!(b["serial"], "S1");
        assert_eq!(b["app"], DEFAULT_APP);
        assert_eq!(b["no_mirror"], true);
        let b = plugin_body(Op::Launch, &s);
        assert!(b.get("no_mirror").is_none());

        s.shot_out = "".into();
        assert_eq!(plugin_body(Op::Screenshot, &s)["out"], "~/phone.png");
        s.log_lines = "".into();
        assert_eq!(plugin_body(Op::Logcat, &s)["lines"], 200);
        assert_eq!(plugin_body(Op::ReverseList, &s)["list"], true);

        s.pair_addr = "a:1".into();
        s.pair_code = "123456".into();
        s.pair_connect = "".into();
        let b = plugin_body(Op::WirelessPair, &s);
        assert_eq!(b["address"], "a:1");
        assert_eq!(b["code"], "123456");
        assert!(b.get("connect").is_none());
        s.apk = "/tmp/a.apk".into();
        assert_eq!(plugin_body(Op::InstallApk, &s)["apk"], "/tmp/a.apk");
        assert_eq!(plugin_body(Op::Devices, &s), json!({"serial": "S1"}));
    }

    #[test]
    fn shell_command_quotes_and_prefers_local_bin() {
        let cmd = pc_command(&[
            "phone".into(),
            "wireless-pair".into(),
            "a b;rm".into(),
            "123".into(),
        ]);
        assert!(cmd.contains("$HOME/.local/bin/platform-dev"));
        assert!(cmd.contains("'a b;rm'"));
        assert!(cmd.contains("2>&1"));
        assert_eq!(shell_arg("~/phone.png"), "\"$HOME\"/'phone.png'");
        assert_eq!(shell_arg("/tmp/a.png"), "/tmp/a.png");
        assert_eq!(shell_arg("a'b"), "'a'\\''b'");
    }

    #[test]
    fn plugin_reply_shapes() {
        // Spawn reply.
        let r = HermesApp::plugin_reply(
            Op::Launch,
            &json!({"ok": true, "started": true, "pid": 42, "argv": ["platform-dev", "phone", "launch"]}),
        )
        .unwrap();
        assert_eq!(r.0, 0);
        assert!(r.1.contains("pid 42"));
        // Quick command reply.
        let r = HermesApp::plugin_reply(
            Op::ReverseList,
            &json!({"ok": true, "exit_code": 0, "stdout": "UsbFfs tcp:9120", "stderr": ""}),
        )
        .unwrap();
        assert_eq!((r.0, r.1.as_str()), (0, "UsbFfs tcp:9120"));
        // Run failure with exit code.
        let r = HermesApp::plugin_reply(
            Op::Screenshot,
            &json!({"ok": false, "exit_code": 1, "stdout": "", "stderr": "adb not found"}),
        )
        .unwrap();
        assert_eq!(r.0, 1);
        assert!(combined_failure(Op::Screenshot, r.0, &r.1, &r.2).contains("platform-tools"));
        // HTTP-style detail.
        let e = HermesApp::plugin_reply(
            Op::Mirror,
            &json!({"ok": false, "detail": "platform-dev missing"}),
        )
        .unwrap_err();
        assert_eq!(e, "platform-dev missing");
    }

    #[test]
    fn android_instructions_and_screenshot_paths() {
        let home = std::path::Path::new("/home/x");
        assert_eq!(
            expand_tilde("~/phone.png", Some(home)),
            std::path::PathBuf::from("/home/x/phone.png")
        );
        assert_eq!(
            expand_tilde("~", Some(home)),
            std::path::PathBuf::from("/home/x")
        );
        assert_eq!(
            expand_tilde("/tmp/shot.png", Some(home)),
            std::path::PathBuf::from("/tmp/shot.png")
        );
        assert_eq!(
            expand_tilde(" ~/a/b.png ", None),
            std::path::PathBuf::from("~/a/b.png")
        );

        let cmds = gateway_mirror_commands("R5CY");
        assert_eq!(
            cmds[0],
            "platform-dev phone launch --app ai.hermes.mobile --serial R5CY"
        );
        assert_eq!(cmds[1], "platform-dev phone mirror --serial R5CY");
        assert_eq!(
            cmds[2],
            "platform-dev phone reverse --port 9120 --serial R5CY"
        );
        let bare = gateway_mirror_commands("  ");
        assert_eq!(bare[0], "platform-dev phone launch --app ai.hermes.mobile");
        assert_eq!(bare[1], "platform-dev phone mirror");
        assert!(!bare[2].contains("--serial"));
        let steps = android_mirror_steps();
        assert_eq!(steps.len(), 5);
        assert!(steps.iter().any(|s| s.contains("Wireless debugging")));
        assert!(steps.iter().any(|s| s.contains("Install APK")));

        // Local CLI args expand ~ (platform-dev does not when spawned without a shell).
        assert_eq!(
            expand_local_argv(
                vec![
                    "phone".into(),
                    "screenshot".into(),
                    "--out".into(),
                    "~/phone.png".into(),
                    "/abs/a.apk".into(),
                ],
                Some(home)
            ),
            vec![
                "phone".to_string(),
                "screenshot".to_string(),
                "--out".to_string(),
                "/home/x/phone.png".to_string(),
                "/abs/a.apk".to_string(),
            ]
        );

        // A valid PNG decodes into a texture; garbage is rejected with a message.
        let ctx = egui::Context::default();
        let png = avatars::png("phone-shot", 16).expect("png");
        let tex = shot_texture(&ctx, &png).expect("texture");
        assert_eq!(tex.resolution_vec2(), egui::vec2(64.0, 64.0));
        assert!(shot_texture(&ctx, b"not a png").is_err());
    }

    #[test]
    fn friendly_errors_point_at_the_fix() {
        assert!(friendly("adb not found (looked in ...)").contains("platform-tools"));
        assert!(friendly("scrcpy not found").contains("scrcpy 2+"));
        assert!(friendly("platform-dev is not installed on this machine")
            .contains("Install platform-dev-rs"));
        assert!(
            friendly("no usable phone attached (state must be `device`)").contains("USB debugging")
        );
        let fail = combined_failure(Op::Logcat, 1, "", "adb: device offline");
        assert!(fail.contains("Logcat failed (exit 1)"));
        assert!(fail.contains("device offline"));
    }
}
