//! Routines screen (official app/cron): list, create, edit, pause/resume, run now, stop, delete, run history.
//!
//! Gateway interface (read from hermes_cli/web_routers/cron.py and apps/desktop/src/api/cron.ts):
//!   GET    /api/cron/jobs                      -> [job]  (all profiles)
//!   POST   /api/cron/jobs?profile=P            body {prompt,schedule,name,deliver,repeat?}
//!   PUT    /api/cron/jobs/{id}?profile=P       body {updates:{..}}
//!   POST   /api/cron/jobs/{id}/(pause|resume|trigger|cancel)?profile=P
//!   DELETE /api/cron/jobs/{id}?profile=P
//!   GET    /api/cron/jobs/{id}/runs?limit=N&profile=P -> {runs:[session-shaped rows]}
//!   GET    /api/cron/delivery-targets          -> {targets:[{id,name,home_target_set}]}
//!   GET    /api/sessions/{sid}/messages?profile=P -> {messages:[..]}   (output of an agent run)
//! Emergency stop: `cli.exec {argv:["status"]}` (banner "PAUSED"), `["pause","--reason",r]`, `["resume"]`.
//! `rest()` in lib.rs has no PUT/DELETE and a 30 s timeout (trigger waits for the whole job), so this file has its own `req`.
use super::*;

#[derive(Default, PartialEq, Clone, Copy)]
enum Mode {
    #[default]
    List,
    Detail,
    Form,
}

#[derive(Debug, Default, Clone, PartialEq)]
enum Estop {
    #[default]
    Unknown,
    Running,
    /// Banner text from `hermes status`.
    Paused(String),
}

#[derive(Default)]
struct Form {
    /// Some(id) = editing that job, None = creating.
    edit: Option<String>,
    profile: String,
    name: String,
    prompt: String,
    schedule: String,
    deliver: String,
    repeat: String,
}

#[derive(Default)]
pub(crate) struct State {
    mode: Mode,
    jobs: Vec<Value>,
    loaded: bool,
    list_rx: Option<Answer>,
    /// One mutation at a time; the string is the toast on success.
    act_rx: Option<(Answer, String)>,
    targets: Vec<(String, String)>,
    targets_rx: Option<Answer>,
    sel: Option<String>,
    runs: Vec<Value>,
    runs_loaded: bool,
    runs_rx: Option<Answer>,
    /// Open run output: (title, text).
    view: Option<(String, String)>,
    view_rx: Option<Answer>,
    form: Form,
    confirm_delete: bool,
    estop: Estop,
    estop_rx: Option<(Answer, u8)>, // 0 = status read, 1 = pause, 2 = resume
    pause_reason: String,
}

// ---- pure helpers (unit-tested) ----

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

/// Effective state: explicit state wins, else the enabled flag (job-state.ts `jobState`).
fn state_of(j: &Value) -> String {
    let st = s(j, "state").trim();
    if !st.is_empty() {
        st.to_string()
    } else if j["enabled"].as_bool() == Some(false) {
        "disabled".into()
    } else {
        "scheduled".into()
    }
}

/// name, else first 60 chars of prompt/script, else id (job-state.ts `jobTitle`).
fn title_of(j: &Value) -> String {
    for k in ["name", "prompt", "script"] {
        let t = s(j, k).trim();
        if !t.is_empty() {
            return t.chars().take(60).collect();
        }
    }
    let id = s(j, "id");
    if id.is_empty() {
        "Routine".into()
    } else {
        id.into()
    }
}

/// "2026-12-19T07:30:00-06:00" -> "2026-12-19 07:30". Empty or odd input -> "-".
fn when(iso: &str) -> String {
    if iso.len() < 16 || iso.as_bytes()[10] != b'T' {
        return "-".into();
    }
    format!("{} {}", &iso[..10], &iso[11..16])
}

/// Epoch seconds -> "YYYY-MM-DD HH:MM" in UTC (no tz database in the app; labelled UTC where shown).
fn when_epoch(t: f64) -> String {
    let secs = t as i64;
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    // civil-from-days (Howard Hinnant)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}",
        rem / 3600,
        rem % 3600 / 60
    )
}

