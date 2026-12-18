//! Craft Studio screen — the RUST ADOBE control surface, driven by the `craft-bridge`
//! (craft bridge CLI, repo artbridge-rs) over the 19 installed design apps' localhost control ports.
//!
//! Desktop runs `craft-bridge apps|open|methods|call|shot` on a background thread with
//! fixed argv (std::process::Command, never a shell). The CLI is the only writer to the
//! apps; this screen just lists apps, opens one, lists its methods, calls a method with
//! JSON params and asks for a screenshot. When the binary is missing the screen says so
//! plainly and shows how to install it — no invented app list.
use super::*;

const BIN: &str = "craft-bridge";
const PHONE_NOTE: &str = "Desktop only: the bridge and the ArtCraft apps run on this machine.";
const MISSING_MSG: &str =
    "craft-bridge is not installed on this machine (looked on PATH and in ~/.local/bin). Build artbridge-rs (cargo build --release) and install the binary to ~/.local/bin/craft-bridge, then press Refresh apps.";

const RED: Color32 = Color32::from_rgb(248, 81, 73);
const GREEN: Color32 = Color32::from_rgb(63, 185, 80);

type LocalRx = Option<(Want, Receiver<Result<(i32, String, String), String>>)>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Want {
    Apps,
    Open,
    Methods,
    Call,
    Shot,
}

impl Want {
    fn title(self) -> &'static str {
        match self {
            Want::Apps => "Apps",
            Want::Open => "Open app",
            Want::Methods => "Methods",
            Want::Call => "Call result",
            Want::Shot => "Screenshot",
        }
    }
}

/// One app row reported by `craft-bridge apps --json`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CraftApp {
    pub name: String,
    pub port: Option<u64>,
    pub installed: bool,
    pub control: bool,
    pub version: String,
}

#[derive(Default)]
pub(crate) struct State {
    init: bool,
    installed: Option<bool>,
    apps: Vec<CraftApp>,
    selected: String,
    methods: Vec<String>,
    method: String,
    params: String,
    call_result: String,
    shot_path: String,
    last_shot: String,
    loading: bool,
    started: Option<Instant>,
    local_rx: LocalRx,
    error: String,
    output: String,
    output_title: String,
    last_argv: Vec<String>,
    refresh_methods: bool,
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

fn str_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn port_of(v: &Value) -> Option<u64> {
    match v {
        Value::Number(_) => v.as_u64(),
        Value::String(s) => s.trim().trim_start_matches(':').parse().ok().or_else(|| {
            s.trim()
                .rsplit_once(':')
                .and_then(|(_, p)| p.trim().parse().ok())
        }),
        _ => None,
    }
}

fn app_from_value(name: &str, v: &Value) -> CraftApp {
    if v.is_object() {
        let n = str_of(&v["name"]);
        let n = if !n.is_empty() {
            n
        } else if !str_of(&v["app"]).is_empty() {
            str_of(&v["app"])
        } else if !str_of(&v["id"]).is_empty() {
            str_of(&v["id"])
        } else {
            name.to_string()
        };
        let port = port_of(&v["port"]).or_else(|| port_of(&v["default_port"]));
        // The real `apps --json` entry carries `installed` and `control` booleans.
        let installed = v["installed"].as_bool().unwrap_or(true);
        let control = v["control"].as_bool().unwrap_or(true);
        let version = {
            let ver = str_of(&v["version"]);
            if !ver.is_empty() {
                ver
            } else {
                str_of(&v["auth"])
            }
        };
        CraftApp {
            name: n,
            port,
            installed,
            control,
            version,
        }
    } else if v.is_number() || v.is_string() {
        CraftApp {
            name: name.to_string(),
            port: port_of(v),
            installed: true,
            control: true,
            version: String::new(),
        }
    } else {
        CraftApp {
            name: name.to_string(),
            port: None,
            installed: true,
            control: true,
            version: String::new(),
        }
    }
}

fn apps_from_value(v: &Value) -> Vec<CraftApp> {
    let mut out = Vec::new();
    if let Some(arr) = v.as_array() {
        for it in arr {
            if let Some(s) = it.as_str() {
                let (name, port) = split_name_port(s);
                out.push(CraftApp {
                    name: name.to_string(),
                    port,
                    installed: true,
                    control: true,
                    version: String::new(),
                });
            } else if it.is_object() {
                let a = app_from_value("", it);
                if !a.name.is_empty() {
                    out.push(a);
                }
            }
        }
        return out;
    }
    if let Some(obj) = v.as_object() {
        if let Some(arr) = obj.get("apps").and_then(|a| a.as_array()) {
            return apps_from_value(&Value::Array(arr.clone()));
        }
        for (k, val) in obj {
            if matches!(
                k.as_str(),
                "ok" | "tool" | "version" | "error" | "apps_dir" | "count" | "installed"
            ) {
                continue;
            }
            let a = app_from_value(k, val);
            if !a.name.is_empty() {
                out.push(a);
            }
        }
        return out;
    }
    out
}

fn split_name_port(s: &str) -> (&str, Option<u64>) {
    let t = s.trim();
    if let Some((name, port)) = t.rsplit_once(':') {
        if let Ok(p) = port.trim().parse::<u64>() {
            return (name.trim(), Some(p));
        }
    }
    (t, None)
}

/// Parse `craft-bridge apps --json` output: `{apps:[{name, default_port, installed, control, ...}]}`,
/// a bare array of objects, a `{name: {port}}` map, or plain `name[:port]` lines.
pub(crate) fn parse_apps_output(text: &str) -> Result<Vec<CraftApp>, String> {
    let t = text.trim();
    if t.is_empty() {
        return Err("empty output".into());
    }
    if let Ok(v) = serde_json::from_str::<Value>(t) {
        if v.is_object() && !v["error"].is_null() {
            return Err(str_of(&v["error"]));
        }
        let apps = apps_from_value(&v);
        if apps.is_empty() {
            return Err(format!(
                "no apps in output: {}",
                truncate_chars(&t.replace('\n', " "), 160)
            ));
        }
        return Ok(apps);
    }
    // Plain text fallback: one app per line (`name`, `name:port`, `name port ...`).
    let mut out = Vec::new();
    for line in t.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if line.starts_with('{') || line.to_ascii_lowercase().starts_with("error") {
            return Err(truncate_chars(line, 200).to_string());
        }
        // Skip the plain-table header and footer lines.
        if line.starts_with("APP ") || line.starts_with("apps dir:") {
            continue;
        }
        let first = line.split_whitespace().next().unwrap_or("");
        let (name, port) = split_name_port(first);
        let port = port.or_else(|| {
            line.split_whitespace()
                .skip(1)
                .find_map(|tok| tok.trim_start_matches(':').parse::<u64>().ok())
        });
        if name.is_empty() {
            continue;
        }
        out.push(CraftApp {
            name: name.to_string(),
            port,
            installed: !line.to_ascii_lowercase().contains("not installed"),
            control: true,
            version: String::new(),
        });
    }
    if out.is_empty() {
        return Err(format!("unrecognised output: {}", truncate_chars(t, 160)));
    }
    Ok(out)
}

