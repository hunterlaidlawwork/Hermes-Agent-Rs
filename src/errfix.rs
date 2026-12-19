//! Report errors screen — integrates `errfix-rs` (binary `errfix`): scan errors, detail pane,
//! Fix / Dry-run buttons and job status.
//!
//! Desktop runs `errfix scan --json`, `errfix report <id> --json`, `errfix fix <id> --yes|--dry-run
//! --json` and `errfix fix --status --json` on a background thread (std::process::Command, fixed
//! argv). Phone runs the same commands on the PC through the gateway `cli.exec` RPC. A missing
//! binary shows the honest "not installed" state with the install command instead of failing.
use super::*;
use std::collections::VecDeque;
use std::time::Duration;

const BIN: &str = "errfix";
const INSTALL_HINT: &str = "install errfix-rs: sh ~/projects/errfix-rs/install.sh  (or curl -fsSL https://raw.githubusercontent.com/Hermes-cli-rs/errfix-rs/main/install.sh | sh)";

const E_CARD: Color32 = Color32::from_rgb(26, 23, 38);
const E_BORDER: Color32 = Color32::from_rgb(48, 43, 68);
const E_SUB: Color32 = Color32::from_rgb(156, 150, 178);
const E_RED: Color32 = Color32::from_rgb(248, 100, 92);
const E_AMBER: Color32 = Color32::from_rgb(245, 180, 70);
const E_GREEN: Color32 = Color32::from_rgb(74, 222, 128);
const E_VIOLET: Color32 = Color32::from_rgb(167, 139, 250);

fn trunc(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// One command the screen can run.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Action {
    Scan,
    Report,
    Dry,
    Fix,
    Github,
    Status,
}

/// Fixed argv for an action. `arg` is the error id, or `--all` for Fix.
pub(crate) fn argv_for(action: Action, arg: &str) -> Vec<String> {
    match action {
        Action::Scan => vec![BIN.into(), "scan".into(), "--json".into()],
        Action::Report => vec![BIN.into(), "report".into(), arg.into(), "--json".into()],
        Action::Dry => vec![
            BIN.into(),
            "fix".into(),
            arg.into(),
            "--dry-run".into(),
            "--json".into(),
        ],
        Action::Fix => {
            if arg == "--all" {
                vec![
                    BIN.into(),
                    "fix".into(),
                    "--all".into(),
                    "--yes".into(),
                    "--json".into(),
                ]
            } else {
                vec![
                    BIN.into(),
                    "fix".into(),
                    arg.into(),
                    "--yes".into(),
                    "--json".into(),
                ]
            }
        }
        Action::Github => vec![
            BIN.into(),
            "report-github".into(),
            arg.into(),
            "--json".into(),
        ],
        Action::Status => vec![BIN.into(), "fix".into(), "--status".into(), "--json".into()],
    }
}

fn list_field(v: &Value, key: &str) -> Vec<Value> {
    v.get(key)
        .and_then(|x| x.as_array())
        .cloned()
        .unwrap_or_default()
}

fn s_field(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string()
}

fn n_field(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(|x| x.as_u64()).unwrap_or(0)
}

#[cfg(not(target_os = "android"))]
type ErrRx = Option<(Action, Receiver<Result<(i32, String, String), String>>)>;

/// Report errors screen state.
#[derive(Default)]
pub(crate) struct State {
    init: bool,
    errors: Vec<Value>,
    sources: Vec<Value>,
    selected: Option<String>,
    detail: Option<Value>,
    jobs: Vec<Value>,
    loading: bool,
    error: String,
    note: String,
    queue: VecDeque<(Action, String)>,
    #[cfg(not(target_os = "android"))]
    rx: ErrRx,
    #[cfg(target_os = "android")]
    rx: Option<(Action, Answer)>,
}

#[cfg(not(target_os = "android"))]
fn run_cli(argv: &[String]) -> Result<(i32, String, String), String> {
    let out = match std::process::Command::new(&argv[0])
        .args(&argv[1..])
        .output()
    {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let alt = home_dir().map(|h| h.join(".local/bin").join(BIN));
            match alt {
                Some(path) if path.is_file() => std::process::Command::new(&path)
                    .args(&argv[1..])
                    .output()
                    .map_err(|e2| {
                        format!("{BIN} is not installed on this machine ({e2}) — {INSTALL_HINT}")
                    })?,
                _ => {
                    return Err(format!(
                        "{BIN} is not installed on this machine ({e}) — {INSTALL_HINT}"
                    ))
                }
            }
        }
        Err(e) => return Err(format!("{BIN}: {e}")),
    };
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

