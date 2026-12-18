//! Spend screen — integrates `token-spend-rs` (binary `spend`): token cost, savings and burn.
//!
//! Desktop runs `spend scan --json --offline` then `spend report --since <window> --json` on a
//! background thread (std::process::Command, fixed argv). Phone runs the same two commands on the
//! PC through the gateway `cli.exec` RPC (the host needs token-spend-rs installed). A missing
//! binary shows the install command instead of failing silently.
//!
//! The screen paints animated charts with the egui painter from the report's `chart` series
//! (`spend chart --json` returns the same numbers): daily bars grow in with an eased 0→1 progress
//! over 0.6 s and spring to new targets on refresh/resize; the cumulative spend vs tokens-saved
//! line draws its stroke progressively with a glow, a moving playhead and a hover readout;
//! per-source savings bars are spring-driven; KPI numbers count up. Repaint is requested only
//! while an animation is running.
use super::*;
use std::time::{Duration, Instant};

const BIN: &str = "spend";
const PHONE_NOTE: &str =
    "Runs `spend …` on the PC through gateway cli.exec (install token-spend-rs on the host).";
const INSTALL_HINT: &str = "install token-spend-rs: sh ~/projects/token-spend-rs/install.sh  (or curl -fsSL https://raw.githubusercontent.com/Hermes-cli-rs/token-spend-rs/main/install.sh | sh)";

const S_CARD: Color32 = Color32::from_rgb(26, 23, 38);
const S_BORDER: Color32 = Color32::from_rgb(48, 43, 68);
const S_FG: Color32 = Color32::from_rgb(236, 233, 246);
const S_SUB: Color32 = Color32::from_rgb(156, 150, 178);
const S_VIOLET: Color32 = Color32::from_rgb(167, 139, 250);
const S_VIOLET_DIM: Color32 = Color32::from_rgb(88, 70, 150);
const S_GREEN: Color32 = Color32::from_rgb(74, 222, 128);
const S_AMBER: Color32 = Color32::from_rgb(245, 180, 70);
const S_RED: Color32 = Color32::from_rgb(248, 100, 92);
const S_GRID: Color32 = Color32::from_rgba_premultiplied(255, 255, 255, 14);

/// Duration of the eased 0→1 progress (bar growth, line draw, KPI count-up).
pub(crate) const ANIM_SECS: f32 = 0.6;

/// Ease-out cubic.
pub(crate) fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Spring per element: retargeting tweens from the current position.
#[derive(Clone, Debug, Default)]
pub(crate) struct Spring {
    pub pos: Vec<f32>,
    pub vel: Vec<f32>,
    pub target: Vec<f32>,
}

impl Spring {
    pub(crate) fn set_target(&mut self, target: Vec<f32>) {
        if self.pos.len() != target.len() {
            self.pos = vec![0.0; target.len()];
            self.vel = vec![0.0; target.len()];
        }
        self.target = target;
    }

    pub(crate) fn step(&mut self, dt: f32, stiffness: f32, damping: f32) -> bool {
        let dt = dt.clamp(0.001, 0.05);
        let mut moving = false;
        for i in 0..self.target.len() {
            let x = self.pos[i] - self.target[i];
            let a = -stiffness * x - damping * self.vel[i];
            self.vel[i] += a * dt;
            self.pos[i] += self.vel[i] * dt;
            if (self.pos[i] - self.target[i]).abs() > 5e-4 || self.vel[i].abs() > 5e-4 {
                moving = true;
            } else {
                self.pos[i] = self.target[i];
                self.vel[i] = 0.0;
            }
        }
        moving
    }

    pub(crate) fn snap_zero(&mut self) {
        self.pos.fill(0.0);
        self.vel.fill(0.0);
    }
}

/// Format a token count compactly (`1.26B`, `37.7M`, `1.5k`).
pub(crate) fn human_tokens(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.2}B", n as f64 / 1e9)
    } else if n >= 1_000_000 {
        format!("{:.2}M", n as f64 / 1e6)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1e3)
    } else {
        n.to_string()
    }
}

fn short(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn day_short(day: &str) -> &str {
    if day.len() > 5 {
        &day[5..]
    } else {
        day
    }
}

fn money_axis(v: f64) -> String {
    if v.abs() >= 100.0 {
        format!("${v:.0}")
    } else if v.abs() >= 1.0 {
        format!("${v:.1}")
    } else {
        format!("${v:.3}")
    }
}

fn jf(v: &Value, path: &[&str]) -> f64 {
    let mut cur = v;
    for p in path {
        cur = &cur[*p];
    }
    cur.as_f64().unwrap_or(0.0)
}

fn ju(v: &Value, path: &[&str]) -> u64 {
    let mut cur = v;
    for p in path {
        cur = &cur[*p];
    }
    cur.as_u64().unwrap_or(0)
}

fn jstr(v: &Value, path: &[&str]) -> String {
    let mut cur = v;
    for p in path {
        cur = &cur[*p];
    }
    cur.as_str().unwrap_or("").to_string()
}

fn jarr(v: &Value, path: &[&str]) -> Vec<Value> {
    let mut cur = v;
    for p in path {
        cur = &cur[*p];
    }
    cur.as_array().cloned().unwrap_or_default()
}

/// `chart` series from a report JSON (`spend chart --json` is the same object).
#[derive(Clone, Debug, Default)]
pub(crate) struct ChartData {
    pub days: Vec<String>,
    pub daily_spend: Vec<f64>,
    pub cumulative_spend: Vec<f64>,
    pub daily_tokens: Vec<u64>,
    pub cumulative_savings: Vec<u64>,
    pub cumulative_savings_usd: Vec<f64>,
}

/// Extract the chart series, aligned to the day list length (missing entries become 0).
pub(crate) fn parse_chart(report: &Value) -> ChartData {
    let c = &report["chart"];
    let days: Vec<String> = jarr(c, &["days"])
        .iter()
        .map(|d| d.as_str().unwrap_or("").to_string())
        .collect();
    let n = days.len();
    let fit = |mut v: Vec<f64>| {
        v.resize(n, 0.0);
        v
    };
    let fv = |key: &str| {
        fit(jarr(c, &[key])
            .iter()
            .map(|x| x.as_f64().unwrap_or(0.0))
            .collect())
    };
    let mut u_savings: Vec<u64> = jarr(c, &["cumulative_savings_tokens"])
        .iter()
        .map(|x| x.as_u64().unwrap_or(0))
        .collect();
    u_savings.resize(n, 0);
    let mut d_tokens: Vec<u64> = jarr(c, &["daily_tokens"])
        .iter()
        .map(|x| x.as_u64().unwrap_or(0))
        .collect();
    d_tokens.resize(n, 0);
    ChartData {
        days,
        daily_spend: fv("daily_spend_usd"),
        cumulative_spend: fv("cumulative_spend_usd"),
        daily_tokens: d_tokens,
        cumulative_savings: u_savings,
        cumulative_savings_usd: fv("cumulative_savings_usd"),
    }
}

/// What a run should do: scan then report (Refresh/open) or only report (window change).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Want {
    ScanThenReport,
    ReportOnly,
}