fn push_method(out: &mut Vec<String>, name: &str) {
    let n = name.trim();
    if !n.is_empty() && !out.contains(&n.to_string()) {
        out.push(n.to_string());
    }
}

fn methods_from_text(out: &mut Vec<String>, text: &str) {
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        // `-cli commands` prints one or more tokens per line; the first slug is the name.
        let first = line.split_whitespace().next().unwrap_or("");
        let first = first.trim_end_matches(':');
        if !first.is_empty()
            && first
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'))
        {
            push_method(out, first);
        } else {
            push_method(out, line);
        }
    }
}

fn methods_from_value(out: &mut Vec<String>, v: &Value) {
    match v {
        Value::String(s) => methods_from_text(out, s),
        Value::Array(arr) => {
            for it in arr {
                methods_from_value(out, it);
            }
        }
        Value::Object(obj) => {
            // The bridge wraps the list as `{app, port, source, methods}`; control.methods
            // may itself return `{methods:[...]}` or `{commands:[{name}]}`.
            if let Some(m) = obj.get("methods") {
                methods_from_value(out, m);
                return;
            }
            if let Some(m) = obj.get("commands") {
                methods_from_value(out, m);
                return;
            }
            for key in ["name", "method", "id", "command"] {
                if let Some(s) = obj.get(key).and_then(|x| x.as_str()) {
                    push_method(out, s);
                    return;
                }
            }
        }
        _ => {}
    }
}

