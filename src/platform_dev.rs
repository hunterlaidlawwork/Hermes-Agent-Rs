//! Platform Dev screen — integrates `platform-dev-rs` (binary `platform-dev`):
//! doctor/targets for Android, Apple (iOS/macOS), Windows and Linux; Android AVD/adb/NDK,
//! Apple simctl/scaffold (honest exit 3 off macOS), Windows GNU/Wine, Linux QEMU/KVM VM,
//! and the four bundled skills (`skill print <platform>`).
//!
//! Desktop: runs `platform-dev` locally on a background thread (std::process::Command, fixed argv).
//! Phone: runs the same argv on the PC through gateway `shell.exec` on `self.util_sid` (30 s hard
//! timeout, 4000-char stdout tail) — quick JSON commands only; boot/build/run are desktop or
//! --dry-run. Skill text is written to a PC file and pulled back in base64 line chunks.
use super::*;

use serde_json::Value;

const BIN: &str = "platform-dev";
const PHONE_NOTE: &str = "Runs platform-dev on the PC through the gateway shell: 30 s limit. Boot, build and VM run stay on the desktop (or use --dry-run).";
const CHUNK_LINES: usize = 45; // 45 * 77 = 3465 chars, under shell.exec's 4000-char stdout tail
const MAX_PHONE_SKILL: usize = 200_000;
const MAC_HINT: &str = "Build and run on a Mac or a macOS CI runner (macos-latest).";

const RED: Color32 = Color32::from_rgb(248, 81, 73);

/// Background result of a local `platform-dev` run: exit code, stdout, stderr.
type LocalRx = Option<(Want, Receiver<Result<(i32, String, String), String>>)>;
const BLUE: Color32 = Color32::from_rgb(88, 166, 255);
const GREEN: Color32 = Color32::from_rgb(63, 185, 80);

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Tab {
    #[default]
    Status,
    Android,
    Apple,
    Windows,
    Linux,
    Skills,
}

impl Tab {
    fn label(self) -> &'static str {
        match self {
            Tab::Status => "Status",
            Tab::Android => "Android",
            Tab::Apple => "Apple",
            Tab::Windows => "Windows",
            Tab::Linux => "Linux",
            Tab::Skills => "Skills",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Want {
    Doctor,
    Targets,
    Avds,
    Devices,
    NdkEnv,
    Boot,
    Install,
    Logcat,
    Shot,
    AppleCheck,
    SimList,
    SimBoot,
    SimShot,
    SimInstall,
    SimLaunch,
    Scaffold,
    SetupGnu,
    SetupInstall,
    Cross,
    RunWine,
    VmList,
    VmCheck,
    VmCreate,
    VmRun,
    SkillList,
    SkillPrint,
}

/// Phone state machine for chunked PC file reads (skill text).
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum PcStep {
    #[default]
    Idle,
    Starting,
    Reading,
    ErrRead,
}

#[derive(Default)]
struct PcJob {
    step: PcStep,
    /// File name under `~/.cache/platform-dev/` on the PC.
    job: String,
    size: usize,
    total: usize,
    line: usize,
    b64: String,
    code: i64,
    title: String,
}

#[derive(Default)]
pub(crate) struct State {
    init: bool,
    tab: Tab,
    // fetched JSON
    doctor: Option<Value>,
    targets: Option<Value>,
    avds: Option<Value>,
    devices: Option<Value>,
    ndk: Option<Value>,
    apple: Option<Value>,
    sim_list: Option<Value>,
    win: Option<Value>,
    vm: Option<Value>,
    linux_check: Option<Value>,
    skill_list: Option<Value>,
    // text fields
    avd: String,
    serial: String,
    apk: String,
    app: String,
    udid: String,
    bundle: String,
    dir: String,
    exe: String,
    iso: String,
    vm_name: String,
    scaffold_kind: String,
    scaffold_name: String,
    scaffold_out: String,
    skill_platform: String,
    // last result
    output: String,
    output_title: String,
    output_skill: bool,
    info: String,
    error: String,
    // async: local process (want, receiver of (exit code, stdout, stderr))
    local_rx: LocalRx,
    // async: phone shell.exec (want, answer)
    sh_rx: Option<(Want, Answer)>,
    pc: PcJob,
    chain_targets: bool,
    busy: bool,
    started: Option<Instant>,
}

// ── pure helpers ─────────────────────────────────────────────────────────────────────────────

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max).collect();
        t.push('…');
        t
    }
}

/// POSIX single-quote a string so the shell treats it as one literal word.
fn shell_sq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Quote a path for the PC's shell, letting a leading `~` expand through `$HOME`.
fn phone_path(p: &str) -> String {
    let p = p.trim();
    if p == "~" {
        return "\"$HOME\"".to_string();
    }
    if let Some(rest) = p.strip_prefix("~/") {
        return format!("\"$HOME\"/{}", shell_sq(rest));
    }
    shell_sq(p)
}

fn expand_tilde_with(p: &str, home: &str) -> String {
    let p = p.trim();
    if p == "~" {
        return home.to_string();
    }
    if let Some(rest) = p.strip_prefix("~/") {
        return format!("{home}/{rest}");
    }
    p.to_string()
}

fn expand_tilde(p: &str) -> String {
    match home_dir() {
        Some(h) => expand_tilde_with(p, &h.to_string_lossy()),
        None => p.trim().to_string(),
    }
}

/// Desktop argv tokens: expand a leading `~` (Command does not go through a shell).
fn expand_tilde_tokens(argv: Vec<String>) -> Vec<String> {
    argv.into_iter()
        .map(|t| {
            if t.starts_with('~') {
                expand_tilde(&t)
            } else {
                t
            }
        })
        .collect()
}

/// Quote one argv token for the PC's shell; bare when it is plainly safe.
fn phone_arg(t: &str) -> String {
    let t = t.trim();
    if t.is_empty() {
        return "''".to_string();
    }
    if t.starts_with('~') {
        return phone_path(t);
    }
    if t.chars().all(|c| {
        c.is_ascii_alphanumeric()
            || matches!(c, '-' | '_' | '.' | '/' | '=' | ':' | ',' | '+' | '@')
    }) {
        return t.to_string();
    }
    shell_sq(t)
}

fn join_phone_args(args: &[String]) -> String {
    args.iter()
        .map(|a| phone_arg(a))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Phone wrapper: prefer the installed binary, fall back to PATH, merge stderr into stdout.
/// Exit code of the whole line is the exit code of the last command (`"$P" ... 2>&1`).
fn phone_cmd(args: &str) -> String {
    format!(
        "if [ -x \"$HOME/.local/bin/platform-dev\" ]; then P=\"$HOME/.local/bin/platform-dev\"; else P=platform-dev; fi; \"$P\" {args} 2>&1"
    )
}

fn phone_skill_start_cmd(job: &str, platform: &str) -> String {
    format!(
        "D=\"$HOME/.cache/platform-dev\"; mkdir -p \"$D\"; if [ -x \"$HOME/.local/bin/platform-dev\" ]; then P=\"$HOME/.local/bin/platform-dev\"; else P=platform-dev; fi; \"$P\" skill print {p} > \"$D/{job}\" 2> \"$D/{job}.err\"; echo \"EXIT=$?\"; wc -c < \"$D/{job}\" 2>/dev/null || echo 0",
        p = phone_arg(platform)
    )
}

fn skill_chunk_cmd(job: &str, from: usize, to: usize) -> String {
    format!("base64 \"$HOME/.cache/platform-dev/{job}\" | sed -n '{from},{to}p'")
}

fn skill_err_cmd(job: &str) -> String {
    format!("tail -c 350 \"$HOME/.cache/platform-dev/{job}.err\" 2>/dev/null || true")
}

/// Parse the `EXIT=<n>` / `<bytes>` lines the phone start command prints.
fn parse_start(stdout: &str) -> (i64, usize) {
    let mut code = -1i64;
    let mut size = 0usize;
    for line in stdout.lines().map(str::trim) {
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("EXIT=") {
            code = rest.trim().parse().unwrap_or(-1);
        } else if let Ok(n) = line.parse::<usize>() {
            size = n;
        }
    }
    (code, size)
}

/// Number of 76-char lines GNU `base64` writes for `bytes` input bytes.
fn b64_lines(bytes: usize) -> usize {
    let b64 = bytes.div_ceil(3) * 4;
    b64.div_ceil(76).max(1)
}

fn b64_decode(s: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u32;
    for b in s.bytes() {
        if b.is_ascii_whitespace() || b == b'=' {
            continue;
        }
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err(format!("unexpected base64 byte {b}")),
        };
        buf = (buf << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

fn missing_bin_msg() -> &'static str {
    "platform-dev is not installed on the PC (~/.local/bin/platform-dev); run platform-dev-rs/install.sh there"
}

fn host_fact_code(code: i32) -> bool {
    code == 3
}

// ── argv builders (fixed argv; tests assert exact tokens) ────────────────────────────────────

fn doctor_argv() -> Vec<String> {
    vec!["doctor".into(), "--json".into()]
}

fn targets_argv() -> Vec<String> {
    vec!["targets".into(), "--json".into()]
}

fn skill_list_argv() -> Vec<String> {
    vec!["skill".into(), "list".into(), "--json".into()]
}

fn skill_argv(p: &str) -> Vec<String> {
    vec!["skill".into(), "print".into(), p.trim().to_string()]
}

fn skill_cmd(p: &str) -> String {
    format!("skill print {}", p.trim())
}

fn android_avds_argv() -> Vec<String> {
    vec!["android".into(), "list-avds".into(), "--json".into()]
}

fn android_devices_argv() -> Vec<String> {
    vec!["android".into(), "devices".into(), "--json".into()]
}

fn android_ndk_argv() -> Vec<String> {
    vec!["android".into(), "ndk-env".into(), "--json".into()]
}

fn android_boot_argv(avd: &str, dry_run: bool) -> Vec<String> {
    let mut v = vec!["android".into(), "boot".into(), avd.trim().to_string()];
    if dry_run {
        v.extend(["--headless".into(), "--dry-run".into()]);
    } else {
        v.extend(["--headless".into(), "--wait".into(), "180".into()]);
    }
    v
}

fn android_install_argv(apk: &str, serial: &str) -> Vec<String> {
    let mut v = vec!["android".into(), "install".into(), apk.trim().to_string()];
    if !serial.trim().is_empty() {
        v.extend(["--serial".into(), serial.trim().to_string()]);
    }
    v
}

fn android_logcat_argv(serial: &str) -> Vec<String> {
    let mut v = vec![
        "android".into(),
        "logcat".into(),
        "--lines".into(),
        "80".into(),
    ];
    if !serial.trim().is_empty() {
        v.extend(["--serial".into(), serial.trim().to_string()]);
    }
    v
}

fn android_shot_argv(out: &str, serial: &str) -> Vec<String> {
    let mut v = vec![
        "android".into(),
        "shot".into(),
        "--out".into(),
        out.trim().to_string(),
    ];
    if !serial.trim().is_empty() {
        v.extend(["--serial".into(), serial.trim().to_string()]);
    }
    v
}

fn apple_check_argv() -> Vec<String> {
    vec!["apple".into(), "check".into(), "--json".into()]
}

fn apple_sim_list_argv() -> Vec<String> {
    vec!["apple".into(), "sim".into(), "list".into(), "--json".into()]
}

fn apple_sim_boot_argv(udid: &str) -> Vec<String> {
    vec![
        "apple".into(),
        "sim".into(),
        "boot".into(),
        udid.trim().to_string(),
        "--wait".into(),
    ]
}

fn apple_sim_shot_argv(out: &str, udid: &str) -> Vec<String> {
    let mut v = vec![
        "apple".into(),
        "sim".into(),
        "screenshot".into(),
        out.trim().to_string(),
    ];
    if !udid.trim().is_empty() {
        v.extend(["--udid".into(), udid.trim().to_string()]);
    }
    v
}

fn apple_sim_install_argv(app: &str, udid: &str) -> Vec<String> {
    let mut v = vec![
        "apple".into(),
        "sim".into(),
        "install".into(),
        app.trim().to_string(),
    ];
    if !udid.trim().is_empty() {
        v.extend(["--udid".into(), udid.trim().to_string()]);
    }
    v
}

fn apple_sim_launch_argv(bundle: &str, udid: &str) -> Vec<String> {
    let mut v = vec![
        "apple".into(),
        "sim".into(),
        "launch".into(),
        bundle.trim().to_string(),
    ];
    if !udid.trim().is_empty() {
        v.extend(["--udid".into(), udid.trim().to_string()]);
    }
    v
}

fn apple_scaffold_argv(kind: &str, name: &str, out: &str) -> Vec<String> {
    vec![
        "apple".into(),
        "scaffold".into(),
        kind.trim().to_string(),
        name.trim().to_string(),
        "--out".into(),
        out.trim().to_string(),
    ]
}

fn windows_setup_argv(install: bool) -> Vec<String> {
    if install {
        vec!["windows".into(), "setup-gnu".into(), "--install".into()]
    } else {
        vec!["windows".into(), "setup-gnu".into(), "--json".into()]
    }
}

fn windows_cross_argv(dir: &str) -> Vec<String> {
    let mut v = vec!["windows".into(), "cross".into()];
    if !dir.trim().is_empty() {
        v.extend(["--dir".into(), dir.trim().to_string()]);
    }
    v.extend(["--release".into(), "--dry-run".into()]);
    v
}

fn windows_wine_argv(exe: &str) -> Vec<String> {
    vec![
        "windows".into(),
        "run-wine".into(),
        exe.trim().to_string(),
        "--dry-run".into(),
    ]
}

fn linux_vm_list_argv() -> Vec<String> {
    vec!["linux".into(), "vm".into(), "list".into(), "--json".into()]
}

fn linux_vm_check_argv() -> Vec<String> {
    vec!["linux".into(), "vm".into(), "check".into(), "--json".into()]
}

fn linux_vm_create_argv(name: &str, iso: &str) -> Vec<String> {
    vec![
        "linux".into(),
        "vm".into(),
        "create".into(),
        "--name".into(),
        name.trim().to_string(),
        "--iso".into(),
        iso.trim().to_string(),
        "--dry-run".into(),
    ]
}

fn linux_vm_run_argv(name: &str, iso: &str) -> Vec<String> {
    let mut v = vec![
        "linux".into(),
        "vm".into(),
        "run".into(),
        "--name".into(),
        name.trim().to_string(),
    ];
    if !iso.trim().is_empty() {
        v.extend(["--iso".into(), iso.trim().to_string()]);
    }
    v.push("--dry-run".into());
    v
}

// ── JSON shaping / exit-code facts ───────────────────────────────────────────────────────────

fn str_or_missing(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "missing".into(),
        other => other.to_string(),
    }
}

fn avail(s: &Value) -> &'static str {
    match s {
        Value::Null => "missing",
        Value::Bool(false) => "unavailable",
        Value::Bool(true) => "ok",
        Value::String(_) => "ok",
        _ => "ok",
    }
}