impl Want {
    fn title(self) -> &'static str {
        match self {
            Want::ScanThenReport => "spend scan + report",
            Want::ReportOnly => "spend report",
        }
    }
}

type LocalRx = Option<(Want, Receiver<Result<(i32, String, String), String>>)>;

/// Spend screen state.
#[derive(Default)]
pub(crate) struct State {
    init: bool,
    since: String,
    report: Option<Value>,
    loading: bool,
    local_rx: LocalRx,
    sh_rx: Option<(Want, Answer)>,
    error: String,
    note: String,
    // Animation.
    anim_start: Option<Instant>,
    last_frame: Option<Instant>,
    bar_spring: Spring,
    savings_spring: Spring,
    last_chart_size: Option<[f32; 2]>,
}

#[cfg(not(target_os = "android"))]
#[cfg(not(target_os = "android"))]
fn run_local_cli(argv: &[String]) -> Result<(i32, String, String), String> {
    let out = match std::process::Command::new(BIN).args(argv).output() {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let alt = home_dir()
                .map(|h| h.join(".local/bin").join(BIN))
                .ok_or_else(|| {
                    format!("{BIN} is not installed on this machine ({e}) — {INSTALL_HINT}")
                })?;
            std::process::Command::new(&alt)
                .args(argv)
                .output()
                .map_err(|e2| {
                    format!("{BIN} is not installed on this machine ({e2}) — {INSTALL_HINT}")
                })?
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

/// Decode a gateway `cli.exec` reply: `{blocked, hint, code, output}`.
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
    fn spend_busy(&self) -> bool {
        self.spend.loading || self.spend.local_rx.is_some() || self.spend.sh_rx.is_some()
    }

    /// Called each time the user navigates to this screen: scan + report.
    pub(crate) fn spend_open(&mut self) {
        if !self.spend.init {
            self.spend.init = true;
        }
        if self.spend.since.is_empty() {
            self.spend.since = "7d".to_string();
        }
        if !self.spend_busy() {
            self.spend_run(Want::ScanThenReport);
        }
    }

    fn spend_argv(&self, want: Want) -> Vec<String> {
        let since = if self.spend.since.is_empty() {
            "7d"
        } else {
            self.spend.since.as_str()
        };
        if want == Want::ScanThenReport {
            vec![
                BIN.to_string(),
                "scan".into(),
                "--json".into(),
                "--offline".into(),
            ]
        } else {
            vec![
                BIN.to_string(),
                "report".into(),
                "--since".into(),
                since.into(),
                "--json".into(),
            ]
        }
    }

    fn spend_run(&mut self, want: Want) {
        if self.spend_busy() {
            self.spend.error = "Failed: a command is still running".into();
            return;
        }
        let scan_argv = self.spend_argv(Want::ScanThenReport);
        let report_argv = self.spend_argv(Want::ReportOnly);
        self.spend.error.clear();
        self.spend.note = format!("running {} …", want.title());
        self.spend.loading = true;

        if cfg!(target_os = "android") {
            if self.conn != Conn::On || self.client.is_none() {
                self.spend.loading = false;
                self.spend.error = "Failed: not connected — connect to the gateway first.".into();
                return;
            }
            if let Some(c) = &self.client {
                let argv = if want == Want::ScanThenReport {
                    scan_argv
                } else {
                    report_argv
                };
                self.spend.sh_rx = Some((
                    want,
                    c.call("cli.exec", json!({ "argv": argv, "timeout": 120 })),
                ));
            }
            return;
        }

        let (tx, rx) = channel();
        let ctx = self.ctx.clone();
        let want_copy = want;
        std::thread::spawn(move || {
            if want_copy == Want::ScanThenReport {
                // Scan is best-effort: a scan error must not hide the report; the report's
                // sources table still reflects the last scan.
                let _ = run_local_cli(&scan_argv);
            }
            let res = run_local_cli(&report_argv);
            let _ = tx.send(res);
            ctx.request_repaint();
        });
        self.spend.local_rx = Some((want, rx));
    }

    fn spend_apply(&mut self, code: i32, stdout: &str, stderr: &str) {
        if code != 0 && code != 3 {
            let msg = if stderr.trim().is_empty() {
                stdout.trim()
            } else {
                stderr.trim()
            };
            self.spend.error = format!("Failed: spend exited {code}: {}", short(msg, 300));
            return;
        }
        match serde_json::from_str::<Value>(stdout.trim()) {
            Ok(v) if v.is_object() => {
                self.spend.report = Some(v);
                self.spend.error.clear();
                self.spend.note = "report updated".to_string();
                // Replay the eased animation; springs tween from the current heights.
                let now = Instant::now();
                self.spend.anim_start = Some(now);
                self.spend.last_frame = Some(now);
            }
            Ok(_) => self.spend.error = "Failed: spend returned JSON that is not an object".into(),
            Err(e) => {
                self.spend.error = format!(
                    "Failed: unexpected output ({e}): {}",
                    short(stdout.trim(), 160)
                );
            }
        }
    }

    fn spend_poll(&mut self) {
        let mut local = None;
        if let Some((want, rx)) = &self.spend.local_rx {
            if let Ok(r) = rx.try_recv() {
                local = Some((*want, r));
            }
        }
        if let Some((_want, r)) = local {
            self.spend.local_rx = None;
            self.spend.loading = false;
            match r {
                Ok((code, so, se)) => self.spend_apply(code, &so, &se),
                Err(e) => self.spend.error = format!("Failed: {e}"),
            }
        }

        let mut sh = None;
        if let Some((want, rx)) = &self.spend.sh_rx {
            if let Ok(r) = rx.try_recv() {
                sh = Some((*want, r));
            }
        }
        if let Some((want, r)) = sh {
            self.spend.sh_rx = None;
            match r {
                Ok(v) => match gw_parts(&v) {
                    Ok((code, out)) => {
                        if want == Want::ScanThenReport {
                            // Scan finished (ignore its output); now ask for the report.
                            if let Some(c) = &self.client {
                                let argv = self.spend_argv(Want::ReportOnly);
                                self.spend.sh_rx = Some((
                                    Want::ReportOnly,
                                    c.call("cli.exec", json!({ "argv": argv, "timeout": 120 })),
                                ));
                            }
                        } else {
                            self.spend.loading = false;
                            self.spend_apply(code, &out, "");
                        }
                    }
                    Err(e) => {
                        self.spend.loading = false;
                        self.spend.error = format!("Failed: {e}");
                    }
                },
                Err(e) => {
                    self.spend.loading = false;
                    self.spend.error = format!("Failed: cli.exec: {e}");
                }
            }
        }
    }

    /// Draw the Spend screen.
    pub(crate) fn spend_ui(&mut self, ui: &mut egui::Ui) {
        if self.header(ui, "Spend") {
            return;
        }
        self.spend_poll();
        let phone = cfg!(target_os = "android");
        let wide = self.wide;
        let busy = self.spend_busy();
        if busy {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
        self.status_line(ui);
        if !self.spend.error.is_empty() {
            ui.add(
                egui::Label::new(RichText::new(&self.spend.error).color(S_RED).size(14.0)).wrap(),
            );
        }
        if phone {
            ui.add(egui::Label::new(RichText::new(PHONE_NOTE).color(S_SUB).size(12.0)).wrap());
        }

        let mut action: Option<Want> = None;
        let mut replay = false;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Token Spend").color(S_FG).size(22.0).strong());
            ui.add_space(8.0);
            for w in ["1d", "7d", "30d", "90d"] {
                let selected = if self.spend.since.is_empty() {
                    "7d"
                } else {
                    self.spend.since.as_str()
                };
                if ui
                    .selectable_label(selected == w, RichText::new(w).color(S_FG))
                    .clicked()
                    && selected != w
                {
                    self.spend.since = w.to_string();
                    action = Some(Want::ReportOnly);
                }
            }
            ui.add_space(8.0);
            if ui.button("Refresh").clicked() {
                action = Some(Want::ScanThenReport);
            }
            if ui.button("Replay").clicked() {
                replay = true;
            }
            if busy {
                ui.spinner();
            }
            if !self.spend.note.is_empty() && !busy {
                ui.label(RichText::new(&self.spend.note).color(S_SUB).size(12.0));
            }
        });
        if replay {
            let now = Instant::now();
            self.spend.anim_start = Some(now);
            self.spend.last_frame = Some(now);
            self.spend.savings_spring.snap_zero();
            self.spend.bar_spring = Spring::default();
        }
        if let Some(w) = action {
            self.spend_run(w);
        }
        ui.add_space(6.0);

        let Some(r) = self.spend.report.clone() else {
            ui.add(
                egui::Label::new(
                    RichText::new("No report yet. Press Refresh (desktop needs the `spend` binary; phone needs it on the PC).")
                        .color(S_SUB)
                        .size(14.0),
                )
                .wrap(),
            );
            return;
        };

        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                draw_report(ui, &mut self.spend, &r, wide);
            });
    }
}