/// Parse `craft-bridge methods <app>`: `{app, port, source, methods}` where `methods` is a
/// string array, an object array or a `-cli commands` text blob; bare arrays and lines too.
pub(crate) fn parse_methods_output(text: &str) -> Result<Vec<String>, String> {
    let t = text.trim();
    if t.is_empty() {
        return Err("empty output".into());
    }
    if let Ok(v) = serde_json::from_str::<Value>(t) {
        let mut out = Vec::new();
        if !v.is_null() {
            if let Some(e) = v.get("error").and_then(|x| x.as_str()) {
                if !e.is_empty() {
                    return Err(e.to_string());
                }
            }
            methods_from_value(&mut out, &v);
        }
        if out.is_empty() {
            let extra = v
                .get("control_error")
                .and_then(|x| x.as_str())
                .map(|e| format!(" ({e})"))
                .unwrap_or_default();
            return Err(format!(
                "no methods in output{extra}: {}",
                truncate_chars(&t.replace('\n', " "), 160)
            ));
        }
        return Ok(out);
    }
    let mut out = Vec::new();
    methods_from_text(&mut out, t);
    if out.is_empty() {
        return Err(format!("unrecognised output: {}", truncate_chars(t, 160)));
    }
    Ok(out)
}

/// Validate and compact the JSON params string for `--params`. Empty means `{}`.
pub(crate) fn parse_params(raw: &str) -> Result<String, String> {
    let t = raw.trim();
    if t.is_empty() {
        return Ok("{}".into());
    }
    let v: Value =
        serde_json::from_str(t).map_err(|e| format!("params are not valid JSON: {e}"))?;
    serde_json::to_string(&v).map_err(|e| format!("params: {e}"))
}

/// `$ craft-bridge <argv>` plus exit code, stdout and stderr for the output log pane.
pub(crate) fn format_log(argv: &[String], code: i32, stdout: &str, stderr: &str) -> String {
    let mut s = format!("$ {BIN} {}\n", argv.join(" "));
    if code != 0 {
        s.push_str(&format!("[exit {code}]\n"));
    }
    let o = stdout.trim_end();
    if !o.is_empty() {
        s.push_str(o);
        s.push('\n');
    }
    let e = stderr.trim_end();
    if !e.is_empty() {
        s.push_str("stderr:\n");
        s.push_str(e);
        s.push('\n');
    }
    s.trim_end().to_string()
}

fn pretty_result(stdout: &str) -> String {
    match serde_json::from_str::<Value>(stdout.trim()) {
        Ok(v) => serde_json::to_string_pretty(&v).unwrap_or_else(|_| stdout.trim().to_string()),
        Err(_) => stdout.trim().to_string(),
    }
}

// ── argv builders (fixed argv; tests assert exact tokens) ────────────────────────────────────

fn apps_argv() -> Vec<String> {
    vec!["apps".into(), "--json".into()]
}

fn open_argv(app: &str) -> Vec<String> {
    vec!["open".into(), app.trim().to_string()]
}

fn methods_argv(app: &str) -> Vec<String> {
    vec!["methods".into(), app.trim().to_string()]
}

fn call_argv(app: &str, method: &str, params: &str) -> Vec<String> {
    vec![
        "call".into(),
        app.trim().to_string(),
        method.trim().to_string(),
        "--params".into(),
        params.to_string(),
    ]
}

