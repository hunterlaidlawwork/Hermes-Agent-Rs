//! Claude Ref screen — integrates `claude-ref-rs` (binary `claude-ref`), the clean-room
//! Claude Code <-> Hermes interop CLI.
//!
//! Desktop: runs `claude-ref ... --json` locally on a background thread (std::process::Command,
//! fixed argv, never the UI thread). Phone: runs `hermes claude-ref ...` on the PC through the
//! gateway `cli.exec` RPC (the plugin registers that CLI subcommand with a fixed allowlist).
//! Shows the Claude inventory, doctor checks, import/export reports and the clean-room notice.
//!
//! Clean-room: the leaked Claude Code CLI source was read as reference only; no Claude Code
//! source, prompt text, strings or assets are copied. This screen only drives the original MIT
//! Rust CLI.
use super::*;

const BIN: &str = "claude-ref";
const CLEAN_ROOM: &str = "Clean-room: original MIT Rust. The leaked Claude Code CLI source was read as reference only; no Claude Code source, prompts, strings or assets were copied into claude-ref or its output. Claude Code is an Anthropic product and trademark; this project is independent and not endorsed by Anthropic.";
const PHONE_NOTE: &str = "Runs `hermes claude-ref …` on the PC through gateway cli.exec (fixed argv; the claude-ref plugin must be enabled there).";

const RED: Color32 = Color32::from_rgb(248, 81, 73);
const GREEN: Color32 = Color32::from_rgb(63, 185, 80);

/// Background result of a local `claude-ref` run: exit code, stdout, stderr.
type LocalRx = Option<(Want, Receiver<Result<(i32, String, String), String>>)>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Want {
    Inventory,
    Doctor,
    Import,
    Export,
    CleanRoom,
}

impl Want {
    fn title(self) -> &'static str {
        match self {
            Want::Inventory => "Inventory",
            Want::Doctor => "Doctor",
            Want::Import => "Import Claude Code -> Hermes",
            Want::Export => "Export Hermes -> Claude Code",
            Want::CleanRoom => "Clean-room notice",
        }
    }
}

/// Fixed argv for each action. `--json` is last for every data command.
fn cli_argv(want: Want, force: bool, dry_run: bool, include_imported: bool) -> Vec<String> {
    let mut argv: Vec<String> = Vec::new();
    match want {
        Want::Inventory => argv.extend(["inventory", "--json"].iter().map(|s| s.to_string())),
        Want::Doctor => argv.extend(["doctor", "--json"].iter().map(|s| s.to_string())),
        Want::Import => {
            argv.push("import".into());
            if dry_run {
                argv.push("--dry-run".into());
            }
            if force {
                argv.push("--force".into());
            }
            argv.push("--json".into());
        }
        Want::Export => {
            argv.push("export".into());
            if dry_run {
                argv.push("--dry-run".into());
            }
            if force {
                argv.push("--force".into());
            }
            if include_imported {
                argv.push("--include-imported".into());
            }
            argv.push("--json".into());
        }
        Want::CleanRoom => argv.push("clean-room".into()),
    }
    argv
}

