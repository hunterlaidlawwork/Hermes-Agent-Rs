//! Audit screen — integrates Hunter's `audit-agent-rs` (crate `audit_agent`): build gates,
//! non-Rust logic, secrets/privacy, license + links, git/CI hygiene, docs.
//!
//! Desktop: `audit_agent::engine::scan_repo` runs in a background thread on this machine and
//! the markdown report is written under `~/.local/share/hermes-mobile/audits/`.
//! Phone: the `audit-agent` CLI runs on the PC through the gateway `shell.exec` (hard 30 s
//! timeout, so `--fast` is forced and cargo gates are skipped). Its `--json` + `--report` files
//! land in `~/.cache/hermes-audit/` on the PC; the JSON comes back in base64 line chunks because
//! `shell.exec` keeps only the last 4000 chars of stdout.
use super::*;

use audit_agent::model::{Config as AuditConfig, Finding, RepoReport, Severity, Status};

const CHUNK_LINES: usize = 45; // 45 * 77 = 3465 chars, under shell.exec's 4000-char stdout tail
const MAX_PHONE_JSON: usize = 120_000;
const PHONE_NOTE: &str = "Runs audit-agent on the PC through the gateway shell: 30 s limit, fast mode (cargo gates skipped).";

const RED: Color32 = Color32::from_rgb(248, 81, 73);
const ORANGE: Color32 = Color32::from_rgb(210, 153, 34);
const BLUE: Color32 = Color32::from_rgb(88, 166, 255);
const GREEN: Color32 = Color32::from_rgb(63, 185, 80);

/// Where the phone-side state machine is.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Step {
    #[default]
    Idle,
    /// shell.exec running `audit-agent scan …`, waiting for EXIT/size.
    Starting,
    /// Pulling the JSON file back in base64 line chunks.
    Reading,
    /// Reading `audit-agent`'s stderr file after a non-0/1 exit.
    ErrRead,
    Done,
}

/// Result of a desktop in-process scan.
struct DesktopOut {
    reports: Vec<RepoReport>,
    saved: String,
    warn: String,
}

#[derive(Default)]
pub(crate) struct State {
    path: String,
    fast: bool,
    major_warn: bool,
    init: bool,
    step: Step,
    started: Option<std::time::Instant>,
    scan_rx: Option<Receiver<Result<DesktopOut, String>>>,
    sh_rx: Option<Answer>,
    repos: Vec<String>,
    repos_loaded: bool,
    repos_rx: Option<Answer>,
    // phone scan bookkeeping
    job: String,
    pc_size: usize,
    pc_total: usize,
    pc_line: usize,
    pc_b64: String,
    pc_md: String,
    pc_code: i64,
    // result
    reports: Vec<RepoReport>,
    error: String,
    saved: String,
    filter: Option<Severity>,
    open: Option<String>,
}

#[derive(Clone)]
struct FindingRow {
    key: String,
    repo: String,
    repo_path: String,
    score: u32,
    sev: Severity,
    code: String,
    loc: String,
    message: String,
    fix: String,
    detail: String,
}

// ── pure helpers ─────────────────────────────────────────────────────────────────────────────

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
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

fn phone_start_cmd(job: &str, path: &str, major_warn: bool) -> String {
    let mw = if major_warn { " --major-warn" } else { "" };
    format!(
        "D=\"$HOME/.cache/hermes-audit\"; mkdir -p \"$D\"; if [ -x \"$HOME/.local/bin/audit-agent\" ]; then A=\"$HOME/.local/bin/audit-agent\"; else A=audit-agent; fi; \"$A\" scan {} --fast --json{mw} --report \"$D/{job}.md\" > \"$D/{job}.json\" 2> \"$D/{job}.err\"; echo \"EXIT=$?\"; wc -c < \"$D/{job}.json\" 2>/dev/null || echo 0",
        phone_path(path)
    )
}

fn chunk_cmd(job: &str, from: usize, to: usize) -> String {
    format!("base64 \"$HOME/.cache/hermes-audit/{job}.json\" | sed -n '{from},{to}p'")
}

fn err_cmd(job: &str) -> String {
    format!("tail -c 350 \"$HOME/.cache/hermes-audit/{job}.err\" 2>/dev/null || true")
}

fn repos_cmd() -> String {
    "cat \"$HOME/.config/audit-agent/repos.txt\" 2>/dev/null || true".to_string()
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

fn parse_reports_json(text: &str) -> Result<Vec<RepoReport>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("invalid JSON: {e}"))?;
    let arr = v["reports"].as_array().ok_or("JSON has no reports array")?;
    serde_json::from_value::<Vec<RepoReport>>(Value::Array(arr.clone()))
        .map_err(|e| format!("unexpected report shape: {e}"))
}

