//! Host Exec screen — integrates `host-exec-rs` (binary `host-exec`), the token-gated
//! localhost host-command bridge.
//!
//! Desktop: runs `host-exec status|policy|receipts --json` and `host-exec call ...` locally on
//! a background thread (std::process::Command, fixed argv, never the UI thread). Phone: runs
//! `hermes host-exec ...` on the PC through the gateway `cli.exec` RPC (the host-exec plugin
//! registers that CLI subcommand).
//! Shows bridge status, the live policy (allowlist, roots, forbidden patterns, confirm rules),
//! recent receipts and a small exec form. Policy, path jail, confirm gating and receipts are
//! enforced by the Rust bridge, never by this screen.
use super::*;

const BIN: &str = "host-exec";
const PHONE_NOTE: &str = "Runs `hermes host-exec …` on the PC through gateway cli.exec (the host-exec plugin must be enabled there).";

const RED: Color32 = Color32::from_rgb(248, 81, 73);
const GREEN: Color32 = Color32::from_rgb(63, 185, 80);

/// Background result of a local `host-exec` run: exit code, stdout, stderr.
type LocalRx = Option<(Want, Receiver<Result<(i32, String, String), String>>)>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Want {
    Status,
    Policy,
    Receipts,
    Exec,
}

impl Want {
    fn title(self) -> &'static str {
        match self {
            Want::Status => "Bridge status",
            Want::Policy => "Policy",
            Want::Receipts => "Receipts",
            Want::Exec => "Exec result",
        }
    }
}

/// Split a command input into argv tokens without a shell: whitespace separates, single and
/// double quotes group, backslash escapes the next character outside single quotes.
pub(crate) fn split_argv(input: &str) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut started = false;
    let mut single = false;
    let mut double = false;
    let mut it = input.chars().peekable();
    while let Some(ch) = it.next() {
        match ch {
            '\'' if !double => {
                single = !single;
                started = true;
            }
            '"' if !single => {
                double = !double;
                started = true;
            }
            '\\' if !single => {
                if let Some(next) = it.next() {
                    cur.push(next);
                    started = true;
                } else {
                    cur.push('\\');
                    started = true;
                }
            }
            c if c.is_whitespace() && !single && !double => {
                if started {
                    out.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            c => {
                cur.push(c);
                started = true;
            }
        }
    }
    if single || double {
        return Err("unterminated quote".into());
    }
    if started {
        out.push(cur);
    }
    Ok(out)
}

fn build_argv(want: Want, confirm: bool, exec_argv: &[String]) -> Vec<String> {
    match want {
        Want::Status => vec!["status".into(), "--json".into()],
        Want::Policy => vec!["policy".into(), "--json".into()],
        Want::Receipts => vec![
            "receipts".into(),
            "--limit".into(),
            "25".into(),
            "--json".into(),
        ],
        Want::Exec => {
            let mut argv: Vec<String> = vec!["call".into()];
            if confirm {
                argv.push("--confirm".into());
            }
            argv.push("--".into());
            argv.extend(exec_argv.iter().cloned());
            argv
        }
    }
}

/// The gateway `cli.exec` runs `hermes <argv>`, so the plugin CLI command is `hermes host-exec ...`.
fn gateway_argv(argv: &[String]) -> Vec<String> {
    let mut out = vec!["host-exec".to_string()];
    out.extend(argv.iter().cloned());
    out
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max).collect();
        out.push('…');
        out
    }
}