// ── drawing ─────────────────────────────────────────────────────────────────────

fn card(ui: &mut egui::Ui, title: &str, value: &str, sub: &str, accent: Color32) {
    egui::Frame::new()
        .fill(S_CARD)
        .corner_radius(10)
        .stroke(egui::Stroke::new(
            1.0,
            if accent == S_GREEN {
                S_VIOLET_DIM
            } else {
                S_BORDER
            },
        ))
        .inner_margin(10)
        .show(ui, |ui| {
            ui.set_min_size(egui::vec2(150.0, 66.0));
            ui.vertical(|ui| {
                ui.label(RichText::new(title).color(S_SUB).size(11.0));
                ui.label(
                    RichText::new(value)
                        .color(if accent == S_GREEN { S_GREEN } else { S_FG })
                        .size(19.0)
                        .strong(),
                );
                ui.label(RichText::new(short(sub, 46)).color(S_SUB).size(10.5));
            });
        });
}

fn section(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(S_CARD)
        .corner_radius(10)
        .stroke(egui::Stroke::new(1.0, S_BORDER))
        .inner_margin(10)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).color(S_FG).size(14.0).strong());
            ui.add_space(4.0);
            body(ui);
        });
}

fn draw_report(ui: &mut egui::Ui, s: &mut State, r: &Value, wide: bool) {
    // Advance the clocks + springs; repaint only while something moves.
    let now = Instant::now();
    let dt = s
        .last_frame
        .map(|t| (now - t).as_secs_f32())
        .unwrap_or(0.016);
    s.last_frame = Some(now);
    let prog = match s.anim_start {
        Some(t) => (t.elapsed().as_secs_f32() / ANIM_SECS).clamp(0.0, 1.0),
        None => 1.0,
    };
    let eased = ease_out_cubic(prog);
    let chart = parse_chart(r);
    let mut moving = prog < 1.0;

    let max_spend = chart
        .daily_spend
        .iter()
        .fold(0.0f64, |a, b| a.max(*b))
        .max(1e-12);
    s.bar_spring.set_target(
        chart
            .daily_spend
            .iter()
            .map(|v| (*v / max_spend) as f32)
            .collect(),
    );
    moving |= s.bar_spring.step(dt, 160.0, 22.0);

    let sav_sources = jarr(&r["savings"], &["sources"]);
    let max_save = sav_sources
        .iter()
        .filter(|x| x["status"].as_str() == Some("ok"))
        .map(|x| x["all_time"].as_u64().unwrap_or(0))
        .max()
        .unwrap_or(0)
        .max(1) as f32;
    s.savings_spring.set_target(
        sav_sources
            .iter()
            .map(|x| {
                if x["status"].as_str() == Some("ok") {
                    x["all_time"].as_u64().unwrap_or(0) as f32 / max_save
                } else {
                    0.0
                }
            })
            .collect(),
    );
    moving |= s.savings_spring.step(dt, 140.0, 20.0);
    if moving {
        ui.ctx().request_repaint();
    }

    let t = &r["totals"];
    let sv = &r["savings"];
    let count = |target: f64| target * eased as f64;

    egui::Frame::new()
        .fill(S_CARD)
        .corner_radius(10)
        .inner_margin(10)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                egui::Label::new(
                    RichText::new(format!(
                        "since {} · {} .. {} · {} record(s), {} session(s), {} request(s)",
                        jstr(r, &["window", "since"]),
                        jstr(r, &["window", "window_start"]),
                        jstr(r, &["window", "window_end"]),
                        ju(t, &["records"]),
                        ju(t, &["sessions"]),
                        ju(t, &["requests"])
                    ))
                    .color(S_SUB)
                    .size(12.5),
                )
                .wrap(),
            );
            ui.add(
                egui::Label::new(
                    RichText::new(jstr(t, &["cost_basis"]))
                        .color(S_SUB)
                        .size(11.5),
                )
                .wrap(),
            );
        });
    ui.add_space(8.0);

    // KPI cards (4 columns on desktop, 2 on phone).
    let cols = if wide { 4 } else { 2 };
    let cards: Vec<(&str, String, String, Color32)> = vec![
        (
            "Cost (window)",
            format!("${:.4}", count(jf(t, &["cost_usd"]))),
            format!(
                "recorded ${:.4} + est ${:.4}",
                jf(t, &["cost_recorded_usd"]),
                jf(t, &["cost_estimated_usd"])
            ),
            S_FG,
        ),
        (
            "Tokens",
            human_tokens(count(jf(t, &["total_tokens"])) as u64),
            format!(
                "{} in · {} out · {} cache read",
                human_tokens(ju(t, &["input"])),
                human_tokens(ju(t, &["output"])),
                human_tokens(ju(t, &["cache_read"]))
            ),
            S_FG,
        ),
        (
            "Cache hit rate",
            format!("{:.1}%", count(jf(t, &["cache_hit_rate"]) * 100.0)),
            format!(
                "{} cache read / {} prompt",
                human_tokens(ju(t, &["cache_read"])),
                human_tokens(ju(t, &["prompt_tokens"]))
            ),
            S_FG,
        ),
        (
            "Tokens saved",
            human_tokens(count(ju(sv, &["total_all_time"]) as f64) as u64),
            format!(
                "{} in 7d · est ${:.2} all-time",
                human_tokens(ju(sv, &["total_7d"])),
                jf(sv, &["usd_saved_all_time"])
            ),
            S_GREEN,
        ),
        (
            "Cost / request",
            format!("${:.5}", count(jf(t, &["cost_per_request"]))),
            format!("{} tokens/turn", human_tokens(ju(t, &["tokens_per_turn"]))),
            S_FG,
        ),
        (
            "Today so far",
            format!("${:.4}", count(jf(r, &["burn", "today_usd"]))),
            format!("7-day avg ${:.4}/day", jf(r, &["burn", "avg7_usd_per_day"])),
            S_FG,
        ),
        (
            "Projected month",
            format!("${:.2}", count(jf(r, &["burn", "projected_month_usd"]))),
            format!("mtd ${:.4}", jf(r, &["burn", "month_to_date_usd"])),
            S_FG,
        ),
        (
            "Prompt tokens avoided",
            format!("{:.2}%", count(jf(sv, &["pct_prompt_avoided"]) * 100.0)),
            format!(
                "{} saved vs {} prompt",
                human_tokens(ju(sv, &["total_window"])),
                human_tokens(ju(sv, &["prompt_tokens_window"]))
            ),
            S_GREEN,
        ),
    ];
    egui::Grid::new("spend_cards")
        .num_columns(cols)
        .spacing([8.0, 8.0])
        .show(ui, |ui| {
            for (i, (title, value, sub, accent)) in cards.iter().enumerate() {
                card(ui, title, value, sub, *accent);
                if i % cols == cols - 1 {
                    ui.end_row();
                }
            }
        });
    ui.add_space(8.0);

    // Budget banner.
    let bg = &r["budget"];
    let ds = jstr(bg, &["daily_status"]);
    let ms = jstr(bg, &["monthly_status"]);
    let color = match (ds.as_str(), ms.as_str()) {
        ("off", "off") => S_SUB,
        (d, m) if d == "breach" || m == "breach" => S_RED,
        (d, m) if d == "warn" || m == "warn" => S_AMBER,
        _ => S_GREEN,
    };
    egui::Frame::new()
        .fill(S_CARD)
        .corner_radius(10)
        .stroke(egui::Stroke::new(1.0, color))
        .inner_margin(10)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Budget").color(S_SUB).size(12.5));
                ui.label(
                    RichText::new(format!("daily {ds} (cap ${:.2})", jf(bg, &["daily_usd"])))
                        .color(color)
                        .strong(),
                );
                ui.label(
                    RichText::new(format!(
                        "monthly {ms} (cap ${:.2})",
                        jf(bg, &["monthly_usd"])
                    ))
                    .color(color)
                    .strong(),
                );
            });
            for a in jarr(bg, &["alerts"]) {
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("! {}", a.as_str().unwrap_or("")))
                            .color(color)
                            .size(12.5),
                    )
                    .wrap(),
                );
            }
        });
    ui.add_space(8.0);

    // Daily bars — animated.
    let chart_h = if wide { 190.0 } else { 150.0 };
    let mut new_size: Option<[f32; 2]> = None;
    section(ui, "Spend per day — animated", |ui| {
        let (rect, resp) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), chart_h),
            egui::Sense::hover(),
        );
        new_size = Some([rect.width(), rect.height()]);
        let painter = ui.painter_at(rect);
        let n = chart.days.len();
        if n == 0 || ju(t, &["records"]) == 0 {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "no records in this window",
                egui::FontId::proportional(13.0),
                S_SUB,
            );
            return;
        }
        let pad_l = 46.0f32;
        let pad_b = 18.0f32;
        let plot = egui::Rect::from_min_max(
            egui::Pos2::new(rect.left() + pad_l, rect.top() + 18.0),
            egui::Pos2::new(rect.right() - 6.0, rect.bottom() - pad_b),
        );
        let max_spend = chart
            .daily_spend
            .iter()
            .fold(0.0f64, |a, b| a.max(*b))
            .max(1e-12);
        for i in 0..=4 {
            let frac = i as f32 / 4.0;
            let y = plot.bottom() - frac * plot.height();
            painter.line_segment(
                [
                    egui::Pos2::new(plot.left(), y),
                    egui::Pos2::new(plot.right(), y),
                ],
                egui::Stroke::new(1.0, S_GRID),
            );
            painter.text(
                egui::Pos2::new(rect.left() + 2.0, y),
                egui::Align2::LEFT_CENTER,
                money_axis(max_spend * frac as f64),
                egui::FontId::proportional(9.5),
                S_SUB,
            );
        }
        let slot = plot.width() / n as f32;
        let hover = resp.hover_pos().map(|p| {
            (((p.x - plot.left()) / slot).floor() as isize).clamp(0, n as isize - 1) as usize
        });
        let bar_w = (slot * 0.62).clamp(2.0, 42.0);
        for (i, day) in chart.days.iter().enumerate() {
            let anim = s.bar_spring.pos.get(i).copied().unwrap_or(0.0) * eased;
            let h = (anim as f64 * plot.height() as f64) as f32;
            let x = plot.left() + slot * (i as f32 + 0.5) - bar_w * 0.5;
            let bar = egui::Rect::from_min_max(
                egui::Pos2::new(x, plot.bottom() - h.max(0.0)),
                egui::Pos2::new(x + bar_w, plot.bottom()),
            );
            let hot = hover == Some(i);
            if h > 0.5 {
                painter.rect_filled(
                    bar.expand2(egui::vec2(2.5, 2.5)),
                    6.0,
                    Color32::from_rgba_unmultiplied(167, 139, 250, if hot { 70 } else { 34 }),
                );
                painter.rect_filled(
                    bar,
                    3.0,
                    if hot {
                        Color32::from_rgb(196, 181, 253)
                    } else {
                        S_VIOLET
                    },
                );
            }
            let step = (n as f32 / 6.0).ceil().max(1.0) as usize;
            if i % step == 0 || i == n - 1 {
                painter.text(
                    egui::Pos2::new(plot.left() + slot * (i as f32 + 0.5), rect.bottom() - 1.0),
                    egui::Align2::CENTER_BOTTOM,
                    day_short(day),
                    egui::FontId::proportional(9.5),
                    S_SUB,
                );
            }
        }
        let idx = hover.unwrap_or(n - 1);
        let readout = format!(
            "{}  ${:.4}  {} tok",
            chart.days[idx],
            chart.daily_spend.get(idx).copied().unwrap_or(0.0),
            human_tokens(chart.daily_tokens.get(idx).copied().unwrap_or(0))
        );
        painter.text(
            egui::Pos2::new(plot.left(), rect.top() + 1.0),
            egui::Align2::LEFT_TOP,
            readout,
            egui::FontId::proportional(11.0),
            S_FG,
        );
    });
    if let Some(sz) = new_size {
        if let Some(last) = s.last_chart_size {
            if (last[0] - sz[0]).abs() > 2.0 || (last[1] - sz[1]).abs() > 2.0 {
                let now = Instant::now();
                s.anim_start = Some(now);
                s.last_frame = Some(now);
            }
        }
        s.last_chart_size = Some(sz);
    }
    ui.add_space(8.0);

    // Cumulative spend vs tokens saved — animated line chart.
    section(ui, "Cumulative spend vs tokens saved — animated", |ui| {
        let h = if wide { 200.0 } else { 165.0 };
        let (rect, resp) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), h), egui::Sense::hover());
        let painter = ui.painter_at(rect);
        let n = chart.days.len();
        if n < 2 {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "not enough days to draw",
                egui::FontId::proportional(13.0),
                S_SUB,
            );
            return;
        }
        let pad_l = 46.0f32;
        let pad_r = 46.0f32;
        let pad_b = 18.0f32;
        let plot = egui::Rect::from_min_max(
            egui::Pos2::new(rect.left() + pad_l, rect.top() + 22.0),
            egui::Pos2::new(rect.right() - pad_r, rect.bottom() - pad_b),
        );
        let max_spend = chart
            .cumulative_spend
            .last()
            .copied()
            .unwrap_or(0.0)
            .max(1e-12);
        let max_saved = chart.cumulative_savings.last().copied().unwrap_or(0).max(1);
        for i in 0..=4 {
            let frac = i as f32 / 4.0;
            let y = plot.bottom() - frac * plot.height();
            painter.line_segment(
                [
                    egui::Pos2::new(plot.left(), y),
                    egui::Pos2::new(plot.right(), y),
                ],
                egui::Stroke::new(1.0, S_GRID),
            );
            painter.text(
                egui::Pos2::new(rect.left() + 2.0, y),
                egui::Align2::LEFT_CENTER,
                money_axis(max_spend * frac as f64),
                egui::FontId::proportional(9.5),
                S_VIOLET,
            );
            painter.text(
                egui::Pos2::new(rect.right() - 2.0, y),
                egui::Align2::RIGHT_CENTER,
                human_tokens((max_saved as f64 * frac as f64) as u64),
                egui::FontId::proportional(9.5),
                S_GREEN,
            );
        }
        for i in 0..=4 {
            let frac = i as f32 / 4.0;
            let x = plot.left() + frac * plot.width();
            painter.line_segment(
                [
                    egui::Pos2::new(x, plot.top()),
                    egui::Pos2::new(x, plot.bottom()),
                ],
                egui::Stroke::new(1.0, S_GRID),
            );
            let di = ((n - 1) as f32 * frac).round() as usize;
            painter.text(
                egui::Pos2::new(x, rect.bottom() - 1.0),
                egui::Align2::CENTER_BOTTOM,
                day_short(&chart.days[di]),
                egui::FontId::proportional(9.5),
                S_SUB,
            );
        }
        let px = |i: f32| plot.left() + (i / (n - 1) as f32) * plot.width();
        let py_spend = |v: f64| plot.bottom() - (v / max_spend) as f32 * plot.height();
        let py_saved =
            |v: u64| plot.bottom() - (v as f64 / max_saved as f64) as f32 * plot.height();

        let hover_frac = resp
            .hover_pos()
            .map(|p| ((p.x - plot.left()) / plot.width()).clamp(0.0, 1.0));
        let head = hover_frac.unwrap_or(eased);
        let upto = head * (n - 1) as f32;
        let mut spend_pts: Vec<egui::Pos2> = Vec::new();
        let mut saved_pts: Vec<egui::Pos2> = Vec::new();
        for i in 0..n {
            let fi = i as f32;
            if fi <= upto {
                spend_pts.push(egui::Pos2::new(px(fi), py_spend(chart.cumulative_spend[i])));
                saved_pts.push(egui::Pos2::new(
                    px(fi),
                    py_saved(chart.cumulative_savings[i]),
                ));
            }
        }
        let li = (upto.floor() as usize).min(n - 1);
        let hi = (li + 1).min(n - 1);
        let frac = upto - li as f32;
        let spend_v = chart.cumulative_spend[li]
            + (chart.cumulative_spend[hi] - chart.cumulative_spend[li]) * frac as f64;
        let saved_v = chart.cumulative_savings[li] as f64
            + (chart.cumulative_savings[hi] as f64 - chart.cumulative_savings[li] as f64)
                * frac as f64;
        let head_spend = egui::Pos2::new(px(upto), py_spend(spend_v));
        let head_saved = egui::Pos2::new(px(upto), py_saved(saved_v as u64));
        if spend_pts.last().copied() != Some(head_spend) {
            spend_pts.push(head_spend);
        }
        if saved_pts.last().copied() != Some(head_saved) {
            saved_pts.push(head_saved);
        }
        for (pts, col) in [(&spend_pts, S_VIOLET), (&saved_pts, S_GREEN)] {
            if pts.len() >= 2 {
                let glow = Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 46);
                painter.add(egui::Shape::line(pts.clone(), egui::Stroke::new(8.0, glow)));
                painter.add(egui::Shape::line(pts.clone(), egui::Stroke::new(2.4, col)));
            }
        }
        let hx = px(upto);
        painter.line_segment(
            [
                egui::Pos2::new(hx, plot.top()),
                egui::Pos2::new(hx, plot.bottom()),
            ],
            egui::Stroke::new(1.0, Color32::from_rgba_unmultiplied(236, 233, 246, 110)),
        );
        painter.circle_filled(
            head_spend,
            5.0,
            Color32::from_rgba_unmultiplied(167, 139, 250, 80),
        );
        painter.circle_filled(head_spend, 3.0, S_VIOLET);
        painter.circle_filled(
            head_saved,
            5.0,
            Color32::from_rgba_unmultiplied(74, 222, 128, 80),
        );
        painter.circle_filled(head_saved, 3.0, S_GREEN);

        let di = (upto.round() as usize).min(n - 1);
        let readout = format!(
            "{}  spend ${:.4}  saved {} (${:.4})",
            chart.days[di],
            chart.cumulative_spend[di],
            human_tokens(chart.cumulative_savings[di]),
            chart.cumulative_savings_usd[di]
        );
        let anchor = egui::Pos2::new(rect.left() + 4.0, rect.top() + 2.0);
        let galley = painter.layout_no_wrap(readout, egui::FontId::proportional(11.0), S_FG);
        let bg_rect =
            egui::Rect::from_min_size(anchor, galley.size()).expand2(egui::vec2(5.0, 2.0));
        painter.rect_filled(
            bg_rect,
            5.0,
            Color32::from_rgba_unmultiplied(12, 11, 18, 220),
        );
        painter.galley(anchor, galley, S_FG);
        // Legend (top right).
        let lx = rect.right() - 156.0;
        painter.line_segment(
            [
                egui::Pos2::new(lx, rect.top() + 4.0),
                egui::Pos2::new(lx + 14.0, rect.top() + 4.0),
            ],
            egui::Stroke::new(2.5, S_VIOLET),
        );
        painter.text(
            egui::Pos2::new(lx + 18.0, rect.top() + 4.0),
            egui::Align2::LEFT_CENTER,
            "cumulative $",
            egui::FontId::proportional(9.5),
            S_SUB,
        );
        painter.line_segment(
            [
                egui::Pos2::new(lx, rect.top() + 16.0),
                egui::Pos2::new(lx + 14.0, rect.top() + 16.0),
            ],
            egui::Stroke::new(2.5, S_GREEN),
        );
        painter.text(
            egui::Pos2::new(lx + 18.0, rect.top() + 16.0),
            egui::Align2::LEFT_CENTER,
            "saved tokens",
            egui::FontId::proportional(9.5),
            S_SUB,
        );
    });
    ui.add_space(8.0);

    // Savings by source — animated horizontal bars.
    section(ui, "Tokens saved by source — animated (estimate)", |ui| {
        let bar_area = (ui.available_width() - 320.0).max(80.0);
        for (i, x) in sav_sources.iter().enumerate() {
            if x["status"].as_str() != Some("ok") {
                continue;
            }
            let label = x["label"].as_str().unwrap_or("?");
            let all = x["all_time"].as_u64().unwrap_or(0);
            let anim =
                (s.savings_spring.pos.get(i).copied().unwrap_or(0.0) * eased).clamp(0.0, 1.2);
            ui.horizontal(|ui| {
                ui.add_sized(
                    [170.0, 16.0],
                    egui::Label::new(RichText::new(short(label, 26)).color(S_FG).size(11.5)),
                );
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(bar_area, 14.0), egui::Sense::hover());
                let p = ui.painter_at(rect);
                p.rect_filled(rect, 4.0, Color32::from_rgb(34, 30, 50));
                let w = anim * (all as f32 / max_save) * rect.width();
                let fill =
                    egui::Rect::from_min_size(rect.min, egui::vec2(w.max(0.0), rect.height()));
                if w > 0.5 {
                    p.rect_filled(
                        fill.expand2(egui::vec2(2.0, 2.0)),
                        5.0,
                        Color32::from_rgba_unmultiplied(74, 222, 128, 40),
                    );
                    p.rect_filled(fill, 4.0, S_GREEN);
                }
                let scope = if x["granularity"].as_str() == Some("daily") {
                    format!("{} 7d", human_tokens(x["last_7d"].as_u64().unwrap_or(0)))
                } else {
                    "all-time".to_string()
                };
                ui.label(
                    RichText::new(format!("{} · {}", human_tokens(all), scope))
                        .color(S_SUB)
                        .size(11.0),
                );
            });
        }
        let none_names: Vec<String> = sav_sources
            .iter()
            .filter(|x| x["status"].as_str() != Some("ok"))
            .map(|x| x["label"].as_str().unwrap_or("?").to_string())
            .collect();
        if !none_names.is_empty() {
            ui.add(
                egui::Label::new(
                    RichText::new(format!("no ledger (0 counted): {}", none_names.join(" · ")))
                        .color(S_SUB)
                        .size(11.0),
                )
                .wrap(),
            );
        }
        ui.add(
            egui::Label::new(
                RichText::new(format!(
                    "total today {} · 7d {} · 30d {} · all-time {} tokens saved · prompt avoided {:.2}% · est ${:.2}",
                    human_tokens(ju(sv, &["total_today"])),
                    human_tokens(ju(sv, &["total_7d"])),
                    human_tokens(ju(sv, &["total_30d"])),
                    human_tokens(ju(sv, &["total_all_time"])),
                    jf(sv, &["pct_prompt_avoided"]) * 100.0,
                    jf(sv, &["usd_saved_all_time"])
                ))
                .color(S_FG)
                .size(12.0),
            )
            .wrap(),
        );
    });
    ui.add_space(8.0);

    // Top models + top sessions (compact tables).
    section(ui, "Top models", |ui| {
        let rows = jarr(r, &["by_model"]);
        if rows.is_empty() {
            ui.label(RichText::new("none").color(S_SUB));
            return;
        }
        egui::Grid::new("spend_models")
            .num_columns(4)
            .striped(true)
            .show(ui, |ui| {
                for h in ["model", "cost", "tokens", "share"] {
                    ui.label(RichText::new(h).color(S_SUB).size(11.0));
                }
                ui.end_row();
                for row in rows.iter().take(6) {
                    ui.label(
                        RichText::new(short(row["key"].as_str().unwrap_or("?"), 34)).color(S_FG),
                    );
                    ui.label(
                        RichText::new(format!("${:.4}", row["cost_usd"].as_f64().unwrap_or(0.0)))
                            .color(S_FG),
                    );
                    ui.label(
                        RichText::new(human_tokens(row["total_tokens"].as_u64().unwrap_or(0)))
                            .color(S_SUB),
                    );
                    ui.label(
                        RichText::new(format!(
                            "{:.1}%",
                            row["share"].as_f64().unwrap_or(0.0) * 100.0
                        ))
                        .color(S_SUB),
                    );
                    ui.end_row();
                }
            });
    });
    ui.add_space(8.0);

    section(ui, "Top sessions", |ui| {
        let rows = jarr(r, &["top_sessions"]);
        if rows.is_empty() {
            ui.label(RichText::new("none").color(S_SUB));
            return;
        }
        egui::Grid::new("spend_sessions")
            .num_columns(4)
            .striped(true)
            .show(ui, |ui| {
                for h in ["cost", "profile:session", "tokens", "requests"] {
                    ui.label(RichText::new(h).color(S_SUB).size(11.0));
                }
                ui.end_row();
                for row in rows.iter().take(5) {
                    ui.label(
                        RichText::new(format!("${:.4}", row["cost_usd"].as_f64().unwrap_or(0.0)))
                            .color(S_FG),
                    );
                    ui.label(
                        RichText::new(format!(
                            "{}:{}",
                            row["profile"].as_str().unwrap_or("?"),
                            short(row["session"].as_str().unwrap_or("?"), 18)
                        ))
                        .color(S_FG),
                    );
                    ui.label(
                        RichText::new(human_tokens(row["total_tokens"].as_u64().unwrap_or(0)))
                            .color(S_SUB),
                    );
                    ui.label(
                        RichText::new(row["requests"].as_u64().unwrap_or(0).to_string())
                            .color(S_SUB),
                    );
                    ui.end_row();
                }
            });
    });
    ui.add_space(8.0);

    section(ui, "Subscription vs metered · burn", |ui| {
        let sub = &r["subscription"];
        ui.add(
            egui::Label::new(
                RichText::new(format!(
                    "metered ${:.4} · {} tokens · {} requests",
                    jf(sub, &["metered_usd"]),
                    human_tokens(ju(sub, &["metered_tokens"])),
                    ju(sub, &["metered_requests"])
                ))
                .color(S_FG)
                .size(12.0),
            )
            .wrap(),
        );
        ui.add(
            egui::Label::new(
                RichText::new(format!(
                    "subscription $0 marginal · {} tokens · {} requests",
                    human_tokens(ju(sub, &["subscription_tokens"])),
                    ju(sub, &["subscription_requests"])
                ))
                .color(S_GREEN)
                .size(12.0),
            )
            .wrap(),
        );
        ui.add(
            egui::Label::new(
                RichText::new(format!(
                    "today ${:.4} · 7-day avg ${:.4}/day · projected month ${:.2} · at today's rate ${:.2}",
                    jf(r, &["burn", "today_usd"]),
                    jf(r, &["burn", "avg7_usd_per_day"]),
                    jf(r, &["burn", "projected_month_usd"]),
                    jf(r, &["burn", "projected_month_today_rate_usd"])
                ))
                .color(S_FG)
                .size(12.0),
            )
            .wrap(),
        );
    });
    ui.add_space(8.0);

    section(ui, "Sources (last scan)", |ui| {
        let rows = jarr(r, &["sources_last_scan"]);
        if rows.is_empty() {
            ui.label(RichText::new("no scan recorded yet").color(S_SUB));
            return;
        }
        for row in rows.iter() {
            let st = row["status"].as_str().unwrap_or("?");
            let c = match st {
                "ok" => S_GREEN,
                "missing" | "skipped" => S_SUB,
                _ => S_AMBER,
            };
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(short(row["name"].as_str().unwrap_or("?"), 20))
                        .color(S_FG)
                        .size(11.5),
                );
                ui.label(RichText::new(st).color(c).size(11.5));
                ui.label(
                    RichText::new(short(row["note"].as_str().unwrap_or(""), 76))
                        .color(S_SUB)
                        .size(11.0),
                );
            });
        }
    });
    ui.add_space(6.0);
    for n in jarr(r, &["notes"]) {
        ui.add(
            egui::Label::new(
                RichText::new(format!("· {}", n.as_str().unwrap_or("")))
                    .color(S_SUB)
                    .size(11.0),
            )
            .wrap(),
        );
    }
    ui.add(
        egui::Label::new(
            RichText::new(format!(
                "store: {} · config: {}",
                jstr(r, &["store_path"]),
                jstr(r, &["config_path"])
            ))
            .color(S_SUB)
            .size(10.5),
        )
        .wrap(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_tokens_formats() {
        assert_eq!(human_tokens(999), "999");
        assert_eq!(human_tokens(1_500), "1.5k");
        assert_eq!(human_tokens(2_000_000), "2.00M");
        assert_eq!(human_tokens(3_000_000_000), "3.00B");
    }

    #[test]
    fn short_and_day_labels() {
        assert_eq!(short("abcdef", 4), "abc…");
        assert_eq!(short("abc", 4), "abc");
        assert_eq!(day_short("2026-12-18"), "12-18");
        assert_eq!(day_short("weird"), "weird");
    }

    #[test]
    fn easing_is_monotonic_and_spring_settles() {
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        let mut prev = 0.0;
        for i in 0..=20 {
            let v = ease_out_cubic(i as f32 / 20.0);
            assert!(v >= prev);
            prev = v;
        }
        let mut s = Spring::default();
        s.set_target(vec![1.0, 0.25]);
        let mut frames = 0;
        while s.step(1.0 / 60.0, 160.0, 22.0) && frames < 600 {
            frames += 1;
        }
        assert!(frames < 180, "spring took {frames} frames");
        assert!((s.pos[0] - 1.0).abs() < 1e-3);
        // Retarget keeps the current position (tween, not jump).
        s.set_target(vec![0.0, 0.25]);
        assert!((s.pos[0] - 1.0).abs() < 1e-3);
        let mut frames = 0;
        while s.step(1.0 / 60.0, 160.0, 22.0) && frames < 600 {
            frames += 1;
        }
        assert!(s.pos[0].abs() < 1e-3);
    }

    #[test]
    fn parse_chart_reads_and_aligns_the_series() {
        let report = json!({
            "chart": {
                "days": ["2026-12-16", "2026-12-17", "2026-12-18"],
                "daily_spend_usd": [0.0, 1.5],
                "cumulative_spend_usd": [0.0, 1.5, 3.0],
                "daily_tokens": [0, 1000, 2000],
                "daily_savings_tokens": [0, 10, 20],
                "cumulative_savings_tokens": [0, 10, 30],
                "cumulative_savings_usd": [0.0, 0.001, 0.002]
            }
        });
        let c = parse_chart(&report);
        assert_eq!(c.days.len(), 3);
        assert_eq!(c.daily_spend, vec![0.0, 1.5, 0.0]); // short series padded with 0
        assert_eq!(c.cumulative_spend, vec![0.0, 1.5, 3.0]);
        assert_eq!(c.daily_tokens, vec![0, 1000, 2000]);
        assert_eq!(c.cumulative_savings, vec![0, 10, 30]);
        assert_eq!(c.cumulative_savings_usd.len(), 3);
        // Missing chart object yields empty series, never a panic.
        let empty = parse_chart(&json!({}));
        assert!(empty.days.is_empty());
    }

    #[test]
    fn json_helpers_walk_paths_with_defaults() {
        let v = json!({"a": {"b": 2.5, "u": 7, "s": "x", "arr": [1, 2]}});
        assert_eq!(jf(&v, &["a", "b"]), 2.5);
        assert_eq!(ju(&v, &["a", "u"]), 7);
        assert_eq!(jstr(&v, &["a", "s"]), "x");
        assert_eq!(jarr(&v, &["a", "arr"]).len(), 2);
        assert_eq!(jf(&v, &["missing", "path"]), 0.0);
        assert_eq!(ju(&v, &["a", "missing"]), 0);
        assert_eq!(jstr(&v, &["nope"]), "");
        assert!(jarr(&v, &["nope"]).is_empty());
    }

    #[test]
    fn gateway_parts_decodes_code_output_and_blocks() {
        let (code, out) =
            gw_parts(&json!({"blocked": false, "code": 0, "output": "{\"ok\":true}"})).unwrap();
        assert_eq!(code, 0);
        assert_eq!(out, "{\"ok\":true}");
        let (code, out) = gw_parts(&json!({"blocked": false, "code": 3, "output": "{}"})).unwrap();
        assert_eq!((code, out.as_str()), (3, "{}"));
        assert!(gw_parts(&json!({"blocked": true, "hint": "nope"})).is_err());
    }
}