#[cfg(target_os = "android")]
fn run_cli(_argv: &[String]) -> Result<(i32, String, String), String> {
    Err("desktop-only path".into())
}

/// Decode a gateway `cli.exec` reply: `{blocked, hint, code, output}`.
#[cfg(target_os = "android")]
fn gw_parts(v: &Value) -> Result<(i32, String), String> {
    if v["blocked"].as_bool() == Some(true) {
        return Err(format!(
            "blocked by the gateway: {}",
            v["hint"].as_str().unwrap_or("")
        ));
    }
    let code = v["code"].as_i64().unwrap_or(-1) as i32;
    let out = match &v["output"] {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    };
    Ok((code, out))
}

impl HermesApp {
    fn errfix_busy(&self) -> bool {
        self.errfix.loading || self.errfix.rx.is_some() || !self.errfix.queue.is_empty()
    }

    /// Called when the user navigates to this screen.
    pub(crate) fn errfix_open(&mut self) {
        if !self.errfix.init {
            self.errfix.init = true;
        }
        if !self.errfix_busy() {
            self.errfix_queue(Action::Scan, String::new());
            self.errfix_queue(Action::Status, String::new());
            self.errfix_pump();
        }
    }

    fn errfix_queue(&mut self, action: Action, arg: String) {
        self.errfix.queue.push_back((action, arg));
    }

    fn errfix_pump(&mut self) {
        if self.errfix.loading || self.errfix.rx.is_some() {
            return;
        }
        let Some((action, arg)) = self.errfix.queue.pop_front() else {
            return;
        };
        let argv = argv_for(action, &arg);
        self.errfix.loading = true;
        self.errfix.error.clear();
        self.errfix.note = match action {
            Action::Scan => "scanning errors…".into(),
            Action::Report => "loading detail…".into(),
            Action::Dry => "planning fix…".into(),
            Action::Fix => "fixing…".into(),
            Action::Github => "reporting to GitHub…".into(),
            Action::Status => "checking jobs…".into(),
        };

        if cfg!(target_os = "android") {
            #[cfg(target_os = "android")]
            {
                if self.conn != Conn::On || self.client.is_none() {
                    self.errfix.loading = false;
                    self.errfix.error =
                        "Failed: not connected — connect to the gateway first.".into();
                    return;
                }
                if let Some(c) = &self.client {
                    self.errfix.rx = Some((
                        action,
                        c.call("cli.exec", json!({ "argv": argv, "timeout": 150 })),
                    ));
                }
            }
            return;
        }

        #[cfg(not(target_os = "android"))]
        {
            let (tx, rx) = channel();
            let ctx = self.ctx.clone();
            std::thread::spawn(move || {
                let res = run_cli(&argv);
                let _ = tx.send(res);
                ctx.request_repaint();
            });
            self.errfix.rx = Some((action, rx));
        }
    }