fn enc(v: &str) -> String {
    let mut o = String::new();
    for b in v.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// `?profile=P` hint the backend verifies; empty profile -> no query.
fn pq(profile: &str, joiner: char) -> String {
    if profile.trim().is_empty() {
        String::new()
    } else {
        format!("{joiner}profile={}", enc(profile.trim()))
    }
}

/// "forever"/"once"/"3"/"" -> repeat JSON value; None = leave unset.
fn repeat_value(t: &str) -> Option<Value> {
    let t = t.trim();
    if t.is_empty() {
        return None;
    }
    Some(match t.parse::<i64>() {
        Ok(n) => json!(n),
        Err(_) => json!(t),
    })
}

fn create_body(f: &Form) -> Result<Value, String> {
    if f.schedule.trim().is_empty() {
        return Err("Schedule is required (e.g. \"every 2h\", \"30m\", \"0 9 * * *\")".into());
    }
    if f.prompt.trim().is_empty() {
        return Err("Prompt is required".into());
    }
    let mut b = json!({
        "prompt": f.prompt.trim(), "schedule": f.schedule.trim(),
        "name": f.name.trim(), "deliver": if f.deliver.trim().is_empty() { "local" } else { f.deliver.trim() },
    });
    if let Some(r) = repeat_value(&f.repeat) {
        b["repeat"] = r;
    }
    Ok(b)
}

/// Edit sends only the fields the form owns. Blank repeat leaves it alone (an empty string would not clear it safely).
fn update_body(f: &Form) -> Result<Value, String> {
    let Value::Object(mut u) = create_body(f)? else {
        unreachable!()
    };
    if f.repeat.trim().is_empty() {
        u.remove("repeat");
    }
    Ok(json!({"updates": u}))
}

/// Pause banner from `hermes status` output (agent/estop.py -> status.py `_estop_status_line`).
fn estop_from_status(out: &str) -> Estop {
    match out.lines().find(|l| l.contains("PAUSED")) {
        Some(l) => Estop::Paused(l.trim().trim_start_matches("⏸️").trim().to_string()),
        None => Estop::Running,
    }
}

/// Plain text of an agent run: assistant and tool-less user turns from /api/sessions/{id}/messages.
fn run_text(v: &Value) -> String {
    let mut o = String::new();
    for m in v["messages"].as_array().into_iter().flatten() {
        let role = s(m, "role");
        let text = match &m["content"] {
            Value::String(t) => t.clone(),
            Value::Array(parts) => parts
                .iter()
                .filter_map(|p| p["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            _ => String::new(),
        };
        if text.trim().is_empty() || role == "system" {
            continue;
        }
        o.push_str(&format!("[{role}]\n{}\n\n", text.trim()));
    }
    if o.is_empty() {
        "This run has no messages.".into()
    } else {
        o
    }
}

impl HermesApp {
    fn rt_req(&self, method: &'static str, path: String, body: Option<Value>, secs: u64) -> Answer {
        let (tx, rx) = channel();
        let (base, token, ctx) = (
            self.settings.base_url.clone(),
            self.settings.token.trim().to_string(),
            self.ctx.clone(),
        );
        std::thread::spawn(move || {
            let _ = tx.send(rt_call(&base, &token, method, &path, body, secs));
            ctx.request_repaint();
        });
        rx
    }

    fn rt_cli(&self, argv: &[&str]) -> Option<Answer> {
        let c = self.client.as_ref()?;
        Some(c.call("cli.exec", json!({"argv": argv, "timeout": 60})))
    }

    fn rt_load(&mut self) {
        self.routines.list_rx = Some(self.rt_req("GET", "/api/cron/jobs".into(), None, 30));
        self.routines.targets_rx =
            Some(self.rt_req("GET", "/api/cron/delivery-targets".into(), None, 30));
        self.rt_read_estop();
    }

    fn rt_read_estop(&mut self) {
        if let Some(rx) = self.rt_cli(&["status"]) {
            self.routines.estop_rx = Some((rx, 0));
        }
    }

    fn rt_load_runs(&mut self, id: &str, profile: &str) {
        self.routines.runs_loaded = false;
        self.routines.runs = vec![];
        self.routines.runs_rx = Some(self.rt_req(
            "GET",
            format!(
                "/api/cron/jobs/{}/runs?limit=20{}",
                enc(id),
                pq(profile, '&')
            ),
            None,
            30,
        ));
    }

    fn rt_act(&mut self, method: &'static str, path: String, body: Option<Value>, done: &str) {
        // trigger waits for the whole job: allow 10 minutes.
        self.routines.act_rx = Some((self.rt_req(method, path, body, 600), done.to_string()));
    }

    /// Called each time the user navigates to this screen.
    pub(crate) fn routines_open(&mut self) {
        self.routines.mode = Mode::List;
        self.routines.view = None;
        self.rt_load();
    }

    fn rt_poll(&mut self) {
        if let Some(rx) = &self.routines.list_rx {
            if let Ok(r) = rx.try_recv() {
                self.routines.list_rx = None;
                match r {
                    Ok(v) => {
                        self.routines.jobs = v.as_array().cloned().unwrap_or_default();
                        self.routines.loaded = true;
                    }
                    Err(e) => self.status = format!("Failed: {e}"),
                }
            }
        }
        if let Some(rx) = &self.routines.targets_rx {
            if let Ok(r) = rx.try_recv() {
                self.routines.targets_rx = None;
                if let Ok(v) = r {
                    self.routines.targets = v["targets"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|t| (s(t, "id").to_string(), s(t, "name").to_string()))
                        .collect();
                }
            }
        }
        if let Some((rx, _)) = &self.routines.act_rx {
            if let Ok(r) = rx.try_recv() {
                let (_, done) = self.routines.act_rx.take().unwrap();
                match r {
                    Ok(_) => {
                        self.status = done;
                        self.routines.list_rx =
                            Some(self.rt_req("GET", "/api/cron/jobs".into(), None, 30));
                        if let Some(id) = self.routines.sel.clone() {
                            if self.routines.mode == Mode::Detail {
                                let p = self.rt_sel_profile();
                                self.rt_load_runs(&id, &p);
                            }
                        }
                    }
                    Err(e) => self.status = format!("Failed: {e}"),
                }
            }
        }
        if let Some(rx) = &self.routines.runs_rx {
            if let Ok(r) = rx.try_recv() {
                self.routines.runs_rx = None;
                self.routines.runs_loaded = true;
                match r {
                    Ok(v) => self.routines.runs = v["runs"].as_array().cloned().unwrap_or_default(),
                    Err(e) => self.status = format!("Failed: {e}"),
                }
            }
        }
        if let Some(rx) = &self.routines.view_rx {
            if let Ok(r) = rx.try_recv() {
                self.routines.view_rx = None;
                match r {
                    Ok(v) => {
                        if let Some(view) = &mut self.routines.view {
                            view.1 = run_text(&v);
                        }
                    }
                    Err(e) => {
                        self.routines.view = self
                            .routines
                            .view
                            .take()
                            .map(|(t, _)| (t, format!("Failed: {e}")))
                    }
                }
            }
        }
        if let Some((rx, kind)) = &self.routines.estop_rx {
            let kind = *kind;
            if let Ok(r) = rx.try_recv() {
                self.routines.estop_rx = None;
                match (r, kind) {
                    (Ok(v), 0) => {
                        if v["code"].as_i64() == Some(0) {
                            self.routines.estop = estop_from_status(s(&v, "output"));
                        } else {
                            self.status = format!(
                                "Failed: could not read pause state ({})",
                                commands::render_reply(&v)
                            );
                        }
                    }
                    (Ok(v), _) => {
                        if v["code"].as_i64() == Some(0) {
                            self.status = commands::render_reply(&v)
                                .lines()
                                .next()
                                .unwrap_or("")
                                .to_string();
                            self.rt_read_estop();
                        } else {
                            self.status = format!("Failed: {}", commands::render_reply(&v));
                        }
                    }
                    (Err(e), _) => self.status = format!("Failed: {e}"),
                }
            }
        }
    }

    fn rt_sel_job(&self) -> Option<&Value> {
        let id = self.routines.sel.as_deref()?;
        self.routines.jobs.iter().find(|j| s(j, "id") == id)
    }

    fn rt_sel_profile(&self) -> String {
        self.rt_sel_job()
            .map(|j| s(j, "profile").to_string())
            .unwrap_or_default()
    }

    fn rt_colors(&self) -> (Color32, Color32, Color32) {
        // (card, muted text, accent)
        if self.wide {
            (D_CARD, D_SUB, D_PRIMARY)
        } else {
            (CARD, MUTED, ACCENT)
        }
    }

    fn rt_title_bar(&mut self, ui: &mut egui::Ui, title: &str) -> bool {
        let mut back = false;
        let wide = self.wide;
        ui.horizontal(|ui| {
            if wide {
                back = ui
                    .add(egui::Button::new("‹ Routines").min_size(egui::vec2(0.0, 32.0)))
                    .clicked();
            } else {
                back = round_btn(ui, Icon::Back).clicked();
            }
            ui.heading(title);
        });
        back
    }

    pub(crate) fn routines_ui(&mut self, ui: &mut egui::Ui) {
        self.rt_poll();
        if self.routines.mode == Mode::List && self.header(ui, "Routines") {
            return;
        }
        if !self.routines.loaded
            && self.routines.list_rx.is_none()
            && self.client.is_some()
            && self.status.is_empty()
        {
            self.rt_load();
        }
        self.status_line(ui);
        let width = if self.wide {
            ui.available_width().min(820.0)
        } else {
            ui.available_width()
        };
        ui.allocate_ui_with_layout(
            egui::vec2(width, ui.available_height()),
            Layout::top_down(Align::Min),
            |ui| match self.routines.mode {
                Mode::List => self.rt_list_ui(ui),
                Mode::Detail => self.rt_detail_ui(ui),
                Mode::Form => self.rt_form_ui(ui),
            },
        );
    }

    fn rt_estop_ui(&mut self, ui: &mut egui::Ui) {
        let (card, muted, _) = self.rt_colors();
        let busy = self.routines.estop_rx.is_some();
        let mut act: Option<u8> = None;
        egui::Frame::new()
            .fill(card)
            .corner_radius(16)
            .inner_margin(12)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                match &self.routines.estop {
                    Estop::Unknown => {
                        ui.label(RichText::new("Emergency stop: state unknown").color(muted));
                    }
                    Estop::Running => {
                        ui.label(
                            RichText::new("Emergency stop: off. New work runs normally.")
                                .color(muted),
                        );
                        ui.horizontal_wrapped(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.routines.pause_reason)
                                    .hint_text("Reason (optional)")
                                    .desired_width(200.0),
                            );
                            if ui
                                .add_enabled(
                                    !busy,
                                    egui::Button::new("Pause everything")
                                        .min_size(egui::vec2(0.0, 44.0)),
                                )
                                .clicked()
                            {
                                act = Some(1);
                            }
                        });
                    }
                    Estop::Paused(line) => {
                        ui.label(RichText::new(line).color(Color32::from_rgb(240, 180, 60)));
                        ui.label(
                            RichText::new(
                                "Cron, kanban and new chat turns are held. Running work finishes.",
                            )
                            .color(muted)
                            .size(13.0),
                        );
                        if ui
                            .add_enabled(
                                !busy,
                                egui::Button::new("Resume").min_size(egui::vec2(0.0, 44.0)),
                            )
                            .clicked()
                        {
                            act = Some(2);
                        }
                    }
                }
            });
        match act {
            Some(1) => {
                let r = self.routines.pause_reason.trim().to_string();
                let rx = if r.is_empty() {
                    self.rt_cli(&["pause"])
                } else {
                    self.rt_cli(&["pause", "--reason", &r])
                };
                self.routines.estop_rx = rx.map(|rx| (rx, 1));
            }
            Some(_) => self.routines.estop_rx = self.rt_cli(&["resume"]).map(|rx| (rx, 2)),
            None => {}
        }
    }

    fn rt_list_ui(&mut self, ui: &mut egui::Ui) {
        let (card, muted, accent) = self.rt_colors();
        self.rt_estop_ui(ui);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui
                .add(egui::Button::new("New routine").min_size(egui::vec2(0.0, 44.0)))
                .clicked()
            {
                let profile = self
                    .profiles
                    .first()
                    .map(|p| p.name.clone())
                    .unwrap_or_default();
                self.routines.form = Form {
                    profile,
                    deliver: "local".into(),
                    ..Default::default()
                };
                self.routines.mode = Mode::Form;
            }
            if ui
                .add_enabled(
                    self.routines.list_rx.is_none(),
                    egui::Button::new("Refresh").min_size(egui::vec2(0.0, 44.0)),
                )
                .clicked()
            {
                self.rt_load();
            }
        });
        let mut open: Option<String> = None;
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                if self.routines.list_rx.is_some() && !self.routines.loaded {
                    ui.label(RichText::new("Loading…").color(muted));
                } else if self.routines.jobs.is_empty() && self.routines.loaded {
                    ui.label(RichText::new("No routines yet").color(muted));
                }
                for j in &self.routines.jobs {
                    let st = state_of(j);
                    let dot = match st.as_str() {
                        "paused" => Color32::from_rgb(240, 180, 60),
                        "error" => Color32::LIGHT_RED,
                        "completed" | "disabled" => muted,
                        _ => accent,
                    };
                    let resp = egui::Frame::new()
                        .fill(card)
                        .corner_radius(16)
                        .inner_margin(12)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.set_min_height(44.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("●").color(dot));
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(title_of(j)).font(FontId::new(18.0, bold())),
                                    )
                                    .wrap(),
                                );
                            });
                            let sched = s(j, "schedule_display");
                            ui.label(
                                RichText::new(format!(
                                    "{st} · {} · {}",
                                    if sched.is_empty() {
                                        "no schedule"
                                    } else {
                                        sched
                                    },
                                    s(j, "profile")
                                ))
                                .color(muted)
                                .size(13.0),
                            );
                            let next = if st == "paused" || st == "completed" || st == "disabled" {
                                "-".to_string()
                            } else {
                                when(s(j, "next_run_at"))
                            };
                            let last = match (s(j, "last_run_at"), s(j, "last_status")) {
                                ("", _) => "never run".to_string(),
                                (t, ls) => format!(
                                    "{} ({})",
                                    when(t),
                                    if ls.is_empty() { "?" } else { ls }
                                ),
                            };
                            ui.label(
                                RichText::new(format!("next {next} · last {last}"))
                                    .color(muted)
                                    .size(13.0),
                            );
                        });
                    if resp.response.interact(Sense::click()).clicked() {
                        open = Some(s(j, "id").to_string());
                    }
                    ui.add_space(6.0);
                }
            });
        if let Some(id) = open {
            let p = self
                .routines
                .jobs
                .iter()
                .find(|j| s(j, "id") == id)
                .map(|j| s(j, "profile").to_string())
                .unwrap_or_default();
            self.routines.sel = Some(id.clone());
            self.routines.mode = Mode::Detail;
            self.routines.confirm_delete = false;
            self.routines.view = None;
            self.rt_load_runs(&id, &p);
        }
    }

    fn rt_detail_ui(&mut self, ui: &mut egui::Ui) {
        let (card, muted, _) = self.rt_colors();
        let Some(job) = self.rt_sel_job().cloned() else {
            self.routines.mode = Mode::List;
            return;
        };
        if self.rt_title_bar(ui, &title_of(&job)) {
            self.routines.mode = Mode::List;
            self.routines.view = None;
            return;
        }
        let id = s(&job, "id").to_string();
        let profile = s(&job, "profile").to_string();
        let st = state_of(&job);
        let idle = self.routines.act_rx.is_none();
        let live = !job["live_execution"].is_null();
        let mut act: Option<(&'static str, String, Option<Value>, &'static str)> = None;
        let base = format!("/api/cron/jobs/{}", enc(&id));
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                egui::Frame::new()
                    .fill(card)
                    .corner_radius(16)
                    .inner_margin(12)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let line = |ui: &mut egui::Ui, k: &str, v: String| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(k).color(muted));
                                ui.add(egui::Label::new(v).wrap().selectable(true));
                            });
                        };
                        line(
                            ui,
                            "State",
                            if live {
                                format!("{st} (running now)")
                            } else {
                                st.clone()
                            },
                        );
                        line(ui, "Schedule", s(&job, "schedule_display").to_string());
                        line(ui, "Profile", profile.clone());
                        line(ui, "Deliver", s(&job, "deliver").to_string());
                        line(ui, "Next run", when(s(&job, "next_run_at")));
                        line(
                            ui,
                            "Last run",
                            format!(
                                "{} {}",
                                when(s(&job, "last_run_at")),
                                s(&job, "last_status")
                            ),
                        );
                        if let Some(n) = job["repeat"]["times"].as_i64() {
                            line(
                                ui,
                                "Repeat",
                                format!(
                                    "{} of {n}",
                                    job["repeat"]["completed"].as_i64().unwrap_or(0)
                                ),
                            );
                        }
                        if job["failure_streak"].as_i64().unwrap_or(0) > 0 {
                            line(ui, "Failures in a row", job["failure_streak"].to_string());
                        }
                        for (k, label) in [
                            ("last_error", "Last error"),
                            ("last_delivery_error", "Delivery error"),
                            ("paused_reason", "Paused because"),
                        ] {
                            if !s(&job, k).is_empty() {
                                line(ui, label, s(&job, k).to_string());
                            }
                        }
                        if !s(&job, "script").is_empty() {
                            line(ui, "Script", s(&job, "script").to_string());
                        }
                        if !s(&job, "prompt").is_empty() {
                            ui.add_space(4.0);
                            ui.label(RichText::new("Prompt").color(muted));
                            ui.add(egui::Label::new(s(&job, "prompt")).wrap().selectable(true));
                        }
                    });
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    let btn = |ui: &mut egui::Ui, t: &str, on: bool| {
                        ui.add_enabled(on, egui::Button::new(t).min_size(egui::vec2(0.0, 44.0)))
                            .clicked()
                    };
                    if st == "paused" || st == "disabled" {
                        if btn(ui, "Resume", idle) {
                            act = Some((
                                "POST",
                                format!("{base}/resume{}", pq(&profile, '?')),
                                None,
                                "Resumed",
                            ));
                        }
                    } else if st != "completed" && btn(ui, "Pause", idle) {
                        act = Some((
                            "POST",
                            format!("{base}/pause{}", pq(&profile, '?')),
                            None,
                            "Paused",
                        ));
                    }
                    if btn(ui, "Run now", idle && !live) {
                        act = Some((
                            "POST",
                            format!("{base}/trigger{}", pq(&profile, '?')),
                            None,
                            "Run finished",
                        ));
                    }
                    if live && btn(ui, "Stop run", idle) {
                        act = Some((
                            "POST",
                            format!("{base}/cancel{}", pq(&profile, '?')),
                            None,
                            "Stop requested",
                        ));
                    }
                    if btn(ui, "Edit", idle) {
                        self.routines.form = Form {
                            edit: Some(id.clone()),
                            profile: profile.clone(),
                            name: s(&job, "name").into(),
                            prompt: s(&job, "prompt").into(),
                            schedule: s(&job, "schedule_display").into(),
                            deliver: s(&job, "deliver").into(),
                            repeat: String::new(),
                        };
                        self.routines.mode = Mode::Form;
                    }
                    if self.routines.confirm_delete {
                        if btn(ui, "Confirm delete", idle) {
                            act = Some((
                                "DELETE",
                                format!("{base}{}", pq(&profile, '?')),
                                None,
                                "Deleted",
                            ));
                            self.routines.confirm_delete = false;
                            self.routines.mode = Mode::List;
                            self.routines.sel = None;
                        }
                        if btn(ui, "Cancel", true) {
                            self.routines.confirm_delete = false;
                        }
                    } else if btn(ui, "Delete", idle) {
                        self.routines.confirm_delete = true;
                    }
                });
                if self.routines.act_rx.is_some() {
                    ui.label(
                        RichText::new("Working… (Run now waits for the job to finish)")
                            .color(muted),
                    );
                }
                ui.add_space(10.0);
                ui.label(RichText::new("Run history").font(FontId::new(18.0, bold())));
                if !self.routines.runs_loaded {
                    ui.label(RichText::new("Loading…").color(muted));
                } else if self.routines.runs.is_empty() {
                    ui.label(RichText::new("No runs yet").color(muted));
                }
                let mut open_run: Option<Value> = None;
                for r in &self.routines.runs {
                    let t = r["started_at"]
                        .as_f64()
                        .map(when_epoch)
                        .unwrap_or_else(|| "-".into());
                    let resp = egui::Frame::new()
                        .fill(card)
                        .corner_radius(12)
                        .inner_margin(10)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new(format!("{t} UTC · {}", s(r, "source")))
                                    .color(muted)
                                    .size(13.0),
                            );
                            ui.add(egui::Label::new(RichText::new(s(r, "title"))).truncate());
                        });
                    if resp.response.interact(Sense::click()).clicked() {
                        open_run = Some(r.clone());
                    }
                    ui.add_space(4.0);
                }
                if let Some(r) = open_run {
                    let title = format!(
                        "{} UTC",
                        r["started_at"].as_f64().map(when_epoch).unwrap_or_default()
                    );
                    if s(&r, "source") == "cron" {
                        self.routines.view = Some((title, "Loading…".into()));
                        self.routines.view_rx = Some(self.rt_req(
                            "GET",
                            format!(
                                "/api/sessions/{}/messages?limit=200{}",
                                enc(s(&r, "id")),
                                pq(&profile, '&')
                            ),
                            None,
                            30,
                        ));
                    } else {
                        // Script-only fire: the API only exposes a preview of the output doc.
                        let text = format!(
                            "{}\n\n(Only a preview is available for script-only runs.)",
                            s(&r, "preview")
                        );
                        self.routines.view = Some((title, text));
                    }
                }
                if let Some((t, text)) = &self.routines.view {
                    ui.add_space(8.0);
                    egui::Frame::new()
                        .fill(card)
                        .corner_radius(12)
                        .inner_margin(10)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new(format!("Output of {t}")).color(muted));
                            ui.add(
                                egui::Label::new(RichText::new(text).monospace().size(13.0))
                                    .wrap()
                                    .selectable(true),
                            );
                        });
                    if ui
                        .add(egui::Button::new("Close output").min_size(egui::vec2(0.0, 44.0)))
                        .clicked()
                    {
                        self.routines.view = None;
                    }
                }
            });
        if let Some((m, p, b, done)) = act {
            self.rt_act(m, p, b, done);
        }
    }

    fn rt_form_ui(&mut self, ui: &mut egui::Ui) {
        let (card, muted, _) = self.rt_colors();
        let editing = self.routines.form.edit.is_some();
        if self.rt_title_bar(
            ui,
            if editing {
                "Edit routine"
            } else {
                "New routine"
            },
        ) {
            self.routines.mode = if editing { Mode::Detail } else { Mode::List };
            return;
        }
        let mut submit = false;
        let profiles: Vec<String> = self.profiles.iter().map(|p| p.name.clone()).collect();
        let targets = self.routines.targets.clone();
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                egui::Frame::new()
                    .fill(card)
                    .corner_radius(16)
                    .inner_margin(12)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let f = &mut self.routines.form;
                        ui.label(RichText::new("Name").color(muted));
                        ui.add(
                            egui::TextEdit::singleline(&mut f.name)
                                .hint_text("Daily digest")
                                .desired_width(f32::INFINITY),
                        );
                        ui.label(RichText::new("Prompt").color(muted));
                        ui.add(
                            egui::TextEdit::multiline(&mut f.prompt)
                                .hint_text("What should the agent do each run?")
                                .desired_rows(4)
                                .desired_width(f32::INFINITY),
                        );
                        ui.label(RichText::new("Schedule").color(muted));
                        ui.add(
                            egui::TextEdit::singleline(&mut f.schedule)
                                .hint_text("every 2h  ·  30m  ·  0 9 * * *")
                                .desired_width(f32::INFINITY),
                        );
                        ui.label(RichText::new("Deliver to").color(muted));
                        egui::ComboBox::from_id_salt("rt_deliver")
                            .selected_text(if f.deliver.is_empty() {
                                "local"
                            } else {
                                f.deliver.as_str()
                            })
                            .width(240.0)
                            .show_ui(ui, |ui| {
                                if targets.is_empty() {
                                    ui.selectable_value(
                                        &mut f.deliver,
                                        "local".to_string(),
                                        "Local (save only)",
                                    );
                                }
                                for (id, name) in &targets {
                                    ui.selectable_value(
                                        &mut f.deliver,
                                        id.clone(),
                                        format!("{name} ({id})"),
                                    );
                                }
                            });
                        if !editing {
                            ui.label(RichText::new("Profile").color(muted));
                            if profiles.is_empty() {
                                ui.add(
                                    egui::TextEdit::singleline(&mut f.profile)
                                        .hint_text("default")
                                        .desired_width(200.0),
                                );
                            } else {
                                egui::ComboBox::from_id_salt("rt_profile")
                                    .selected_text(f.profile.as_str())
                                    .width(240.0)
                                    .show_ui(ui, |ui| {
                                        for p in &profiles {
                                            ui.selectable_value(&mut f.profile, p.clone(), p);
                                        }
                                    });
                            }
                            ui.label(
                                RichText::new("Repeat (blank = forever, \"once\", or a number)")
                                    .color(muted),
                            );
                            ui.add(egui::TextEdit::singleline(&mut f.repeat).desired_width(200.0));
                        }
                    });
                ui.add_space(8.0);
                let idle = self.routines.act_rx.is_none();
                submit = ui
                    .add_enabled(
                        idle,
                        egui::Button::new(if editing { "Save" } else { "Create" })
                            .min_size(egui::vec2(120.0, 44.0)),
                    )
                    .clicked();
            });
        if submit {
            let f = &self.routines.form;
            let built = if let Some(id) = &f.edit {
                update_body(f).map(|b| {
                    (
                        "PUT",
                        format!("/api/cron/jobs/{}{}", enc(id), pq(&f.profile, '?')),
                        b,
                        "Saved",
                    )
                })
            } else {
                create_body(f).map(|b| {
                    (
                        "POST",
                        format!("/api/cron/jobs{}", pq(&f.profile, '?')),
                        b,
                        "Created",
                    )
                })
            };
            match built {
                Ok((m, p, b, done)) => {
                    self.rt_act(m, p, Some(b), done);
                    self.routines.mode = if editing { Mode::Detail } else { Mode::List };
                }
                Err(e) => self.status = format!("Failed: {e}"),
            }
        }
    }
}