fn parse_repos(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .collect()
}

fn sanitize_name(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .take(60)
        .collect();
    if out.is_empty() {
        out.push_str("repo");
    }
    out
}

fn sev_color(s: Severity) -> Color32 {
    match s {
        Severity::Blocker => RED,
        Severity::Major => ORANGE,
        Severity::Minor => BLUE,
        Severity::Info => MUTED,
    }
}

fn status_color(s: Status) -> Color32 {
    match s {
        Status::Pass => GREEN,
        Status::Fail => RED,
        Status::Skip => MUTED,
    }
}

fn severity_counts(reports: &[RepoReport]) -> [usize; 4] {
    let mut c = [0usize; 4];
    for r in reports {
        c[0] += r.counts.blocker;
        c[1] += r.counts.major;
        c[2] += r.counts.minor;
        c[3] += r.counts.info;
    }
    c
}

fn push_row(rows: &mut Vec<FindingRow>, repo: &RepoReport, f: &Finding, filter: Option<Severity>) {
    if filter.is_some_and(|s| f.severity != s) {
        return;
    }
    let loc = f.loc();
    rows.push(FindingRow {
        key: format!("{}|{}|{}|{}", repo.name, f.code, loc, f.message),
        repo: repo.name.clone(),
        repo_path: repo.path.clone(),
        score: repo.score,
        sev: f.severity,
        code: f.code.clone(),
        loc,
        message: f.message.clone(),
        fix: f.fix.clone(),
        detail: f.detail.clone().unwrap_or_default(),
    });
}

fn collect_findings(reports: &[RepoReport], filter: Option<Severity>) -> Vec<FindingRow> {
    let mut rows = Vec::new();
    for r in reports {
        for c in &r.categories {
            for f in &c.findings {
                push_row(&mut rows, r, f, filter);
            }
        }
    }
    rows.sort_by(|a, b| {
        a.sev
            .cmp(&b.sev)
            .then_with(|| a.repo.cmp(&b.repo))
            .then_with(|| a.loc.cmp(&b.loc))
            .then_with(|| a.code.cmp(&b.code))
    });
    rows
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max).collect();
        t.push('…');
        t
    }
}

fn finding_copy(row: &FindingRow) -> String {
    format!(
        "{} {} {} — {}\nfix: {}",
        row.sev.as_str().to_uppercase(),
        row.code,
        row.loc,
        row.message,
        row.fix
    )
}

fn finding_prompt(row: &FindingRow) -> String {
    let mut s = format!(
        "Audit finding from audit-agent\n\nRepo: {} ({}, score {}/100)\nSeverity: {}\nCode: {}\nLocation: {}\nIssue: {}\nFix: {}\n",
        row.repo,
        row.repo_path,
        row.score,
        row.sev.as_str().to_uppercase(),
        row.code,
        row.loc,
        row.message,
        row.fix
    );
    let d = row.detail.trim();
    if !d.is_empty() {
        s.push_str(&format!("Detail:\n{}\n", truncate_chars(d, 600)));
    }
    s.push_str("\nPlease fix this finding.");
    s
}