fn notes_join(v: &Value) -> String {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| n.as_str())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Per-platform readiness rows from `doctor --json`: (label, ok, detail).
fn doctor_rows(v: &Value) -> Vec<(String, bool, String)> {
    let mut rows = Vec::new();

    let a = &v["android"];
    let android_ok = avail(&a["adb"]) == "ok" && avail(&a["emulator"]) == "ok";
    let avds: Vec<&str> = a["avds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str())
        .collect();
    let mut ad = format!(
        "sdk {} · adb {} · emulator {} · ndk {} · build-tools {} · avds {} ({}) · scrcpy {}",
        str_or_missing(&a["sdk"]),
        avail(&a["adb"]),
        avail(&a["emulator"]),
        if avail(&a["ndk"]) == "ok" {
            str_or_missing(&a["ndk"])
        } else {
            "missing".into()
        },
        str_or_missing(&a["latest_build_tools"]),
        if avds.is_empty() {
            "none".to_string()
        } else {
            avds.join(", ")
        },
        str_or_missing(&a["avds_source"]),
        avail(&a["scrcpy"]),
    );
    let platforms: Vec<&str> = a["platforms"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str())
        .collect();
    if !platforms.is_empty() {
        ad.push_str(&format!(" · platforms {}", platforms.join(",")));
    }
    rows.push(("Android".into(), android_ok, ad));

    let ap = &v["apple"];
    let apple_ok = ap["available"].as_bool() == Some(true);
    let a_detail = if apple_ok {
        format!(
            "xcodebuild {} · simctl {} · swift {}",
            str_or_missing(&ap["xcodebuild"]),
            str_or_missing(&ap["simctl"]),
            str_or_missing(&ap["swift"])
        )
    } else {
        let mut d = ap["reason"].as_str().unwrap_or("unavailable").to_string();
        let n = notes_join(&ap["notes"]);
        if !n.is_empty() {
            d.push_str(" · ");
            d.push_str(&n);
        }
        d
    };
    rows.push(("Apple".into(), apple_ok, a_detail));

    let w = &v["windows"];
    let win_ok = w["ready"].as_bool() == Some(true);
    let mut wd = format!(
        "target {} ({}) · mingw gcc {} · mingw ld {} · wine {} · qemu {}",
        str_or_missing(&w["rust_target"]),
        if w["rust_target_installed"].as_bool() == Some(true) {
            "installed"
        } else {
            "not installed"
        },
        avail(&w["mingw_gcc"]),
        avail(&w["mingw_ld"]),
        avail(&w["wine"]),
        avail(&w["qemu"]),
    );
    let wn = notes_join(&w["notes"]);
    if !wn.is_empty() {
        wd.push_str(" · notes: ");
        wd.push_str(&wn);
    }
    rows.push(("Windows".into(), win_ok, wd));

    let l = &v["linux"];
    let linux_ok = l["kvm"].as_bool() == Some(true) && avail(&l["qemu_system"]) == "ok";
    let mut ld = format!(
        "qemu-system {} · qemu-img {} · kvm {} · flatpak {} · appimagetool {} · systemctl {}",
        avail(&l["qemu_system"]),
        avail(&l["qemu_img"]),
        if l["kvm"].as_bool() == Some(true) {
            "available"
        } else {
            "missing"
        },
        avail(&l["flatpak"]),
        avail(&l["appimagetool"]),
        avail(&l["systemctl"]),
    );
    let ln = notes_join(&l["notes"]);
    if !ln.is_empty() {
        ld.push_str(" · notes: ");
        ld.push_str(&ln);
    }
    rows.push(("Linux".into(), linux_ok, ld));

    rows
}

/// Rows from `targets --json`: (platform, available, toolchain — summary).
fn targets_rows(v: &Value) -> Vec<(String, bool, String)> {
    v["targets"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|t| {
            let p = t["platform"].as_str().unwrap_or("?").to_string();
            let ok = t["available"].as_bool() == Some(true);
            let summary = format!(
                "{} — {}",
                t["toolchain"].as_str().unwrap_or(""),
                t["summary"].as_str().unwrap_or("")
            );
            (p, ok, summary)
        })
        .collect()
}

fn parse_json(s: &str) -> Result<Value, String> {
    serde_json::from_str(s.trim()).map_err(|e| format!("invalid JSON: {e}"))
}

/// Fact text for the "requires macOS host with Xcode" (exit 3) case.
fn sim_fact(v: &Value, stderr: &str) -> String {
    let mut r = v
        .get("reason")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if r.is_empty() {
        r = stderr.trim().to_string();
    }
    let mut out = r;
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str(MAC_HINT);
    out
}

fn sim_fact_text(stdout: &str, stderr: &str) -> String {
    let reason = serde_json::from_str::<Value>(stdout)
        .ok()
        .and_then(|v| v.get("reason").and_then(|x| x.as_str()).map(str::to_string));
    let r = reason.unwrap_or_else(|| {
        if !stderr.trim().is_empty() {
            truncate_chars(stderr.trim(), 500)
        } else {
            truncate_chars(stdout.trim(), 500)
        }
    });
    let mut out = r;
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str(MAC_HINT);
    out
}

/// Non-error fact for `windows setup-gnu --json` with `ready:false` (exit 1 is not a crash).
fn setup_gnu_fact(v: &Value) -> Option<String> {
    if v["ready"].as_bool() == Some(false) {
        let mut s = String::from("Windows GNU toolchain is not ready on this host.");
        for n in v["notes"].as_array().into_iter().flatten() {
            if let Some(t) = n.as_str() {
                s.push_str("\n- ");
                s.push_str(t);
            }
        }
        Some(s)
    } else {
        None
    }
}

fn setup_gnu_fact_text(stdout: &str, stderr: &str) -> String {
    let mut s = String::from("Windows GNU toolchain is not ready on this host.");
    let t = if !stderr.trim().is_empty() {
        stderr.trim()
    } else {
        stdout.trim()
    };
    if !t.is_empty() {
        s.push('\n');
        s.push_str(&truncate_chars(t, 400));
    }
    s
}

fn error_text(code: i32, stdout: &str, stderr: &str) -> String {
    let e = stderr.trim();
    let o = stdout.trim();
    let body = if !e.is_empty() {
        e.to_string()
    } else if !o.is_empty() {
        o.to_string()
    } else {
        return format!("Failed: exit code {code}");
    };
    format!("Failed: {}", truncate_chars(&body, 500))
}

fn err_suffix(e: &str) -> String {
    if e.is_empty() {
        String::new()
    } else {
        format!(" ({})", truncate_chars(e, 300))
    }
}

fn join_out(stdout: &str, stderr: &str) -> String {
    let o = stdout.trim();
    let e = stderr.trim();
    if e.is_empty() {
        o.to_string()
    } else if o.is_empty() {
        e.to_string()
    } else {
        format!("{o}\n{e}")
    }
}

fn want_title(w: Want) -> &'static str {
    match w {
        Want::Boot => "Android boot",
        Want::Install => "Android install",
        Want::Logcat => "Android logcat",
        Want::Shot => "Android screenshot",
        Want::SimBoot => "Apple sim boot",
        Want::SimShot => "Apple sim screenshot",
        Want::SimInstall => "Apple sim install",
        Want::SimLaunch => "Apple sim launch",
        Want::Scaffold => "Apple scaffold",
        Want::SetupInstall => "Windows setup-gnu --install",
        Want::Cross => "Windows cross (dry-run)",
        Want::RunWine => "Windows run-wine (dry-run)",
        Want::VmCreate => "Linux vm create (dry-run)",
        Want::VmRun => "Linux vm run (dry-run)",
        Want::SkillPrint => "Skill",
        _ => "platform-dev",
    }
}