/// The gateway `cli.exec` runs `hermes <argv>`, so the plugin CLI command is `hermes claude-ref ...`.
fn gateway_argv(argv: &[String]) -> Vec<String> {
    let mut out = vec!["claude-ref".to_string()];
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

/// Parse the JSON a data command prints. The CLI prints only JSON on stdout, so trimming is enough.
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

/// Human lines for an import/export report JSON.
fn report_lines(v: &Value) -> Vec<String> {
    let mut lines = Vec::new();
    lines.push(format!(
        "{} written · {} would-write · {} unchanged · {} skipped{}",
        u64_of(&v["written"]),
        u64_of(&v["would_write"]),
        u64_of(&v["unchanged"]),
        u64_of(&v["skipped"]),
        if v["dry_run"].as_bool() == Some(true) {
            " (dry run)"
        } else {
            ""
        }
    ));
    if v["skipped"].as_u64().unwrap_or(0) > 0 && v["force"].as_bool() != Some(true) {
        lines.push(
            "Skipped files already exist with different content; enable Force to overwrite.".into(),
        );
    }
    for item in v["items"].as_array().into_iter().flatten() {
        lines.push(format!(
            "[{}] {} {} -> {}",
            text_of_any(&item["status"]),
            text_of_any(&item["kind"]),
            text_of_any(&item["name"]),
            text_of_any(&item["dest"])
        ));
    }
    lines
}

/// Human lines for a doctor report JSON.
fn doctor_lines(v: &Value) -> Vec<String> {
    let mut lines = Vec::new();
    lines.push(if v["ok"].as_bool() == Some(true) {
        "doctor: OK".to_string()
    } else {
        "doctor: NEEDS ATTENTION".to_string()
    });
    for c in v["checks"].as_array().into_iter().flatten() {
        lines.push(format!(
            "[{}] {}: {}",
            if c["ok"].as_bool() == Some(true) {
                "ok"
            } else {
                "!!"
            },
            text_of_any(&c["name"]),
            text_of_any(&c["detail"])
        ));
    }
    lines
}

/// Names from an inventory item array (commands/agents/skills/...).
fn item_names(v: &Value, key: &str) -> Vec<String> {
    v["claude"][key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|i| i["name"].as_str().map(str::to_string))
        .collect()
}

#[derive(Default)]
pub(crate) struct State {
    init: bool,
    inv: Option<Value>,
    doctor: Option<Value>,
    loading: bool,
    started: Option<Instant>,
    local_rx: LocalRx,
    sh_rx: Option<(Want, Answer)>,
    error: String,
    output: String,
    output_title: String,
    force: bool,
    dry_run: bool,
    include_imported: bool,
    refresh_after: bool,
}

impl HermesApp {
    fn claude_ref_busy(&self) -> bool {
        self.claude_ref.loading
            || self.claude_ref.local_rx.is_some()
            || self.claude_ref.sh_rx.is_some()
    }

    /// Called each time the user navigates to this screen: load the inventory.
    pub(crate) fn claude_ref_open(&mut self) {
        if !self.claude_ref.init {
            self.claude_ref.init = true;
            self.claude_ref.dry_run = false;
        }
        if !self.claude_ref_busy() {
            self.claude_ref_run(
                Want::Inventory,
                cli_argv(Want::Inventory, false, false, false),
            );
        }
    }

    /// Dispatch one CLI call: desktop background thread, phone gateway `cli.exec`.
    fn claude_ref_run(&mut self, want: Want, argv: Vec<String>) {
        if self.claude_ref_busy() {
            self.claude_ref.error = "Failed: a command is still running".into();
            return;
        }
        self.claude_ref.error.clear();
        self.claude_ref.started = Some(Instant::now());
        self.claude_ref.loading = true;

        if cfg!(target_os = "android") {
            if self.conn != Conn::On || self.client.is_none() {
                self.claude_ref.loading = false;
                self.claude_ref.error =
                    "Failed: not connected — connect to the gateway first.".into();
                return;
            }
            if let Some(c) = &self.client {
                let gw = gateway_argv(&argv);
                self.claude_ref.sh_rx = Some((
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
        self.claude_ref.local_rx = Some((want, rx));
    }

    fn claude_ref_poll(&mut self) {
        let mut local = None;
        if let Some((want, rx)) = &self.claude_ref.local_rx {
            if let Ok(r) = rx.try_recv() {
                local = Some((*want, r));
            }
        }
        if let Some((want, r)) = local {
            self.claude_ref.local_rx = None;
            self.claude_ref.loading = false;
            match r {
                Ok((code, so, se)) => apply_result(&mut self.claude_ref, want, code, &so, &se),
                Err(e) => self.claude_ref.error = format!("Failed: {e}"),
            }
        }

        let mut sh = None;
        if let Some((want, rx)) = &self.claude_ref.sh_rx {
            if let Ok(r) = rx.try_recv() {
                sh = Some((*want, r));
            }
        }
        if let Some((want, r)) = sh {
            self.claude_ref.sh_rx = None;
            self.claude_ref.loading = false;
            match r {
                Ok(v) => match gateway_parts(&v) {
                    Ok((code, out)) => apply_result(&mut self.claude_ref, want, code, &out, ""),
                    Err(e) => self.claude_ref.error = format!("Failed: {e}"),
                },
                Err(e) => self.claude_ref.error = format!("Failed: cli.exec: {e}"),
            }
        }

        if self.claude_ref.refresh_after && !self.claude_ref_busy() {
            self.claude_ref.refresh_after = false;
            // Kick off an inventory refresh without clearing the report output.
            self.claude_ref_run(
                Want::Inventory,
                cli_argv(Want::Inventory, false, false, false),
            );
        }
    }

    pub(crate) fn claude_ref_ui(&mut self, ui: &mut egui::Ui) {
        if self.header(ui, "Claude Ref") {
            return;
        }
        self.claude_ref_poll();
        let phone = cfg!(target_os = "android");
        let wide = self.wide;
        let busy = self.claude_ref_busy();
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

        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "Inspect Claude Code config (~/.claude) and move commands, agents, skills and memory between Claude Code and Hermes.",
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

            // Clean-room notice, always visible.
            card_frame(ui, card_bg, border, wide, |ui| {
                ui.label(RichText::new("Clean-room rule").font(FontId::new(if wide { 16.0 } else { 15.0 }, bold())).color(fg));
                ui.add(
                    egui::Label::new(RichText::new(CLEAN_ROOM).color(sub).size(13.0))
                        .wrap()
                        .selectable(true),
                );
                ui.add_space(4.0);
                if !busy && action_btn(ui, "Print notice from CLI", phone, false, accent, card_bg) {
                    action = Some((Want::CleanRoom, cli_argv(Want::CleanRoom, false, false, false)));
                }
            });
            ui.add_space(8.0);

            // Actions.
            card_frame(ui, card_bg, border, wide, |ui| {
                ui.label(RichText::new("Actions").font(FontId::new(if wide { 16.0 } else { 15.0 }, bold())).color(fg));
                ui.horizontal_wrapped(|ui| {
                    if !busy && action_btn(ui, "Refresh inventory", phone, true, accent, card_bg) {
                        action = Some((Want::Inventory, cli_argv(Want::Inventory, false, false, self.claude_ref.dry_run)));
                    }
                    if !busy && action_btn(ui, "Doctor", phone, false, accent, card_bg) {
                        action = Some((Want::Doctor, cli_argv(Want::Doctor, false, false, false)));
                    }
                });
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(&mut self.claude_ref.dry_run, "Dry run");
                    ui.checkbox(&mut self.claude_ref.force, "Force overwrite");
                    ui.checkbox(&mut self.claude_ref.include_imported, "Include imported (export)");
                });
                ui.horizontal_wrapped(|ui| {
                    if !busy && action_btn(ui, "Import Claude -> Hermes", phone, false, accent, card_bg) {
                        action = Some((
                            Want::Import,
                            cli_argv(
                                Want::Import,
                                self.claude_ref.force,
                                self.claude_ref.dry_run,
                                self.claude_ref.include_imported,
                            ),
                        ));
                    }
                    if !busy && action_btn(ui, "Export Hermes -> Claude", phone, false, accent, card_bg) {
                        action = Some((
                            Want::Export,
                            cli_argv(
                                Want::Export,
                                self.claude_ref.force,
                                self.claude_ref.dry_run,
                                self.claude_ref.include_imported,
                            ),
                        ));
                    }
                });
                if phone {
                    ui.add(
                        egui::Label::new(
                            RichText::new("Import/export run the claude-ref binary on the PC (plugin CLI command via cli.exec).")
                                .color(sub)
                                .size(12.0),
                        )
                        .wrap(),
                    );
                }
                if busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        let secs = self.claude_ref.started.map(|t| t.elapsed().as_secs()).unwrap_or(0);
                        ui.label(RichText::new(format!("Running claude-ref… {secs}s")).color(sub).size(13.0));
                    });
                }
            });
            ui.add_space(8.0);

            if !self.claude_ref.error.is_empty() {
                ui.add(
                    egui::Label::new(
                        RichText::new(&self.claude_ref.error)
                            .color(Color32::LIGHT_RED)
                            .size(14.0),
                    )
                    .wrap()
                    .selectable(true),
                );
                ui.add_space(4.0);
            }

            if let Some(inv) = self.claude_ref.inv.clone() {
                let summary = &inv["summary"];
                card_frame(ui, card_bg, border, wide, |ui| {
                    ui.label(
                        RichText::new(format!(
                            "Claude Code ({}) — {} command(s), {} agent(s), {} skill(s), {} hook(s), {} memory file(s), {} output style(s)",
                            text_of_any(&inv["claude"]["root"]),
                            u64_of(&summary["claude_commands"]),
                            u64_of(&summary["claude_agents"]),
                            u64_of(&summary["claude_skills"]),
                            u64_of(&summary["claude_hooks"]),
                            u64_of(&summary["claude_md_files"]),
                            u64_of(&summary["claude_output_styles"]),
                        ))
                        .color(fg)
                        .size(14.0),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!(
                                "Hermes ({}) — {} skill(s), {} imported-claude skill(s); plugin {}",
                                text_of_any(&inv["hermes"]["root"]),
                                u64_of(&summary["hermes_skills"]),
                                u64_of(&summary["imported_skills"]),
                                if inv["hermes"]["plugin_present"].as_bool() == Some(true) { "present" } else { "not installed" },
                            ))
                            .color(sub)
                            .size(13.0),
                        )
                        .wrap()
                        .selectable(true),
                    );
                    let s = &inv["claude"]["settings"];
                    if s["present"].as_bool() == Some(true) {
                        let valid = s["valid"].as_bool() == Some(true);
                        ui.label(
                            RichText::new(format!(
                                "settings.json: {} · model {} · style {} · defaultMode {} · hooks {} · plugins {}",
                                if valid { "valid" } else { "INVALID JSON" },
                                empty_dash(&text_of_any(&s["model"])),
                                empty_dash(&text_of_any(&s["output_style"])),
                                empty_dash(&text_of_any(&s["default_mode"])),
                                s["hook_events"].as_array().map(|a| a.len()).unwrap_or(0),
                                s["enabled_plugins"].as_array().map(|a| a.len()).unwrap_or(0),
                            ))
                            .color(if valid { sub } else { RED })
                            .size(13.0),
                        );
                    } else {
                        ui.label(RichText::new("settings.json: not present (optional)").color(sub).size(13.0));
                    }
                    if !valid_settings(&inv) {
                        ui.label(RichText::new("settings.json could not be parsed as JSON").color(RED).size(13.0));
                    }
                });
                ui.add_space(6.0);

                let names = |key: &str| -> String {
                    let v = item_names(&inv, key);
                    if v.is_empty() {
                        "—".into()
                    } else {
                        truncate_chars(&v.join(", "), 240)
                    }
                };
                card_frame(ui, card_bg, border, wide, |ui| {
                    ui.label(RichText::new("Configured items").font(FontId::new(16.0, bold())).color(fg));
                    kv_line(ui, "commands", &names("commands"), sub, fg);
                    kv_line(ui, "agents", &names("agents"), sub, fg);
                    kv_line(ui, "skills", &names("skills"), sub, fg);
                    kv_line(ui, "output styles", &names("output_styles"), sub, fg);
                    let hooks: Vec<String> = inv["claude"]["hooks"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|h| format!("{} [{}] {}", text_of_any(&h["event"]), text_of_any(&h["kind"]), text_of_any(&h["matcher"])))
                        .collect();
                    kv_line(ui, "hooks", &if hooks.is_empty() { "—".into() } else { truncate_chars(&hooks.join("; "), 240) }, sub, fg);
                    let hook_files: Vec<String> = inv["claude"]["hooks_dir"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect();
                    kv_line(ui, "hooks/ files", &if hook_files.is_empty() { "—".into() } else { hook_files.join(", ") }, sub, fg);
                    let md: Vec<String> = inv["claude"]["claude_md"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|f| format!("{} ({} lines)", text_of_any(&f["path"]), u64_of(&f["lines"])))
                        .collect();
                    kv_line(ui, "memory", &if md.is_empty() { "—".into() } else { md.join(", ") }, sub, fg);
                    let imported: Vec<String> = inv["hermes"]["imported"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|i| i["name"].as_str().map(str::to_string))
                        .collect();
                    kv_line(ui, "imported-claude", &if imported.is_empty() { "—".into() } else { truncate_chars(&imported.join(", "), 240) }, sub, fg);
                });
                ui.add_space(6.0);
            } else if !busy && self.claude_ref.error.is_empty() {
                ui.label(RichText::new("No inventory yet — press Refresh inventory.").color(sub).size(15.0));
            }

            if let Some(doc) = self.claude_ref.doctor.clone() {
                card_frame(ui, card_bg, border, wide, |ui| {
                    let ok = doc["ok"].as_bool() == Some(true);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Doctor").font(FontId::new(16.0, bold())).color(fg));
                        ui.label(
                            RichText::new(if ok { "OK" } else { "needs attention" })
                                .color(if ok { GREEN } else { RED })
                                .size(13.0),
                        );
                    });
                    for line in doctor_lines(&doc) {
                        ui.add(
                            egui::Label::new(RichText::new(line).monospace().size(12.5).color(fg))
                                .wrap()
                                .selectable(true),
                        );
                    }
                });
                ui.add_space(6.0);
            }

            if !self.claude_ref.output.is_empty() {
                card_frame(ui, card_bg, border, wide, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let title = if self.claude_ref.output_title.is_empty() {
                            "Output".to_string()
                        } else {
                            self.claude_ref.output_title.clone()
                        };
                        ui.label(RichText::new(title).font(FontId::new(16.0, bold())).color(fg));
                        if action_btn(ui, "Copy", phone, false, accent, card_bg) {
                            copy = Some(self.claude_ref.output.clone());
                        }
                    });
                    egui::ScrollArea::both().max_height(340.0).show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&self.claude_ref.output)
                                    .monospace()
                                    .size(12.0)
                                    .color(fg),
                            )
                            .wrap()
                            .selectable(true),
                        );
                    });
                });
                ui.add_space(6.0);
            }

            ui.add(
                egui::Label::new(
                    RichText::new(format!(
                        "CLI: {BIN} inventory|import|export|doctor|clean-room — MIT, clean-room, no network."
                    ))
                    .color(sub)
                    .size(12.0),
                )
                .wrap(),
            );
        });

        if let Some(t) = copy {
            ui.ctx().copy_text(t);
            self.status = "Copied Claude Ref output".into();
        }
        if let Some((want, argv)) = action {
            match want {
                Want::CleanRoom => {
                    self.claude_ref.output_title = want.title().into();
                }
                Want::Import | Want::Export => {
                    self.claude_ref.output_title = want.title().into();
                }
                _ => {}
            }
            self.claude_ref_run(want, argv);
        }
    }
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