fn shot_argv(app: &str, out: &str) -> Vec<String> {
    vec![
        "shot".into(),
        app.trim().to_string(),
        "--out".into(),
        out.trim().to_string(),
    ]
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

/// Run the CLI locally (never on the UI thread): plain `craft-bridge` first, then
/// `~/.local/bin/craft-bridge`. A missing binary is reported as "not installed".
#[cfg(not(target_os = "android"))]
fn run_local(argv: &[String]) -> Result<(i32, String, String), String> {
    let out = match std::process::Command::new(BIN).args(argv).output() {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let alt = home_dir()
                .map(|h| h.join(".local/bin").join(BIN))
                .ok_or_else(|| MISSING_MSG.to_string())?;
            match std::process::Command::new(&alt).args(argv).output() {
                Ok(o) => o,
                Err(_) => return Err(MISSING_MSG.to_string()),
            }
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

#[cfg(target_os = "android")]
fn run_local(_argv: &[String]) -> Result<(i32, String, String), String> {
    Err("desktop-only path".into())
}

fn error_text(code: i32, stdout: &str, stderr: &str) -> String {
    let body = if !stderr.trim().is_empty() {
        stderr.trim().to_string()
    } else if !stdout.trim().is_empty() {
        stdout.trim().to_string()
    } else {
        return format!("Failed: exit code {code}");
    };
    format!("Failed: {}", truncate_chars(&body, 400))
}

fn apply_result(
    st: &mut State,
    want: Want,
    argv: &[String],
    code: i32,
    stdout: &str,
    stderr: &str,
) {
    st.output = format_log(argv, code, stdout, stderr);
    st.output_title = want.title().into();
    if code != 0 {
        if want == Want::Open && code == 3 {
            // Documented "launched but the control port did not come up" exit.
            st.error = "Failed: open exited 3 — the app launched but its control port did not become ready (see output)".into();
        } else {
            st.error = error_text(code, stdout, stderr);
        }
        if want == Want::Apps {
            st.installed = Some(false);
        }
        return;
    }
    st.error.clear();
    match want {
        Want::Apps => match parse_apps_output(stdout) {
            Ok(apps) => {
                st.installed = Some(true);
                if !apps.iter().any(|a| a.name == st.selected) {
                    st.selected = apps.first().map(|a| a.name.clone()).unwrap_or_default();
                    st.methods.clear();
                    if !st.selected.is_empty() {
                        st.refresh_methods = true;
                    }
                }
                st.apps = apps;
            }
            Err(e) => {
                st.installed = Some(true);
                st.error = format!("Failed: apps: {e}");
            }
        },
        Want::Open => {
            // `open` prints {app, version, port, pid, ready, ...}; exit 3 means not ready.
            if let Ok(v) = serde_json::from_str::<Value>(stdout.trim()) {
                let name = str_of(&v["app"]);
                if let Some(a) = st.apps.iter_mut().find(|a| a.name == name) {
                    if let Some(p) = v["port"].as_u64() {
                        a.port = Some(p);
                    }
                }
            }
        }
        Want::Methods => match parse_methods_output(stdout) {
            Ok(m) => st.methods = m,
            Err(e) => st.error = format!("Failed: methods: {e}"),
        },
        Want::Call => {
            st.call_result = pretty_result(stdout);
        }
        Want::Shot => {
            let path = expand_tilde(&st.shot_path);
            match std::fs::metadata(&path) {
                Ok(m) => st.last_shot = format!("saved: {path} ({} bytes)", m.len()),
                Err(_) => {
                    let out = stdout.trim();
                    st.last_shot = if out.is_empty() {
                        format!("shot exited 0; no file yet at {path}")
                    } else {
                        format!("{out} · {path}")
                    };
                }
            }
        }
    }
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
            .font(FontId::new(if wide { 16.0 } else { 15.0 }, bold()))
            .color(fg),
    );
}

fn field_label(ui: &mut egui::Ui, sub: Color32, text: &str) {
    ui.label(RichText::new(text).color(sub).size(13.0));
}

fn mono_block(ui: &mut egui::Ui, text: &str, fg: Color32, max_h: f32) {
    egui::ScrollArea::both().max_height(max_h).show(ui, |ui| {
        ui.add(
            egui::Label::new(RichText::new(text).monospace().size(12.0).color(fg))
                .wrap()
                .selectable(true),
        );
    });
}

// ── screen ───────────────────────────────────────────────────────────────────────────────────

impl HermesApp {
    fn craft_busy(&self) -> bool {
        self.craft.loading || self.craft.local_rx.is_some()
    }

    /// Called each time the user navigates to this screen: read the app list.
    pub(crate) fn craft_open(&mut self) {
        if !self.craft.init {
            self.craft.init = true;
            if self.craft.params.trim().is_empty() {
                self.craft.params = "{}".into();
            }
        }
        if !self.craft_busy() {
            self.craft_run(Want::Apps, apps_argv());
        }
    }

    fn craft_poll(&mut self) {
        let mut done = None;
        if let Some((want, rx)) = &self.craft.local_rx {
            if let Ok(r) = rx.try_recv() {
                done = Some((*want, r));
            }
        }
        if let Some((want, r)) = done {
            self.craft.local_rx = None;
            self.craft.loading = false;
            match r {
                Ok((code, so, se)) => {
                    let argv = self.craft.last_argv.clone();
                    apply_result(&mut self.craft, want, &argv, code, &so, &se);
                }
                Err(e) => {
                    // A missing binary is a state, not a crash: show the install hint.
                    if e.contains("not installed") {
                        self.craft.installed = Some(false);
                    }
                    self.craft.error = format!("Failed: {e}");
                }
            }
            if self.craft.refresh_methods && !self.craft_busy() {
                self.craft.refresh_methods = false;
                if !self.craft.selected.is_empty() {
                    self.craft_run(Want::Methods, methods_argv(&self.craft.selected));
                    return;
                }
            }
        }
        if self.craft_busy() {
            self.ctx
                .request_repaint_after(std::time::Duration::from_millis(400));
        }
    }

    fn craft_run(&mut self, want: Want, args: Vec<String>) {
        if self.craft_busy() {
            self.craft.error = "Failed: a command is still running".into();
            return;
        }
        self.craft.error.clear();
        self.craft.started = Some(Instant::now());
        self.craft.loading = true;
        self.craft.last_argv = args.clone();

        if cfg!(target_os = "android") {
            self.craft.loading = false;
            self.craft.error = format!("Failed: {PHONE_NOTE}");
            return;
        }

        let (tx, rx) = channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let res = run_local(&args);
            let _ = tx.send(res);
            ctx.request_repaint();
        });
        self.craft.local_rx = Some((want, rx));
    }

    pub(crate) fn craft_ui(&mut self, ui: &mut egui::Ui) {
        if self.header(ui, "Craft Studio") {
            return;
        }
        self.craft_poll();
        let phone = cfg!(target_os = "android");
        let wide = self.wide;
        let busy = self.craft_busy();
        if busy {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(400));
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
        let mut copy: Option<String> = None;
        let mut pick_app: Option<String> = None;

        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "RUST ADOBE control surface: list the ArtCraft apps the bridge knows, open one on its control port, list its methods, call a method with JSON params and take a screenshot.",
                    )
                    .color(sub)
                    .size(14.0),
                )
                .wrap(),
            );
            if phone {
                ui.add(egui::Label::new(RichText::new(PHONE_NOTE).color(sub).size(13.0)).wrap());
            }
            ui.add_space(6.0);

            // Not installed state (honest, no fake apps).
            if self.craft.installed == Some(false) {
                card_frame(ui, card_bg, border, wide, |ui| {
                    ui.label(
                        RichText::new("Bridge not installed")
                            .font(FontId::new(if wide { 16.0 } else { 15.0 }, bold()))
                            .color(RED),
                    );
                    ui.add(
                        egui::Label::new(RichText::new(MISSING_MSG).color(fg).size(13.5))
                            .wrap()
                            .selectable(true),
                    );
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("Expected CLI: {BIN} apps | open <app> | methods <app> | call <app> <method> --params JSON | shot <app> --out f.png"))
                                .color(sub)
                                .size(12.0),
                        )
                        .wrap(),
                    );
                    if !busy && action_btn(ui, "Check again", phone, true, accent, card_bg) {
                        action = Some((Want::Apps, apps_argv()));
                    }
                });
                ui.add_space(8.0);
            }

            // Actions.
            card_frame(ui, card_bg, border, wide, |ui| {
                heading(ui, fg, "Actions", wide);
                ui.horizontal_wrapped(|ui| {
                    if !busy && action_btn(ui, "Refresh apps", phone, true, accent, card_bg) {
                        action = Some((Want::Apps, apps_argv()));
                    }
                    if !busy
                        && !self.craft.selected.is_empty()
                        && action_btn(ui, "Reload methods", phone, false, accent, card_bg)
                    {
                        action = Some((Want::Methods, methods_argv(&self.craft.selected)));
                    }
                });
                if busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        let secs = self.craft.started.map(|t| t.elapsed().as_secs()).unwrap_or(0);
                        ui.label(RichText::new(format!("Running craft-bridge… {secs}s")).color(sub).size(13.0));
                    });
                }
            });
            ui.add_space(8.0);

            if !self.craft.error.is_empty() {
                ui.add(
                    egui::Label::new(RichText::new(&self.craft.error).color(Color32::LIGHT_RED).size(14.0))
                        .wrap()
                        .selectable(true),
                );
                ui.add_space(4.0);
            }

            // Apps.
            if self.craft.installed != Some(false) {
                card_frame(ui, card_bg, border, wide, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        heading(ui, fg, "Apps", wide);
                        ui.label(
                            RichText::new(format!("{} app(s)", self.craft.apps.len()))
                                .color(sub)
                                .size(13.0),
                        );
                    });
                    if self.craft.apps.is_empty() {
                        let msg = if busy {
                            "Reading the app list…"
                        } else {
                            "No apps reported yet — press Refresh apps."
                        };
                        ui.label(RichText::new(msg).color(sub).size(13.0));
                    }
                    for app in &self.craft.apps {
                        let sel = self.craft.selected == app.name;
                        ui.horizontal_wrapped(|ui| {
                            let port = app
                                .port
                                .map(|p| format!(":{p}"))
                                .unwrap_or_else(|| "port ?".into());
                            let label = if app.version.is_empty() {
                                format!("{} {}", app.name, port)
                            } else {
                                format!("{} {} · {}", app.name, port, app.version)
                            };
                            if ui.selectable_label(sel, label).clicked() {
                                pick_app = Some(app.name.clone());
                            }
                            let state = if !app.installed {
                                "not installed"
                            } else if app.control {
                                "installed · control"
                            } else {
                                "installed · no control port"
                            };
                            ui.label(
                                RichText::new(state)
                                    .color(if app.installed && app.control { GREEN } else { sub })
                                    .size(12.0),
                            );
                            if !busy && action_btn(ui, "Open", phone, false, accent, card_bg) {
                                pick_app = Some(app.name.clone());
                                action = Some((Want::Open, open_argv(&app.name)));
                            }
                            if !busy && action_btn(ui, "Methods", phone, false, accent, card_bg) {
                                pick_app = Some(app.name.clone());
                            }
                        });
                    }
                });
                ui.add_space(6.0);
            }

            let selected = self.craft.selected.clone();

            // Methods.
            card_frame(ui, card_bg, border, wide, |ui| {
                ui.horizontal_wrapped(|ui| {
                    heading(ui, fg, "Methods", wide);
                    if selected.is_empty() {
                        ui.label(RichText::new("select an app first").color(sub).size(13.0));
                    } else {
                        let port = self
                            .craft
                            .apps
                            .iter()
                            .find(|a| a.name == selected)
                            .and_then(|a| a.port);
                        let p = port.map(|p| format!(" · port {p}")).unwrap_or_default();
                        ui.label(RichText::new(format!("{selected}{p}")).color(sub).size(13.0));
                    }
                });
                if self.craft.methods.is_empty() {
                    ui.label(RichText::new("No methods loaded — press Methods on an app.").color(sub).size(13.0));
                } else {
                    let cur = self.craft.method.clone();
                    let mut pick: Option<String> = None;
                    egui::ScrollArea::vertical()
                        .max_height(200.0)
                        .id_salt("craft_methods")
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                for m in &self.craft.methods {
                                    if chip_btn(ui, m, cur == *m, phone, accent, card_bg, border, fg) {
                                        pick = Some(m.clone());
                                    }
                                }
                            });
                        });
                    if let Some(p) = pick {
                        self.craft.method = p;
                    }
                }
            });
            ui.add_space(6.0);

            // Call.
            card_frame(ui, card_bg, border, wide, |ui| {
                heading(ui, fg, "Call", wide);
                field_label(ui, sub, "Method");
                ui.add(
                    egui::TextEdit::singleline(&mut self.craft.method)
                        .hint_text("e.g. info  or  ui.render")
                        .desired_width(f32::INFINITY)
                        .font(FontId::new(if phone { 17.0 } else { 13.5 }, FontFamily::Monospace)),
                );
                field_label(ui, sub, "Params (JSON)");
                ui.add(
                    egui::TextEdit::multiline(&mut self.craft.params)
                        .hint_text("{\"path\": \"/tmp/out.png\"}")
                        .desired_width(f32::INFINITY)
                        .desired_rows(3)
                        .font(FontId::new(if phone { 16.0 } else { 13.0 }, FontFamily::Monospace)),
                );
                ui.add_space(4.0);
                if !busy && action_btn(ui, "Call", phone, true, accent, card_bg) {
                    if selected.is_empty() {
                        self.craft.error = "Failed: select an app first".into();
                    } else if self.craft.method.trim().is_empty() {
                        self.craft.error = "Failed: enter a method first".into();
                    } else {
                        match parse_params(&self.craft.params) {
                            Ok(p) => action = Some((Want::Call, call_argv(&selected, &self.craft.method, &p))),
                            Err(e) => self.craft.error = format!("Failed: {e}"),
                        }
                    }
                }
                if !self.craft.call_result.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Result").color(sub).size(13.0));
                        if action_btn(ui, "Copy", phone, false, accent, card_bg) {
                            copy = Some(self.craft.call_result.clone());
                        }
                    });
                    mono_block(ui, &self.craft.call_result, fg, 280.0);
                }
            });
            ui.add_space(6.0);

            // Screenshot.
            card_frame(ui, card_bg, border, wide, |ui| {
                heading(ui, fg, "Screenshot", wide);
                field_label(ui, sub, "Save path");
                ui.add(
                    egui::TextEdit::singleline(&mut self.craft.shot_path)
                        .hint_text("~/.cache/craft-bridge/shot.png")
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(4.0);
                if !busy && action_btn(ui, "Screenshot", phone, false, accent, card_bg) {
                    if selected.is_empty() {
                        self.craft.error = "Failed: select an app first".into();
                    } else {
                        if self.craft.shot_path.trim().is_empty() {
                            self.craft.shot_path = format!("~/.cache/craft-bridge/shot-{}.png", nanos());
                        }
                        let out = expand_tilde(&self.craft.shot_path);
                        action = Some((Want::Shot, shot_argv(&selected, &out)));
                    }
                }
                if !self.craft.last_shot.is_empty() {
                    ui.add(
                        egui::Label::new(RichText::new(&self.craft.last_shot).color(fg).size(13.0))
                            .wrap()
                            .selectable(true),
                    );
                }
            });
            ui.add_space(6.0);

            // Output log.
            if !self.craft.output.is_empty() {
                card_frame(ui, card_bg, border, wide, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let title = if self.craft.output_title.is_empty() {
                            "Output".to_string()
                        } else {
                            self.craft.output_title.clone()
                        };
                        heading(ui, fg, &title, wide);
                        if action_btn(ui, "Copy", phone, false, accent, card_bg) {
                            copy = Some(self.craft.output.clone());
                        }
                    });
                    mono_block(ui, &self.craft.output, fg, 260.0);
                });
                ui.add_space(6.0);
            }

            ui.add(
                egui::Label::new(
                    RichText::new(format!(
                        "CLI: {BIN} apps | open <app> | methods <app> | call <app> <method> --params JSON | shot <app> --out f.png"
                    ))
                    .color(sub)
                    .size(12.0),
                )
                .wrap(),
            );
        });

        if let Some(app) = pick_app {
            let changed = self.craft.selected != app;
            self.craft.selected = app;
            if changed && !busy {
                self.craft.methods.clear();
                action = Some((Want::Methods, methods_argv(&self.craft.selected)));
            }
        }
        if let Some(t) = copy {
            ui.ctx().copy_text(t);
            self.status = "Copied Craft Studio output".into();
        }
        if let Some((want, args)) = action {
            self.craft_run(want, args);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argv_builders_match_the_cli() {
        assert_eq!(apps_argv(), vec!["apps", "--json"]);
        assert_eq!(open_argv("cadcraft"), vec!["open", "cadcraft"]);
        assert_eq!(methods_argv("cadcraft"), vec!["methods", "cadcraft"]);
        assert_eq!(
            call_argv("cadcraft", "info", "{}"),
            vec!["call", "cadcraft", "info", "--params", "{}"]
        );
        assert_eq!(
            shot_argv("texturecraft", "/tmp/shot.png"),
            vec!["shot", "texturecraft", "--out", "/tmp/shot.png"]
        );
    }

    #[test]
    fn parse_apps_json_array_of_objects() {
        let apps = parse_apps_output(
            r#"[{"name":"cadcraft","port":7311,"installed":true,"control":true},{"name":"wordcraft","port":"7312","installed":false,"control":true}]"#,
        )
        .unwrap();
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].name, "cadcraft");
        assert_eq!(apps[0].port, Some(7311));
        assert!(apps[0].installed && apps[0].control);
        assert_eq!(apps[1].port, Some(7312));
        assert!(!apps[1].installed);
    }

    #[test]
    fn parse_apps_json_bridge_envelope_and_map_shapes() {
        // Real `craft-bridge apps --json` envelope: {apps_dir, count, installed, apps:[...]}.
        let real = r#"{"apps_dir":"/x/apps","count":2,"installed":1,"apps":[
            {"name":"cadcraft","version":"0.21.0","default_port":7311,"installed":true,"control":true,"auth":"token"},
            {"name":"craft-anything","version":"0.7.0","default_port":7400,"installed":false,"control":false,"auth":"none"}
        ]}"#;
        let apps = parse_apps_output(real).unwrap();
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].name, "cadcraft");
        assert_eq!(apps[0].port, Some(7311));
        assert_eq!(apps[0].version, "0.21.0");
        assert!(apps[0].installed && apps[0].control);
        assert_eq!(apps[1].name, "craft-anything");
        assert!(!apps[1].installed);
        assert!(!apps[1].control);

        let map = parse_apps_output(r#"{"filmcraft":{"port":7420},"anicraft":7421}"#).unwrap();
        assert_eq!(map.len(), 2);
        assert!(map
            .iter()
            .any(|a| a.name == "filmcraft" && a.port == Some(7420)));
        assert!(map
            .iter()
            .any(|a| a.name == "anicraft" && a.port == Some(7421)));
    }

    #[test]
    fn parse_apps_plain_table_and_lines() {
        let table = "APP             VERSION  CONTROL AUTH        DEFAULT     PATH\ncadcraft        0.21.0   yes     token       7311        /x/cadcraft.AppImage\ncraft-anything  0.7.0    no      none        7400        (not installed)\n\napps dir: /x  (installed 1/2)\n";
        let apps = parse_apps_output(table).unwrap();
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].name, "cadcraft");
        assert_eq!(apps[0].port, Some(7311));
        assert!(apps
            .iter()
            .any(|a| a.name == "craft-anything" && !a.installed));

        let lines = parse_apps_output("cadcraft:7311 running\nphotocraft 7312\n").unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].name, "cadcraft");
        assert_eq!(lines[0].port, Some(7311));
        assert_eq!(lines[1].port, Some(7312));
    }

    #[test]
    fn parse_apps_errors() {
        assert!(parse_apps_output("").is_err());
        assert!(parse_apps_output("error: bridge not installed").is_err());
        assert!(parse_apps_output(r#"{"ok":true,"apps":[]}"#).is_err());
        assert!(parse_apps_output(r#"{"error":"bridge not installed"}"#)
            .unwrap_err()
            .contains("not installed"));
    }

    #[test]
    fn parse_methods_handles_json_and_lines() {
        assert_eq!(
            parse_methods_output(r#"["info","ui.render","ui.screenshot"]"#).unwrap(),
            vec!["info", "ui.render", "ui.screenshot"]
        );
        assert_eq!(
            parse_methods_output(r#"[{"name":"info"},{"method":"run"}]"#).unwrap(),
            vec!["info", "run"]
        );
        assert_eq!(
            parse_methods_output(
                r#"{"app":"cadcraft","port":7311,"source":"control.methods","methods":["engine.execute","info"]}"#
            )
            .unwrap(),
            vec!["engine.execute", "info"]
        );
        assert_eq!(
            parse_methods_output(
                r#"{"app":"cadcraft","source":"cli:commands","methods":"info\nrender\nrender-seq\n"}"#
            )
            .unwrap(),
            vec!["info", "render", "render-seq"]
        );
        assert_eq!(
            parse_methods_output(r#"{"methods":{"commands":[{"name":"info"},{"id":"run"}]}}"#)
                .unwrap(),
            vec!["info", "run"]
        );
        assert_eq!(
            parse_methods_output("info\nui.render\n\n").unwrap(),
            vec!["info", "ui.render"]
        );
        assert!(parse_methods_output("").is_err());
        assert!(parse_methods_output(r#"{"error":"unknown app"}"#)
            .unwrap_err()
            .contains("unknown app"));
    }

    #[test]
    fn parse_params_validates_and_compacts() {
        assert_eq!(parse_params("").unwrap(), "{}");
        assert_eq!(parse_params("  ").unwrap(), "{}");
        assert_eq!(parse_params(" { \"a\" : 1 } ").unwrap(), r#"{"a":1}"#);
        assert!(parse_params("{not json").is_err());
        assert!(parse_params("\"oops").is_err());
    }

    #[test]
    fn format_log_shows_argv_exit_and_streams() {
        let argv = vec!["open".to_string(), "cadcraft".to_string()];
        let log = format_log(&argv, 0, "{\"ok\":true}\n", "");
        assert_eq!(log, "$ craft-bridge open cadcraft\n{\"ok\":true}");
        let log = format_log(&argv, 1, "", "no such app: cadcraft");
        assert!(log.contains("[exit 1]"));
        assert!(log.contains("stderr:\nno such app: cadcraft"));
    }

    #[test]
    fn result_pretty_prints_json() {
        assert_eq!(pretty_result("{\"ok\":true}"), "{\n  \"ok\": true\n}");
        assert_eq!(pretty_result("plain text\n"), "plain text");
    }

    #[test]
    fn tilde_expansion() {
        assert_eq!(
            expand_tilde_with("~/x/shot.png", "/home/u"),
            "/home/u/x/shot.png"
        );
        assert_eq!(expand_tilde_with("/tmp/x.png", "/home/u"), "/tmp/x.png");
        assert_eq!(expand_tilde_with("~", "/home/u"), "/home/u");
    }

    /// Locate the bridge on PATH or in ~/.local/bin; None means skip the live test.
    fn find_bin() -> Option<std::path::PathBuf> {
        if std::process::Command::new(BIN)
            .arg("--version")
            .output()
            .is_ok()
        {
            return Some(std::path::PathBuf::from(BIN));
        }
        let alt = home_dir()?.join(".local/bin").join(BIN);
        alt.is_file().then_some(alt)
    }

    #[test]
    fn real_cli_apps_lists_parseable_output() {
        let Some(bin) = find_bin() else {
            eprintln!("skipping: {BIN} not installed");
            return;
        };
        let out = std::process::Command::new(&bin)
            .arg("apps")
            .arg("--json")
            .output()
            .expect("spawn craft-bridge");
        assert!(
            out.status.success(),
            "apps --json failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let apps =
            parse_apps_output(&String::from_utf8_lossy(&out.stdout)).expect("apps output parses");
        assert!(!apps.is_empty(), "no apps reported by craft-bridge");
    }
}