    fn errfix_handle(&mut self, action: Action, code: i32, stdout: &str, stderr: &str) {
        if code != 0 && code != 4 {
            let msg = if stderr.trim().is_empty() {
                stdout.trim()
            } else {
                stderr.trim()
            };
            self.errfix.error = format!("errfix exited {code}: {}", trunc(msg, 320));
            return;
        }
        match serde_json::from_str::<Value>(stdout.trim()) {
            Ok(v) if v.is_object() || v.is_array() => {
                self.errfix.error.clear();
                match action {
                    Action::Scan => {
                        let errors = list_field(&v, "errors");
                        self.errfix.sources = list_field(&v, "sources");
                        self.errfix.note = format!("{} open error(s)", errors.len());
                        let keep = self
                            .errfix
                            .selected
                            .as_ref()
                            .map(|id| errors.iter().any(|e| s_field(e, "id") == *id))
                            .unwrap_or(false);
                        if !keep {
                            self.errfix.selected = None;
                            self.errfix.detail = None;
                        }
                        if let Some(first) = errors.first() {
                            let id = s_field(first, "id");
                            if !id.is_empty() && !keep {
                                self.errfix.selected = Some(id.clone());
                                self.errfix_queue(Action::Report, id);
                            }
                        }
                        self.errfix.errors = errors;
                    }
                    Action::Report => {
                        self.errfix.detail = Some(v);
                    }
                    Action::Status => {
                        self.errfix.jobs = list_field(&v, "jobs");
                    }
                    Action::Github => {
                        let act = s_field(&v, "action");
                        let url = s_field(&v, "issue_url");
                        self.errfix.note = match act.as_str() {
                            "queued" => {
                                format!(
                                    "queued in local outbox {} — run errfix outbox --flush",
                                    url
                                )
                            }
                            "commented" => format!("commented on existing issue {url}"),
                            "dry-run" => "report-github dry-run done".to_string(),
                            _ => format!("created GitHub issue {url}"),
                        };
                    }
                    Action::Dry | Action::Fix => {
                        let jobs = list_field(&v, "jobs");
                        let summary: Vec<String> = jobs
                            .iter()
                            .map(|j| {
                                format!(
                                    "{} · {}",
                                    s_field(j, "status"),
                                    trunc(&s_field(j, "reason"), 160)
                                )
                            })
                            .collect();
                        let notes: Vec<String> = list_field(&v, "notes")
                            .iter()
                            .filter_map(|n| n.as_str().map(str::to_string))
                            .collect();
                        let mut parts = summary;
                        parts.extend(notes);
                        self.errfix.note = if parts.is_empty() {
                            format!("{action:?} done")
                        } else {
                            trunc(&parts.join(" | "), 400)
                        };
                        self.errfix_queue(Action::Status, String::new());
                        self.errfix_queue(Action::Scan, String::new());
                    }
                }
            }
            Ok(_) => {
                self.errfix.error = "Failed: errfix returned JSON that is not an object".into()
            }
            Err(e) => {
                self.errfix.error = format!(
                    "Failed: unexpected output ({e}): {}",
                    trunc(stdout.trim(), 160)
                );
            }
        }
    }

    fn errfix_poll(&mut self) {
        #[cfg(not(target_os = "android"))]
        {
            let mut got = None;
            if let Some((action, rx)) = &self.errfix.rx {
                if let Ok(r) = rx.try_recv() {
                    got = Some((*action, r));
                }
            }
            if let Some((action, r)) = got {
                self.errfix.rx = None;
                self.errfix.loading = false;
                match r {
                    Ok((code, so, se)) => self.errfix_handle(action, code, &so, &se),
                    Err(e) => self.errfix.error = format!("Failed: {e}"),
                }
                self.errfix_pump();
            }
        }
        #[cfg(target_os = "android")]
        {
            let mut got = None;
            if let Some((action, rx)) = &self.errfix.rx {
                if let Ok(r) = rx.try_recv() {
                    got = Some((*action, r));
                }
            }
            if let Some((action, r)) = got {
                self.errfix.rx = None;
                self.errfix.loading = false;
                match r {
                    Ok(v) => match gw_parts(&v) {
                        Ok((code, out)) => self.errfix_handle(action, code, &out, ""),
                        Err(e) => self.errfix.error = format!("Failed: {e}"),
                    },
                    Err(e) => self.errfix.error = format!("Failed: cli.exec: {e}"),
                }
                self.errfix_pump();
            }
        }
        if self.errfix.loading {
            self.ctx.request_repaint_after(Duration::from_millis(120));
        }
    }