/// Fold one command result into the screen state. JSON wants store their parsed value; text
/// wants land in `output`; exit 3 is a host fact (info), exit 1 from `windows setup-gnu` is
/// "not ready" (info); any other non-zero exit is `Failed: <real error>`.
fn apply_result(s: &mut State, want: Want, code: i32, stdout: &str, stderr: &str) {
    let out = stdout.trim();
    let err = stderr.trim();
    if code == 127 {
        s.error = format!("Failed: {}", missing_bin_msg());
        s.output.clear();
        s.output_title.clear();
        s.output_skill = false;
        return;
    }
    match want {
        Want::Doctor => match parse_json(out) {
            Ok(v) => {
                s.doctor = Some(v);
                s.error.clear();
            }
            Err(e) => s.error = format!("Failed: doctor --json: {e}{}", err_suffix(err)),
        },
        Want::Targets => match parse_json(out) {
            Ok(v) => {
                s.targets = Some(v);
                s.error.clear();
            }
            Err(e) => s.error = format!("Failed: targets --json: {e}{}", err_suffix(err)),
        },
        Want::Avds => match parse_json(out) {
            Ok(v) => {
                if s.avd.trim().is_empty() {
                    if let Some(first) = v["avds"]
                        .as_array()
                        .and_then(|a| a.first())
                        .and_then(|x| x.as_str())
                    {
                        s.avd = first.to_string();
                    }
                }
                s.avds = Some(v);
                s.error.clear();
            }
            Err(e) => s.error = format!("Failed: android list-avds --json: {e}{}", err_suffix(err)),
        },
        Want::Devices => match parse_json(out) {
            Ok(v) => {
                s.devices = Some(v);
                s.error.clear();
            }
            Err(e) => s.error = format!("Failed: android devices --json: {e}{}", err_suffix(err)),
        },
        Want::NdkEnv => match parse_json(out) {
            Ok(v) => {
                s.ndk = Some(v);
                s.error.clear();
            }
            Err(e) => s.error = format!("Failed: android ndk-env --json: {e}{}", err_suffix(err)),
        },
        Want::AppleCheck => match parse_json(out) {
            Ok(v) => {
                s.apple = Some(v);
                s.error.clear();
            }
            Err(e) => s.error = format!("Failed: apple check --json: {e}{}", err_suffix(err)),
        },
        Want::SimList => {
            if host_fact_code(code) {
                match parse_json(out) {
                    Ok(v) => {
                        s.info = sim_fact(&v, err);
                        s.sim_list = Some(v);
                    }
                    Err(_) => s.info = sim_fact_text(out, err),
                }
                s.error.clear();
                s.output.clear();
                s.output_title.clear();
                s.output_skill = false;
            } else if code != 0 {
                s.error = error_text(code, out, err);
            } else {
                match parse_json(out) {
                    Ok(v) => {
                        s.sim_list = Some(v);
                        s.error.clear();
                    }
                    Err(e) => {
                        s.error = format!("Failed: apple sim list --json: {e}{}", err_suffix(err))
                    }
                }
            }
        }
        Want::SetupGnu => {
            if code == 1 {
                match parse_json(out) {
                    Ok(v) => {
                        s.info = setup_gnu_fact(&v).unwrap_or_else(|| {
                            "Windows GNU toolchain is not ready on this host.".into()
                        });
                        s.win = Some(v);
                    }
                    Err(_) => s.info = setup_gnu_fact_text(out, err),
                }
                s.error.clear();
            } else if code != 0 {
                s.error = error_text(code, out, err);
            } else {
                match parse_json(out) {
                    Ok(v) => {
                        if let Some(f) = setup_gnu_fact(&v) {
                            s.info = f;
                        }
                        s.win = Some(v);
                        s.error.clear();
                    }
                    Err(e) => {
                        s.error =
                            format!("Failed: windows setup-gnu --json: {e}{}", err_suffix(err))
                    }
                }
            }
        }
        Want::VmList => match parse_json(out) {
            Ok(v) => {
                s.vm = Some(v);
                s.error.clear();
            }
            Err(e) => s.error = format!("Failed: linux vm list --json: {e}{}", err_suffix(err)),
        },
        Want::VmCheck => match parse_json(out) {
            Ok(v) => {
                s.linux_check = Some(v);
                s.error.clear();
            }
            Err(e) => s.error = format!("Failed: linux vm check --json: {e}{}", err_suffix(err)),
        },
        Want::SkillList => match parse_json(out) {
            Ok(v) => {
                s.skill_list = Some(v);
                s.error.clear();
            }
            Err(e) => s.error = format!("Failed: skill list --json: {e}{}", err_suffix(err)),
        },
        _ => {
            let title = want_title(want).to_string();
            if host_fact_code(code) {
                s.info = sim_fact_text(out, err);
                s.error.clear();
                s.output.clear();
                s.output_title.clear();
                s.output_skill = false;
            } else if code != 0 {
                s.error = error_text(code, out, err);
                s.output = join_out(out, err);
                s.output_title = title;
                s.output_skill = false;
            } else {
                s.output = join_out(out, err);
                s.output_title = if want == Want::SkillPrint {
                    format!("Skill: {}", s.skill_platform)
                } else {
                    title
                };
                s.output_skill = want == Want::SkillPrint;
                s.error.clear();
            }
        }
    }
}

/// Run the CLI locally (never on the UI thread): plain `platform-dev` first, then
/// `~/.local/bin/platform-dev` when it is not on PATH.
fn run_local(argv: &[String]) -> Result<(i32, String, String), String> {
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
    let code = out.status.code().unwrap_or(-1);
    Ok((
        code,
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

// ── UI helpers ───────────────────────────────────────────────────────────────────────────────

fn action_btn(
    ui: &mut egui::Ui,
    label: &str,
    phone: bool,
    primary: bool,
    accent: Color32,
    card_bg: Color32,
) -> bool {
    let fill = if primary { accent } else { card_bg };
    let text = RichText::new(label)
        .size(if phone { 17.0 } else { 14.0 })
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
        .min_size(egui::vec2(0.0, if phone { 44.0 } else { 30.0 }));
    ui.add(b).clicked()
}

#[allow(clippy::too_many_arguments)]
fn chip_btn(
    ui: &mut egui::Ui,
    label: &str,
    selected: bool,
    phone: bool,
    accent: Color32,
    card_bg: Color32,
    border: Color32,
    fg: Color32,
) -> bool {
    let b = egui::Button::new(
        RichText::new(label)
            .size(if phone { 15.0 } else { 13.0 })
            .color(if selected { Color32::WHITE } else { fg }),
    )
    .fill(if selected { accent } else { card_bg })
    .stroke(Stroke::new(1.0, if selected { accent } else { border }))
    .corner_radius(if phone { 16 } else { 8 })
    .min_size(egui::vec2(0.0, if phone { 40.0 } else { 28.0 }));
    ui.add(b).clicked()
}

fn card_frame(
    ui: &mut egui::Ui,
    card_bg: Color32,
    border: Color32,
    wide: bool,
    add: impl FnOnce(&mut egui::Ui),
) {
    egui::Frame::new()
        .fill(card_bg)
        .corner_radius(if wide { 14 } else { 20 })
        .stroke(Stroke::new(1.0, border))
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

fn heading(ui: &mut egui::Ui, fg: Color32, text: &str, wide: bool) {
    ui.label(
        RichText::new(text)
            .font(FontId::new(if wide { 18.0 } else { 16.0 }, bold()))
            .color(fg),
    );
}

fn field_label(ui: &mut egui::Ui, sub: Color32, text: &str) {
    ui.label(RichText::new(text).color(sub).size(14.0));
}

fn kv(ui: &mut egui::Ui, k: &str, v: &str, sub: Color32, fg: Color32) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(k).color(sub).size(13.0));
        ui.add(
            egui::Label::new(RichText::new(v).color(fg).size(13.0))
                .wrap()
                .selectable(true),
        );
    });
}

fn render_tools(ui: &mut egui::Ui, t: &Value, sub: Color32, fg: Color32) {
    for (k, f) in [
        ("qemu-system", "qemu_system"),
        ("qemu-img", "qemu_img"),
        ("kvm", "kvm"),
        ("flatpak", "flatpak"),
        ("appimagetool", "appimagetool"),
        ("systemctl", "systemctl"),
        ("virsh", "virsh"),
    ] {
        kv(ui, k, &str_or_missing(&t[f]), sub, fg);
    }
    for n in t["notes"].as_array().into_iter().flatten() {
        if let Some(s) = n.as_str() {
            ui.add(
                egui::Label::new(RichText::new(format!("note: {s}")).color(sub).size(13.0)).wrap(),
            );
        }
    }
}

// ── screen ───────────────────────────────────────────────────────────────────────────────────

impl HermesApp {
    fn platform_dev_busy(&self) -> bool {
        self.platform_dev.local_rx.is_some()
            || self.platform_dev.sh_rx.is_some()
            || self.platform_dev.pc.step != PcStep::Idle
    }

    /// Called each time the user navigates to this screen: kick off `doctor --json`
    /// (then `targets --json` once doctor answers).
    pub(crate) fn platform_dev_open(&mut self) {
        if !self.platform_dev.init {
            self.platform_dev.init = true;
            if self.platform_dev.scaffold_kind.trim().is_empty() {
                self.platform_dev.scaffold_kind = "ios-swiftui".into();
            }
            if self.platform_dev.scaffold_out.trim().is_empty() {
                self.platform_dev.scaffold_out = "~/projects".into();
            }
            if self.platform_dev.skill_platform.trim().is_empty() {
                self.platform_dev.skill_platform = "android".into();
            }
        }
        self.platform_dev.chain_targets = true;
        if self.platform_dev_busy() {
            return;
        }
        self.platform_dev_run(Want::Doctor, doctor_argv());
    }

    /// Send one shell.exec command on the PC using the app's utility session.
    fn platform_dev_sh(&mut self, args: &[String], want: Want) -> bool {
        let (Some(c), Some(sid)) = (&self.client, self.util_sid.clone()) else {
            return false;
        };
        let cmd = phone_cmd(&join_phone_args(args));
        self.platform_dev.sh_rx = Some((
            want,
            c.call("shell.exec", json!({"session_id": sid, "command": cmd})),
        ));
        true
    }

    fn platform_dev_pc_send(&mut self, cmd: String) -> bool {
        let (Some(c), Some(sid)) = (&self.client, self.util_sid.clone()) else {
            return false;
        };
        self.platform_dev.sh_rx = Some((
            Want::SkillPrint,
            c.call("shell.exec", json!({"session_id": sid, "command": cmd})),
        ));
        true
    }

    fn platform_dev_pc_start(&mut self, platform: &str) -> bool {
        let job = format!("skill-{}.txt", nanos());
        let cmd = phone_skill_start_cmd(&job, platform);
        self.platform_dev.pc = PcJob {
            step: PcStep::Starting,
            job,
            size: 0,
            total: 0,
            line: 1,
            b64: String::new(),
            code: -1,
            title: format!("Skill: {platform}"),
        };
        if self.platform_dev_pc_send(cmd) {
            true
        } else {
            self.platform_dev.pc.step = PcStep::Idle;
            false
        }
    }

    fn platform_dev_pc_next_chunk(&mut self) {
        let from = self.platform_dev.pc.line;
        let job = self.platform_dev.pc.job.clone();
        if from > self.platform_dev.pc.total {
            self.platform_dev.error = "Failed: chunk cursor past the end of the skill file".into();
            self.platform_dev.pc.step = PcStep::Idle;
            return;
        }
        let to = (from + CHUNK_LINES - 1).min(self.platform_dev.pc.total);
        let cmd = skill_chunk_cmd(&job, from, to);
        if !self.platform_dev_pc_send(cmd) {
            self.platform_dev.error =
                "Failed: lost the gateway session while reading the skill".into();
            self.platform_dev.pc.step = PcStep::Idle;
        }
    }

    fn platform_dev_pc_finish(&mut self) {
        let bytes = match b64_decode(&self.platform_dev.pc.b64) {
            Ok(b) => b,
            Err(e) => {
                self.platform_dev.error = format!(
                    "Failed: skill decode failed ({e}); file on the PC: ~/.cache/platform-dev/{}",
                    self.platform_dev.pc.job
                );
                self.platform_dev.pc.step = PcStep::Idle;
                return;
            }
        };
        match String::from_utf8(bytes) {
            Ok(text) => {
                self.platform_dev.output = text;
                self.platform_dev.output_title = self.platform_dev.pc.title.clone();
                self.platform_dev.output_skill = true;
                self.platform_dev.error.clear();
                self.platform_dev.info.clear();
            }
            Err(_) => {
                self.platform_dev.error = format!(
                    "Failed: skill bytes from the PC were not UTF-8; file on the PC: ~/.cache/platform-dev/{}",
                    self.platform_dev.pc.job
                );
            }
        }
        self.platform_dev.pc.step = PcStep::Idle;
    }