fn action_btn(
    ui: &mut egui::Ui,
    label: &str,
    phone: bool,
    primary: bool,
    accent: Color32,
    card: Color32,
) -> bool {
    let fill = if primary { accent } else { card };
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

// ── screen ───────────────────────────────────────────────────────────────────────────────────

impl HermesApp {
    /// Called each time the user navigates to this screen: kick off loads here.
    pub(crate) fn audit_open(&mut self) {
        let phone = cfg!(target_os = "android");
        if !self.audit.init {
            self.audit.init = true;
            self.audit.fast = phone; // gateway shell.exec stops at 30 s; fast is the only usable mode
        }
        if !self.audit.repos_loaded {
            if phone {
                if let (Some(sid), Some(c)) = (self.util_sid.clone(), &self.client) {
                    self.audit.repos_loaded = true;
                    self.audit.repos_rx = Some(c.call(
                        "shell.exec",
                        json!({"session_id": sid, "command": repos_cmd()}),
                    ));
                }
            } else {
                self.audit.repos_loaded = true;
                if let Some(home) = home_dir() {
                    let p = home.join(".config/audit-agent/repos.txt");
                    if let Ok(t) = std::fs::read_to_string(p) {
                        self.audit.repos = parse_repos(&t);
                    }
                }
            }
        }
    }

    /// Send one shell.exec command on the PC using the app's utility session.
    fn audit_sh(&mut self, cmd: String) -> bool {
        let (Some(c), Some(sid)) = (&self.client, self.util_sid.clone()) else {
            return false;
        };
        self.audit.sh_rx = Some(c.call("shell.exec", json!({"session_id": sid, "command": cmd})));
        true
    }

    fn audit_poll(&mut self) {
        let mut scan = None;
        if let Some(rx) = &self.audit.scan_rx {
            if let Ok(r) = rx.try_recv() {
                scan = Some(r);
            }
        }
        if let Some(r) = scan {
            self.audit.scan_rx = None;
            match r {
                Ok(out) => {
                    self.audit.reports = out.reports;
                    self.audit.saved = out.saved;
                    self.audit.error = out.warn;
                    self.status.clear();
                }
                Err(e) => self.audit.error = e,
            }
        }

        let mut sh = None;
        if let Some(rx) = &self.audit.sh_rx {
            if let Ok(r) = rx.try_recv() {
                sh = Some(r);
            }
        }
        if let Some(r) = sh {
            self.audit.sh_rx = None;
            self.audit_handle_sh(r);
        }

        let mut repos = None;
        if let Some(rx) = &self.audit.repos_rx {
            if let Ok(r) = rx.try_recv() {
                repos = Some(r);
            }
        }
        if let Some(r) = repos {
            self.audit.repos_rx = None;
            if let Ok(v) = r {
                let list = parse_repos(&text_of(&v["stdout"]));
                if !list.is_empty() {
                    self.audit.repos = list;
                }
            }
        }
    }

    fn audit_handle_sh(&mut self, r: Result<Value, String>) {
        match self.audit.step {
            Step::Starting => match r {
                Ok(v) => {
                    let (code, size) = parse_start(&text_of(&v["stdout"]));
                    self.audit.pc_code = code;
                    if code == 0 || code == 1 {
                        self.audit.pc_size = size;
                        self.audit.pc_b64.clear();
                        self.audit.pc_line = 1;
                        self.audit.pc_total = b64_lines(size);
                        if size == 0 {
                            self.audit.error = format!(
                                "audit-agent produced no JSON report on the PC (exit {code}). Check ~/.cache/hermes-audit/{}.err on the PC.",
                                self.audit.job
                            );
                            self.audit.step = Step::Done;
                        } else if size > MAX_PHONE_JSON {
                            self.audit.error = format!(
                                "Report is {size} bytes — too large to pull through the 30 s shell bridge. Run the audit on desktop, or read ~/.cache/hermes-audit/{}.md on the PC.",
                                self.audit.job
                            );
                            self.audit.step = Step::Done;
                        } else {
                            self.audit.step = Step::Reading;
                            self.audit_next_chunk();
                        }
                    } else {
                        self.audit.step = Step::ErrRead;
                        let cmd = err_cmd(&self.audit.job);
                        if !self.audit_sh(cmd) {
                            self.audit.error = format!("audit-agent failed on the PC (exit {code}) and the gateway session is gone.");
                            self.audit.step = Step::Done;
                        }
                    }
                }
                Err(e) => {
                    self.audit.error = format!("shell.exec: {e}");
                    self.audit.step = Step::Done;
                }
            },
            Step::Reading => match r {
                Ok(v) => {
                    if v["code"].as_i64().is_some_and(|c| c != 0) {
                        let err = text_of(&v["stderr"]);
                        self.audit.error = format!(
                            "Reading the report failed on the PC: {}",
                            truncate_chars(err.trim(), 300)
                        );
                        self.audit.step = Step::Done;
                        return;
                    }
                    let chunk = text_of(&v["stdout"]);
                    if chunk.trim().is_empty() {
                        self.audit.error = format!("The gateway returned an empty chunk while reading the report (line {}).", self.audit.pc_line);
                        self.audit.step = Step::Done;
                        return;
                    }
                    self.audit.pc_b64.push_str(&chunk);
                    self.audit.pc_line += CHUNK_LINES;
                    if self.audit.pc_line > self.audit.pc_total {
                        self.audit_finish_phone();
                    } else {
                        self.audit_next_chunk();
                    }
                }
                Err(e) => {
                    self.audit.error = format!("Reading the report failed: {e}");
                    self.audit.step = Step::Done;
                }
            },
            Step::ErrRead => {
                let tail = match r {
                    Ok(v) => truncate_chars(text_of(&v["stdout"]).trim(), 350),
                    Err(e) => format!("could not read stderr: {e}"),
                };
                self.audit.error = if tail.is_empty() {
                    format!("audit-agent failed on the PC (exit {})", self.audit.pc_code)
                } else {
                    format!(
                        "audit-agent failed on the PC (exit {}): {tail}",
                        self.audit.pc_code
                    )
                };
                self.audit.step = Step::Done;
            }
            _ => {}
        }
    }

    fn audit_next_chunk(&mut self) {
        let from = self.audit.pc_line;
        if from > self.audit.pc_total {
            self.audit_finish_phone();
            return;
        }
        let to = (from + CHUNK_LINES - 1).min(self.audit.pc_total);
        let cmd = chunk_cmd(&self.audit.job, from, to);
        if !self.audit_sh(cmd) {
            self.audit.error = "Lost the gateway session while reading the report.".into();
            self.audit.step = Step::Done;
        }
    }

    fn audit_finish_phone(&mut self) {
        let bytes = match b64_decode(&self.audit.pc_b64) {
            Ok(b) => b,
            Err(e) => {
                self.audit.error = format!(
                    "Report decode failed ({e}). Markdown report on the PC: {}",
                    self.audit.pc_md
                );
                self.audit.step = Step::Done;
                return;
            }
        };
        let text = match String::from_utf8(bytes) {
            Ok(t) => t,
            Err(_) => {
                self.audit.error = format!(
                    "Report bytes from the PC were not UTF-8. Markdown report on the PC: {}",
                    self.audit.pc_md
                );
                self.audit.step = Step::Done;
                return;
            }
        };
        match parse_reports_json(&text) {
            Ok(reports) => {
                self.audit.reports = reports;
                self.audit.saved = self.audit.pc_md.clone();
                self.audit.error.clear();
                self.status.clear();
            }
            Err(e) => {
                self.audit.error = format!(
                    "Could not parse the report from the PC ({e}). Markdown report on the PC: {}",
                    self.audit.pc_md
                );
            }
        }
        self.audit.step = Step::Done;
    }

    fn audit_start(&mut self) {
        let path = self.audit.path.trim().to_string();
        if path.is_empty() {
            self.audit.error = "Enter a project folder to audit.".into();
            return;
        }
        self.audit.reports.clear();
        self.audit.saved.clear();
        self.audit.filter = None;
        self.audit.open = None;
        self.audit.error.clear();
        self.audit.started = Some(std::time::Instant::now());
        if cfg!(target_os = "android") {
            if self.conn != Conn::On || self.client.is_none() {
                self.audit.error = "Not connected — connect to the gateway first.".into();
                return;
            }
            if self.util_sid.is_none() {
                if self.util_rx.is_none() {
                    if let Some(c) = &self.client {
                        self.util_rx = Some(c.call("session.create", json!({})));
                    }
                }
                self.audit.error =
                    "Waiting for a gateway session — tap Run again when it is ready.".into();
                return;
            }
            self.audit.fast = true;
            let job = format!("audit-{}", nanos());
            self.audit.job = job.clone();
            self.audit.pc_md = format!("~/.cache/hermes-audit/{job}.md");
            self.audit.pc_b64.clear();
            self.audit.pc_line = 1;
            self.audit.pc_total = 0;
            self.audit.pc_size = 0;
            self.audit.pc_code = -1;
            self.audit.step = Step::Starting;
            let cmd = phone_start_cmd(&job, &path, self.audit.major_warn);
            if !self.audit_sh(cmd) {
                self.audit.error = "Not connected — connect to the gateway first.".into();
                self.audit.step = Step::Idle;
            }
            return;
        }
        let full = expand_tilde(&path);
        let (fast, major_warn) = (self.audit.fast, self.audit.major_warn);
        let (tx, rx) = channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let cfg = AuditConfig {
                fast,
                fix_safe: false,
                major_warn,
                llm: false,
                timeout_secs: 300,
                jobs: 1,
                categories: None,
            };
            let report = audit_agent::engine::scan_repo(std::path::Path::new(&full), &cfg);
            let md = audit_agent::report::markdown_report(
                std::slice::from_ref(&report),
                "scan report",
                unix_now(),
            );
            let mut saved = String::new();
            let mut warn = String::new();
            if let Some(home) = home_dir() {
                let dir = home.join(".local/share/hermes-mobile/audits");
                let file = dir.join(format!("{}-{}.md", sanitize_name(&report.name), unix_now()));
                match std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&file, &md)) {
                    Ok(_) => saved = file.display().to_string(),
                    Err(e) => {
                        warn = format!("Failed: scan done but the report file was not written: {e}")
                    }
                }
            } else {
                warn = "Failed: scan done but HOME is unset, report not written".into();
            }
            let out = DesktopOut {
                reports: vec![report],
                saved,
                warn,
            };
            let _ = tx.send(Ok(out));
            ctx.request_repaint();
        });
        self.audit.scan_rx = Some(rx);
    }

    pub(crate) fn audit_ui(&mut self, ui: &mut egui::Ui) {
        if self.header(ui, "Audit") {
            return;
        }
        self.audit_poll();
        let phone = cfg!(target_os = "android");
        let wide = self.wide;
        let busy = self.audit.scan_rx.is_some() || self.audit.sh_rx.is_some();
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

        let mut start = false;
        let mut toggle: Option<String> = None;
        let mut copy: Option<String> = None;
        let mut send: Option<String> = None;
        let mut copy_path: Option<String> = None;
        let mut new_filter = self.audit.filter;

        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            // ── controls ──
            egui::Frame::new()
                .fill(card_bg)
                .corner_radius(if wide { 14 } else { 22 })
                .stroke(Stroke::new(1.0, border))
                .inner_margin(14)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(
                        egui::Label::new(
                            RichText::new("audit-agent: build gates, non-Rust logic, secrets, license, git/CI hygiene, docs.")
                                .color(sub)
                                .size(14.0),
                        )
                        .wrap(),
                    );
                    if phone {
                        ui.add(egui::Label::new(RichText::new(PHONE_NOTE).color(sub).size(13.0)).wrap());
                    }
                    let repos = self.audit.repos.clone();
                    if !repos.is_empty() {
                        ui.add_space(4.0);
                        ui.label(RichText::new("From ~/.config/audit-agent/repos.txt").color(sub).size(13.0));
                        let mut pick: Option<String> = None;
                        ui.horizontal_wrapped(|ui| {
                            for r in &repos {
                                let b = egui::Button::new(RichText::new(r).size(if phone { 16.0 } else { 13.0 }))
                                    .fill(border)
                                    .corner_radius(if phone { 18 } else { 8 })
                                    .min_size(egui::vec2(0.0, if phone { 44.0 } else { 28.0 }));
                                if ui.add(b).clicked() {
                                    pick = Some(r.clone());
                                }
                            }
                        });
                        if let Some(r) = pick {
                            self.audit.path = r;
                        }
                    }
                    ui.add_space(4.0);
                    ui.label(RichText::new(if phone { "Project folder on the PC" } else { "Project folder" }).color(sub).size(14.0));
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut self.audit.path)
                            .hint_text(if phone { "/project on the PC, e.g. ~/projects/app" } else { "/path/to/project" })
                            .desired_width(f32::INFINITY),
                    );
                    if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !busy {
                        start = true;
                    }
                    if phone {
                        ui.checkbox(&mut self.audit.major_warn, RichText::new("Treat majors as warnings").size(14.0).color(sub));
                    } else {
                        ui.checkbox(
                            &mut self.audit.fast,
                            RichText::new("Fast — skip cargo gates (fmt, clippy, test, doc, release build)").size(14.0).color(sub),
                        );
                        ui.checkbox(&mut self.audit.major_warn, RichText::new("Treat majors as warnings").size(14.0).color(sub));
                    }
                    let label = if busy { "Scanning…" } else { "Run audit" };
                    let w = if phone { ui.available_width() } else { 170.0 };
                    let btn = egui::Button::new(RichText::new(label).size(if phone { 18.0 } else { 15.0 }).color(Color32::WHITE))
                        .fill(if busy { Color32::from_gray(70) } else { accent })
                        .corner_radius(if phone { 22 } else { 8 })
                        .min_size(egui::vec2(w, if phone { 46.0 } else { 34.0 }));
                    if ui.add_enabled(!busy, btn).clicked() {
                        start = true;
                    }
                    if busy {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            let secs = self.audit.started.map(|t| t.elapsed().as_secs()).unwrap_or(0);
                            let msg = if phone && self.audit.step == Step::Reading {
                                let done = self.audit.pc_line.saturating_sub(1).min(self.audit.pc_total);
                                let pct = done
                                    .saturating_mul(100)
                                    .checked_div(self.audit.pc_total)
                                    .unwrap_or(0);
                                format!("Reading the {} B report from the PC ({done}/{} lines, {pct}%)…", self.audit.pc_size, self.audit.pc_total)
                            } else if phone {
                                format!("Scanning {} on the PC… {secs}s", self.audit.path.trim())
                            } else {
                                format!("Scanning {}… {secs}s", self.audit.path.trim())
                            };
                            ui.add(egui::Label::new(RichText::new(msg).color(sub).size(14.0)).wrap());
                        });
                    }
                });

            ui.add_space(8.0);

            if !self.audit.error.is_empty() {
                egui::Frame::new()
                    .fill(if wide { D_PANEL } else { Color32::from_rgb(24, 14, 16) })
                    .corner_radius(12)
                    .stroke(Stroke::new(1.0, RED))
                    .inner_margin(12)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(egui::Label::new(RichText::new(&self.audit.error).color(RED).size(15.0)).wrap().selectable(true));
                    });
                ui.add_space(8.0);
            }

            if self.audit.reports.is_empty() {
                if !busy && self.audit.error.is_empty() {
                    ui.label(RichText::new("No scan yet — enter a project folder and run an audit.").color(sub).size(15.0));
                }
                return;
            }

            // ── per-repo score cards ──
            for r in &self.audit.reports {
                egui::Frame::new()
                    .fill(card_bg)
                    .corner_radius(if wide { 14 } else { 22 })
                    .stroke(Stroke::new(1.0, border))
                    .inner_margin(14)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(&r.name).font(FontId::new(if wide { 22.0 } else { 20.0 }, bold())).color(fg));
                            ui.label(
                                RichText::new(if r.passed { "PASS" } else { "FAIL" })
                                    .color(if r.passed { GREEN } else { RED })
                                    .size(14.0),
                            );
                            ui.label(RichText::new(format!("{}/100", r.score)).color(fg).size(16.0));
                        });
                        ui.add(egui::Label::new(RichText::new(&r.path).color(sub).size(13.0)).wrap().selectable(true));
                        ui.label(
                            RichText::new(format!(
                                "{} blocker · {} major · {} minor · {} info",
                                r.counts.blocker, r.counts.major, r.counts.minor, r.counts.info
                            ))
                            .color(sub)
                            .size(14.0),
                        );
                        ui.add_space(4.0);
                        for c in &r.categories {
                            let cat_c = status_color(c.status);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&c.name).color(fg).size(14.0));
                                ui.label(RichText::new(c.status.as_str()).color(cat_c).size(13.0));
                            });
                            ui.add(egui::Label::new(RichText::new(&c.summary).color(sub).size(13.0)).wrap());
                        }
                        for n in &r.notes {
                            ui.add(egui::Label::new(RichText::new(format!("note: {n}")).color(sub).size(13.0)).wrap());
                        }
                    });
                ui.add_space(8.0);
            }

            if !self.audit.saved.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.add(
                        egui::Label::new(RichText::new(format!("Markdown report: {}", self.audit.saved)).color(sub).size(13.0))
                            .wrap()
                            .selectable(true),
                    );
                    if action_btn(ui, "Copy path", phone, false, accent, card_bg) {
                        copy_path = Some(self.audit.saved.clone());
                    }
                });
                ui.add_space(6.0);
            }

            // ── findings by severity ──
            let counts = severity_counts(&self.audit.reports);
            let total: usize = counts.iter().sum();
            ui.label(RichText::new(format!("Findings ({total})")).font(FontId::new(if wide { 20.0 } else { 18.0 }, bold())).color(fg));
            ui.horizontal_wrapped(|ui| {
                let chip = |ui: &mut egui::Ui, label: String, selected: bool, color: Color32| -> bool {
                    let b = egui::Button::new(RichText::new(label).size(if phone { 15.0 } else { 13.0 }).color(if selected { Color32::WHITE } else { color }))
                        .fill(if selected { accent } else { card_bg })
                        .stroke(Stroke::new(1.0, if selected { accent } else { border }))
                        .corner_radius(if phone { 16 } else { 8 })
                        .min_size(egui::vec2(0.0, if phone { 40.0 } else { 28.0 }));
                    ui.add(b).clicked()
                };
                if chip(ui, format!("All ({total})"), new_filter.is_none(), fg) {
                    new_filter = None;
                }
                for (sev, label, n) in [
                    (Severity::Blocker, "Blocker", counts[0]),
                    (Severity::Major, "Major", counts[1]),
                    (Severity::Minor, "Minor", counts[2]),
                    (Severity::Info, "Info", counts[3]),
                ] {
                    if chip(ui, format!("{label} ({n})"), new_filter == Some(sev), sev_color(sev)) {
                        new_filter = Some(sev);
                    }
                }
            });

            let rows = collect_findings(&self.audit.reports, new_filter);
            if rows.is_empty() {
                ui.add_space(4.0);
                ui.label(RichText::new("No findings for this filter.").color(GREEN).size(15.0));
            }
            for row in &rows {
                let sc = sev_color(row.sev);
                let is_open = self.audit.open.as_deref() == Some(row.key.as_str());
                egui::Frame::new()
                    .fill(card_bg)
                    .corner_radius(12)
                    .stroke(Stroke::new(1.0, border))
                    .inner_margin(12)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(row.sev.as_str().to_uppercase()).color(sc).font(FontId::new(13.0, bold())));
                            ui.label(RichText::new(&row.code).monospace().size(13.0).color(fg));
                            ui.add(egui::Label::new(RichText::new(&row.loc).monospace().size(13.0).color(sub)).wrap().selectable(true));
                        });
                        ui.add(egui::Label::new(RichText::new(&row.message).color(fg).size(15.0)).wrap());
                        ui.add(egui::Label::new(RichText::new(format!("Fix: {}", row.fix)).color(sub).size(14.0)).wrap());
                        if is_open && !row.detail.is_empty() {
                            egui::Frame::new()
                                .fill(if wide { D_BG } else { Color32::from_rgb(16, 16, 18) })
                                .corner_radius(8)
                                .inner_margin(8)
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.add(
                                        egui::Label::new(RichText::new(truncate_chars(&row.detail, 2000)).monospace().size(12.0).color(sub))
                                            .wrap()
                                            .selectable(true),
                                    );
                                });
                        }
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            if !row.detail.is_empty()
                                && action_btn(ui, if is_open { "Hide details" } else { "Details" }, phone, false, accent, card_bg) {
                                    toggle = Some(row.key.clone());
                                }
                            if action_btn(ui, "Copy", phone, false, accent, card_bg) {
                                copy = Some(finding_copy(row));
                            }
                            if action_btn(ui, "Send to chat", phone, true, accent, card_bg) {
                                send = Some(finding_prompt(row));
                            }
                        });
                    });
                ui.add_space(6.0);
            }
            ui.add_space(20.0);
        });

        if new_filter != self.audit.filter {
            self.audit.filter = new_filter;
        }
        if let Some(k) = toggle {
            self.audit.open = if self.audit.open.as_deref() == Some(k.as_str()) {
                None
            } else {
                Some(k)
            };
        }
        if let Some(t) = copy_path {
            ui.ctx().copy_text(t);
            self.status = "Copied report path.".into();
        }
        if let Some(t) = copy {
            ui.ctx().copy_text(t);
            self.status = "Copied finding.".into();
        }
        if start {
            self.audit_start();
        }
        if let Some(prompt) = send {
            if self.client.is_some() && self.conn == Conn::On {
                // Same route as the welcome stage: new chat + auto_send once session.create answers.
                self.input = prompt;
                self.open_new_chat(None);
                self.auto_send = true;
            } else {
                self.status = "Failed: not connected".into();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
      "tool": "audit-agent",
      "version": "0.1.0",
      "generated_unix": 1797613810,
      "summary": {"targets": 1, "passed": 0, "failed": 1},
      "reports": [{
        "name": "repo",
        "path": "/tmp/repo",
        "kind": "repo",
        "score": 24,
        "passed": false,
        "counts": {"blocker": 1, "major": 1, "minor": 1, "info": 1},
        "notes": ["note one"],
        "categories": [
          {"name": "build", "status": "skip", "summary": "no Cargo.toml; not a Rust crate", "findings": []},
          {"name": "secrets", "status": "fail", "summary": "4 finding(s): 1 blocker, 1 major, 1 minor, 1 info",
           "findings": [
             {"code": "SEC.KEY", "severity": "blocker", "file": "src/main.rs", "line": 7, "message": "hardcoded key", "fix": "remove it", "category": "secrets", "detail": "let key = ..."},
             {"code": "SEC.HOME", "severity": "major", "file": "README.md", "message": "home path", "fix": "use ~", "category": "secrets"},
             {"code": "SEC.HANDLE", "severity": "minor", "file": "README.md", "line": 2, "message": "handle", "fix": "remove handle", "category": "secrets"},
             {"code": "SEC.NOTE", "severity": "info", "file": "docs/a.md", "line": 1, "message": "persona", "fix": "rewrite", "category": "secrets"}
           ]}
        ]
      }]
    }"#;

    #[test]
    fn parses_real_report_shape() {
        let reports = parse_reports_json(SAMPLE).expect("sample parses");
        assert_eq!(reports.len(), 1);
        let r = &reports[0];
        assert_eq!(r.name, "repo");
        assert_eq!(r.score, 24);
        assert!(!r.passed);
        assert_eq!(r.counts.blocker, 1);
        assert_eq!(r.categories.len(), 2);
        assert_eq!(r.categories[0].status, Status::Skip);
        let f = &r.categories[1].findings[0];
        assert_eq!(f.severity, Severity::Blocker);
        assert_eq!(f.loc(), "src/main.rs:7");
        assert_eq!(f.detail.as_deref(), Some("let key = ..."));
        // omitted optional fields become None
        assert!(r.categories[1].findings[2].line == Some(2));
        assert!(r.categories[1].findings[1].line.is_none());
    }

    #[test]
    fn findings_sorted_by_severity_and_filtered() {
        let reports = parse_reports_json(SAMPLE).unwrap();
        let all = collect_findings(&reports, None);
        assert_eq!(all.len(), 4);
        assert_eq!(all[0].sev, Severity::Blocker);
        assert_eq!(all[1].sev, Severity::Major);
        assert_eq!(all[2].sev, Severity::Minor);
        assert_eq!(all[3].sev, Severity::Info);
        let only_minor = collect_findings(&reports, Some(Severity::Minor));
        assert_eq!(only_minor.len(), 1);
        assert_eq!(only_minor[0].code, "SEC.HANDLE");
        assert_eq!(severity_counts(&reports), [1, 1, 1, 1]);
    }

    #[test]
    fn finding_prompt_and_copy_carry_location_and_fix() {
        let reports = parse_reports_json(SAMPLE).unwrap();
        let all = collect_findings(&reports, None);
        let p = finding_prompt(&all[0]);
        assert!(p.contains("repo (/tmp/repo, score 24/100)"), "{p}");
        assert!(p.contains("Severity: BLOCKER"));
        assert!(p.contains("Code: SEC.KEY"));
        assert!(p.contains("Location: src/main.rs:7"));
        assert!(p.contains("Issue: hardcoded key"));
        assert!(p.contains("Fix: remove it"));
        assert!(p.contains("Detail:\nlet key = ..."));
        let c = finding_copy(&all[0]);
        assert!(c.contains("BLOCKER SEC.KEY src/main.rs:7"));
        assert!(c.contains("fix: remove it"));
    }

    #[test]
    fn base64_roundtrip_and_line_count() {
        assert_eq!(b64_decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(b64_decode("aGVs\nbG8=").unwrap(), b"hello");
        assert_eq!(b64_decode("").unwrap(), b"");
        assert!(b64_decode("@@@").is_err());
        // 5591-byte probe JSON: 7456 base64 chars, GNU base64 wraps at 76 -> 99 lines.
        assert_eq!(b64_lines(5591), 99);
        assert_eq!(b64_lines(1), 1);
        assert_eq!(b64_lines(3), 1);
        assert_eq!(b64_lines(58), 2);
    }

    #[test]
    fn start_output_parsing() {
        assert_eq!(parse_start("EXIT=0\n5591\n"), (0, 5591));
        assert_eq!(parse_start("EXIT=1\n0\n"), (1, 0));
        assert_eq!(parse_start("  EXIT=2 \n 12 \n"), (2, 12));
        assert_eq!(parse_start(""), (-1, 0));
    }

    #[test]
    fn shell_quoting_blocks_injection() {
        assert_eq!(shell_sq("/a'b"), "'/a'\\''b'");
        assert_eq!(phone_path("~/my repo"), "\"$HOME\"/'my repo'");
        assert_eq!(phone_path("~"), "\"$HOME\"");
        assert_eq!(phone_path("/tmp/x; rm -rf /"), "'/tmp/x; rm -rf /'");
        let cmd = phone_start_cmd("audit-12", "~/proj", false);
        assert!(cmd.contains("--fast --json --report"), "{cmd}");
        assert!(cmd.contains("scan \"$HOME\"/'proj'"), "{cmd}");
        assert!(!cmd.contains("--major-warn"));
        let cmd2 = phone_start_cmd("audit-12", "/tmp/a b", true);
        assert!(cmd2.contains("--major-warn"), "{cmd2}");
        assert!(cmd2.contains("scan '/tmp/a b'"), "{cmd2}");
        assert_eq!(
            chunk_cmd("audit-12", 1, 45),
            "base64 \"$HOME/.cache/hermes-audit/audit-12.json\" | sed -n '1,45p'"
        );
    }

    #[test]
    fn tilde_and_repos_and_names() {
        assert_eq!(expand_tilde_with("~/x", "/home/u"), "/home/u/x");
        assert_eq!(expand_tilde_with("~", "/home/u"), "/home/u");
        assert_eq!(expand_tilde_with(" /abs/path ", "/home/u"), "/abs/path");
        assert_eq!(parse_repos("# comment\n\n~/a\n /b \n"), vec!["~/a", "/b"]);
        assert_eq!(sanitize_name("my repo/1"), "my_repo_1");
        assert_eq!(sanitize_name(""), "repo");
    }
}