/// One blocking HTTP call (run on a worker thread). Same auth header as lib.rs `rest_call`.
fn rt_call(
    base: &str,
    token: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
    secs: u64,
) -> Result<Value, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(secs)))
        .http_status_as_error(false)
        .build()
        .into();
    let url = format!("{}{path}", base.trim().trim_end_matches('/'));
    let tok = ("X-Hermes-Session-Token", token);
    let resp = match (method, body) {
        ("GET", _) => agent.get(&url).header(tok.0, tok.1).call(),
        ("DELETE", _) => agent.delete(&url).header(tok.0, tok.1).call(),
        ("POST", Some(b)) => agent.post(&url).header(tok.0, tok.1).send_json(&b),
        ("POST", None) => agent.post(&url).header(tok.0, tok.1).send_empty(),
        ("PUT", Some(b)) => agent.put(&url).header(tok.0, tok.1).send_json(&b),
        _ => return Err(format!("unsupported request {method} {path}")),
    };
    let mut resp = resp.map_err(|e| format!("network: {e}"))?;
    let status = resp.status();
    let v: Value = resp
        .body_mut()
        .read_json()
        .map_err(|e| format!("HTTP {status}: unreadable body ({e})"))?;
    if status.is_success() {
        Ok(v)
    } else {
        Err(format!("HTTP {status}: {}", text_of(&v["detail"])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_and_state() {
        let j = json!({"id": "abc", "name": "", "prompt": "", "script": "x.sh", "enabled": false});
        assert_eq!(title_of(&j), "x.sh");
        assert_eq!(state_of(&j), "disabled");
        assert_eq!(state_of(&json!({"state": "paused"})), "paused");
        assert_eq!(title_of(&json!({"id": "abc"})), "abc");
    }

    #[test]
    fn times() {
        assert_eq!(when("2026-12-19T07:30:00-06:00"), "2026-12-19 07:30");
        assert_eq!(when(""), "-");
        // value from a real runs row: 1797600648 = 2026-12-18 13:30:48 UTC
        assert_eq!(when_epoch(1797600648.0), "2026-12-18 13:30");
        assert_eq!(when_epoch(0.0), "1970-01-01 00:00");
    }

    #[test]
    fn bodies() {
        let mut f = Form {
            schedule: "every 2h".into(),
            prompt: "hi".into(),
            ..Default::default()
        };
        let b = create_body(&f).unwrap();
        assert_eq!(b["deliver"], "local");
        assert!(b.get("repeat").is_none());
        f.repeat = "3".into();
        assert_eq!(create_body(&f).unwrap()["repeat"], 3);
        f.repeat = "once".into();
        assert_eq!(create_body(&f).unwrap()["repeat"], "once");
        f.repeat.clear();
        let u = update_body(&f).unwrap();
        assert_eq!(u["updates"]["schedule"], "every 2h");
        assert!(u["updates"].get("repeat").is_none());
        f.schedule.clear();
        assert!(create_body(&f).is_err());
    }

    #[test]
    fn query_encoding() {
        assert_eq!(pq("my prof", '?'), "?profile=my%20prof");
        assert_eq!(pq("  ", '&'), "");
    }

    #[test]
    fn estop() {
        assert_eq!(
            estop_from_status("Model: x\nGateway: running"),
            Estop::Running
        );
        let out = "x\n⏸️  PAUSED (global emergency stop — reason: nap; `hermes resume` to lift)\ny";
        match estop_from_status(out) {
            Estop::Paused(l) => assert!(l.starts_with("PAUSED") && l.contains("nap")),
            _ => panic!("expected paused"),
        }
    }

    #[test]
    fn run_output() {
        let v = json!({"messages": [
            {"role": "system", "content": "sys"},
            {"role": "user", "content": "do it"},
            {"role": "assistant", "content": [{"type": "text", "text": "done"}]},
            {"role": "tool", "content": ""}]});
        assert_eq!(run_text(&v), "[user]\ndo it\n\n[assistant]\ndone\n\n");
        assert_eq!(
            run_text(&json!({"messages": []})),
            "This run has no messages."
        );
    }
}