fn text_of_any(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn u64_of(v: &Value) -> u64 {
    v.as_u64().unwrap_or(0)
}

fn parse_json_output(out: &str) -> Result<Value, String> {
    let text = out.trim();
    if text.is_empty() {
        return Err("empty output".into());
    }
    serde_json::from_str::<Value>(text)
        .map_err(|e| format!("unexpected output ({e}): {}", truncate_chars(text, 160)))
}

/// Decode a gateway `cli.exec` reply: `{blocked, hint, code, output}`.
fn gateway_parts(v: &Value) -> Result<(i32, String), String> {
    if v["blocked"].as_bool() == Some(true) {
        return Err(format!(
            "blocked by the gateway: {}",
            text_of_any(&v["hint"])
        ));
    }
    let code = v["code"].as_i64().unwrap_or(-1) as i32;
    Ok((code, text_of_any(&v["output"])))
}

#[derive(Default)]
pub(crate) struct State {
    init: bool,
    status: Option<Value>,
    policy: Option<Value>,
    receipts: Vec<Value>,
    loading: bool,
    started: Option<Instant>,
    local_rx: LocalRx,
    sh_rx: Option<(Want, Answer)>,
    error: String,
    output: String,
    output_title: String,
    argv_input: String,
    confirm: bool,
    refresh_after: bool,
}

impl HermesApp {
    fn host_exec_busy(&self) -> bool {
        self.host_exec.loading
            || self.host_exec.local_rx.is_some()
            || self.host_exec.sh_rx.is_some()
    }

    /// Called each time the user navigates to this screen: load the bridge status.
    pub(crate) fn host_exec_open(&mut self) {
        if !self.host_exec.init {
            self.host_exec.init = true;
        }
        if !self.host_exec_busy() {
            self.host_exec_run(Want::Status);
        }
    }

    fn host_exec_run(&mut self, want: Want) {
        if self.host_exec_busy() {
            self.host_exec.error = "Failed: a command is still running".into();
            return;
        }
        let exec_argv = if want == Want::Exec {
            match split_argv(&self.host_exec.argv_input) {
                Ok(v) if !v.is_empty() => v,
                Ok(_) => {
                    self.host_exec.error =
                        "Failed: enter an argv to run (for example: git status)".into();
                    return;
                }
                Err(e) => {
                    self.host_exec.error = format!("Failed: {e}");
                    return;
                }
            }
        } else {
            Vec::new()
        };
        let argv = build_argv(want, self.host_exec.confirm, &exec_argv);
        self.host_exec.error.clear();
        self.host_exec.started = Some(Instant::now());
        self.host_exec.loading = true;

        if cfg!(target_os = "android") {
            if self.conn != Conn::On || self.client.is_none() {
                self.host_exec.loading = false;
                self.host_exec.error =
                    "Failed: not connected — connect to the gateway first.".into();
                return;
            }
            if let Some(c) = &self.client {
                let gw = gateway_argv(&argv);
                self.host_exec.sh_rx = Some((
                    want,
                    c.call("cli.exec", json!({"argv": gw, "timeout": 120})),
                ));
            }
            return;
        }

        let (tx, rx) = channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let res = run_local_cli(&argv);
            let _ = tx.send(res);
            ctx.request_repaint();
        });
        self.host_exec.local_rx = Some((want, rx));
    }

    fn host_exec_poll(&mut self) {
        let mut local = None;
        if let Some((want, rx)) = &self.host_exec.local_rx {
            if let Ok(r) = rx.try_recv() {
                local = Some((*want, r));
            }
        }
        if let Some((want, r)) = local {
            self.host_exec.local_rx = None;
            self.host_exec.loading = false;
            match r {
                Ok((code, so, se)) => apply_result(&mut self.host_exec, want, code, &so, &se),
                Err(e) => self.host_exec.error = format!("Failed: {e}"),
            }
        }

        let mut sh = None;
        if let Some((want, rx)) = &self.host_exec.sh_rx {
            if let Ok(r) = rx.try_recv() {
                sh = Some((*want, r));
            }
        }
        if let Some((want, r)) = sh {
            self.host_exec.sh_rx = None;
            self.host_exec.loading = false;
            match r {
                Ok(v) => match gateway_parts(&v) {
                    Ok((code, out)) => apply_result(&mut self.host_exec, want, code, &out, ""),
                    Err(e) => self.host_exec.error = format!("Failed: {e}"),
                },
                Err(e) => self.host_exec.error = format!("Failed: cli.exec: {e}"),
            }
        }

        if self.host_exec.refresh_after && !self.host_exec_busy() {
            self.host_exec.refresh_after = false;
            self.host_exec_run(Want::Receipts);
        }
    }

    pub(crate) fn host_exec_ui(&mut self, ui: &mut egui::Ui) {
        if self.header(ui, "Host Exec") {
            return;
        }
        self.host_exec_poll();
        let phone = cfg!(target_os = "android");
        let wide = self.wide;
        let busy = self.host_exec_busy();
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

        let mut action: Option<Want> = None;
        let mut copy: Option<String> = None;

        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "Token-gated loopback bridge for host-only commands: fixed argv (no shell), allowlist, path jail, confirm-gated destructive verbs and receipts.",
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
                ui.label(RichText::new("Actions").font(FontId::new(if wide { 16.0 } else { 15.0 }, bold())).color(fg));
                ui.horizontal_wrapped(|ui| {
                    if !busy && action_btn(ui, "Refresh status", phone, true, accent, card_bg) {
                        action = Some(Want::Status);
                    }
                    if !busy && action_btn(ui, "Policy", phone, false, accent, card_bg) {
                        action = Some(Want::Policy);
                    }
                    if !busy && action_btn(ui, "Receipts", phone, false, accent, card_bg) {
                        action = Some(Want::Receipts);
                    }
                });
                if busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        let secs = self.host_exec.started.map(|t| t.elapsed().as_secs()).unwrap_or(0);
                        ui.label(RichText::new(format!("Running host-exec… {secs}s")).color(sub).size(13.0));
                    });
                }
            });
            ui.add_space(8.0);

            if !self.host_exec.error.is_empty() {
                ui.add(
                    egui::Label::new(RichText::new(&self.host_exec.error).color(Color32::LIGHT_RED).size(14.0))
                        .wrap()
                        .selectable(true),
                );
                ui.add_space(4.0);
            }

            // Bridge status.
            if let Some(st) = self.host_exec.status.clone() {
                card_frame(ui, card_bg, border, wide, |ui| {
                    let ok = st["ok"].as_bool() == Some(true);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Bridge").font(FontId::new(16.0, bold())).color(fg));
                        ui.label(
                            RichText::new(if ok { "OK" } else { "DOWN" })
                                .color(if ok { GREEN } else { RED })
                                .size(13.0),
                        );
                    });
                    let b = &st["bridge"];
                    if b.is_object() {
                        kv_line(
                            ui,
                            "service",
                            &format!(
                                "{} {} · {}:{} · {} allowlisted · {}",
                                text_of_any(&b["service"]),
                                text_of_any(&b["version"]),
                                empty_dash(&text_of_any(&b["bind"])),
                                text_of_any(&b["port"]),
                                u64_of(&b["allow_count"]),
                                if b["default_deny"].as_bool() == Some(true) { "default deny" } else { "policy?" }
                            ),
                            sub,
                            fg,
                        );
                        kv_line(ui, "receipts file", &text_of_any(&b["receipts_file"]), sub, fg);
                    }
                    kv_line(
                        ui,
                        "token file",
                        &format!(
                            "{} ({})",
                            text_of_any(&st["token_file"]),
                            if st["token_present"].as_bool() == Some(true) { "present" } else { "missing" }
                        ),
                        sub,
                        fg,
                    );
                    if !ok {
                        let err = if st["error"].as_str().map(|s| !s.is_empty()).unwrap_or(false) {
                            text_of_any(&st["error"])
                        } else if !st["bridge"]["error"].is_null() {
                            text_of_any(&st["bridge"]["error"])
                        } else {
                            "bridge not reachable".into()
                        };
                        ui.add(egui::Label::new(RichText::new(err).color(RED).size(13.0)).wrap().selectable(true));
                    }
                });
                ui.add_space(6.0);
            } else if !busy && self.host_exec.error.is_empty() {
                ui.label(RichText::new("No status yet — press Refresh status.").color(sub).size(15.0));
            }

            // Policy / allowlist.
            if let Some(p) = self.host_exec.policy.clone() {
                card_frame(ui, card_bg, border, wide, |ui| {
                    ui.label(RichText::new("Policy").font(FontId::new(16.0, bold())).color(fg));
                    let allow: Vec<String> = p["allow"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect();
                    kv_line(
                        ui,
                        "allowlist",
                        &if allow.is_empty() { "— (deny all)".into() } else { allow.join(", ") },
                        sub,
                        fg,
                    );
                    let default_note = if p["default_deny"].as_bool() == Some(true) { "deny" } else { "?" };
                    kv_line(ui, "default", default_note, sub, fg);
                    let roots = |key: &str| -> String {
                        p[key]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|x| x.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    };
                    kv_line(ui, "allowed roots", empty_dash(&roots("allowed_roots")), sub, fg);
                    kv_line(ui, "denied roots", empty_dash(&roots("denied_roots")), sub, fg);
                    let list = |key: &str| -> Vec<String> {
                        p[key]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|x| x.as_str().map(str::to_string))
                            .collect()
                    };
                    let forbidden = list("forbidden_patterns");
                    kv_line(ui, "forbidden", &if forbidden.is_empty() { "—".into() } else { forbid_line(&forbidden) }, sub, fg);
                    let confirm = list("confirm_rules");
                    kv_line(ui, "confirm", &if confirm.is_empty() { "—".into() } else { truncate_chars(&confirm.join("; "), 300) }, sub, fg);
                    kv_line(
                        ui,
                        "timeouts",
                        &format!("default {} ms · max {} ms", u64_of(&p["default_timeout_ms"]), u64_of(&p["max_timeout_ms"])),
                        sub,
                        fg,
                    );
                });
                ui.add_space(6.0);
            }

            // Exec form.
            card_frame(ui, card_bg, border, wide, |ui| {
                ui.label(RichText::new("Run a host command").font(FontId::new(16.0, bold())).color(fg));
                ui.add(
                    egui::TextEdit::singleline(&mut self.host_exec.argv_input)
                        .hint_text("argv, e.g. git status  or  git -C ~/projects/repo log --oneline -5")
                        .desired_width(f32::INFINITY)
                        .font(FontId::new(if phone { 17.0 } else { 14.0 }, FontFamily::Monospace)),
                );
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(&mut self.host_exec.confirm, "Confirm destructive verb");
                    if !busy && action_btn(ui, "Run via bridge", phone, false, accent, card_bg) {
                        action = Some(Want::Exec);
                    }
                });
                ui.add(
                    egui::Label::new(
                        RichText::new(
                            "Fixed argv via `host-exec call` (no shell). The bridge enforces the allowlist, path jail (~/projects, ~/.hermes), forbidden patterns, confirm rules and writes a receipt.",
                        )
                        .color(sub)
                        .size(12.0),
                    )
                    .wrap(),
                );
            });
            ui.add_space(6.0);

            // Receipts.
            if !self.host_exec.receipts.is_empty() {
                card_frame(ui, card_bg, border, wide, |ui| {
                    ui.label(
                        RichText::new(format!("Receipts ({})", self.host_exec.receipts.len()))
                            .font(FontId::new(16.0, bold()))
                            .color(fg),
                    );
                    let text = receipt_lines(&self.host_exec.receipts).join("\n");
                    if action_btn(ui, "Copy", phone, false, accent, card_bg) {
                        copy = Some(text.clone());
                    }
                    egui::ScrollArea::both().max_height(260.0).show(ui, |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(text).monospace().size(12.0).color(fg))
                                .wrap()
                                .selectable(true),
                        );
                    });
                });
                ui.add_space(6.0);
            }

            // Last execution output.
            if !self.host_exec.output.is_empty() {
                card_frame(ui, card_bg, border, wide, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let title = if self.host_exec.output_title.is_empty() {
                            "Output".to_string()
                        } else {
                            self.host_exec.output_title.clone()
                        };
                        ui.label(RichText::new(title).font(FontId::new(16.0, bold())).color(fg));
                        if action_btn(ui, "Copy", phone, false, accent, card_bg) {
                            copy = Some(self.host_exec.output.clone());
                        }
                    });
                    egui::ScrollArea::both().max_height(300.0).show(ui, |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(&self.host_exec.output).monospace().size(12.0).color(fg))
                                .wrap()
                                .selectable(true),
                        );
                    });
                });
                ui.add_space(6.0);
            }

            ui.add(
                egui::Label::new(
                    RichText::new(format!("CLI: {BIN} status|policy|call|receipts — MIT, loopback-only, token-gated, no shell."))
                        .color(sub)
                        .size(12.0),
                )
                .wrap(),
            );
        });

        if let Some(t) = copy {
            ui.ctx().copy_text(t);
            self.status = "Copied Host Exec output".into();
        }
        if let Some(want) = action {
            self.host_exec_run(want);
        }
    }
}

