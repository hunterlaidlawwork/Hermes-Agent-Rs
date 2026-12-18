//! Hermes Port screen — integrates `hermes-port-rs` (binary `hermes-port`): port a machine's
//! prior AI setup into Hermes.
//!
//! Sections: Scan (what was found, masked values only), Plan (what would go where),
//! Apply (dry run then `--yes`, both gated by the CLI's own `--yes` rule), Rebuild
//! (candidates from `rebuild-plan`, checkbox selection, Rebuild selected / Rebuild all,
//! job queue from `rebuild --status`) and an output log pane with the exact argv and exit
//! code of the last run.
//!
//! Desktop runs `hermes-port ...` locally on a background thread (std::process::Command,
//! fixed argv, JSON via `--json`). The phone cannot spawn processes, so this screen is
//! desktop-only; the `/port` plugin and `hermes port` CLI cover the phone/gateway side.
use super::*;

const BIN: &str = "hermes-port";
const PHONE_NOTE: &str = "Desktop only: the phone reaches the same features through `/port` and `hermes port` on the gateway host.";

const RED: Color32 = Color32::from_rgb(248, 81, 73);

type LocalRx = Option<(Want, Receiver<Result<(i32, String, String), String>>)>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Want {
    Scan,
    Plan,
    ApplyDry,
    ApplyYes,
    RebuildPlan,
    RebuildStatus,
    Rebuild,
}

impl Want {
    fn title(self) -> &'static str {
        match self {
            Want::Scan => "Scan",
            Want::Plan => "Plan",
            Want::ApplyDry => "Apply (dry run)",
            Want::ApplyYes => "Apply",
            Want::RebuildPlan => "Rebuild plan",
            Want::RebuildStatus => "Rebuild queue",
            Want::Rebuild => "Rebuild",
        }
    }
}

/// One rebuild candidate from `rebuild-plan --json` (fixed fields of `Candidate`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct RebuildItem {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub path: String,
    pub effort: String,
    pub proposed_repo: String,
    pub proposed_crate: String,
    pub proposed_bin: String,
    pub gui: String,
    pub summary: String,
}