fn empty_dash(s: &str) -> &str {
    if s.trim().is_empty() {
        "-"
    } else {
        s
    }
}

fn valid_settings(inv: &Value) -> bool {
    let s = &inv["claude"]["settings"];
    s["present"].as_bool() != Some(true) || s["valid"].as_bool() == Some(true)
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

/// Run the CLI locally (never on the UI thread): `claude-ref` first, then `~/.local/bin/claude-ref`.
#[cfg(not(target_os = "android"))]
fn run_local_cli(argv: &[String]) -> Result<(i32, String, String), String> {
    let out = match std::process::Command::new(BIN).args(argv).output() {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let alt = home_dir()
                .map(|h| h.join(".local/bin").join(BIN))
                .ok_or_else(|| format!("{BIN} is not installed on this machine ({e}) — run claude-ref-rs/install.sh"))?;
            std::process::Command::new(&alt)
                .args(argv)
                .output()
                .map_err(|e2| format!("{BIN} is not installed on this machine ({e2}) — run claude-ref-rs/install.sh"))?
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

/// Stub for Android builds (phone path uses gateway cli.exec instead).
#[cfg(target_os = "android")]
fn run_local_cli(_argv: &[String]) -> Result<(i32, String, String), String> {
    Err("local claude-ref is not used on phone; use the gateway cli.exec path".into())
}

/// Apply a CLI result to the screen state. Pure enough to unit-test.
fn apply_result(s: &mut State, want: Want, code: i32, stdout: &str, stderr: &str) {
    let raw = format!("{stdout}{stderr}");
    if code == 127 || (code != 0 && raw.contains("not found")) {
        s.error = format!("Failed: {}", truncate_chars(raw.trim(), 240));
        return;
    }
    match want {
        Want::CleanRoom => {
            if code != 0 {
                s.error = format!(
                    "Failed: clean-room exited {code}: {}",
                    truncate_chars(raw.trim(), 240)
                );
                return;
            }
            s.output_title = want.title().into();
            s.output = truncate_chars(raw.trim(), 12000);
            s.error.clear();
            s.refresh_after = false;
        }
        Want::Inventory => match parse_json_output(stdout) {
            Ok(v) => {
                s.inv = Some(v);
                s.error.clear();
            }
            Err(e) => {
                s.error = format!(
                    "Failed: inventory --json: {e}{}",
                    err_suffix_if_any(stdout, stderr)
                );
            }
        },
        Want::Doctor => match parse_json_output(stdout) {
            Ok(v) => {
                s.output_title = want.title().into();
                s.output = doctor_lines(&v).join("\n");
                s.doctor = Some(v);
                s.error.clear();
                s.refresh_after = false;
            }
            Err(e) => {
                s.error = format!(
                    "Failed: doctor --json: {e}{}",
                    err_suffix_if_any(stdout, stderr)
                );
            }
        },
        Want::Import | Want::Export => match parse_json_output(stdout) {
            Ok(v) => {
                let lines = report_lines(&v);
                s.output_title = want.title().into();
                s.output = lines.join("\n");
                s.error.clear();
                s.refresh_after = true;
            }
            Err(e) => {
                s.error = format!(
                    "Failed: {} --json: {e}{}",
                    want.title(),
                    err_suffix_if_any(stdout, stderr)
                );
            }
        },
    }
}

fn err_suffix_if_any(stdout: &str, stderr: &str) -> String {
    let s = if !stderr.trim().is_empty() {
        stderr.trim()
    } else {
        stdout.trim()
    };
    if s.is_empty() {
        String::new()
    } else {
        format!(": {}", truncate_chars(s, 240))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INV: &str = r#"{
        "tool": "claude-ref",
        "version": "0.1.0",
        "clean_room": "Clean-room original Rust...",
        "claude": {
            "root": "~/.claude",
            "present": true,
            "settings": {"present": true, "valid": true, "model": "opus", "output_style": "Terse", "default_mode": "", "hook_events": ["PostToolUse"], "enabled_plugins": ["a@b"]},
            "claude_md": [{"path": "~/.claude/CLAUDE.md", "bytes": 40, "lines": 2}],
            "commands": [{"name": "repo", "path": "~/.claude/commands/repo.md", "description": "Open repo"}],
            "agents": [{"name": "reviewer", "path": "~/.claude/agents/reviewer.md", "description": "Review"}],
            "skills": [{"name": "review", "path": "~/.claude/skills/review/SKILL.md", "description": "Review a diff"}],
            "hooks": [{"event": "PostToolUse", "matcher": "Bash", "kind": "command"}],
            "hooks_dir": ["post.cjs"],
            "output_styles": [{"name": "Terse", "path": "~/.claude/output-styles/Terse.md", "description": "terse"}]
        },
        "hermes": {
            "root": "~/.hermes", "present": true,
            "skills_root": "~/.agents/skills", "skills_root_present": true,
            "skills": [{"name": "demo", "path": "~/.agents/skills/demo/SKILL.md", "description": "Demo"}],
            "imported": [], "commands_dir": "~/.hermes/commands", "commands": [],
            "plugin_present": true
        },
        "summary": {"claude_commands": 1, "claude_agents": 1, "claude_skills": 1, "claude_hooks": 2, "claude_md_files": 1, "claude_output_styles": 1, "hermes_skills": 1, "imported_skills": 0}
    }"#;

    const DOCTOR: &str = r#"{"ok": true, "checks": [
        {"name": "claude config dir", "ok": true, "detail": "~/.claude"},
        {"name": "claude settings", "ok": true, "detail": "~/.claude/settings.json: model=opus"}
    ]}"#;

    const REPORT: &str = r#"{"direction": "import", "dry_run": true, "force": false, "written": 0, "would_write": 2, "unchanged": 0, "skipped": 1, "items": [
        {"kind": "command", "name": "repo", "source": "~/.claude/commands/repo.md", "dest": "~/.agents/skills/imported-claude/command-repo/SKILL.md", "status": "would-write"},
        {"kind": "memory", "name": "CLAUDE.md", "source": "~/.claude/CLAUDE.md", "dest": "~/.agents/skills/imported-claude/claude-md/SKILL.md", "status": "skipped-existing"}
    ]}"#;

    #[test]
    fn argv_builders_are_fixed() {
        assert_eq!(
            cli_argv(Want::Inventory, false, false, false),
            vec!["inventory", "--json"]
        );
        assert_eq!(
            cli_argv(Want::Doctor, true, true, true),
            vec!["doctor", "--json"]
        );
        assert_eq!(
            cli_argv(Want::CleanRoom, false, false, false),
            vec!["clean-room"]
        );
        assert_eq!(
            cli_argv(Want::Import, false, true, true),
            vec!["import", "--dry-run", "--json"]
        );
        assert_eq!(
            cli_argv(Want::Import, true, true, false),
            vec!["import", "--dry-run", "--force", "--json"]
        );
        assert_eq!(
            cli_argv(Want::Export, true, false, true),
            vec!["export", "--force", "--include-imported", "--json"]
        );
        assert_eq!(
            gateway_argv(&cli_argv(Want::Inventory, false, false, false)),
            vec!["claude-ref", "inventory", "--json"]
        );
    }

    #[test]
    fn parses_inventory_and_doctor_and_reports() {
        let mut s = State::default();
        apply_result(&mut s, Want::Inventory, 0, INV, "");
        assert!(s.error.is_empty(), "{}", s.error);
        let inv = s.inv.as_ref().unwrap();
        assert_eq!(inv["summary"]["claude_commands"], 1);
        assert_eq!(item_names(inv, "commands"), vec!["repo"]);
        assert_eq!(item_names(inv, "agents"), vec!["reviewer"]);
        assert_eq!(item_names(inv, "output_styles"), vec!["Terse"]);
        assert!(valid_settings(inv));

        apply_result(&mut s, Want::Doctor, 0, DOCTOR, "");
        let doc = s.doctor.unwrap();
        let lines = doctor_lines(&doc);
        assert_eq!(lines[0], "doctor: OK");
        assert!(lines[1].starts_with("[ok] claude config dir"));
        assert_eq!(s.output_title, "Doctor");

        let mut r = State::default();
        apply_result(&mut r, Want::Import, 0, REPORT, "");
        assert!(r.output_title.starts_with("Import"));
        assert!(r.output.contains("0 written"));
        assert!(r.output.contains("[would-write] command repo"));
        assert!(r.output.contains("enable Force"));
        assert!(r.refresh_after);
    }

    #[test]
    fn bad_json_and_exit_codes_show_real_errors() {
        let mut s = State::default();
        apply_result(&mut s, Want::Inventory, 0, "not json", "boom");
        assert!(
            s.error.starts_with("Failed: inventory --json:"),
            "{}",
            s.error
        );
        assert!(s.error.contains("boom"), "{}", s.error);

        let mut m = State::default();
        apply_result(&mut m, Want::Doctor, 127, "", "sh: claude-ref: not found");
        assert!(m.error.starts_with("Failed: "), "{}", m.error);
        assert!(m.error.contains("not found"));

        let mut c = State::default();
        apply_result(
            &mut c,
            Want::CleanRoom,
            0,
            "CLEAN-ROOM NOTICE — claude-ref (MIT)\n",
            "",
        );
        assert_eq!(c.output_title, "Clean-room notice");
        assert!(c.output.contains("CLEAN-ROOM NOTICE"));
    }

    #[test]
    fn gateway_reply_decoding() {
        assert_eq!(
            gateway_parts(&json!({"blocked": true, "hint": "needs terminal"})),
            Err("blocked by the gateway: needs terminal".into())
        );
        assert_eq!(
            gateway_parts(&json!({"blocked": false, "code": 0, "output": "{}"})),
            Ok((0, "{}".into()))
        );
        assert_eq!(
            gateway_parts(&json!({"blocked": false, "code": 1, "output": "err"})),
            Ok((1, "err".into()))
        );
    }

    #[test]
    fn doctor_not_ok_is_surfaced_in_lines_not_a_crash() {
        let lines = doctor_lines(
            &json!({"ok": false, "checks": [{"name": "claude config dir", "ok": false, "detail": "not found"}]}),
        );
        assert_eq!(lines[0], "doctor: NEEDS ATTENTION");
        assert!(lines[1].contains("[!!] claude config dir"));
    }
}