    /// Draw the Report errors screen.
    pub(crate) fn errfix_ui(&mut self, ui: &mut egui::Ui) {
        if self.header(ui, "Report errors") {
            return;
        }
        self.errfix_poll();

        let mut action: Option<(Action, String)> = None;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!self.errfix.loading, egui::Button::new("Scan"))
                .clicked()
            {
                action = Some((Action::Scan, String::new()));
            }
            if ui
                .add_enabled(
                    !self.errfix.loading && !self.errfix.errors.is_empty(),
                    egui::Button::new("Fix all"),
                )
                .clicked()
            {
                action = Some((Action::Fix, "--all".into()));
            }
            if ui
                .add_enabled(!self.errfix.loading, egui::Button::new("Jobs"))
                .clicked()
            {
                action = Some((Action::Status, String::new()));
            }
            ui.label(
                egui::RichText::new(&self.errfix.note)
                    .color(E_SUB)
                    .size(12.0),
            );
        });
        if !self.errfix.error.is_empty() {
            let not_installed = self.errfix.error.contains("not installed");
            egui::Frame::new()
                .fill(Color32::from_rgb(58, 26, 30))
                .stroke(egui::Stroke::new(1.0, Color32::from_rgb(127, 29, 29)))
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    ui.label(egui::RichText::new(&self.errfix.error).color(E_RED).size(12.0));
                    if not_installed {
                        ui.label(
                            egui::RichText::new(
                                "errfix is not installed — the Report errors screen needs the errfix CLI on the host.",
                            )
                            .color(E_AMBER)
                            .size(12.0),
                        );
                        ui.label(egui::RichText::new(INSTALL_HINT).color(E_SUB).size(11.0));
                    }
                });
            ui.add_space(6.0);
        }

        // Errors list.
        egui::Frame::new()
            .fill(E_CARD)
            .stroke(egui::Stroke::new(1.0, E_BORDER))
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new("Open errors (gateway.log, journald, desktop log, plugins, config, doctor, stack-sync)")
                        .color(E_SUB)
                        .size(11.0),
                );
                ui.add_space(4.0);
                let errors = self.errfix.errors.clone();
                if errors.is_empty() {
                    ui.label(
                        egui::RichText::new(if self.errfix.loading { "scanning…" } else { "No open errors." })
                            .color(E_SUB),
                    );
                }
                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    for e in &errors {
                        let id = s_field(e, "id");
                        let sev = s_field(e, "severity");
                        let is_error = sev == "error";
                        let occ = n_field(e, "occurrences");
                        let src = s_field(e, "source");
                        let fast = s_field(e, "fastpath");
                        let title = s_field(e, "title");
                        let active = self.errfix.selected.as_deref() == Some(id.as_str());
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                egui::RichText::new(if is_error { "ERROR" } else { "WARN" })
                                    .color(if is_error { E_RED } else { E_AMBER })
                                    .size(10.0)
                                    .strong(),
                            );
                            let label = format!("{}  ×{}  [{}]", trunc(&title, 74), occ, src);
                            if ui.selectable_label(active, label).clicked() {
                                action = Some((Action::Report, id.clone()));
                            }
                            if fast.is_empty() {
                                ui.label(egui::RichText::new("agent").color(E_VIOLET).size(10.0));
                            } else {
                                ui.label(egui::RichText::new(format!("fastpath:{fast}")).color(E_GREEN).size(10.0));
                            }
                            if ui.small_button("Fix").clicked() {
                                action = Some((Action::Fix, id.clone()));
                            }
                            if ui.small_button("Dry").clicked() {
                                action = Some((Action::Dry, id.clone()));
                            }
                            if ui
                                .small_button("GitHub")
                                .on_hover_text("Report to GitHub (labels bug, errfix, auto-fix)")
                                .clicked()
                            {
                                action = Some((Action::Github, id.clone()));
                            }
                        });
                    }
                });
            });
        ui.add_space(8.0);

        // Detail pane.
        if let Some(d) = self.errfix.detail.clone() {
            egui::Frame::new()
                .fill(E_CARD)
                .stroke(egui::Stroke::new(1.0, E_BORDER))
                .inner_margin(egui::Margin::same(10))
                .show(ui, |ui| {
                    let id = s_field(&d, "id");
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            egui::RichText::new(s_field(&d, "title"))
                                .strong()
                                .size(14.0),
                        );
                        ui.label(egui::RichText::new(&id).color(E_SUB).size(11.0));
                        if ui.small_button("Dry run").clicked() {
                            action = Some((Action::Dry, id.clone()));
                        }
                        if ui.small_button("Report to GitHub").clicked() {
                            action = Some((Action::Github, id.clone()));
                        }
                        if ui.button("Fix").clicked() {
                            action = Some((Action::Fix, id.clone()));
                        }
                    });
                    ui.label(
                        egui::RichText::new(format!(
                            "{} · {} · ×{} · first {} · last {}",
                            s_field(&d, "source"),
                            s_field(&d, "severity"),
                            n_field(&d, "occurrences"),
                            s_field(&d, "time"),
                            s_field(&d, "last_seen")
                        ))
                        .color(E_SUB)
                        .size(11.0),
                    );
                    if let Some(fp) = d.get("fastpath_detail").filter(|f| f.is_object()) {
                        let auto = fp
                            .get("automatic")
                            .and_then(|a| a.as_bool())
                            .unwrap_or(false);
                        ui.label(
                            egui::RichText::new(format!(
                                "fastpath: {} ({}) — {}",
                                s_field(fp, "id"),
                                if auto { "auto" } else { "manual" },
                                s_field(fp, "remedy")
                            ))
                            .color(E_GREEN)
                            .size(12.0),
                        );
                    }
                    if d.get("resolved").and_then(|r| r.as_bool()) == Some(true) {
                        ui.label(
                            egui::RichText::new(format!(
                                "resolved {} — {}",
                                s_field(&d, "resolved_at"),
                                s_field(&d, "resolution")
                            ))
                            .color(E_GREEN)
                            .size(12.0),
                        );
                    }
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .max_height(200.0)
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new(s_field(&d, "detail"))
                                    .monospace()
                                    .size(11.5),
                            );
                        });
                });
            ui.add_space(8.0);
        }

        // Jobs pane.
        egui::Frame::new()
            .fill(E_CARD)
            .stroke(egui::Stroke::new(1.0, E_BORDER))
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.label(egui::RichText::new("Fix jobs").strong().size(13.0));
                let jobs = self.errfix.jobs.clone();
                if jobs.is_empty() {
                    ui.label(egui::RichText::new("No jobs yet.").color(E_SUB).size(12.0));
                }
                egui::ScrollArea::vertical()
                    .max_height(180.0)
                    .show(ui, |ui| {
                        for j in jobs.iter().rev() {
                            let status = s_field(j, "status");
                            let color = match status.as_str() {
                                "fixed" => E_GREEN,
                                "failed" => E_RED,
                                "needs-human" => E_AMBER,
                                _ => E_VIOLET,
                            };
                            let kind = if s_field(j, "kind") == "fastpath" {
                                format!("fastpath:{}", s_field(j, "fastpath"))
                            } else {
                                "agent".to_string()
                            };
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    egui::RichText::new(&status)
                                        .color(color)
                                        .monospace()
                                        .size(11.0),
                                );
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{} · {} · {}",
                                        s_field(j, "id"),
                                        kind,
                                        trunc(&s_field(j, "title"), 50)
                                    ))
                                    .color(E_SUB)
                                    .size(11.0),
                                );
                            });
                            let reason = s_field(j, "reason");
                            if !reason.is_empty() {
                                ui.label(
                                    egui::RichText::new(trunc(&reason, 220))
                                        .color(E_SUB)
                                        .size(11.0),
                                );
                            }
                        }
                    });
            });

        if let Some((a, arg)) = action {
            self.errfix_queue(a, arg);
            self.errfix_pump();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argv_is_fixed_and_never_shell() {
        assert_eq!(argv_for(Action::Scan, ""), vec!["errfix", "scan", "--json"]);
        assert_eq!(
            argv_for(Action::Status, ""),
            vec!["errfix", "fix", "--status", "--json"]
        );
        assert_eq!(
            argv_for(Action::Report, "e123"),
            vec!["errfix", "report", "e123", "--json"]
        );
        assert_eq!(
            argv_for(Action::Dry, "e123"),
            vec!["errfix", "fix", "e123", "--dry-run", "--json"]
        );
        assert_eq!(
            argv_for(Action::Fix, "e123"),
            vec!["errfix", "fix", "e123", "--yes", "--json"]
        );
        assert_eq!(
            argv_for(Action::Fix, "--all"),
            vec!["errfix", "fix", "--all", "--yes", "--json"]
        );
        assert_eq!(
            argv_for(Action::Github, "e123"),
            vec!["errfix", "report-github", "e123", "--json"]
        );
    }

    #[test]
    fn json_field_helpers_are_defensive() {
        let v: Value = serde_json::from_str(
            r#"{"id":"e1","title":"boom","occurrences":3,"errors":[{"id":"a"}],"jobs":[{"id":"j"}]}"#,
        )
        .unwrap();
        assert_eq!(s_field(&v, "id"), "e1");
        assert_eq!(s_field(&v, "missing"), "");
        assert_eq!(n_field(&v, "occurrences"), 3);
        assert_eq!(n_field(&v, "missing"), 0);
        assert_eq!(list_field(&v, "errors").len(), 1);
        assert!(list_field(&v, "nope").is_empty());
    }

    #[test]
    fn trunc_adds_ellipsis_only_when_cut() {
        assert_eq!(trunc("abc", 3), "abc");
        assert_eq!(trunc("abcdef", 4), "abc…");
    }
}