fn apply_result(st: &mut State, want: Want, code: i32, stdout: &str, stderr: &str) {
    match want {
        Want::Status => match parse_json_output(stdout) {
            Ok(v) => {
                st.status = Some(v);
                st.error.clear();
            }
            Err(e) => {
                let extra = if stderr.trim().is_empty() {
                    String::new()
                } else {
                    format!(" — {}", truncate_chars(stderr.trim(), 240))
                };
                st.error = format!("Failed: {e}{extra}");
            }
        },
        Want::Policy => match parse_json_output(stdout) {
            Ok(v) => {
                st.policy = Some(v);
                st.error.clear();
            }
            Err(e) => {
                let extra = if stderr.trim().is_empty() {
                    String::new()
                } else {
                    format!(" — {}", truncate_chars(stderr.trim(), 240))
                };
                st.error = format!("Failed: {e}{extra}");
            }
        },
        Want::Receipts => match parse_json_output(stdout) {
            Ok(v) => {
                st.receipts = v["receipts"].as_array().cloned().unwrap_or_default();
                st.error.clear();
            }
            Err(e) => {
                let extra = if stderr.trim().is_empty() {
                    String::new()
                } else {
                    format!(" — {}", truncate_chars(stderr.trim(), 240))
                };
                st.error = format!("Failed: {e}{extra}");
            }
        },
        Want::Exec => {
            st.output_title = Want::Exec.title().into();
            let mut parts: Vec<String> = Vec::new();
            let so = stdout.trim_end();
            let se = stderr.trim_end();
            if !so.is_empty() {
                parts.push(so.to_string());
            }
            if !se.is_empty() {
                parts.push(se.to_string());
            }
            if code != 0 {
                parts.push(format!("[exit {code}]"));
            }
            st.output = if parts.is_empty() {
                "[no output]".into()
            } else {
                parts.join("\n")
            };
            st.error.clear();
            if code == 0 {
                st.refresh_after = true;
            }
        }
    }
}