    fn platform_dev_pc_reply(&mut self, r: Result<Value, String>) {
        match self.platform_dev.pc.step {
            PcStep::Starting => match r {
                Ok(v) => {
                    let so = text_of(&v["stdout"]);
                    let (code, size) = parse_start(&so);
                    self.platform_dev.pc.code = code;
                    if code == 127 {
                        self.platform_dev.error = format!("Failed: {}", missing_bin_msg());
                        self.platform_dev.pc.step = PcStep::Idle;
                    } else if code == 0 && size == 0 {
                        self.platform_dev.error =
                            "Failed: skill print returned no text on the PC".into();
                        self.platform_dev.pc.step = PcStep::Idle;
                    } else if code == 0 && size > MAX_PHONE_SKILL {
                        self.platform_dev.error = format!(
                            "Failed: skill text is {size} bytes — too large to pull through the 30 s shell bridge; read ~/.cache/platform-dev/{} on the PC",
                            self.platform_dev.pc.job
                        );
                        self.platform_dev.pc.step = PcStep::Idle;
                    } else if code == 0 {
                        self.platform_dev.pc.size = size;
                        self.platform_dev.pc.total = b64_lines(size);
                        self.platform_dev.pc.line = 1;
                        self.platform_dev.pc.b64.clear();
                        self.platform_dev.pc.step = PcStep::Reading;
                        self.platform_dev_pc_next_chunk();
                    } else {
                        self.platform_dev.pc.step = PcStep::ErrRead;
                        let cmd = skill_err_cmd(&self.platform_dev.pc.job);
                        if !self.platform_dev_pc_send(cmd) {
                            self.platform_dev.error =
                                format!("Failed: skill print failed on the PC (exit {code}) and the gateway session is gone");
                            self.platform_dev.pc.step = PcStep::Idle;
                        }
                    }
                }
                Err(e) => {
                    self.platform_dev.error = format!("Failed: shell.exec: {e}");
                    self.platform_dev.pc.step = PcStep::Idle;
                }
            },
            PcStep::Reading => match r {
                Ok(v) => {
                    if v["code"].as_i64().is_some_and(|c| c != 0) {
                        let err = text_of(&v["stderr"]);
                        self.platform_dev.error = format!(
                            "Failed: reading the skill from the PC failed: {}",
                            truncate_chars(err.trim(), 300)
                        );
                        self.platform_dev.pc.step = PcStep::Idle;
                        return;
                    }
                    let chunk = text_of(&v["stdout"]);
                    if chunk.trim().is_empty() {
                        self.platform_dev.error = format!(
                            "Failed: the gateway returned an empty chunk while reading the skill (line {})",
                            self.platform_dev.pc.line
                        );
                        self.platform_dev.pc.step = PcStep::Idle;
                        return;
                    }
                    self.platform_dev.pc.b64.push_str(&chunk);
                    self.platform_dev.pc.line += CHUNK_LINES;
                    if self.platform_dev.pc.line > self.platform_dev.pc.total {
                        self.platform_dev_pc_finish();
                    } else {
                        self.platform_dev_pc_next_chunk();
                    }
                }
                Err(e) => {
                    self.platform_dev.error =
                        format!("Failed: reading the skill from the PC failed: {e}");
                    self.platform_dev.pc.step = PcStep::Idle;
                }
            },
            PcStep::ErrRead => {
                let tail = match r {
                    Ok(v) => truncate_chars(text_of(&v["stdout"]).trim(), 350),
                    Err(e) => format!("could not read stderr: {e}"),
                };
                let code = self.platform_dev.pc.code;
                self.platform_dev.error = if tail.is_empty() {
                    format!("Failed: skill print failed on the PC (exit {code})")
                } else {
                    format!("Failed: skill print failed on the PC (exit {code}): {tail}")
                };
                self.platform_dev.pc.step = PcStep::Idle;
            }
            PcStep::Idle => {}
        }
    }

    fn platform_dev_poll(&mut self) {
        let mut local = None;
        if let Some((want, rx)) = &self.platform_dev.local_rx {
            if let Ok(r) = rx.try_recv() {
                local = Some((*want, r));
            }
        }
        if let Some((want, r)) = local {
            self.platform_dev.local_rx = None;
            match r {
                Ok((code, so, se)) => apply_result(&mut self.platform_dev, want, code, &so, &se),
                Err(e) => self.platform_dev.error = format!("Failed: {e}"),
            }
        }

        let mut sh = None;
        if let Some((want, rx)) = &self.platform_dev.sh_rx {
            if let Ok(r) = rx.try_recv() {
                sh = Some((*want, r));
            }
        }
        if let Some((want, r)) = sh {
            self.platform_dev.sh_rx = None;
            if self.platform_dev.pc.step != PcStep::Idle {
                self.platform_dev_pc_reply(r);
            } else {
                match r {
                    Ok(v) => {
                        if v["blocked"].as_bool() == Some(true) {
                            self.platform_dev.error =
                                format!("Failed: blocked by the gateway: {}", text_of(&v["hint"]));
                        } else {
                            let code = v["code"].as_i64().unwrap_or(-1) as i32;
                            let so = text_of(&v["stdout"]);
                            let se = text_of(&v["stderr"]);
                            apply_result(&mut self.platform_dev, want, code, &so, &se);
                        }
                    }
                    Err(e) => self.platform_dev.error = format!("Failed: shell.exec: {e}"),
                }
            }
        }

        self.platform_dev.busy = self.platform_dev_busy();
        if self.platform_dev.chain_targets && !self.platform_dev.busy {
            self.platform_dev.chain_targets = false;
            if self.platform_dev.doctor.is_some() && self.platform_dev.targets.is_none() {
                self.platform_dev_run(Want::Targets, targets_argv());
            }
        }
    }