#[derive(Default)]
pub(crate) struct State {
    init: bool,
    scan: Option<Value>,
    plan: Option<Value>,
    apply: Option<Value>,
    rebuild_plan: Option<Value>,
    rebuild_status: Option<Value>,
    selected: Vec<String>,
    confirm_apply: bool,
    confirm_rebuild: bool,
    loading: bool,
    started: Option<Instant>,
    local_rx: LocalRx,
    error: String,
    output: String,
    output_title: String,
    refresh_status: bool,
    last_argv: Vec<String>,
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

fn parse_json_output(stdout: &str) -> Result<Value, String> {
    let text = stdout.trim();
    if text.is_empty() {
        return Err("empty output".into());
    }
    serde_json::from_str::<Value>(text)
        .map_err(|e| format!("unexpected output ({e}): {}", truncate_chars(text, 160)))
}

fn u64_of(v: &Value) -> u64 {
    v.as_u64()
        .or_else(|| v.as_i64().map(|n| n.max(0) as u64))
        .unwrap_or(0)
}

fn str_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// `$ hermes-port <argv>` plus exit code, stdout and stderr for the output log pane.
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

/// Counts grid for `scan --json`: fixed order so the screen never reshuffles.
pub(crate) fn scan_counts(v: &Value) -> Vec<(&'static str, u64)> {
    let c = &v["counts"];
    [
        ("providers", "providers"),
        ("oauth", "provider_oauth"),
        ("sessions", "sessions"),
        ("skills", "skills"),
        ("commands", "commands"),
        ("agents", "agents"),
        ("memory", "memory"),
        ("plugins", "plugins"),
        ("profiles", "profiles"),
        ("repos", "repos"),
        ("mcp", "mcp"),
        ("configs", "configs"),
        ("messages", "messages"),
    ]
    .into_iter()
    .map(|(label, key)| (label, u64_of(&c[key])))
    .collect()
}

/// Provider rows from `scan --json`: masked fingerprints only (the CLI never prints secrets).
pub(crate) fn provider_lines(v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for p in v["providers"].as_array().into_iter().flatten() {
        let state = if p["already_present"].as_bool() == Some(true) {
            "present"
        } else if p["in_registry"].as_bool() == Some(true) {
            "in registry"
        } else {
            "new"
        };
        out.push(format!(
            "{} ({}) · {} · {} · {} · {} · {}",
            str_of(&p["provider"]),
            str_of(&p["display"]),
            str_of(&p["kind"]),
            str_of(&p["source_kind"]),
            str_of(&p["source"]),
            str_of(&p["masked"]),
            state
        ));
    }
    out
}

/// Plan rows from `plan --json`: `[action] kind name — dest (reason)`.
pub(crate) fn plan_lines(v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for it in v["items"].as_array().into_iter().flatten() {
        let action = str_of(&it["action"]);
        let mut line = format!(
            "[{}] {} {} — {}",
            if action.is_empty() { "?" } else { &action },
            str_of(&it["kind"]),
            str_of(&it["name"]),
            str_of(&it["dest"])
        );
        let reason = str_of(&it["reason"]);
        if !reason.is_empty() {
            line.push_str(" (");
            line.push_str(&reason);
            line.push(')');
        }
        if it["conflict"].as_bool() == Some(true) {
            line.push_str(" [conflict]");
        }
        out.push(line);
    }
    out
}

/// One-line summary of an `apply --json` result.
pub(crate) fn apply_summary(v: &Value) -> String {
    let c = &v["counts"];
    let mut s = format!(
        "written {} · merged {} · unchanged {} · skipped {} · manual {} · would write {} · failed {}",
        u64_of(&c["written"]),
        u64_of(&c["merged"]),
        u64_of(&c["unchanged"]),
        u64_of(&c["skipped"]),
        u64_of(&c["manual"]),
        u64_of(&c["would_write"]),
        u64_of(&c["failed"])
    );
    let note = str_of(&v["note"]);
    if !note.is_empty() {
        s.push_str(" — ");
        s.push_str(&note);
    }
    let backups = v["backups"].as_array().map(|a| a.len()).unwrap_or(0);
    if backups > 0 {
        s.push_str(&format!(" · {backups} backup(s)"));
    }
    s
}

/// Rebuild candidates from `rebuild-plan --json`.
pub(crate) fn rebuild_items(v: &Value) -> Vec<RebuildItem> {
    let mut out = Vec::new();
    for it in v["items"].as_array().into_iter().flatten() {
        let name = str_of(&it["name"]);
        let id = str_of(&it["id"]);
        let id = if id.is_empty() { name.clone() } else { id };
        if id.is_empty() {
            continue;
        }
        out.push(RebuildItem {
            id,
            name,
            kind: str_of(&it["kind"]),
            path: str_of(&it["path"]),
            effort: str_of(&it["effort"]),
            proposed_repo: str_of(&it["proposed_repo"]),
            proposed_crate: str_of(&it["proposed_crate"]),
            proposed_bin: str_of(&it["proposed_bin"]),
            gui: str_of(&it["gui"]),
            summary: str_of(&it["summary"]),
        });
    }
    out
}

/// Job rows from `rebuild --status --json` (or `rebuild --yes --json`).
pub(crate) fn job_lines(v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for j in v["jobs"].as_array().into_iter().flatten() {
        let sha = str_of(&j["sha"]);
        let mut line = format!(
            "{} · {} · {} · {}",
            str_of(&j["id"]),
            str_of(&j["name"]),
            str_of(&j["status"]),
            str_of(&j["repo"])
        );
        if !sha.is_empty() {
            line.push_str(" · ");
            line.push_str(&truncate_chars(&sha, 12));
        }
        let msg = str_of(&j["message"]);
        if !msg.is_empty() {
            line.push_str(" — ");
            line.push_str(&truncate_chars(&msg, 120));
        }
        out.push(line);
    }
    out
}

fn counts_line(v: &Value) -> String {
    let c = &v["counts"];
    format!(
        "{} import · {} merge · {} manual · {} skip · {} conflict",
        u64_of(&c["import"]),
        u64_of(&c["merge"]),
        u64_of(&c["manual"]),
        u64_of(&c["skip"]),
        u64_of(&c["conflict"])
    )
}

// ── argv builders (fixed argv; tests assert exact tokens) ────────────────────────────────────

fn scan_argv() -> Vec<String> {
    vec!["scan".into(), "--json".into()]
}

fn plan_argv() -> Vec<String> {
    vec!["plan".into(), "--json".into()]
}

fn apply_argv(yes: bool) -> Vec<String> {
    vec![
        "apply".into(),
        if yes {
            "--yes".into()
        } else {
            "--dry-run".into()
        },
        "--json".into(),
    ]
}

fn rebuild_plan_argv() -> Vec<String> {
    vec!["rebuild-plan".into(), "--json".into()]
}

fn rebuild_status_argv() -> Vec<String> {
    vec!["rebuild".into(), "--status".into(), "--json".into()]
}

/// `rebuild --select a,b [--dry-run|--yes] --json`; names come from the checked candidates.
fn rebuild_select_argv(ids: &[String], yes: bool) -> Vec<String> {
    vec![
        "rebuild".into(),
        "--select".into(),
        ids.join(","),
        if yes {
            "--yes".into()
        } else {
            "--dry-run".into()
        },
        "--json".into(),
    ]
}

fn rebuild_all_argv(yes: bool) -> Vec<String> {
    vec![
        "rebuild".into(),
        "--all".into(),
        if yes {
            "--yes".into()
        } else {
            "--dry-run".into()
        },
        "--json".into(),
    ]
}

/// Run the CLI locally (never on the UI thread): plain `hermes-port` first, then
/// `~/.local/bin/hermes-port` when it is not on PATH.
#[cfg(not(target_os = "android"))]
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
                .map_err(|e2| format!("{BIN} is not installed on this machine ({e2}) — run hermes-port-rs/install.sh"))?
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
        // Exit 2 is a documented refusal (e.g. unknown rebuild name) — show the real message.
        let msg = parse_json_output(stdout)
            .ok()
            .and_then(|v| {
                let e = str_of(&v["error"]);
                (!e.is_empty()).then_some(e)
            })
            .unwrap_or_else(|| error_text(code, stdout, stderr));
        st.error = if msg.starts_with("Failed") {
            msg
        } else {
            format!("Failed: {msg}")
        };
        return;
    }
    match parse_json_output(stdout) {
        Ok(v) => {
            st.error.clear();
            match want {
                Want::Scan => st.scan = Some(v),
                Want::Plan => st.plan = Some(v),
                Want::RebuildPlan => {
                    // Drop selections that are no longer candidates.
                    let ids: Vec<String> = rebuild_items(&v).into_iter().map(|i| i.id).collect();
                    st.selected.retain(|s| ids.contains(s));
                    st.rebuild_plan = Some(v);
                }
                Want::RebuildStatus => st.rebuild_status = Some(v),
                Want::ApplyDry | Want::ApplyYes => st.apply = Some(v),
                Want::Rebuild => {
                    st.rebuild_status = Some(v);
                    st.refresh_status = true;
                }
            }
        }
        Err(e) => st.error = format!("Failed: {e}"),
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

fn kv_line(ui: &mut egui::Ui, k: &str, v: &str, sub: Color32, fg: Color32) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(k).color(sub).size(13.0));
        ui.add(
            egui::Label::new(RichText::new(v).color(fg).size(13.0))
                .wrap()
                .selectable(true),
        );
    });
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
    fn port_busy(&self) -> bool {
        self.port.loading || self.port.local_rx.is_some()
    }

    /// Called each time the user navigates to this screen: read the scan (read-only).
    pub(crate) fn port_open(&mut self) {
        if !self.port.init {
            self.port.init = true;
        }
        if !self.port_busy() {
            self.port_run(Want::Scan, scan_argv());
        }
    }

    fn port_poll(&mut self) {
        let mut done = None;
        if let Some((want, rx)) = &self.port.local_rx {
            if let Ok(r) = rx.try_recv() {
                done = Some((*want, r));
            }
        }
        if let Some((want, r)) = done {
            self.port.local_rx = None;
            self.port.loading = false;
            match r {
                Ok((code, so, se)) => {
                    let argv = self.port.last_argv.clone();
                    apply_result(&mut self.port, want, &argv, code, &so, &se);
                }
                Err(e) => self.port.error = format!("Failed: {e}"),
            }
            if want == Want::RebuildPlan
                && self.port.rebuild_plan.is_some()
                && self.port.rebuild_status.is_none()
            {
                self.port_run(Want::RebuildStatus, rebuild_status_argv());
                return;
            }
            if self.port.refresh_status && !self.port_busy() {
                self.port.refresh_status = false;
                self.port_run(Want::RebuildStatus, rebuild_status_argv());
            }
        }
        if self.port_busy() {
            self.ctx
                .request_repaint_after(std::time::Duration::from_millis(400));
        }
    }

    fn port_run(&mut self, want: Want, args: Vec<String>) {
        if self.port_busy() {
            self.port.error = "Failed: a command is still running".into();
            return;
        }
        self.port.error.clear();
        self.port.started = Some(Instant::now());
        self.port.loading = true;
        self.port.last_argv = args.clone();

        if cfg!(target_os = "android") {
            self.port.loading = false;
            self.port.error = format!("Failed: {PHONE_NOTE}");
            return;
        }

        let (tx, rx) = channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let res = run_local(&args);
            let _ = tx.send(res);
            ctx.request_repaint();
        });
        self.port.local_rx = Some((want, rx));
    }

    pub(crate) fn port_ui(&mut self, ui: &mut egui::Ui) {
        if self.header(ui, "Hermes Port") {
            return;
        }
        self.port_poll();
        let phone = cfg!(target_os = "android");
        let wide = self.wide;
        let busy = self.port_busy();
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
        let mut toggle_sel: Option<(String, bool)> = None;
        let items = self
            .port
            .rebuild_plan
            .as_ref()
            .map(rebuild_items)
            .unwrap_or_default();

        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "Port a machine's prior AI setup into Hermes: scan providers/keys/chats/skills/repos/MCP (masked values only), plan where each goes, apply safely, and rebuild old non-Rust projects in Rust.",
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

            // Actions.
            card_frame(ui, card_bg, border, wide, |ui| {
                heading(ui, fg, "Actions", wide);
                ui.horizontal_wrapped(|ui| {
                    if !busy && action_btn(ui, "Scan", phone, true, accent, card_bg) {
                        action = Some((Want::Scan, scan_argv()));
                    }
                    if !busy && action_btn(ui, "Plan", phone, false, accent, card_bg) {
                        action = Some((Want::Plan, plan_argv()));
                    }
                    if !busy && action_btn(ui, "Rebuild plan", phone, false, accent, card_bg) {
                        action = Some((Want::RebuildPlan, rebuild_plan_argv()));
                    }
                    if !busy && action_btn(ui, "Queue status", phone, false, accent, card_bg) {
                        action = Some((Want::RebuildStatus, rebuild_status_argv()));
                    }
                });
                if busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        let secs = self.port.started.map(|t| t.elapsed().as_secs()).unwrap_or(0);
                        ui.label(RichText::new(format!("Running hermes-port… {secs}s")).color(sub).size(13.0));
                    });
                }
            });
            ui.add_space(8.0);

            if !self.port.error.is_empty() {
                ui.add(
                    egui::Label::new(RichText::new(&self.port.error).color(Color32::LIGHT_RED).size(14.0))
                        .wrap()
                        .selectable(true),
                );
                ui.add_space(4.0);
            }

            // Scan.
            if let Some(s) = self.port.scan.clone() {
                card_frame(ui, card_bg, border, wide, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        heading(ui, fg, "Scan", wide);
                        ui.label(
                            RichText::new(format!(
                                "{} {} · {}",
                                str_of(&s["tool"]),
                                str_of(&s["version"]),
                                str_of(&s["generated_at"])
                            ))
                            .color(sub)
                            .size(12.0),
                        );
                    });
                    let counts = scan_counts(&s);
                    ui.horizontal_wrapped(|ui| {
                        for (label, n) in counts {
                            ui.label(
                                RichText::new(format!("{label} {n}"))
                                    .color(if n > 0 { fg } else { sub })
                                    .size(13.0),
                            );
                        }
                    });
                    let providers = provider_lines(&s);
                    if !providers.is_empty() {
                        ui.add_space(4.0);
                        ui.label(RichText::new(format!("Providers ({})", providers.len())).color(sub).size(13.0));
                        mono_block(ui, &providers.join("\n"), fg, 160.0);
                    }
                    ui.add(
                        egui::Label::new(
                            RichText::new("Only masked fingerprints; secret values are never printed and nothing is written by a scan.")
                                .color(sub)
                                .size(12.0),
                        )
                        .wrap(),
                    );
                });
                ui.add_space(6.0);
            } else if !busy && self.port.error.is_empty() {
                ui.label(RichText::new("No scan yet — press Scan.").color(sub).size(15.0));
            }

            // Plan.
            if let Some(p) = self.port.plan.clone() {
                card_frame(ui, card_bg, border, wide, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        heading(ui, fg, "Plan", wide);
                        ui.label(RichText::new(counts_line(&p)).color(sub).size(13.0));
                    });
                    let lines = plan_lines(&p);
                    if lines.is_empty() {
                        ui.label(RichText::new("No plan items.").color(sub).size(13.0));
                    } else {
                        let total = lines.len();
                        let shown: Vec<String> = lines.into_iter().take(200).collect();
                        let mut text = shown.join("\n");
                        if total > shown.len() {
                            text.push_str(&format!("\n… {} more", total - shown.len()));
                        }
                        mono_block(ui, &text, fg, 240.0);
                    }
                });
                ui.add_space(6.0);
            }

            // Apply.
            card_frame(ui, card_bg, border, wide, |ui| {
                heading(ui, fg, "Apply", wide);
                ui.add(
                    egui::Label::new(
                        RichText::new("Dry run writes nothing. Apply writes only with --yes; the CLI keeps 0600 keys, backups and redacted output.")
                            .color(sub)
                            .size(13.0),
                    )
                    .wrap(),
                );
                ui.checkbox(
                    &mut self.port.confirm_apply,
                    "I understand Apply --yes writes files under this home",
                );
                ui.horizontal_wrapped(|ui| {
                    if !busy && action_btn(ui, "Dry run", phone, false, accent, card_bg) {
                        action = Some((Want::ApplyDry, apply_argv(false)));
                    }
                    if !busy
                        && self.port.confirm_apply
                        && action_btn(ui, "Apply --yes", phone, true, accent, card_bg)
                    {
                        action = Some((Want::ApplyYes, apply_argv(true)));
                    }
                });
                if let Some(a) = &self.port.apply {
                    let summary = apply_summary(a);
                    ui.add(
                        egui::Label::new(
                            RichText::new(summary)
                                .color(if u64_of(&a["counts"]["failed"]) > 0 { RED } else { fg })
                                .size(13.0),
                        )
                        .wrap()
                        .selectable(true),
                    );
                }
            });
            ui.add_space(6.0);

            // Rebuild.
            card_frame(ui, card_bg, border, wide, |ui| {
                heading(ui, fg, "Rebuild", wide);
                if self.port.rebuild_plan.is_none() {
                    ui.add(
                        egui::Label::new(
                            RichText::new("Press Rebuild plan to list non-Rust projects with a proposed Rust rebuild.")
                                .color(sub)
                                .size(13.0),
                        )
                        .wrap(),
                    );
                } else if items.is_empty() {
                    ui.label(
                        RichText::new("Nothing to rebuild: no non-Rust projects found under the scanned project folders.")
                            .color(sub)
                            .size(13.0),
                    );
                } else {
                    ui.label(
                        RichText::new(format!("Candidates ({}) — pick the ones to rebuild", items.len()))
                            .color(sub)
                            .size(13.0),
                    );
                    egui::ScrollArea::vertical()
                        .max_height(280.0)
                        .id_salt("port_rebuild_list")
                        .show(ui, |ui| {
                            for it in &items {
                                let mut on = self.port.selected.iter().any(|s| s == &it.id);
                                let label = format!(
                                    "{} · {} · {} · {} → {} ({})",
                                    if it.name.is_empty() { &it.id } else { &it.name },
                                    it.kind,
                                    it.effort,
                                    it.path,
                                    if it.proposed_crate.is_empty() { "?" } else { &it.proposed_crate },
                                    if it.gui.is_empty() { "?" } else { &it.gui }
                                );
                                if ui.checkbox(&mut on, label).changed() {
                                    toggle_sel = Some((it.id.clone(), on));
                                }
                            }
                        });
                    ui.horizontal_wrapped(|ui| {
                        if ui.small_button("Select all").clicked() {
                            self.port.selected = items.iter().map(|i| i.id.clone()).collect();
                        }
                        if ui.small_button("Clear").clicked() {
                            self.port.selected.clear();
                        }
                        ui.label(
                            RichText::new(format!("{} selected", self.port.selected.len()))
                                .color(sub)
                                .size(12.5),
                        );
                    });
                }
                ui.checkbox(
                    &mut self.port.confirm_rebuild,
                    "I understand Rebuild --yes writes specs and spawns the hermes agent",
                );
                ui.horizontal_wrapped(|ui| {
                    if !busy && action_btn(ui, "Rebuild selected (dry-run)", phone, false, accent, card_bg) {
                        if self.port.selected.is_empty() {
                            self.port.error = "Failed: tick at least one candidate first".into();
                        } else {
                            action = Some((Want::Rebuild, rebuild_select_argv(&self.port.selected, false)));
                        }
                    }
                    if !busy
                        && self.port.confirm_rebuild
                        && action_btn(ui, "Rebuild selected --yes", phone, false, accent, card_bg)
                    {
                        if self.port.selected.is_empty() {
                            self.port.error = "Failed: tick at least one candidate first".into();
                        } else {
                            action = Some((Want::Rebuild, rebuild_select_argv(&self.port.selected, true)));
                        }
                    }
                    if !busy && action_btn(ui, "Rebuild all (dry-run)", phone, false, accent, card_bg) {
                        action = Some((Want::Rebuild, rebuild_all_argv(false)));
                    }
                    if !busy
                        && self.port.confirm_rebuild
                        && action_btn(ui, "Rebuild all --yes", phone, false, accent, card_bg)
                    {
                        action = Some((Want::Rebuild, rebuild_all_argv(true)));
                    }
                });
            });
            ui.add_space(6.0);

            // Queue.
            if let Some(q) = self.port.rebuild_status.clone() {
                card_frame(ui, card_bg, border, wide, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        heading(ui, fg, "Rebuild queue", wide);
                        ui.label(
                            RichText::new(format!("{} job(s)", q["jobs"].as_array().map(|a| a.len()).unwrap_or(0)))
                                .color(sub)
                                .size(13.0),
                        );
                    });
                    let jobs = job_lines(&q);
                    if jobs.is_empty() {
                        ui.label(RichText::new("No rebuild jobs queued.").color(sub).size(13.0));
                    } else {
                        mono_block(ui, &jobs.join("\n"), fg, 200.0);
                    }
                    let qf = str_of(&q["queue_file"]);
                    if !qf.is_empty() {
                        kv_line(ui, "queue file", &qf, sub, fg);
                    }
                });
                ui.add_space(6.0);
            }

            // Output log.
            if !self.port.output.is_empty() {
                card_frame(ui, card_bg, border, wide, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let title = if self.port.output_title.is_empty() {
                            "Output".to_string()
                        } else {
                            self.port.output_title.clone()
                        };
                        heading(ui, fg, &title, wide);
                        if action_btn(ui, "Copy", phone, false, accent, card_bg) {
                            copy = Some(self.port.output.clone());
                        }
                    });
                    mono_block(ui, &self.port.output, fg, 300.0);
                });
                ui.add_space(6.0);
            }

            ui.add(
                egui::Label::new(
                    RichText::new(format!(
                        "CLI: {BIN} scan|plan|apply [--dry-run] [--yes]|report|rebuild-plan|rebuild [--select a,b|--all] [--dry-run] [--yes] [--status]"
                    ))
                    .color(sub)
                    .size(12.0),
                )
                .wrap(),
            );
        });

        if let Some((id, on)) = toggle_sel {
            if on {
                if !self.port.selected.iter().any(|s| s == &id) {
                    self.port.selected.push(id);
                }
            } else {
                self.port.selected.retain(|s| s != &id);
            }
        }
        if let Some(t) = copy {
            ui.ctx().copy_text(t);
            self.status = "Copied Hermes Port output".into();
        }
        if let Some((want, args)) = action {
            self.port_run(want, args);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argv_builders_match_the_cli() {
        assert_eq!(scan_argv(), vec!["scan", "--json"]);
        assert_eq!(plan_argv(), vec!["plan", "--json"]);
        assert_eq!(apply_argv(false), vec!["apply", "--dry-run", "--json"]);
        assert_eq!(apply_argv(true), vec!["apply", "--yes", "--json"]);
        assert_eq!(rebuild_plan_argv(), vec!["rebuild-plan", "--json"]);
        assert_eq!(rebuild_status_argv(), vec!["rebuild", "--status", "--json"]);
        assert_eq!(
            rebuild_select_argv(&["oldpy".into(), "site".into()], false),
            vec!["rebuild", "--select", "oldpy,site", "--dry-run", "--json"]
        );
        assert_eq!(
            rebuild_select_argv(&["oldpy".into()], true),
            vec!["rebuild", "--select", "oldpy", "--yes", "--json"]
        );
        assert_eq!(
            rebuild_all_argv(false),
            vec!["rebuild", "--all", "--dry-run", "--json"]
        );
        assert_eq!(
            rebuild_all_argv(true),
            vec!["rebuild", "--all", "--yes", "--json"]
        );
    }

    #[test]
    fn format_log_shows_argv_exit_and_streams() {
        let argv = vec!["scan".to_string(), "--json".to_string()];
        let log = format_log(&argv, 0, "{\"ok\":true}\n", "");
        assert_eq!(log, "$ hermes-port scan --json\n{\"ok\":true}");
        let log = format_log(&argv, 2, "", "refused: nothing selected");
        assert!(log.contains("[exit 2]"));
        assert!(log.contains("stderr:\nrefused: nothing selected"));
        let log = format_log(&argv, 1, "out", "err");
        assert!(log.contains("out"));
        assert!(log.contains("err"));
    }

    #[test]
    fn parse_json_output_rejects_garbage() {
        assert!(parse_json_output("").is_err());
        assert!(parse_json_output("not json").is_err());
        assert_eq!(parse_json_output("{\"ok\":true}").unwrap()["ok"], true);
    }

    #[test]
    fn scan_counts_fixed_order_and_defaults() {
        let v = json!({"counts": {"providers": 3, "provider_oauth": 2, "sessions": 879, "skills": 326, "plugins": 58, "repos": 36, "messages": 92119}});
        let c = scan_counts(&v);
        assert_eq!(c.len(), 13);
        assert_eq!(c[0], ("providers", 3));
        assert_eq!(c[1], ("oauth", 2));
        assert_eq!(c[2], ("sessions", 879));
        assert_eq!(c[3], ("skills", 326));
        assert_eq!(c[12], ("messages", 92119));
        assert_eq!(c[5], ("agents", 0));
    }

    #[test]
    fn provider_lines_mask_and_state() {
        let v = json!({"providers": [{
            "provider": "anthropic", "display": "Claude", "kind": "oauth",
            "source_kind": "file", "source": "~/.claude/.credentials.json",
            "masked": "sk-a…5wAA", "in_registry": true, "already_present": true
        }, {
            "provider": "openrouter", "display": "OpenRouter", "kind": "api_key",
            "source_kind": "envfile", "source": "~/.hermes/.env",
            "masked": "sk-o…4947", "in_registry": false, "already_present": false
        }]});
        let lines = provider_lines(&v);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("sk-a…5wAA"));
        assert!(lines[0].contains("present"));
        assert!(lines[1].contains("openrouter"));
        assert!(lines[1].contains("new"));
    }

    #[test]
    fn plan_lines_and_counts() {
        let v = json!({
            "items": [
                {"kind": "skill", "provider": "claude", "name": "my-skill", "dest": "~/.agents/skills/my-skill", "action": "import", "reason": "new", "conflict": false},
                {"kind": "config", "provider": "codex", "name": "config.toml", "dest": "~/.codex/config.toml", "action": "skip", "reason": "exists", "conflict": true}
            ],
            "counts": {"import": 1, "merge": 2, "manual": 3, "skip": 4, "conflict": 5}
        });
        let lines = plan_lines(&v);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("[import] skill my-skill — "));
        assert!(lines[0].contains("(new)"));
        assert!(lines[1].contains("[conflict]"));
        assert_eq!(
            counts_line(&v),
            "1 import · 2 merge · 3 manual · 4 skip · 5 conflict"
        );
        assert!(plan_lines(&json!({})).is_empty());
    }

    #[test]
    fn apply_summary_reports_counts_and_note() {
        let v = json!({
            "counts": {"written": 2, "merged": 1, "unchanged": 3, "skipped": 0, "manual": 1, "would_write": 0, "failed": 0},
            "note": "applied", "backups": ["a.bak"]
        });
        let s = apply_summary(&v);
        assert!(s.contains("written 2"));
        assert!(s.contains("merged 1"));
        assert!(s.contains("— applied"));
        assert!(s.contains("1 backup(s)"));
        let dry = apply_summary(
            &json!({"counts": {"would_write": 4}, "note": "dry run: nothing written"}),
        );
        assert!(dry.contains("would write 4"));
    }

    #[test]
    fn rebuild_items_parses_candidates_and_skips_blank() {
        let v = json!({"items": [{
            "id": "oldpy", "name": "oldpy", "kind": "python", "path": "~/projects/oldpy",
            "files": 12, "effort": "small", "proposed_repo": "oldpy-rs",
            "proposed_crate": "oldpy-rs", "proposed_bin": "oldpy",
            "gui": "cli", "summary": "CLI", "notes": []
        }, {"id": "", "name": ""}]});
        let items = rebuild_items(&v);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "oldpy");
        assert_eq!(items[0].kind, "python");
        assert_eq!(items[0].proposed_bin, "oldpy");
        assert_eq!(items[0].gui, "cli");
    }

    #[test]
    fn job_lines_formats_queue() {
        let v = json!({"jobs": [
            {"id": "oldpy", "name": "oldpy", "status": "running", "repo": "~/projects/oldpy-rs", "sha": "0123456789abcdef", "message": ""},
            {"id": "site", "name": "site", "status": "failed", "repo": "", "sha": "", "message": "runner exited 1"}
        ]});
        let lines = job_lines(&v);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("oldpy · oldpy · running"));
        assert!(lines[0].contains("0123456789ab"));
        assert!(lines[1].contains("runner exited 1"));
        assert!(job_lines(&json!({"jobs": []})).is_empty());
    }

    /// Look for the binary on PATH or in ~/.local/bin; None means skip the live tests.
    fn find_bin() -> Option<std::path::PathBuf> {
        let on_path = std::process::Command::new(BIN).arg("--version").output();
        if on_path.is_ok() {
            return Some(std::path::PathBuf::from(BIN));
        }
        let alt = home_dir()?.join(".local/bin").join(BIN);
        alt.is_file().then_some(alt)
    }

    #[test]
    fn real_cli_scan_plan_and_rebuild_plan_on_temp_root() {
        let Some(bin) = find_bin() else {
            eprintln!("skipping: {BIN} not installed");
            return;
        };
        let dir = std::env::temp_dir().join(format!("hermes-port-screen-{}", nanos()));
        let _ = std::fs::create_dir_all(&dir);
        let root = dir.to_string_lossy().into_owned();
        for (verb, key) in [
            ("scan", "counts"),
            ("plan", "items"),
            ("rebuild-plan", "items"),
        ] {
            let argv: Vec<String> = vec![
                "--root".into(),
                root.clone(),
                "--no-projects".into(),
                "--no-env".into(),
                verb.into(),
                "--json".into(),
            ];
            let out = std::process::Command::new(&bin)
                .args(&argv)
                .output()
                .expect("spawn hermes-port");
            assert!(
                out.status.success(),
                "{verb} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            let v: Value = serde_json::from_slice(&out.stdout).expect("json");
            assert_eq!(v["tool"], "hermes-port");
            assert!(v.get(key).is_some(), "{verb} missing {key}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