fn forbid_line(items: &[String]) -> String {
    truncate_chars(&items.join("; "), 300)
}

fn receipt_lines(items: &[Value]) -> Vec<String> {
    let mut lines = Vec::new();
    for it in items {
        let argv = it["argv"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let decision = text_of_any(&it["decision"]);
        let code = text_of_any(&it["code"]);
        let tag = if code.is_empty() {
            decision
        } else {
            format!("{decision} ({code})")
        };
        let exit = if it["exit_code"].is_null() {
            String::new()
        } else {
            format!(" exit={}", text_of_any(&it["exit_code"]))
        };
        lines.push(format!(
            "{} {}{} · {}",
            text_of_any(&it["time_utc"]),
            tag,
            exit,
            argv
        ));
    }
    lines
}

fn empty_dash(s: &str) -> &str {
    if s.trim().is_empty() {
        "-"
    } else {
        s
    }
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

/// Run the CLI locally (never on the UI thread): `host-exec` first, then `~/.local/bin/host-exec`.
#[cfg(not(target_os = "android"))]
fn run_local_cli(argv: &[String]) -> Result<(i32, String, String), String> {
    let out = match std::process::Command::new(BIN).args(argv).output() {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let alt = home_dir()
                .map(|h| h.join(".local/bin").join(BIN))
                .ok_or_else(|| format!("{BIN} is not installed on this machine ({e}) — run host-exec-rs/install.sh"))?;
            std::process::Command::new(&alt)
                .args(argv)
                .output()
                .map_err(|e2| format!("{BIN} is not installed on this machine ({e2}) — run host-exec-rs/install.sh"))?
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
fn run_local_cli(_argv: &[String]) -> Result<(i32, String, String), String> {
    Err("desktop-only path".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_argv_handles_quotes_and_escapes() {
        assert_eq!(split_argv("git status").unwrap(), vec!["git", "status"]);
        assert_eq!(
            split_argv("git commit -m \"hello world\"").unwrap(),
            vec!["git", "commit", "-m", "hello world"]
        );
        assert_eq!(
            split_argv("git log --format='%h %s'").unwrap(),
            vec!["git", "log", "--format=%h %s"]
        );
        assert_eq!(split_argv("a\\ b c").unwrap(), vec!["a b", "c"]);
        assert_eq!(split_argv("  ").unwrap(), Vec::<String>::new());
        assert!(split_argv("git \"unterminated").is_err());
        assert!(split_argv("git 'unterminated").is_err());
    }

    #[test]
    fn build_argv_matches_cli_verbs() {
        assert_eq!(
            build_argv(Want::Status, false, &[]),
            vec!["status", "--json"]
        );
        assert_eq!(
            build_argv(Want::Policy, false, &[]),
            vec!["policy", "--json"]
        );
        assert_eq!(
            build_argv(Want::Receipts, false, &[]),
            vec!["receipts", "--limit", "25", "--json"]
        );
        assert_eq!(
            build_argv(Want::Exec, false, &["git".into(), "status".into()]),
            vec!["call", "--", "git", "status"]
        );
        assert_eq!(
            build_argv(
                Want::Exec,
                true,
                &["docker".into(), "rm".into(), "x".into()]
            ),
            vec!["call", "--confirm", "--", "docker", "rm", "x"]
        );
    }

    #[test]
    fn gateway_argv_prefixes_plugin_command() {
        assert_eq!(
            gateway_argv(&["status".into(), "--json".into()]),
            vec!["host-exec", "status", "--json"]
        );
    }

    #[test]
    fn parse_json_output_rejects_garbage() {
        assert!(parse_json_output("").is_err());
        assert!(parse_json_output("not json").is_err());
        assert_eq!(parse_json_output("{\"ok\":true}").unwrap()["ok"], true);
    }

    #[test]
    fn receipt_lines_format_entries() {
        let items = vec![json!({
            "time_utc": "2026-12-18T00:00:00Z",
            "decision": "allowed",
            "code": "",
            "exit_code": 0,
            "argv": ["git", "status"]
        })];
        let lines = receipt_lines(&items);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("allowed"));
        assert!(lines[0].contains("exit=0"));
        assert!(lines[0].contains("git status"));
    }
}