    /// Dispatch one CLI call: desktop background thread, phone gateway shell.exec.
    fn platform_dev_run(&mut self, want: Want, args: Vec<String>) {
        if self.platform_dev_busy() {
            self.platform_dev.error = "Failed: a command is still running".into();
            return;
        }
        if want == Want::SkillPrint {
            if let Some(p) = args.last() {
                self.platform_dev.skill_platform = p.clone();
            }
        }
        self.platform_dev.error.clear();
        self.platform_dev.info.clear();
        self.platform_dev.started = Some(Instant::now());

        if cfg!(target_os = "android") {
            if self.conn != Conn::On || self.client.is_none() {
                self.platform_dev.error =
                    "Failed: not connected — connect to the gateway first.".into();
                return;
            }
            if self.util_sid.is_none() {
                if self.util_rx.is_none() {
                    if let Some(c) = &self.client {
                        self.util_rx = Some(c.call("session.create", json!({})));
                    }
                }
                self.platform_dev.error =
                    "Failed: waiting for a gateway session — tap again when it is ready.".into();
                return;
            }
            if want == Want::SkillPrint {
                let p = args.last().cloned().unwrap_or_else(|| "android".into());
                if !self.platform_dev_pc_start(&p) {
                    self.platform_dev.error =
                        "Failed: not connected — connect to the gateway first.".into();
                }
                return;
            }
            if !self.platform_dev_sh(&args, want) {
                self.platform_dev.error =
                    "Failed: not connected — connect to the gateway first.".into();
            }
            return;
        }

        let args = expand_tilde_tokens(args);
        let (tx, rx) = channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let res = run_local(&args);
            let _ = tx.send(res);
            ctx.request_repaint();
        });
        self.platform_dev.local_rx = Some((want, rx));
        self.platform_dev.busy = true;
    }

    pub(crate) fn platform_dev_ui(&mut self, ui: &mut egui::Ui) {
        if self.header(ui, "Platform Dev") {
            return;
        }
        self.platform_dev_poll();
        let phone = cfg!(target_os = "android");
        let wide = self.wide;
        let busy = self.platform_dev.busy || self.platform_dev_busy();
        if busy {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(500));
        }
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

        let mut action: Option<(Want, Vec<String>)> = None;
        let mut new_tab: Option<Tab> = None;
        let mut copy: Option<String> = None;
        let mut send: Option<String> = None;

        ui.horizontal_wrapped(|ui| {
            for t in [
                Tab::Status,
                Tab::Android,
                Tab::Apple,
                Tab::Windows,
                Tab::Linux,
                Tab::Skills,
            ] {
                let selected = self.platform_dev.tab == t;
                if chip_btn(ui, t.label(), selected, phone, accent, card_bg, border, fg) {
                    new_tab = Some(t);
                }
            }
        });
        ui.add_space(6.0);
        if let Some(t) = new_tab {
            self.platform_dev.tab = t;
        }

        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new("platform-dev: Android, Apple (iOS/macOS), Windows and Linux dev + emulation, with 4 bundled skills.")
                        .color(sub)
                        .size(14.0),
                )
                .wrap(),
            );
            if phone {
                ui.add(egui::Label::new(RichText::new(PHONE_NOTE).color(sub).size(13.0)).wrap());
            }
            if busy {
                ui.horizontal(|ui| {
                    ui.spinner();
                    let secs = self.platform_dev.started.map(|t| t.elapsed().as_secs()).unwrap_or(0);
                    ui.label(RichText::new(format!("Running platform-dev… {secs}s")).color(sub).size(14.0));
                });
            }
            ui.add_space(6.0);

            match self.platform_dev.tab {
                Tab::Status => {
                    ui.horizontal_wrapped(|ui| {
                        if !busy && action_btn(ui, "Refresh (doctor)", phone, true, accent, card_bg) {
                            action = Some((Want::Doctor, doctor_argv()));
                        }
                        if !busy && action_btn(ui, "Targets table", phone, false, accent, card_bg) {
                            action = Some((Want::Targets, targets_argv()));
                        }
                    });
                    ui.add_space(6.0);
                    if let Some(d) = &self.platform_dev.doctor {
                        let tool = d["tool"].as_str().unwrap_or("platform-dev");
                        let ver = d["version"].as_str().unwrap_or("");
                        let os = d["host"]["os"].as_str().unwrap_or("?");
                        let arch = d["host"]["arch"].as_str().unwrap_or("?");
                        ui.label(
                            RichText::new(format!("{tool} {ver} — {os} {arch}"))
                                .font(FontId::new(if wide { 20.0 } else { 18.0 }, bold()))
                                .color(fg),
                        );
                        ui.add_space(4.0);
                        for (label, ok, detail) in doctor_rows(d) {
                            card_frame(ui, card_bg, border, wide, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(RichText::new(&label).font(FontId::new(16.0, bold())).color(fg));
                                    ui.label(
                                        RichText::new(if ok { "ok" } else { "not available" })
                                            .color(if ok { GREEN } else { sub })
                                            .size(13.0),
                                    );
                                });
                                ui.add(
                                    egui::Label::new(RichText::new(&detail).color(sub).size(13.0))
                                        .wrap()
                                        .selectable(true),
                                );
                            });
                            ui.add_space(6.0);
                        }
                    } else if !busy {
                        ui.label(RichText::new("No doctor report yet — press Refresh.").color(sub).size(15.0));
                    }
                    if let Some(t) = &self.platform_dev.targets {
                        ui.add_space(4.0);
                        ui.label(RichText::new("Targets").font(FontId::new(16.0, bold())).color(fg));
                        let host = format!(
                            "{} {}",
                            t["host"]["os"].as_str().unwrap_or("?"),
                            t["host"]["arch"].as_str().unwrap_or("?")
                        );
                        ui.label(RichText::new(format!("host {host}")).color(sub).size(12.0));
                        for (p, ok, summary) in targets_rows(t) {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(format!("{p} {}", if ok { "yes" } else { "no" }))
                                        .color(if ok { GREEN } else { sub })
                                        .size(13.0),
                                );
                                ui.add(
                                    egui::Label::new(RichText::new(summary).color(sub).size(13.0))
                                        .wrap()
                                        .selectable(true),
                                );
                            });
                        }
                    }
                }
                Tab::Android => {
                    if phone {
                        ui.add(
                            egui::Label::new(
                                RichText::new("Phone: boot runs --dry-run only — a real boot blocks longer than the 30 s gateway limit.")
                                    .color(sub)
                                    .size(13.0),
                            )
                            .wrap(),
                        );
                        ui.add_space(4.0);
                    }
                    card_frame(ui, card_bg, border, wide, |ui| {
                        heading(ui, fg, "AVD, device and APK", wide);
                        field_label(ui, sub, "AVD name");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.platform_dev.avd)
                                .hint_text("e.g. lb33")
                                .desired_width(f32::INFINITY),
                        );
                        let avd_list: Vec<String> = self
                            .platform_dev
                            .avds
                            .as_ref()
                            .and_then(|a| a["avds"].as_array())
                            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                            .unwrap_or_default();
                        if !avd_list.is_empty() {
                            let cur = self.platform_dev.avd.trim().to_string();
                            let mut pick: Option<String> = None;
                            ui.horizontal_wrapped(|ui| {
                                for name in &avd_list {
                                    if chip_btn(ui, name, cur == name.as_str(), phone, accent, card_bg, border, fg) {
                                        pick = Some(name.clone());
                                    }
                                }
                            });
                            if let Some(p) = pick {
                                self.platform_dev.avd = p;
                            }
                        }
                        field_label(ui, sub, "Serial (optional)");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.platform_dev.serial)
                                .hint_text("e.g. emulator-5554")
                                .desired_width(f32::INFINITY),
                        );
                        field_label(ui, sub, "APK path");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.platform_dev.apk)
                                .hint_text("~/app.apk")
                                .desired_width(f32::INFINITY),
                        );
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            if !busy && action_btn(ui, "List AVDs", phone, false, accent, card_bg) {
                                action = Some((Want::Avds, android_avds_argv()));
                            }
                            if !busy && action_btn(ui, "Devices", phone, false, accent, card_bg) {
                                action = Some((Want::Devices, android_devices_argv()));
                            }
                            if !busy && action_btn(ui, "NDK env", phone, false, accent, card_bg) {
                                action = Some((Want::NdkEnv, android_ndk_argv()));
                            }
                        });
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            let boot_label = if phone { "Boot (--dry-run)" } else { "Boot headless" };
                            if !busy && action_btn(ui, boot_label, phone, false, accent, card_bg) {
                                let avd = self.platform_dev.avd.trim().to_string();
                                if avd.is_empty() {
                                    self.platform_dev.error = "Failed: enter an AVD name first".into();
                                } else {
                                    action = Some((Want::Boot, android_boot_argv(&avd, phone)));
                                }
                            }
                            if !busy && action_btn(ui, "Install APK", phone, false, accent, card_bg) {
                                let apk = self.platform_dev.apk.trim().to_string();
                                if apk.is_empty() {
                                    self.platform_dev.error = "Failed: enter an APK path first".into();
                                } else {
                                    action = Some((Want::Install, android_install_argv(&apk, &self.platform_dev.serial)));
                                }
                            }
                            if !busy && action_btn(ui, "Logcat", phone, false, accent, card_bg) {
                                action = Some((Want::Logcat, android_logcat_argv(&self.platform_dev.serial)));
                            }
                            if !busy && action_btn(ui, "Screenshot", phone, false, accent, card_bg) {
                                let out = format!("~/.cache/platform-dev/shot-{}.png", nanos());
                                action = Some((Want::Shot, android_shot_argv(&out, &self.platform_dev.serial)));
                            }
                        });
                        if phone {
                            ui.add(
                                egui::Label::new(
                                    RichText::new("Install works when the APK is on the PC; screenshot returns a file on the PC.")
                                        .color(sub)
                                        .size(12.0),
                                )
                                .wrap(),
                            );
                        }
                    });
                    ui.add_space(8.0);
                    if let Some(dv) = &self.platform_dev.devices {
                        card_frame(ui, card_bg, border, wide, |ui| {
                            heading(ui, fg, "Devices", wide);
                            let arr: Vec<&Value> = dv["devices"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
                            if arr.is_empty() {
                                ui.label(
                                    RichText::new(format!("No devices attached (adb: {}).", str_or_missing(&dv["adb"])))
                                        .color(sub)
                                        .size(13.0),
                                );
                            }
                            for d in arr {
                                let line = format!(
                                    "{} · {} · {}",
                                    d["serial"].as_str().unwrap_or("?"),
                                    d["state"].as_str().unwrap_or("?"),
                                    d["model"].as_str().unwrap_or("—")
                                );
                                ui.add(
                                    egui::Label::new(RichText::new(line).monospace().size(13.0).color(fg))
                                        .wrap()
                                        .selectable(true),
                                );
                            }
                        });
                        ui.add_space(8.0);
                    }
                    if let Some(n) = &self.platform_dev.ndk {
                        card_frame(ui, card_bg, border, wide, |ui| {
                            heading(ui, fg, "NDK env", wide);
                            for (k, v) in [
                                ("sdk", &n["sdk"]),
                                ("ndk", &n["ndk"]),
                                ("target", &n["target"]),
                                ("api", &n["api"]),
                                ("clang", &n["clang"]),
                                ("ar", &n["ar"]),
                                ("ranlib", &n["ranlib"]),
                            ] {
                                kv(ui, k, &str_or_missing(v), sub, fg);
                            }
                        });
                        ui.add_space(8.0);
                    }
                }
                Tab::Apple => {
                    card_frame(ui, card_bg, border, wide, |ui| {
                        heading(ui, fg, "Apple tools", wide);
                        ui.add(
                            egui::Label::new(
                                RichText::new("Xcode, simctl and codesign only exist on macOS. Scaffolding works on any host.")
                                    .color(sub)
                                    .size(13.0),
                            )
                            .wrap(),
                        );
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            if !busy && action_btn(ui, "Check (--json)", phone, false, accent, card_bg) {
                                action = Some((Want::AppleCheck, apple_check_argv()));
                            }
                            if !busy && action_btn(ui, "Sim list (--json)", phone, false, accent, card_bg) {
                                action = Some((Want::SimList, apple_sim_list_argv()));
                            }
                        });
                        if let Some(a) = &self.platform_dev.apple {
                            if a["available"].as_bool() == Some(true) {
                                for (k, f) in [
                                    ("xcode-select", "xcode_select"),
                                    ("xcodebuild", "xcodebuild"),
                                    ("xcrun", "xcrun"),
                                    ("simctl", "simctl"),
                                    ("swift", "swift"),
                                    ("codesign", "codesign"),
                                ] {
                                    kv(ui, k, &str_or_missing(&a[f]), sub, fg);
                                }
                            } else {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(a["reason"].as_str().unwrap_or("unavailable"))
                                            .color(fg)
                                            .size(14.0),
                                    )
                                    .wrap()
                                    .selectable(true),
                                );
                                ui.add(
                                    egui::Label::new(
                                        RichText::new("Requires a macOS host with Xcode — the iOS simulator does not run on Linux or Windows.")
                                            .color(sub)
                                            .size(13.0),
                                    )
                                    .wrap(),
                                );
                            }
                            for n in a["notes"].as_array().into_iter().flatten() {
                                if let Some(t) = n.as_str() {
                                    ui.add(
                                        egui::Label::new(RichText::new(format!("note: {t}")).color(sub).size(13.0))
                                            .wrap(),
                                    );
                                }
                            }
                        }
                        if let Some(sl) = &self.platform_dev.sim_list {
                            if sl["available"].as_bool() == Some(false) {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(sl["reason"].as_str().unwrap_or("no simulators"))
                                            .color(fg)
                                            .size(13.0),
                                    )
                                    .wrap()
                                    .selectable(true),
                                );
                            } else {
                                let arr: Vec<&Value> =
                                    sl["devices"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
                                if arr.is_empty() {
                                    ui.label(RichText::new("No simulators available.").color(sub).size(13.0));
                                }
                                for d in arr {
                                    let line = format!(
                                        "{} · {} · {} · {}",
                                        d["name"].as_str().unwrap_or("?"),
                                        d["state"].as_str().unwrap_or("?"),
                                        d["runtime"].as_str().unwrap_or("?"),
                                        d["udid"].as_str().unwrap_or("?")
                                    );
                                    ui.add(
                                        egui::Label::new(RichText::new(line).monospace().size(12.0).color(fg))
                                            .wrap()
                                            .selectable(true),
                                    );
                                }
                            }
                        }
                    });
                    ui.add_space(8.0);
                    card_frame(ui, card_bg, border, wide, |ui| {
                        heading(ui, fg, "Simulator actions", wide);
                        ui.add(
                            egui::Label::new(
                                RichText::new("macOS only — on Linux every action below exits 3 with the host fact.")
                                    .color(sub)
                                    .size(13.0),
                            )
                            .wrap(),
                        );
                        field_label(ui, sub, "Simulator UDID (optional)");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.platform_dev.udid)
                                .hint_text("e.g. 8A3D-…")
                                .desired_width(f32::INFINITY),
                        );
                        field_label(ui, sub, "App path (.app)");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.platform_dev.app)
                                .hint_text("~/build/MyApp.app")
                                .desired_width(f32::INFINITY),
                        );
                        field_label(ui, sub, "Bundle id");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.platform_dev.bundle)
                                .hint_text("com.example.App")
                                .desired_width(f32::INFINITY),
                        );
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            if !busy && action_btn(ui, "Sim boot", phone, false, accent, card_bg) {
                                let udid = self.platform_dev.udid.trim().to_string();
                                if udid.is_empty() {
                                    self.platform_dev.error = "Failed: enter a simulator UDID first".into();
                                } else {
                                    action = Some((Want::SimBoot, apple_sim_boot_argv(&udid)));
                                }
                            }
                            if !busy && action_btn(ui, "Sim screenshot", phone, false, accent, card_bg) {
                                let out = format!("~/.cache/platform-dev/sim-shot-{}.png", nanos());
                                action = Some((
                                    Want::SimShot,
                                    apple_sim_shot_argv(&out, &self.platform_dev.udid),
                                ));
                            }
                            if !busy && action_btn(ui, "Sim install", phone, false, accent, card_bg) {
                                let app = self.platform_dev.app.trim().to_string();
                                if app.is_empty() {
                                    self.platform_dev.error = "Failed: enter an app path first".into();
                                } else {
                                    action = Some((Want::SimInstall, apple_sim_install_argv(&app, &self.platform_dev.udid)));
                                }
                            }
                            if !busy && action_btn(ui, "Sim launch", phone, false, accent, card_bg) {
                                let bundle = self.platform_dev.bundle.trim().to_string();
                                if bundle.is_empty() {
                                    self.platform_dev.error = "Failed: enter a bundle id first".into();
                                } else {
                                    action = Some((Want::SimLaunch, apple_sim_launch_argv(&bundle, &self.platform_dev.udid)));
                                }
                            }
                        });
                    });
                    ui.add_space(8.0);
                    card_frame(ui, card_bg, border, wide, |ui| {
                        heading(ui, fg, "Scaffold (works on any host)", wide);
                        let mut pick: Option<String> = None;
                        ui.horizontal_wrapped(|ui| {
                            for k in ["ios-swiftui", "macos-swiftui", "swift-cli", "c"] {
                                let selected = self.platform_dev.scaffold_kind == k;
                                if chip_btn(ui, k, selected, phone, accent, card_bg, border, fg) {
                                    pick = Some(k.to_string());
                                }
                            }
                        });
                        if let Some(p) = pick {
                            self.platform_dev.scaffold_kind = p;
                        }
                        field_label(ui, sub, "Project name");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.platform_dev.scaffold_name)
                                .hint_text("e.g. MyApp")
                                .desired_width(f32::INFINITY),
                        );
                        field_label(ui, sub, "Output dir");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.platform_dev.scaffold_out)
                                .hint_text("~/projects")
                                .desired_width(f32::INFINITY),
                        );
                        ui.add_space(6.0);
                        if !busy && action_btn(ui, "Scaffold", phone, true, accent, card_bg) {
                            let name = self.platform_dev.scaffold_name.trim().to_string();
                            if name.is_empty() {
                                self.platform_dev.error = "Failed: enter a project name first".into();
                            } else {
                                action = Some((
                                    Want::Scaffold,
                                    apple_scaffold_argv(
                                        &self.platform_dev.scaffold_kind,
                                        &name,
                                        &self.platform_dev.scaffold_out,
                                    ),
                                ));
                            }
                        }
                    });
                }
                Tab::Windows => {
                    card_frame(ui, card_bg, border, wide, |ui| {
                        heading(ui, fg, "Windows GNU toolchain", wide);
                        ui.horizontal_wrapped(|ui| {
                            if !busy && action_btn(ui, "Setup check (--json)", phone, true, accent, card_bg) {
                                action = Some((Want::SetupGnu, windows_setup_argv(false)));
                            }
                            if !phone && !busy && action_btn(ui, "Install target", phone, false, accent, card_bg) {
                                action = Some((Want::SetupInstall, windows_setup_argv(true)));
                            }
                        });
                        if phone {
                            ui.add(
                                egui::Label::new(
                                    RichText::new("Install runs rustup on this machine — desktop only.")
                                        .color(sub)
                                        .size(12.0),
                                )
                                .wrap(),
                            );
                        }
                        if let Some(w) = &self.platform_dev.win {
                            let ready = w["ready"].as_bool() == Some(true);
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(if ready { "Ready" } else { "Not ready" })
                                        .color(if ready { GREEN } else { RED })
                                        .size(14.0),
                                );
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("target {}", str_or_missing(&w["rust_target"])))
                                            .color(sub)
                                            .size(13.0),
                                    )
                                    .wrap(),
                                );
                            });
                            for (k, f) in [
                                ("rustup", "rustup"),
                                ("rust target installed", "rust_target_installed"),
                                ("mingw gcc", "mingw_gcc"),
                                ("mingw ld", "mingw_ld"),
                                ("wine", "wine"),
                                ("qemu", "qemu"),
                            ] {
                                kv(ui, k, &str_or_missing(&w[f]), sub, fg);
                            }
                            for n in w["notes"].as_array().into_iter().flatten() {
                                if let Some(t) = n.as_str() {
                                    ui.add(
                                        egui::Label::new(RichText::new(format!("note: {t}")).color(sub).size(13.0))
                                            .wrap(),
                                    );
                                }
                            }
                        }
                    });
                    ui.add_space(8.0);
                    card_frame(ui, card_bg, border, wide, |ui| {
                        heading(ui, fg, "Cross build and Wine (--dry-run)", wide);
                        field_label(ui, sub, "Project dir (optional for cross)");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.platform_dev.dir)
                                .hint_text("~/projects/app")
                                .desired_width(f32::INFINITY),
                        );
                        field_label(ui, sub, "EXE path for Wine");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.platform_dev.exe)
                                .hint_text("~/app/target/x86_64-pc-windows-gnu/release/app.exe")
                                .desired_width(f32::INFINITY),
                        );
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            if !busy && action_btn(ui, "Cross --dry-run", phone, false, accent, card_bg) {
                                action = Some((Want::Cross, windows_cross_argv(&self.platform_dev.dir)));
                            }
                            if !busy && action_btn(ui, "Run Wine --dry-run", phone, false, accent, card_bg) {
                                let exe = self.platform_dev.exe.trim().to_string();
                                if exe.is_empty() {
                                    self.platform_dev.error = "Failed: enter an EXE path first".into();
                                } else {
                                    action = Some((Want::RunWine, windows_wine_argv(&exe)));
                                }
                            }
                        });
                    });
                }
                Tab::Linux => {
                    card_frame(ui, card_bg, border, wide, |ui| {
                        heading(ui, fg, "QEMU / KVM VMs", wide);
                        ui.horizontal_wrapped(|ui| {
                            if !busy && action_btn(ui, "VM list (--json)", phone, false, accent, card_bg) {
                                action = Some((Want::VmList, linux_vm_list_argv()));
                            }
                            if !busy && action_btn(ui, "VM check (--json)", phone, false, accent, card_bg) {
                                action = Some((Want::VmCheck, linux_vm_check_argv()));
                            }
                        });
                        if let Some(vm) = &self.platform_dev.vm {
                            kv(ui, "vm dir", &str_or_missing(&vm["vm_dir"]), sub, fg);
                            kv(
                                ui,
                                "kvm",
                                if vm["kvm"].as_bool() == Some(true) { "available" } else { "missing" },
                                sub,
                                fg,
                            );
                            let arr: Vec<&Value> = vm["vms"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
                            if arr.is_empty() {
                                ui.label(RichText::new("No VMs in the vm dir.").color(sub).size(13.0));
                            }
                            for v in arr {
                                let line = format!(
                                    "{} · {} · {} bytes",
                                    v["name"].as_str().unwrap_or("?"),
                                    v["disk"].as_str().unwrap_or("?"),
                                    v["size_bytes"].as_u64().unwrap_or(0)
                                );
                                ui.add(
                                    egui::Label::new(RichText::new(line).monospace().size(13.0).color(fg))
                                        .wrap()
                                        .selectable(true),
                                );
                            }
                            let doms: Vec<&str> = vm["libvirt_domains"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|x| x.as_str())
                                .collect();
                            if !doms.is_empty() {
                                kv(ui, "libvirt domains", &doms.join(", "), sub, fg);
                            }
                            if vm["tools"].is_object() {
                                render_tools(ui, &vm["tools"], sub, fg);
                            }
                        }
                        if let Some(l) = &self.platform_dev.linux_check {
                            render_tools(ui, l, sub, fg);
                        }
                    });
                    ui.add_space(8.0);
                    card_frame(ui, card_bg, border, wide, |ui| {
                        heading(ui, fg, "Create / run VM (--dry-run)", wide);
                        field_label(ui, sub, "VM name");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.platform_dev.vm_name)
                                .hint_text("e.g. win11")
                                .desired_width(f32::INFINITY),
                        );
                        field_label(ui, sub, "ISO path");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.platform_dev.iso)
                                .hint_text("~/isos/foo.iso")
                                .desired_width(f32::INFINITY),
                        );
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            if !busy && action_btn(ui, "Create --dry-run", phone, false, accent, card_bg) {
                                let n = self.platform_dev.vm_name.trim().to_string();
                                let iso = self.platform_dev.iso.trim().to_string();
                                if n.is_empty() || iso.is_empty() {
                                    self.platform_dev.error = "Failed: enter a VM name and an ISO path first".into();
                                } else {
                                    action = Some((Want::VmCreate, linux_vm_create_argv(&n, &iso)));
                                }
                            }
                            if !busy && action_btn(ui, "Run --dry-run", phone, false, accent, card_bg) {
                                let n = self.platform_dev.vm_name.trim().to_string();
                                if n.is_empty() {
                                    self.platform_dev.error = "Failed: enter a VM name first".into();
                                } else {
                                    action = Some((Want::VmRun, linux_vm_run_argv(&n, &self.platform_dev.iso)));
                                }
                            }
                        });
                    });
                }
                Tab::Skills => {
                    card_frame(ui, card_bg, border, wide, |ui| {
                        heading(ui, fg, "Skill index and reader", wide);
                        if !busy && action_btn(ui, "List skills (--json)", phone, false, accent, card_bg) {
                            action = Some((Want::SkillList, skill_list_argv()));
                        }
                        if let Some(list) = &self.platform_dev.skill_list {
                            let arr: Vec<&Value> = list.as_array().map(|a| a.iter().collect()).unwrap_or_default();
                            if arr.is_empty() {
                                ui.label(RichText::new("No skills reported.").color(sub).size(13.0));
                            }
                            for it in arr {
                                let line = format!(
                                    "{} — {} ({} bytes)",
                                    it["platform"].as_str().unwrap_or("?"),
                                    it["title"].as_str().unwrap_or(""),
                                    it["bytes"].as_u64().unwrap_or(0)
                                );
                                ui.add(
                                    egui::Label::new(RichText::new(line).color(fg).size(13.0))
                                        .wrap()
                                        .selectable(true),
                                );
                            }
                        }
                        ui.add_space(4.0);
                        field_label(ui, sub, "Print a bundled skill (SKILL.md)");
                        let mut pick: Option<String> = None;
                        ui.horizontal_wrapped(|ui| {
                            for p in ["android", "apple", "windows", "linux"] {
                                let selected = self.platform_dev.skill_platform == p;
                                if chip_btn(ui, p, selected, phone, accent, card_bg, border, fg) {
                                    pick = Some(p.to_string());
                                }
                            }
                        });
                        if let Some(p) = pick {
                            self.platform_dev.skill_platform = p;
                        }
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!(
                                    "platform-dev {}",
                                    skill_cmd(&self.platform_dev.skill_platform)
                                ))
                                .color(sub)
                                .size(12.0),
                            )
                            .wrap(),
                        );
                        ui.add_space(4.0);
                        if !busy && action_btn(ui, "Print skill", phone, true, accent, card_bg) {
                            let p = self.platform_dev.skill_platform.clone();
                            action = Some((Want::SkillPrint, skill_argv(&p)));
                        }
                        if phone {
                            ui.add(
                                egui::Label::new(
                                    RichText::new("Phone: the skill is written to a PC file and pulled in base64 chunks (30 s / 4000-char shell limit).")
                                        .color(sub)
                                        .size(12.0),
                                )
                                .wrap(),
                            );
                        }
                    });
                }
            }

            ui.add_space(10.0);
            if !self.platform_dev.error.is_empty() {
                egui::Frame::new()
                    .fill(if wide { D_PANEL } else { Color32::from_rgb(24, 14, 16) })
                    .corner_radius(12)
                    .stroke(Stroke::new(1.0, RED))
                    .inner_margin(12)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(RichText::new(&self.platform_dev.error).color(RED).size(15.0))
                                .wrap()
                                .selectable(true),
                        );
                    });
                ui.add_space(8.0);
            }
            if !self.platform_dev.info.is_empty() {
                egui::Frame::new()
                    .fill(card_bg)
                    .corner_radius(12)
                    .stroke(Stroke::new(1.0, BLUE))
                    .inner_margin(12)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(RichText::new(&self.platform_dev.info).color(fg).size(14.0))
                                .wrap()
                                .selectable(true),
                        );
                    });
                ui.add_space(8.0);
            }
            if !self.platform_dev.output.is_empty() {
                let title = if self.platform_dev.output_title.is_empty() {
                    "Output".to_string()
                } else {
                    self.platform_dev.output_title.clone()
                };
                let out_text = self.platform_dev.output.clone();
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(&title)
                            .font(FontId::new(if wide { 17.0 } else { 15.0 }, bold()))
                            .color(fg),
                    );
                    if action_btn(ui, "Copy", phone, false, accent, card_bg) {
                        copy = Some(out_text.clone());
                    }
                    if action_btn(ui, "Send to chat", phone, true, accent, card_bg) {
                        let prompt = if self.platform_dev.output_skill {
                            format!(
                                "Use the platform-dev skill for {}:\n\n{}",
                                self.platform_dev.skill_platform, out_text
                            )
                        } else {
                            format!("{title}\n\n{out_text}")
                        };
                        send = Some(prompt);
                    }
                });
                egui::Frame::new()
                    .fill(if wide { D_BG } else { Color32::from_rgb(12, 12, 14) })
                    .corner_radius(10)
                    .inner_margin(8)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        egui::ScrollArea::both().max_height(340.0).id_salt("pd_out").show(ui, |ui| {
                            ui.add(
                                egui::Label::new(RichText::new(&out_text).monospace().size(12.0).color(fg))
                                    .extend()
                                    .selectable(true),
                            );
                        });
                    });
            }
            ui.add_space(12.0);
        });

        if let Some(t) = copy {
            ui.ctx().copy_text(t);
            self.status = "Copied platform-dev output.".into();
        }
        if let Some(prompt) = send {
            if self.client.is_some() && self.conn == Conn::On {
                self.input = prompt;
                self.open_new_chat(None);
                self.auto_send = true;
            } else {
                self.status = "Failed: not connected".into();
            }
        }
        if let Some((want, args)) = action {
            if !self.platform_dev_busy() {
                self.platform_dev_run(want, args);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOCTOR: &str = r#"{"tool":"platform-dev","version":"0.1.0","host":{"os":"linux","arch":"x86_64","macos":false},
      "android":{"sdk":"~/Android/Sdk","sdk_exists":true,"adb":"~/Android/Sdk/platform-tools/adb","emulator":"~/Android/Sdk/emulator/emulator","avdmanager":"~/Android/Sdk/cmdline-tools/latest/bin/avdmanager","sdkmanager":"~/Android/Sdk/cmdline-tools/latest/bin/sdkmanager","ndk":"~/Android/Sdk/ndk/27.0.12077973","latest_build_tools":"36.1.0","platforms":["android-32","android-33","android-34","android-36"],"system_images":["android-33;default;x86_64"],"scrcpy":null,"avds":["lb33"],"avds_source":"emulator"},
      "apple":{"available":false,"host":"linux","platform":"apple","reason":"requires a macOS host with Xcode (xcodebuild / xcrun simctl); this host is linux","xcode_select":null,"xcodebuild":null,"xcrun":null,"simctl":null,"swift":null,"codesign":null,"notes":["scaffolding works on any host: platform-dev apple scaffold <ios-swiftui|macos-swiftui|swift-cli|c> NAME --out DIR"]},
      "windows":{"host":"linux x86_64","rustup":"~/.cargo/bin/rustup","rust_target":"x86_64-pc-windows-gnu","rust_target_installed":true,"mingw_gcc":"/usr/bin/x86_64-w64-mingw32-gcc","mingw_ld":"/usr/bin/x86_64-w64-mingw32-ld","wine":"/usr/bin/wine","qemu":"/usr/bin/qemu-system-x86_64","ready":true,"notes":[]},
      "linux":{"host":"linux x86_64","qemu_system":"/usr/bin/qemu-system-x86_64","qemu_img":"/usr/bin/qemu-img","virsh":null,"flatpak":"/usr/bin/flatpak","appimagetool":null,"systemctl":"/usr/bin/systemctl","kvm":true,"notes":["appimagetool not found: download the AppImageKit appimagetool release or use flatpak-builder"]}}"#;

    const TARGETS: &str = r#"{"host":{"arch":"x86_64","os":"linux"},"targets":[
      {"available":true,"platform":"android","summary":"sdk found, 1 AVD(s), 1 system image(s)","toolchain":"aarch64-linux-android (rust target installed)"},
      {"available":false,"platform":"apple","summary":"requires a macOS host with Xcode","toolchain":"xcodebuild + xcrun simctl (macOS only)"},
      {"available":true,"platform":"windows","summary":"mingw gcc found, wine found","toolchain":"x86_64-pc-windows-gnu (rust target installed)"},
      {"available":true,"platform":"linux","summary":"native host, qemu found, kvm available, flatpak found","toolchain":"x86_64-unknown-linux-gnu"}]}"#;

    const SIM_LIST_LINUX: &str = r#"{"available":false,"host":"linux","reason":"requires a macOS host with Xcode (xcodebuild / xcrun simctl); this host is linux"}"#;
    const APPLE_STDERR: &str = "platform-dev: apple sim list requires a macOS host with Xcode (xcodebuild / xcrun simctl); this host is linux. The iOS simulator and Xcode only run on macOS; QEMU cannot legally or practically emulate macOS/iOS on non-Apple hardware. Build and run on a Mac or a macOS CI runner (macos-latest).";

    const WIN_NOT_READY: &str = r#"{"host":"linux x86_64","rustup":"~/.cargo/bin/rustup","rust_target":"x86_64-pc-windows-gnu","rust_target_installed":false,"mingw_gcc":null,"mingw_ld":null,"wine":null,"qemu":null,"ready":false,"notes":["install mingw: sudo apt install gcc-mingw-w64"]}"#;

    const DEVICES: &str = r#"{"adb":"~/Android/Sdk/platform-tools/adb","devices":[{"serial":"TESTDEVICE01","state":"device","model":"MODEL_X","product":"product_x","device":"device_x","transport_id":"5"}]}"#;

    const NDK: &str = r#"{"sdk":"/home/u/Android/Sdk","ndk":"/home/u/Android/Sdk/ndk/27.0.12077973","target":"aarch64-linux-android","api":26,"clang":"/x/clang","ar":"/x/ar","ranlib":"/x/ranlib","exports":{"ANDROID_HOME":"/home/u/Android/Sdk"}}"#;

    const VM_LIST: &str = r#"{"kvm":true,"libvirt_domains":[],"tools":{"appimagetool":null,"flatpak":"/usr/bin/flatpak","host":"linux x86_64","kvm":true,"notes":["appimagetool not found"],"qemu_img":"/usr/bin/qemu-img","qemu_system":"/usr/bin/qemu-system-x86_64","systemctl":"/usr/bin/systemctl","virsh":null},"vm_dir":"~/.local/share/platform-dev/vms","vms":[{"name":"win11","disk":"~/.local/share/platform-dev/vms/win11.qcow2","size_bytes":4096}]}"#;

    const SKILL_LIST: &str = r#"[{"platform":"android","skill_name":"platform-dev-android","title":"Android dev and emulation","bytes":6735},{"platform":"apple","skill_name":"platform-dev-apple","title":"Apple dev","bytes":5738}]"#;

    #[test]
    fn avail_buckets() {
        assert_eq!(avail(&json!(null)), "missing");
        assert_eq!(avail(&json!(false)), "unavailable");
        assert_eq!(avail(&json!(true)), "ok");
        assert_eq!(avail(&json!("/usr/bin/adb")), "ok");
        assert_eq!(str_or_missing(&json!(null)), "missing");
        assert_eq!(str_or_missing(&json!(26)), "26");
    }

    #[test]
    fn doctor_rows_real_fixture() {
        let v: Value = serde_json::from_str(DOCTOR).unwrap();
        let rows = doctor_rows(&v);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].0, "Android");
        assert!(rows[0].1, "{}", rows[0].2);
        assert!(rows[0].2.contains("avds lb33 (emulator)"), "{}", rows[0].2);
        assert!(rows[0].2.contains("scrcpy missing"), "{}", rows[0].2);
        assert!(rows[0].2.contains("build-tools 36.1.0"), "{}", rows[0].2);
        assert_eq!(rows[1].0, "Apple");
        assert!(!rows[1].1);
        assert!(
            rows[1].2.contains("requires a macOS host with Xcode"),
            "{}",
            rows[1].2
        );
        assert!(
            rows[1].2.contains("scaffolding works on any host"),
            "{}",
            rows[1].2
        );
        assert_eq!(rows[2].0, "Windows");
        assert!(rows[2].1);
        assert!(rows[2].2.contains("mingw gcc ok"), "{}", rows[2].2);
        assert!(
            rows[2]
                .2
                .contains("target x86_64-pc-windows-gnu (installed)"),
            "{}",
            rows[2].2
        );
        assert_eq!(rows[3].0, "Linux");
        assert!(rows[3].1);
        assert!(rows[3].2.contains("kvm available"), "{}", rows[3].2);
        assert!(rows[3].2.contains("appimagetool missing"), "{}", rows[3].2);
        assert!(
            rows[3].2.contains("notes: appimagetool not found"),
            "{}",
            rows[3].2
        );
    }

    #[test]
    fn targets_rows_parse() {
        let v: Value = serde_json::from_str(TARGETS).unwrap();
        let rows = targets_rows(&v);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0], ("android".to_string(), true, "aarch64-linux-android (rust target installed) — sdk found, 1 AVD(s), 1 system image(s)".to_string()));
        assert_eq!(rows[1].0, "apple");
        assert!(!rows[1].1);
        assert!(
            rows[1].2.contains("xcodebuild + xcrun simctl"),
            "{}",
            rows[1].2
        );
    }

    #[test]
    fn argv_builders_are_fixed() {
        assert_eq!(doctor_argv(), vec!["doctor", "--json"]);
        assert_eq!(targets_argv(), vec!["targets", "--json"]);
        assert_eq!(android_avds_argv(), vec!["android", "list-avds", "--json"]);
        assert_eq!(android_devices_argv(), vec!["android", "devices", "--json"]);
        assert_eq!(android_ndk_argv(), vec!["android", "ndk-env", "--json"]);
        assert_eq!(
            android_boot_argv("lb33", false),
            vec!["android", "boot", "lb33", "--headless", "--wait", "180"]
        );
        assert_eq!(
            android_boot_argv("lb33", true),
            vec!["android", "boot", "lb33", "--headless", "--dry-run"]
        );
        assert_eq!(
            android_install_argv("/tmp/a.apk", "emulator-5554"),
            vec![
                "android",
                "install",
                "/tmp/a.apk",
                "--serial",
                "emulator-5554"
            ]
        );
        assert_eq!(
            android_install_argv("/tmp/a.apk", ""),
            vec!["android", "install", "/tmp/a.apk"]
        );
        assert_eq!(
            android_logcat_argv(""),
            vec!["android", "logcat", "--lines", "80"]
        );
        assert_eq!(
            android_logcat_argv("DEV1"),
            vec!["android", "logcat", "--lines", "80", "--serial", "DEV1"]
        );
        assert_eq!(
            android_shot_argv("/tmp/s.png", ""),
            vec!["android", "shot", "--out", "/tmp/s.png"]
        );
        assert_eq!(
            android_shot_argv("/tmp/s.png", "DEV1"),
            vec!["android", "shot", "--out", "/tmp/s.png", "--serial", "DEV1"]
        );
        assert_eq!(apple_check_argv(), vec!["apple", "check", "--json"]);
        assert_eq!(
            apple_sim_list_argv(),
            vec!["apple", "sim", "list", "--json"]
        );
        assert_eq!(
            apple_sim_boot_argv("UDID-1"),
            vec!["apple", "sim", "boot", "UDID-1", "--wait"]
        );
        assert_eq!(
            apple_sim_shot_argv("/tmp/s.png", "U"),
            vec!["apple", "sim", "screenshot", "/tmp/s.png", "--udid", "U"]
        );
        assert_eq!(
            apple_sim_shot_argv("/tmp/s.png", ""),
            vec!["apple", "sim", "screenshot", "/tmp/s.png"]
        );
        assert_eq!(
            apple_sim_install_argv("/tmp/A.app", ""),
            vec!["apple", "sim", "install", "/tmp/A.app"]
        );
        assert_eq!(
            apple_sim_launch_argv("com.x", "U"),
            vec!["apple", "sim", "launch", "com.x", "--udid", "U"]
        );
        assert_eq!(
            apple_scaffold_argv("ios-swiftui", "MyApp", "~/projects"),
            vec![
                "apple",
                "scaffold",
                "ios-swiftui",
                "MyApp",
                "--out",
                "~/projects"
            ]
        );
        assert_eq!(
            windows_setup_argv(false),
            vec!["windows", "setup-gnu", "--json"]
        );
        assert_eq!(
            windows_setup_argv(true),
            vec!["windows", "setup-gnu", "--install"]
        );
        assert_eq!(
            windows_cross_argv("/p"),
            vec!["windows", "cross", "--dir", "/p", "--release", "--dry-run"]
        );
        assert_eq!(
            windows_cross_argv(""),
            vec!["windows", "cross", "--release", "--dry-run"]
        );
        assert_eq!(
            windows_wine_argv("/p/a.exe"),
            vec!["windows", "run-wine", "/p/a.exe", "--dry-run"]
        );
        assert_eq!(linux_vm_list_argv(), vec!["linux", "vm", "list", "--json"]);
        assert_eq!(
            linux_vm_check_argv(),
            vec!["linux", "vm", "check", "--json"]
        );
        assert_eq!(
            linux_vm_create_argv("win11", "~/a.iso"),
            vec![
                "linux",
                "vm",
                "create",
                "--name",
                "win11",
                "--iso",
                "~/a.iso",
                "--dry-run"
            ]
        );
        assert_eq!(
            linux_vm_run_argv("win11", "~/a.iso"),
            vec![
                "linux",
                "vm",
                "run",
                "--name",
                "win11",
                "--iso",
                "~/a.iso",
                "--dry-run"
            ]
        );
        assert_eq!(
            linux_vm_run_argv("win11", ""),
            vec!["linux", "vm", "run", "--name", "win11", "--dry-run"]
        );
        assert_eq!(skill_list_argv(), vec!["skill", "list", "--json"]);
        assert_eq!(skill_argv("apple"), vec!["skill", "print", "apple"]);
        assert_eq!(skill_cmd("ios"), "skill print ios");
    }

    #[test]
    fn phone_quoting_blocks_injection() {
        assert_eq!(shell_sq("/a'b"), "'/a'\\''b'");
        assert_eq!(phone_path("~/my repo"), "\"$HOME\"/'my repo'");
        assert_eq!(phone_path("~"), "\"$HOME\"");
        assert_eq!(phone_path("/tmp/x; rm -rf /"), "'/tmp/x; rm -rf /'");
        assert_eq!(
            join_phone_args(&["android".into(), "install".into(), "/tmp/my app.apk".into()]),
            "android install '/tmp/my app.apk'"
        );
        assert_eq!(
            join_phone_args(&[
                "android".into(),
                "shot".into(),
                "--out".into(),
                "~/.cache/platform-dev/shot-1.png".into()
            ]),
            "android shot --out \"$HOME\"/'.cache/platform-dev/shot-1.png'"
        );
        let cmd = phone_cmd(&join_phone_args(&skill_argv("android")));
        assert!(cmd.contains("\"$HOME/.local/bin/platform-dev\""), "{cmd}");
        assert!(cmd.contains("\"$P\" skill print android 2>&1"), "{cmd}");
    }

    #[test]
    fn phone_skill_chunk_commands() {
        let start = phone_skill_start_cmd("skill-7.txt", "android");
        assert!(
            start.contains(
                "\"$P\" skill print android > \"$D/skill-7.txt\" 2> \"$D/skill-7.txt.err\""
            ),
            "{start}"
        );
        assert!(
            start.contains("echo \"EXIT=$?\"; wc -c < \"$D/skill-7.txt\""),
            "{start}"
        );
        assert_eq!(
            skill_chunk_cmd("skill-7.txt", 1, 45),
            "base64 \"$HOME/.cache/platform-dev/skill-7.txt\" | sed -n '1,45p'"
        );
        assert_eq!(
            skill_err_cmd("skill-7.txt"),
            "tail -c 350 \"$HOME/.cache/platform-dev/skill-7.txt.err\" 2>/dev/null || true"
        );
        assert_eq!(parse_start("EXIT=0\n6735\n"), (0, 6735));
        assert_eq!(parse_start("EXIT=127\n0\n"), (127, 0));
        assert_eq!(parse_start(""), (-1, 0));
    }

    #[test]
    fn base64_roundtrip_and_line_count() {
        assert_eq!(b64_decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(b64_decode("aGVs\nbG8=").unwrap(), b"hello");
        assert_eq!(b64_decode("").unwrap(), b"");
        assert!(b64_decode("@@@").is_err());
        assert_eq!(b64_lines(5591), 99);
        assert_eq!(b64_lines(1), 1);
        assert_eq!(b64_lines(58), 2);
    }

    #[test]
    fn tilde_expansion() {
        assert_eq!(expand_tilde_with("~/x", "/home/u"), "/home/u/x");
        assert_eq!(expand_tilde_with("~", "/home/u"), "/home/u");
        assert_eq!(expand_tilde_with(" /abs/path ", "/home/u"), "/abs/path");
        let plain = expand_tilde_tokens(vec!["android".into(), "--out".into(), "/tmp/x".into()]);
        assert_eq!(plain, vec!["android", "--out", "/tmp/x"]);
        let v = expand_tilde_tokens(vec![
            "--out".into(),
            "~/.cache/platform-dev/shot-1.png".into(),
        ]);
        assert!(!v[1].starts_with('~'), "{}", v[1]);
        assert!(
            v[1].ends_with("/.cache/platform-dev/shot-1.png"),
            "{}",
            v[1]
        );
    }

    #[test]
    fn apply_json_commands() {
        let mut s = State::default();
        apply_result(&mut s, Want::Doctor, 0, DOCTOR, "");
        assert!(s.doctor.is_some());
        assert!(s.error.is_empty());

        apply_result(&mut s, Want::Targets, 0, TARGETS, "");
        assert_eq!(targets_rows(s.targets.as_ref().unwrap()).len(), 4);

        apply_result(
            &mut s,
            Want::Avds,
            0,
            r#"{"sdk":"~/Android/Sdk","source":"emulator","avds":["lb33","lb34"]}"#,
            "",
        );
        assert!(s.avds.is_some());
        assert_eq!(s.avd, "lb33");

        apply_result(&mut s, Want::Devices, 0, DEVICES, "");
        assert_eq!(
            s.devices.as_ref().unwrap()["devices"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        apply_result(&mut s, Want::NdkEnv, 0, NDK, "");
        assert_eq!(
            s.ndk.as_ref().unwrap()["target"].as_str(),
            Some("aarch64-linux-android")
        );
        assert_eq!(s.ndk.as_ref().unwrap()["api"].as_u64(), Some(26));

        apply_result(
            &mut s,
            Want::AppleCheck,
            0,
            r#"{"available":false,"host":"linux","reason":"requires a macOS host with Xcode"}"#,
            "",
        );
        assert_eq!(
            s.apple.as_ref().unwrap()["available"].as_bool(),
            Some(false)
        );

        apply_result(&mut s, Want::VmList, 0, VM_LIST, "");
        assert_eq!(s.vm.as_ref().unwrap()["vms"].as_array().unwrap().len(), 1);

        apply_result(
            &mut s,
            Want::VmCheck,
            0,
            r#"{"kvm":true,"qemu_system":"/usr/bin/qemu-system-x86_64","notes":[]}"#,
            "",
        );
        assert_eq!(s.linux_check.as_ref().unwrap()["kvm"].as_bool(), Some(true));

        apply_result(&mut s, Want::SkillList, 0, SKILL_LIST, "");
        assert_eq!(s.skill_list.as_ref().unwrap().as_array().unwrap().len(), 2);

        apply_result(&mut s, Want::Doctor, 0, "not json", "boom");
        assert!(s.error.starts_with("Failed: doctor --json"), "{}", s.error);
    }

    #[test]
    fn apple_exit3_is_host_fact_not_error() {
        let mut s = State::default();
        apply_result(&mut s, Want::SimList, 3, SIM_LIST_LINUX, APPLE_STDERR);
        assert!(s.error.is_empty(), "{}", s.error);
        assert!(
            s.info.contains("requires a macOS host with Xcode"),
            "{}",
            s.info
        );
        assert!(s.info.contains("macos-latest"), "{}", s.info);
        assert_eq!(
            s.sim_list.as_ref().unwrap()["available"].as_bool(),
            Some(false)
        );
        assert!(s.output.is_empty());

        let mut s2 = State::default();
        apply_result(&mut s2, Want::SimBoot, 3, "", APPLE_STDERR);
        assert!(s2.error.is_empty(), "{}", s2.error);
        assert!(
            s2.info.contains("requires a macOS host with Xcode"),
            "{}",
            s2.info
        );
        assert!(s2.info.contains("macos-latest"), "{}", s2.info);
        assert!(s2.output.is_empty());

        // Non-JSON exit-3 stdout still becomes a fact.
        let mut s3 = State::default();
        apply_result(
            &mut s3,
            Want::SimInstall,
            3,
            "platform-dev: requires macOS",
            "",
        );
        assert!(s3.error.is_empty());
        assert!(s3.info.contains("requires macOS"), "{}", s3.info);
        assert!(s3.info.contains("macos-latest"));
        assert!(host_fact_code(3));
        assert!(!host_fact_code(0));
        assert!(!host_fact_code(1));
    }

    #[test]
    fn windows_setup_exit1_is_not_ready_not_error() {
        let mut s = State::default();
        apply_result(&mut s, Want::SetupGnu, 1, WIN_NOT_READY, "");
        assert!(s.error.is_empty(), "{}", s.error);
        assert!(s.info.contains("not ready"), "{}", s.info);
        assert!(s.info.contains("gcc-mingw-w64"), "{}", s.info);
        assert_eq!(s.win.as_ref().unwrap()["ready"].as_bool(), Some(false));
        assert!(setup_gnu_fact(&serde_json::from_str::<Value>(WIN_NOT_READY).unwrap()).is_some());
        assert!(setup_gnu_fact(&json!({"ready": true, "notes": []})).is_none());

        let mut ok = State::default();
        apply_result(
            &mut ok,
            Want::SetupGnu,
            0,
            r#"{"ready":true,"notes":[],"rust_target":"x86_64-pc-windows-gnu","mingw_gcc":"/usr/bin/gcc"}"#,
            "",
        );
        assert!(ok.error.is_empty());
        assert!(ok.info.is_empty());
        assert_eq!(ok.win.as_ref().unwrap()["ready"].as_bool(), Some(true));
    }

    #[test]
    fn failed_commands_show_real_error() {
        let mut s = State::default();
        apply_result(&mut s, Want::Logcat, 1, "", "adb: device offline");
        assert_eq!(s.error, "Failed: adb: device offline");
        assert_eq!(error_text(2, "bad output\n", ""), "Failed: bad output");
        assert_eq!(error_text(4, "", ""), "Failed: exit code 4");

        let mut missing = State::default();
        apply_result(
            &mut missing,
            Want::Doctor,
            127,
            "",
            "sh: 1: platform-dev: not found",
        );
        assert!(missing.error.starts_with("Failed: "), "{}", missing.error);
        assert!(
            missing.error.contains("not installed on the PC"),
            "{}",
            missing.error
        );
        assert!(missing.error.contains("install.sh"), "{}", missing.error);
    }

    #[test]
    fn text_commands_and_skill_print() {
        let mut s = State::default();
        apply_result(
            &mut s,
            Want::Boot,
            0,
            "booted emulator-5554 (AVD lb33)\n",
            "",
        );
        assert_eq!(s.output_title, "Android boot");
        assert!(s.output.contains("booted emulator-5554"), "{}", s.output);

        s.skill_platform = "android".into();
        apply_result(
            &mut s,
            Want::SkillPrint,
            0,
            "# Android dev and emulation\n\nbody\n",
            "",
        );
        assert!(s.output_skill);
        assert_eq!(s.output_title, "Skill: android");
        assert!(s.output.contains("# Android dev and emulation"));

        apply_result(
            &mut s,
            Want::Cross,
            0,
            "cargo build --target x86_64-pc-windows-gnu",
            "",
        );
        assert!(!s.output_skill);
        assert_eq!(s.output_title, "Windows cross (dry-run)");
        assert!(s.output.contains("cargo build"));

        apply_result(
            &mut s,
            Want::Scaffold,
            0,
            "created MyApp/App.swift\nnext: open in Xcode",
            "",
        );
        assert_eq!(s.output_title, "Apple scaffold");

        // A new failure replaces the error and keeps the raw output visible.
        apply_result(
            &mut s,
            Want::Install,
            1,
            "",
            "adb: failed to install: no space",
        );
        assert_eq!(s.error, "Failed: adb: failed to install: no space");
        assert_eq!(s.output_title, "Android install");
    }
}
