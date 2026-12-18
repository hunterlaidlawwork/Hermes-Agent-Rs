//! Lobby screen. WORKER-OWNED FILE: edit only this file (see WORKERS.md). Everything in the parent module is reachable via `super::*`.
//!
//! Three tabs:
//!   Group    - asks `lobby-hub-rs` (`POST /ask`, which runs `lobby group ask --json`) and shows plan,
//!              each profile's answer, peer asks, chair verdict and receipt path.
//!   Board    - reads a running `lobby-multiplayer-rs` board (`GET /api/state`), posts notes/ideas.
//!   Receipts - `GET /api/receipts` on the hub (last 5 group receipts).
//!
//! Both services are plain HTTP, so phone and desktop use the same code path; no gateway method is
//! needed. The hub address defaults to the gateway host on port 8790 (lobby-hub default).
//! Port notes: `/ask` is implemented from `lobby-hub-rs/src/server.rs`, `/api/state`, `/api/note` and
//! `/api/idea` from `lobby-multiplayer-rs/crates/lobby-http/src/lib.rs`. Nothing is copied that holds secrets.
use super::*;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const HUB_PORT: u16 = 8790; // lobby-hub default
const BOARD_PORT: u16 = 8787; // `lobby up` default
const MAX_QUESTION: usize = 4000; // lobby-hub validate.rs MAX_QUESTION_CHARS
const EFFORTS: [&str; 4] = ["auto", "low", "medium", "high"]; // lobby-hub validate.rs EFFORTS

#[derive(PartialEq, Clone, Copy, Default)]
enum Tab {
    #[default]
    Group,
    Board,
    Brief,
    Receipts,
}

#[derive(PartialEq, Clone, Copy, Default)]
enum ProfMode {
    #[default]
    All,
    Auto,
    Pick,
}

/// One profile's answer in a group run.
#[derive(Debug, Default, PartialEq)]
struct Seat {
    profile: String,
    effort: String,
    ms: u64,
    ok: bool,
    score: String,
    text: String,
    /// True when only `answer_excerpt` (clipped to 400 chars by lobby) was available.
    clipped: bool,
    error: String,
}

#[derive(Debug, Default, PartialEq)]
struct Peer {
    from: String,
    to: String,
    question: String,
    ok: bool,
    excerpt: String,
    error: String,
}

#[derive(Debug, Default, PartialEq)]
struct Chair {
    profile: String,
    ok: bool,
    ms: u64,
    verdict: String,
    answer: String,
    error: String,
}

/// Parsed `lobby group ask --json` result.
#[derive(Debug, Default, PartialEq)]
struct AskView {
    plan: String,
    seats: Vec<Seat>,
    peers: Vec<Peer>,
    chair: Option<Chair>,
    final_answer: String,
    stopped: String,
    errors: Vec<String>,
    receipt: String,
    totals: String,
    dry_run: bool,
    /// Non-JSON output from lobby, kept verbatim.
    raw: String,
}

#[derive(Debug, PartialEq)]
struct ReceiptRow {
    name: String,
    when: String,
    preview: String,
}

fn s(v: &Value, k: &str) -> String {
    match &v[k] {
        Value::Null => String::new(),
        Value::String(x) => x.clone(),
        other => other.to_string(),
    }
}

fn u(v: &Value, k: &str) -> u64 {
    v[k].as_u64().unwrap_or(0)
}

fn nonempty(a: String, b: String) -> (String, bool) {
    if a.trim().is_empty() {
        (b, true)
    } else {
        (a, false)
    }
}

/// Pull a readable message out of the two error shapes the services use:
/// hub `{"ok":false,"error":{"code","message"}}`, board `{"type":"error","error":{"message"}}`, or `{"error":"text"}`.
fn error_text(v: &Value) -> Option<String> {
    let e = v.get("error")?;
    let t = e.get("message").and_then(Value::as_str).or_else(|| e.as_str())?;
    Some(t.to_string())
}

/// `(planner, brain, auto_mode)` from a `/api/toggles` response. A missing field reads as ON:
/// the lobby's defaults are all ON, so an older board that omits a key still shows enabled.
fn toggle_flags(v: &Value) -> (bool, bool, bool) {
    (
        v["planner"].as_bool().unwrap_or(true),
        v["brain"].as_bool().unwrap_or(true),
        v["auto_mode"].as_bool().unwrap_or(true),
    )
}

/// Parse the hub's `/ask` response (`{ok, result, summary, receipt}`).
fn parse_ask(resp: &Value) -> AskView {
    let result = &resp["result"];
    let mut out = AskView { receipt: s(resp, "receipt"), ..Default::default() };
    if let Value::String(raw) = result {
        out.raw = raw.clone();
        return out;
    }
    if out.receipt.is_empty() {
        out.receipt = s(result, "receipt");
    }
    out.dry_run = result["dry_run"].as_bool().unwrap_or(false);
    let plan = &result["effort_plan"];
    let mut bits = vec![];
    if !plan["users"].is_null() || !result["users"].is_null() {
        let users = if plan["users"].is_null() { &result["users"] } else { &plan["users"] };
        bits.push(format!("users {users}"));
    }
    let ge = s(plan, "global_effort");
    if !ge.is_empty() {
        let rq = s(plan, "requested_effort");
        bits.push(if !rq.is_empty() && rq != ge { format!("effort {ge} (asked {rq})") } else { format!("effort {ge}") });
    }
    if !plan["k"].is_null() {
        bits.push(format!("{} of {} profiles", plan["k"], plan["candidates"]));
    }
    out.plan = bits.join(" · ");
    for a in result["selected"].as_array().into_iter().flatten() {
        let (text, clipped) = nonempty(s(a, "answer"), s(a, "answer_excerpt"));
        out.seats.push(Seat {
            profile: s(a, "profile"),
            effort: s(a, "effort"),
            ms: u(a, "ms"),
            ok: a["ok"].as_bool().unwrap_or(false),
            score: s(a, "score"),
            clipped: clipped && !text.is_empty(),
            text,
            error: s(a, "error"),
        });
    }
    for p in result["peer_asks"].as_array().into_iter().flatten() {
        out.peers.push(Peer {
            from: s(p, "from"),
            to: s(p, "to"),
            question: s(p, "question"),
            ok: p["ok"].as_bool().unwrap_or(false),
            excerpt: s(p, "excerpt"),
            error: s(p, "error"),
        });
    }
    if result["chair"].is_object() {
        let c = &result["chair"];
        out.chair = Some(Chair {
            profile: s(c, "profile"),
            ok: c["ok"].as_bool().unwrap_or(false),
            ms: u(c, "ms"),
            verdict: s(c, "verdict"),
            answer: s(c, "answer"),
            error: s(c, "error"),
        });
    }
    out.final_answer = s(result, "final_answer");
    out.stopped = s(result, "stopped_reason");
    for e in result["errors"].as_array().into_iter().flatten() {
        out.errors.push(e.as_str().map(str::to_string).unwrap_or_else(|| e.to_string()));
    }
    let t = &result["totals"];
    if !t.is_null() {
        out.totals = format!("{:.1}s · ~{} tokens · {} calls", u(t, "ms") as f64 / 1000.0, u(t, "est_tokens"), u(t, "calls"));
    }
    out
}

fn parse_receipts(v: &Value) -> Vec<ReceiptRow> {
    v["receipts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| ReceiptRow { name: s(r, "name"), when: s(r, "modified_utc"), preview: s(r, "preview") })
        .collect()
}

/// `http://host:port/...` -> `host` (no scheme, path or port). Empty when nothing usable.
fn host_of(base: &str) -> String {
    let b = base.trim();
    let b = b.split("://").nth(1).unwrap_or(b);
    let b = b.split('/').next().unwrap_or("");
    if let Some(rest) = b.strip_prefix('[') {
        return rest.split(']').next().map(|h| format!("[{h}]")).unwrap_or_default();
    }
    b.split(':').next().unwrap_or("").to_string()
}

fn default_url(base: &str, port: u16) -> String {
    let h = host_of(base);
    format!("http://{}:{port}", if h.is_empty() { "127.0.0.1" } else { &h })
}

/// "5m ago" from a unix-seconds float. Empty for 0.
fn ago(ts: f64) -> String {
    if ts <= 0.0 {
        return String::new();
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(ts);
    let d = (now - ts).max(0.0) as u64;
    match d {
        0..=59 => format!("{d}s ago"),
        60..=3599 => format!("{}m ago", d / 60),
        3600..=86399 => format!("{}h ago", d / 3600),
        _ => format!("{}d ago", d / 86400),
    }
}

/// Short one-line text for an event's data object.
fn event_line(e: &Value) -> String {
    let d = &e["data"];
    let detail = ["title", "text", "name", "bot", "note"].iter().map(|k| s(d, k)).find(|t| !t.is_empty()).unwrap_or_default();
    let detail: String = detail.chars().take(90).collect();
    format!("{} {}", s(e, "kind"), detail).trim().to_string()
}

fn http(method: &'static str, url: String, token: String, body: Option<Value>, secs: u64) -> Result<Value, String> {
    let agent: ureq::Agent =
        ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(secs))).http_status_as_error(false).build().into();
    let tok = token.trim();
    let resp = match (method, body) {
        ("GET", _) => {
            let mut r = agent.get(&url);
            if !tok.is_empty() {
                r = r.header("X-Lobby-Token", tok);
            }
            r.call()
        }
        ("POST", b) => {
            let mut r = agent.post(&url);
            if !tok.is_empty() {
                r = r.header("X-Lobby-Token", tok);
            }
            r.send_json(&b.unwrap_or_else(|| json!({})))
        }
        ("PUT", b) => {
            let mut r = agent.put(&url);
            if !tok.is_empty() {
                r = r.header("X-Lobby-Token", tok);
            }
            r.send_json(&b.unwrap_or_else(|| json!({})))
        }
        _ => return Err(format!("unsupported request {method}")),
    };
    let mut resp = resp.map_err(|e| format!("network: {e}"))?;
    let status = resp.status();
    let v: Value = resp.body_mut().read_json().map_err(|e| format!("HTTP {status}: unreadable body ({e})"))?;
    if status.is_success() {
        Ok(v)
    } else {
        Err(format!("HTTP {status}: {}", error_text(&v).unwrap_or_else(|| v.to_string())))
    }
}

/// All state for this screen lives here.
pub(crate) struct State {
    tab: Tab,
    hub_url: String,
    hub_token: String,
    board_url: String,
    board_token: String,
    // join from anywhere
    invite_link: String,
    invite_msg: String,
    // group form
    question: String,
    users: u32,
    mode: ProfMode,
    picked: Vec<String>,
    effort: usize,
    max_profiles: u32,
    // hub
    health_rx: Option<Answer>,
    health: Option<Result<Value, String>>,
    ask_rx: Option<Answer>,
    ask_started: Option<Instant>,
    ask: Option<Result<AskView, String>>,
    receipts_rx: Option<Answer>,
    receipts: Option<Result<Vec<ReceiptRow>, String>>,
    // brief / rules panel + scope gate dialog
    brief_rx: Option<Answer>,
    brief: Option<Result<Value, String>>,
    brief_goal: String,
    brief_deliverables: String,
    brief_constraints: String,
    brief_save_rx: Option<Answer>,
    brief_save_msg: String,
    scope_open: bool,
    scope_proposal: String,
    scope_rationale: String,
    scope_rx: Option<Answer>,
    scope_result: Option<Result<Value, String>>,
    // board
    board_rx: Option<Answer>,
    board: Option<Result<Value, String>>,
    post_rx: Option<Answer>,
    post_msg: String,
    note: String,
    idea: String,
    // board toggles: planner / master brain / auto mode (ON by default on the board)
    toggles_rx: Option<Answer>,
    toggle_post_rx: Option<Answer>,
    toggles_msg: String,
    planner_on: bool,
    brain_on: bool,
    auto_on: bool,
}

impl Default for State {
    fn default() -> Self {
        State {
            tab: Tab::Group,
            hub_url: String::new(),
            hub_token: String::new(),
            board_url: String::new(),
            board_token: String::new(),
            invite_link: String::new(),
            invite_msg: String::new(),
            question: String::new(),
            users: 1,
            mode: ProfMode::All,
            picked: vec![],
            effort: 0,
            max_profiles: 0,
            health_rx: None,
            health: None,
            ask_rx: None,
            ask_started: None,
            ask: None,
            receipts_rx: None,
            receipts: None,
            brief_rx: None,
            brief: None,
            brief_goal: String::new(),
            brief_deliverables: String::new(),
            brief_constraints: String::new(),
            brief_save_rx: None,
            brief_save_msg: String::new(),
            scope_open: false,
            scope_proposal: String::new(),
            scope_rationale: String::new(),
            scope_rx: None,
            scope_result: None,
            board_rx: None,
            board: None,
            post_rx: None,
            post_msg: String::new(),
            note: String::new(),
            idea: String::new(),
            toggles_rx: None,
            toggle_post_rx: None,
            toggles_msg: String::new(),
            planner_on: true,
            brain_on: true,
            auto_on: true,
        }
    }
}

#[derive(Debug, Default, PartialEq)]
struct InviteParts {
    base: String,
    token: String,
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parse an invite link carrying the hub URL + token:
/// `https://host/?token=T`, `https://host/#token=T`, `http://host:8790/?token=T`,
/// `lobby://join?url=<enc>&token=T`, or a bare `token=T` with `base` supplied by the caller.
fn parse_invite(raw: &str) -> Option<InviteParts> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(rest) = t.strip_prefix("lobby://") {
        let (_, q) = rest.split_once('?').unwrap_or(("", rest));
        let mut out = InviteParts::default();
        for pair in q.split(['&', '#']) {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            match k {
                "url" | "hub" | "lobby" => out.base = pct_decode(v).trim_end_matches('/').to_string(),
                "token" => out.token = pct_decode(v),
                _ => {}
            }
        }
        if out.base.is_empty() {
            // lobby://host:port/?token=T
            let host = rest.split(['/', '?', '#']).next().unwrap_or("");
            if !host.is_empty() {
                out.base = format!("http://{host}");
            }
        }
        return if out.base.is_empty() { None } else { Some(out) };
    }
    let with_scheme = if t.contains("://") { t.to_string() } else { format!("http://{t}") };
    let (scheme, rest) = with_scheme.split_once("://")?;
    let cut = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..cut];
    let tail = &rest[cut..];
    if authority.is_empty() {
        return None;
    }
    let mut out = InviteParts { base: format!("{scheme}://{authority}"), token: String::new() };
    if let Some((_, frag_or_query)) = tail.split_once(['?', '#']) {
        for pair in frag_or_query.split(['&', '#']) {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            match k {
                "token" => out.token = pct_decode(v),
                "url" | "hub" | "lobby" if v.starts_with("http") || v.starts_with("http%3A") => {
                    out.base = pct_decode(v).trim_end_matches('/').to_string();
                }
                _ => {}
            }
        }
    }
    Some(out)
}

fn list_of_strings(v: &Value, key: &str) -> Vec<String> {
    v[key]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).filter(|x| !x.trim().is_empty()).collect())
        .unwrap_or_default()
}

fn lines_to_json(s: &str) -> Value {
    Value::Array(
        s.lines()
            .map(|l| l.trim().trim_start_matches(['-', '*']).trim())
            .filter(|l| !l.is_empty())
            .map(|l| Value::String(l.to_string()))
            .collect(),
    )
}

fn list_text(v: &Value, key: &str) -> String {
    list_of_strings(v, key).join("\n")
}

fn lobby_card<R>(wide: bool, ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) {
    let (fill, line) = if wide { (D_CARD, D_BORDER) } else { (CARD, Color32::from_gray(40)) };
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, line))
        .corner_radius(10.0)
        .inner_margin(10.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        });
    ui.add_space(6.0);
}

fn lobby_btn(wide: bool, ui: &mut egui::Ui, text: &str) -> egui::Response {
    let h = if wide { 32.0 } else { 44.0 };
    ui.add(egui::Button::new(text).min_size(egui::vec2(88.0, h)))
}

impl HermesApp {
    /// Called each time the user navigates to this screen: kick off loads here.
    pub(crate) fn lobby_open(&mut self) {
        if self.lobby.hub_url.is_empty() {
            self.lobby.hub_url = default_url(&self.settings.base_url, HUB_PORT);
        }
        if self.lobby.board_url.is_empty() {
            self.lobby.board_url = default_url(&self.settings.base_url, BOARD_PORT);
        }
        if self.lobby.hub_token.trim().is_empty() {
            self.lobby.hub_token = powerkit::hub_token_from_env("LOBBY_HUB_TOKEN");
        }
        self.lobby_check_hub();
        self.lobby_load_brief();
        self.lobby_load_toggles();
    }

    /// `GET /api/toggles` -> (planner, brain, auto_mode); a missing field stays ON (the default).
    fn lobby_toggles_url(&self) -> String {
        format!("{}/api/toggles", self.lobby.board_url.trim().trim_end_matches('/'))
    }

    fn lobby_load_toggles(&mut self) {
        let u = self.lobby_toggles_url();
        self.lobby.toggles_rx = Some(self.lobby_call("GET", u, self.lobby.board_token.clone(), None, 8));
    }

    fn lobby_set_toggle(&mut self, key: &'static str, on: bool) {
        let u = self.lobby_toggles_url();
        self.lobby.toggle_post_rx = Some(self.lobby_call("POST", u, self.lobby.board_token.clone(), Some(json!({ key: on })), 8));
        self.lobby.toggles_msg = format!("Saving {key}…");
    }

    fn lobby_load_brief(&mut self) {
        let (u, t) = (self.lobby_hub("/brief"), self.lobby.hub_token.clone());
        self.lobby.brief_rx = Some(self.lobby_call("GET", u, t, None, 8));
    }

    fn lobby_save_brief(&mut self) {
        let body = json!({
            "goal": self.lobby.brief_goal.trim(),
            "deliverables": lines_to_json(&self.lobby.brief_deliverables),
            "constraints": lines_to_json(&self.lobby.brief_constraints),
            "author": "host",
        });
        let (u, t) = (self.lobby_hub("/brief"), self.lobby.hub_token.clone());
        self.lobby.brief_save_rx = Some(self.lobby_call("PUT", u, t, Some(body), 12));
        self.lobby.brief_save_msg = "Saving brief and compiling rules…".into();
    }

    fn lobby_scope_check(&mut self) {
        let mut body = json!({"proposal": self.lobby.scope_proposal.trim()});
        let rat = self.lobby.scope_rationale.trim();
        if !rat.is_empty() {
            body["rationale"] = json!(rat);
        }
        let (u, t) = (self.lobby_hub("/scope/check"), self.lobby.hub_token.clone());
        self.lobby.scope_rx = Some(self.lobby_call("POST", u, t, Some(body), 12));
        self.lobby.scope_result = None;
    }

    fn lobby_call(&self, method: &'static str, url: String, token: String, body: Option<Value>, secs: u64) -> Answer {
        let (tx, rx) = channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(http(method, url, token, body, secs));
            ctx.request_repaint();
        });
        rx
    }

    fn lobby_hub(&self, path: &str) -> String {
        format!("{}{path}", self.lobby.hub_url.trim().trim_end_matches('/'))
    }

    fn lobby_check_hub(&mut self) {
        let (u, t) = (self.lobby_hub("/health"), self.lobby.hub_token.clone());
        self.lobby.health_rx = Some(self.lobby_call("GET", u, t, None, 8));
        let (u, t) = (self.lobby_hub("/api/receipts"), self.lobby.hub_token.clone());
        self.lobby.receipts_rx = Some(self.lobby_call("GET", u, t, None, 8));
    }

    fn lobby_load_board(&mut self) {
        let u = format!("{}/api/state", self.lobby.board_url.trim().trim_end_matches('/'));
        self.lobby.board_rx = Some(self.lobby_call("GET", u, self.lobby.board_token.clone(), None, 10));
    }

    fn lobby_ask(&mut self) {
        let l = &self.lobby;
        let profiles = match l.mode {
            ProfMode::All => json!("all"),
            ProfMode::Auto => json!("auto"),
            ProfMode::Pick => json!(l.picked),
        };
        let mut body = json!({"question": l.question.trim(), "users": l.users, "profiles": profiles, "effort": EFFORTS[l.effort]});
        if l.max_profiles > 0 {
            body["max_profiles"] = json!(l.max_profiles);
        }
        let (u, t) = (self.lobby_hub("/ask"), self.lobby.hub_token.clone());
        // Hub timeout defaults to 180 s; wait a little longer so its own 504 message wins.
        self.lobby.ask_rx = Some(self.lobby_call("POST", u, t, Some(body), 200));
        self.lobby.ask_started = Some(Instant::now());
        self.lobby.ask = None;
    }

    fn lobby_poll(&mut self) {
        let mut reload_brief = false;
        let l = &mut self.lobby;
        if let Some(rx) = &l.health_rx {
            if let Ok(r) = rx.try_recv() {
                l.health_rx = None;
                l.health = Some(r);
            }
        }
        if let Some(rx) = &l.receipts_rx {
            if let Ok(r) = rx.try_recv() {
                l.receipts_rx = None;
                l.receipts = Some(r.map(|v| parse_receipts(&v)));
            }
        }
        if let Some(rx) = &l.brief_rx {
            if let Ok(r) = rx.try_recv() {
                l.brief_rx = None;
                if let Ok(v) = &r {
                    if let Some(b) = v.get("brief").filter(|x| x.is_object()) {
                        l.brief_goal = s(b, "goal");
                        l.brief_deliverables = list_text(b, "deliverables");
                        l.brief_constraints = list_text(b, "constraints");
                    }
                }
                l.brief = Some(r);
            }
        }
        if let Some(rx) = &l.brief_save_rx {
            if let Ok(r) = rx.try_recv() {
                l.brief_save_rx = None;
                match r {
                    Ok(_) => {
                        l.brief_save_msg = "Saved. BUILD RULES compiled and served to the room.".into();
                        reload_brief = true;
                    }
                    Err(e) => l.brief_save_msg = format!("Failed: {e}"),
                }
            }
        }
        if let Some(rx) = &l.scope_rx {
            if let Ok(r) = rx.try_recv() {
                l.scope_rx = None;
                l.scope_result = Some(r);
            }
        }
        if let Some(rx) = &l.ask_rx {
            if let Ok(r) = rx.try_recv() {
                l.ask_rx = None;
                l.ask = Some(r.map(|v| parse_ask(&v)));
                // a finished run writes a new receipt
                let (u, t) = (self.lobby_hub("/api/receipts"), self.lobby.hub_token.clone());
                self.lobby.receipts_rx = Some(self.lobby_call("GET", u, t, None, 8));
            }
        }
        if reload_brief {
            self.lobby_load_brief();
        }
        let l = &mut self.lobby;
        if let Some(rx) = &l.board_rx {
            if let Ok(r) = rx.try_recv() {
                l.board_rx = None;
                l.board = Some(r);
            }
        }
        let mut reload_board = false;
        if let Some(rx) = &l.post_rx {
            if let Ok(r) = rx.try_recv() {
                l.post_rx = None;
                match r {
                    Ok(_) => {
                        l.post_msg = "Posted.".into();
                        reload_board = true;
                    }
                    Err(e) => l.post_msg = format!("Failed: {e}"),
                }
            }
        }
        let mut reload_toggles = false;
        if let Some(rx) = &l.toggles_rx {
            if let Ok(r) = rx.try_recv() {
                l.toggles_rx = None;
                match r {
                    Ok(v) => {
                        let (p, b, a) = toggle_flags(&v);
                        l.planner_on = p;
                        l.brain_on = b;
                        l.auto_on = a;
                    }
                    Err(e) => l.toggles_msg = format!("Failed: {e}"),
                }
            }
        }
        if let Some(rx) = &l.toggle_post_rx {
            if let Ok(r) = rx.try_recv() {
                l.toggle_post_rx = None;
                match r {
                    Ok(v) => {
                        let (p, b, a) = toggle_flags(&v);
                        l.planner_on = p;
                        l.brain_on = b;
                        l.auto_on = a;
                        l.toggles_msg = "Saved — applies at once and persists across restarts.".into();
                    }
                    Err(e) => {
                        l.toggles_msg = format!("Failed: {e}");
                        reload_toggles = true;
                    }
                }
            }
        }
        if reload_board {
            self.lobby_load_board();
        }
        if reload_toggles {
            self.lobby_load_toggles();
        }
    }

    pub(crate) fn lobby_ui(&mut self, ui: &mut egui::Ui) {
        if self.header(ui, "Lobby") {
            return;
        }
        self.lobby_poll();
        if self.lobby.ask_rx.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(500)); // elapsed counter
        }
        self.status_line(ui);
        let mut tab = self.lobby.tab;
        ui.horizontal(|ui| {
            ui.selectable_value(&mut tab, Tab::Group, "Group");
            ui.selectable_value(&mut tab, Tab::Board, "Board");
            ui.selectable_value(&mut tab, Tab::Brief, "Brief / Rules");
            ui.selectable_value(&mut tab, Tab::Receipts, "Receipts");
        });
        self.lobby.tab = tab;
        ui.separator();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match tab {
            Tab::Group => self.lobby_group(ui),
            Tab::Board => self.lobby_board(ui),
            Tab::Brief => self.lobby_brief(ui),
            Tab::Receipts => self.lobby_receipts(ui),
        });
        self.lobby_scope_dialog(ui.ctx());
    }

    fn lobby_hub_bar(&mut self, ui: &mut egui::Ui) {
        let wide = self.wide;
        let mut recheck = false;
        let mut use_invite = false;
        lobby_card(wide, ui, |ui| {
            ui.label(RichText::new("Hub (lobby-hub, runs `lobby group ask` on the PC)").color(MUTED).size(13.0));
            ui.add(egui::TextEdit::singleline(&mut self.lobby.hub_url).desired_width(f32::INFINITY).hint_text("http://host:8790"));
            ui.add(
                egui::TextEdit::singleline(&mut self.lobby.hub_token)
                    .password(true)
                    .desired_width(f32::INFINITY)
                    .hint_text("hub token (empty if the hub has none)"),
            );
            recheck = lobby_btn(wide, ui, "Check hub").clicked();
            ui.label(RichText::new("Join from anywhere — paste the invite link (hub URL + token)").color(MUTED).size(13.0));
            ui.add(
                egui::TextEdit::singleline(&mut self.lobby.invite_link)
                    .desired_width(f32::INFINITY)
                    .hint_text("https://host.ts.net/?token=…  or  http://host:8787/i/CODE"),
            );
            ui.horizontal(|ui| {
                use_invite = lobby_btn(wide, ui, "Use invite").clicked();
                if !self.lobby.invite_msg.is_empty() {
                    let c = if self.lobby.invite_msg.starts_with("Failed") { Color32::LIGHT_RED } else { MUTED };
                    ui.colored_label(c, &self.lobby.invite_msg);
                }
            });
            match &self.lobby.health {
                None if self.lobby.health_rx.is_some() => {
                    ui.label(RichText::new("Checking…").color(MUTED));
                }
                None => {}
                Some(Err(e)) => {
                    ui.colored_label(Color32::LIGHT_RED, format!("Hub unreachable: {e}"));
                }
                Some(Ok(h)) => {
                    let avail = h["lobby_group_available"].as_bool().unwrap_or(false);
                    let txt = format!(
                        "Hub {} up · `lobby group` {} · {}",
                        s(h, "version"),
                        if avail { "available" } else { "NOT installed" },
                        s(h, "lobby_binary")
                    );
                    ui.colored_label(if avail { MUTED } else { Color32::LIGHT_RED }, txt);
                }
            }
        });
        if use_invite {
            match parse_invite(&self.lobby.invite_link) {
                Some(p) => {
                    self.lobby.hub_url = p.base.clone();
                    if !p.token.is_empty() {
                        self.lobby.hub_token = p.token.clone();
                    }
                    self.lobby.invite_msg = if p.token.is_empty() {
                        format!("Invite applied (no token in link): {}", p.base)
                    } else {
                        format!("Invite applied: {} (token set, hidden)", p.base)
                    };
                    recheck = true;
                }
                None => self.lobby.invite_msg = "Failed: not an invite link (need URL + ?token=… or #token=…)".into(),
            }
        }
        if recheck {
            self.lobby_check_hub();
            self.lobby_load_brief();
        }
    }

    fn rules_lines(ui: &mut egui::Ui, rules: &Value, head: Color32) {
        for (key, label) in [
            ("in_scope", "IN SCOPE"),
            ("out_of_scope", "OUT OF SCOPE"),
            ("artifacts", "ARTIFACTS"),
            ("definition_of_done", "DEFINITION OF DONE"),
            ("conventions", "CONVENTIONS"),
            ("ownership", "WHO TOUCHES WHAT"),
        ] {
            let items = list_of_strings(rules, key);
            if items.is_empty() {
                continue;
            }
            ui.label(RichText::new(format!("{label} ({})", items.len())).size(14.0).color(ACCENT));
            for it in items {
                ui.add(egui::Label::new(RichText::new(format!("• {it}")).color(head)).wrap().selectable(true));
            }
            ui.add_space(4.0);
        }
    }

    fn lobby_brief(&mut self, ui: &mut egui::Ui) {
        let wide = self.wide;
        let head = if wide { D_HEAD } else { Color32::WHITE };
        self.lobby_hub_bar(ui);
        let saving = self.lobby.brief_save_rx.is_some();
        let mut save = false;
        let mut refresh = false;
        let mut open_scope = false;
        lobby_card(wide, ui, |ui| {
            ui.label(RichText::new("Host brief → BUILD RULES").size(17.0).color(head));
            ui.label(
                RichText::new("Goal, deliverables and constraints. Saving compiles explicit BUILD RULES (in/out of scope, artifacts, definition of done, conventions, who touches what) stored on the hub and served to every participant and group prompt.")
                    .color(MUTED)
                    .size(12.0),
            );
            ui.label(RichText::new("Goal").color(MUTED).size(13.0));
            ui.add(
                egui::TextEdit::singleline(&mut self.lobby.brief_goal)
                    .desired_width(f32::INFINITY)
                    .hint_text("What this build is"),
            );
            ui.label(RichText::new("Deliverables (one per line)").color(MUTED).size(13.0));
            ui.add(
                egui::TextEdit::multiline(&mut self.lobby.brief_deliverables)
                    .desired_rows(4)
                    .desired_width(f32::INFINITY)
                    .hint_text("PUT /brief and /rules endpoints\nscope gate rejects unrelated work"),
            );
            ui.label(RichText::new("Constraints (one per line — start with No/Do not for out-of-scope rules)").color(MUTED).size(13.0));
            ui.add(
                egui::TextEdit::multiline(&mut self.lobby.brief_constraints)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .hint_text("No telemetry or analytics\nuse Rust std only\neni touches src/server.rs"),
            );
            ui.horizontal_wrapped(|ui| {
                let can_save = !saving
                    && (!self.lobby.brief_goal.trim().is_empty()
                        || !self.lobby.brief_deliverables.trim().is_empty()
                        || !self.lobby.brief_constraints.trim().is_empty());
                save = ui.add_enabled_ui(can_save, |ui| lobby_btn(wide, ui, "Save brief")).inner.clicked();
                refresh = lobby_btn(wide, ui, "Refresh").clicked();
                open_scope = lobby_btn(wide, ui, "Scope gate…").clicked();
                if saving {
                    ui.spinner();
                }
            });
            if !self.lobby.brief_save_msg.is_empty() {
                let c = if self.lobby.brief_save_msg.starts_with("Failed") { Color32::LIGHT_RED } else { MUTED };
                ui.colored_label(c, &self.lobby.brief_save_msg);
            }
        });
        if save {
            self.lobby_save_brief();
        }
        if refresh {
            self.lobby_load_brief();
        }
        if open_scope {
            self.lobby.scope_open = true;
            self.lobby.scope_result = None;
        }
        match &self.lobby.brief {
            None if self.lobby.brief_rx.is_some() => {
                ui.label(RichText::new("Loading brief and rules…").color(MUTED));
            }
            None => {
                ui.label(RichText::new("Not loaded. Check the hub above or save a brief.").color(MUTED));
            }
            Some(Err(e)) => {
                ui.colored_label(Color32::LIGHT_RED, format!("Failed: {e}"));
            }
            Some(Ok(v)) => {
                let rules = &v["rules"];
                if rules.is_object() && !rules.is_null() {
                    let goal = s(rules, "goal");
                    let source = s(rules, "source");
                    lobby_card(wide, ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("BUILD RULES — served to everyone").size(16.0).color(head));
                            if !source.is_empty() {
                                ui.label(RichText::new(format!("source: {source}")).color(MUTED).size(12.0));
                            }
                        });
                        if !goal.is_empty() {
                            ui.label(RichText::new(format!("Goal: {goal}")).color(MUTED));
                        }
                        Self::rules_lines(ui, rules, head);
                    });
                } else {
                    lobby_card(wide, ui, |ui| {
                        ui.label(RichText::new("No build rules yet").size(16.0).color(head));
                        ui.label(RichText::new("Write a brief above and Save — the hub compiles explicit rules for the room.").color(MUTED));
                    });
                }
            }
        }
    }

    fn lobby_scope_dialog(&mut self, ctx: &egui::Context) {
        if !self.lobby.scope_open {
            return;
        }
        let res = self.lobby.scope_result.clone();
        let busy = self.lobby.scope_rx.is_some();
        let wide = self.wide;
        let mut open = true;
        let mut check = false;
        egui::Window::new("Scope gate")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(420.0)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new("Unrelated work is refused. If the check asks how it relates, write the explanation here; it is recorded and checked against the BUILD RULES.")
                        .color(MUTED)
                        .size(12.0),
                );
                ui.label(RichText::new("Proposal").color(MUTED).size(13.0));
                ui.add(
                    egui::TextEdit::multiline(&mut self.lobby.scope_proposal)
                        .desired_rows(3)
                        .desired_width(f32::INFINITY)
                        .hint_text("What do you want to build?"),
                );
                ui.label(RichText::new("Explanation — how it relates (needed only after needs_explanation)").color(MUTED).size(13.0));
                ui.add(
                    egui::TextEdit::multiline(&mut self.lobby.scope_rationale)
                        .desired_rows(3)
                        .desired_width(f32::INFINITY)
                        .hint_text("It serves the <in_scope rule> because …"),
                );
                ui.horizontal(|ui| {
                    let ok = !busy && !self.lobby.scope_proposal.trim().is_empty();
                    check = ui.add_enabled_ui(ok, |ui| lobby_btn(wide, ui, "Check scope")).inner.clicked();
                    if busy {
                        ui.spinner();
                    }
                });
                if let Some(r) = &res {
                    match r {
                        Ok(v) => {
                            let verdict = s(v, "verdict");
                            let color = match verdict.as_str() {
                                "in_scope" => ACCENT,
                                "needs_explanation" => Color32::from_rgb(255, 190, 90),
                                _ => Color32::LIGHT_RED,
                            };
                            ui.label(RichText::new(format!("Verdict: {verdict}")).color(color).size(16.0));
                            ui.add(egui::Label::new(RichText::new(s(v, "reason")).color(if self.wide { D_HEAD } else { Color32::WHITE })).wrap().selectable(true));
                            let recorded = v["recorded"].as_bool().unwrap_or(false);
                            ui.label(
                                RichText::new(format!(
                                    "Explanation recorded: {} · accepted: {}",
                                    if recorded { "yes" } else { "no" },
                                    if v["accepted"].as_bool().unwrap_or(false) { "yes" } else { "no" }
                                ))
                                .color(MUTED)
                                .size(12.0),
                            );
                            let matched = list_of_strings(v, "matched");
                            if !matched.is_empty() {
                                ui.label(RichText::new(format!("Matched rules: {}", matched.join(" · "))).color(MUTED).size(12.0));
                            }
                        }
                        Err(e) => {
                            ui.colored_label(Color32::LIGHT_RED, format!("Failed: {e}"));
                        }
                    }
                }
            });
        if !open {
            self.lobby.scope_open = false;
        }
        if check {
            self.lobby_scope_check();
        }
    }

    fn lobby_group(&mut self, ui: &mut egui::Ui) {
        let wide = self.wide;
        self.lobby_hub_bar(ui);
        let busy = self.lobby.ask_rx.is_some();
        let chars = self.lobby.question.trim().chars().count();
        let mut go = false;
        lobby_card(wide, ui, |ui| {
            ui.label(RichText::new("Ask the group").size(17.0).color(if self.wide { D_HEAD } else { Color32::WHITE }));
            ui.add(
                egui::TextEdit::multiline(&mut self.lobby.question)
                    .desired_rows(4)
                    .desired_width(f32::INFINITY)
                    .hint_text("One question for the profiles"),
            );
            let over = chars > MAX_QUESTION;
            ui.colored_label(if over { Color32::LIGHT_RED } else { MUTED }, format!("{chars}/{MAX_QUESTION}"));
            ui.horizontal(|ui| {
                ui.label("People:");
                ui.add(egui::DragValue::new(&mut self.lobby.users).range(1..=64));
                ui.label("Max profiles:");
                ui.add(egui::DragValue::new(&mut self.lobby.max_profiles).range(0..=32));
            });
            ui.label(RichText::new("People scales how many profiles answer. Max profiles 0 = no cap.").color(MUTED).size(12.0));
            ui.horizontal_wrapped(|ui| {
                ui.label("Effort:");
                for (i, e) in EFFORTS.iter().enumerate() {
                    ui.selectable_value(&mut self.lobby.effort, i, *e);
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Profiles:");
                ui.selectable_value(&mut self.lobby.mode, ProfMode::All, "All");
                ui.selectable_value(&mut self.lobby.mode, ProfMode::Auto, "Auto-select");
                ui.selectable_value(&mut self.lobby.mode, ProfMode::Pick, "Pick");
            });
            if self.lobby.mode == ProfMode::Pick {
                // The hub only accepts ^[a-z0-9_-]+$ names; skip anything else instead of sending a doomed request.
                let names: Vec<String> = self
                    .profiles
                    .iter()
                    .map(|p| p.name.clone())
                    .filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-'))
                    .collect();
                if names.is_empty() {
                    ui.label(RichText::new("No profiles loaded from the gateway yet. Connect, then reopen this screen.").color(MUTED));
                }
                ui.horizontal_wrapped(|ui| {
                    for n in names {
                        let mut on = self.lobby.picked.contains(&n);
                        if ui.checkbox(&mut on, &n).changed() {
                            if on {
                                self.lobby.picked.push(n);
                            } else {
                                self.lobby.picked.retain(|x| x != &n);
                            }
                        }
                    }
                });
            }
            let pick_empty = self.lobby.mode == ProfMode::Pick && self.lobby.picked.is_empty();
            ui.horizontal(|ui| {
                let ok = !busy && chars > 0 && !over && !pick_empty && !self.lobby.hub_url.trim().is_empty();
                go = ui.add_enabled_ui(ok, |ui| lobby_btn(wide, ui, "Ask group")).inner.clicked();
                if busy {
                    ui.spinner();
                    let secs = self.lobby.ask_started.map(|t| t.elapsed().as_secs()).unwrap_or(0);
                    ui.label(RichText::new(format!("Waiting for the profiles… {secs}s (hub cap 180s)")).color(MUTED));
                }
            });
            if pick_empty {
                ui.label(RichText::new("Pick at least one profile.").color(MUTED));
            }
        });
        if go {
            self.lobby_ask();
        }
        match &self.lobby.ask {
            None => {}
            Some(Err(e)) => {
                ui.colored_label(Color32::LIGHT_RED, format!("Failed: {e}"));
            }
            Some(Ok(a)) => self.lobby_ask_view(ui, a),
        }
    }

    fn lobby_ask_view(&self, ui: &mut egui::Ui, a: &AskView) {
        let wide = self.wide;
        let head = if wide { D_HEAD } else { Color32::WHITE };
        if !a.raw.is_empty() {
            lobby_card(wide, ui, |ui| {
                ui.label(RichText::new("lobby printed non-JSON output").color(MUTED));
                ui.add(egui::Label::new(a.raw.as_str()).wrap().selectable(true));
            });
            return;
        }
        lobby_card(wide, ui, |ui| {
            ui.label(RichText::new(if a.dry_run { "Plan (dry run)" } else { "Plan" }).size(16.0).color(head));
            if !a.plan.is_empty() {
                ui.label(RichText::new(&a.plan).color(MUTED));
            }
            if !a.totals.is_empty() {
                ui.label(RichText::new(&a.totals).color(MUTED).size(13.0));
            }
            if !a.stopped.is_empty() {
                ui.label(RichText::new(format!("Stopped: {}", a.stopped)).color(MUTED).size(13.0));
            }
        });
        if a.seats.is_empty() && !a.dry_run {
            ui.label(RichText::new("No profile answered.").color(MUTED));
        }
        for seat in &a.seats {
            lobby_card(wide, ui, |ui| {
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(28.0, 28.0), Sense::hover());
                    paint_avatar(ui.painter(), rect.center(), 14.0, &seat.profile);
                    ui.label(RichText::new(&seat.profile).size(17.0).color(head));
                    let meta = format!("{} · {:.1}s{}", seat.effort, seat.ms as f64 / 1000.0, if seat.score.is_empty() { String::new() } else { format!(" · score {}", seat.score) });
                    ui.label(RichText::new(meta).color(MUTED).size(13.0));
                });
                if !seat.ok || !seat.error.is_empty() {
                    ui.colored_label(Color32::LIGHT_RED, format!("Failed: {}", if seat.error.is_empty() { "no answer" } else { &seat.error }));
                }
                if !seat.text.is_empty() {
                    ui.add(egui::Label::new(seat.text.as_str()).wrap().selectable(true));
                    if seat.clipped {
                        ui.label(RichText::new("Clipped excerpt: lobby only returned the first 400 characters.").color(MUTED).size(12.0));
                    }
                    if ui.small_button("Copy").clicked() {
                        ui.ctx().copy_text(seat.text.clone());
                    }
                }
            });
        }
        if !a.peers.is_empty() {
            lobby_card(wide, ui, |ui| {
                ui.label(RichText::new("Peer asks").size(16.0).color(head));
                for p in &a.peers {
                    ui.label(RichText::new(format!("{} -> {}: {}", p.from, p.to, p.question)).color(head));
                    let body = if !p.error.is_empty() { format!("Failed: {}", p.error) } else { p.excerpt.clone() };
                    let c = if p.ok { MUTED } else { Color32::LIGHT_RED };
                    ui.add(egui::Label::new(RichText::new(body).color(c)).wrap().selectable(true));
                    ui.add_space(4.0);
                }
            });
        }
        let final_text = if a.final_answer.is_empty() { a.chair.as_ref().map(|c| c.answer.clone()).unwrap_or_default() } else { a.final_answer.clone() };
        if let Some(c) = &a.chair {
            lobby_card(wide, ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("Chair: {}", c.profile)).size(16.0).color(head));
                    if !c.verdict.is_empty() {
                        ui.label(RichText::new(format!("verdict {}", c.verdict)).color(ACCENT));
                    }
                    ui.label(RichText::new(format!("{:.1}s", c.ms as f64 / 1000.0)).color(MUTED).size(13.0));
                });
                if !c.ok || !c.error.is_empty() {
                    ui.colored_label(Color32::LIGHT_RED, format!("Failed: {}", if c.error.is_empty() { "chair gave no synthesis" } else { &c.error }));
                }
                if !final_text.is_empty() {
                    ui.add(egui::Label::new(final_text.as_str()).wrap().selectable(true));
                    if ui.small_button("Copy").clicked() {
                        ui.ctx().copy_text(final_text.clone());
                    }
                }
            });
        } else if !a.dry_run {
            ui.label(RichText::new("No chair synthesis in this run.").color(MUTED));
        }
        for e in &a.errors {
            ui.colored_label(Color32::LIGHT_RED, format!("Failed: {e}"));
        }
        if !a.receipt.is_empty() {
            ui.label(RichText::new(format!("Receipt: {}", a.receipt)).color(MUTED).size(12.0));
        }
    }

    fn lobby_receipts(&mut self, ui: &mut egui::Ui) {
        let wide = self.wide;
        self.lobby_hub_bar(ui);
        match &self.lobby.receipts {
            None if self.lobby.receipts_rx.is_some() => {
                ui.label(RichText::new("Loading…").color(MUTED));
            }
            None => {
                ui.label(RichText::new("Not loaded. Check the hub above.").color(MUTED));
            }
            Some(Err(e)) => {
                ui.colored_label(Color32::LIGHT_RED, format!("Failed: {e}"));
            }
            Some(Ok(rows)) if rows.is_empty() => {
                ui.label(RichText::new("No group receipts yet.").color(MUTED));
            }
            Some(Ok(rows)) => {
                for r in rows {
                    lobby_card(wide, ui, |ui| {
                        ui.label(RichText::new(&r.when).color(MUTED).size(13.0));
                        ui.label(RichText::new(&r.name).color(if self.wide { D_HEAD } else { Color32::WHITE }));
                        ui.add(egui::Label::new(RichText::new(&r.preview).color(MUTED).size(12.0)).wrap());
                    });
                }
                ui.label(RichText::new("The hub lists the last 5 receipts, preview only.").color(MUTED).size(12.0));
            }
        }
    }

    fn lobby_board(&mut self, ui: &mut egui::Ui) {
        let wide = self.wide;
        let (mut load, mut post_note, mut post_idea) = (false, false, false);
        lobby_card(wide, ui, |ui| {
            ui.label(RichText::new("Board (lobby up, multi-agent build board)").color(MUTED).size(13.0));
            ui.add(egui::TextEdit::singleline(&mut self.lobby.board_url).desired_width(f32::INFINITY).hint_text("http://host:8787"));
            ui.add(
                egui::TextEdit::singleline(&mut self.lobby.board_token)
                    .password(true)
                    .desired_width(f32::INFINITY)
                    .hint_text("member token (needed to post)"),
            );
            ui.horizontal(|ui| {
                load = lobby_btn(wide, ui, "Load board").clicked();
                if self.lobby.board_rx.is_some() {
                    ui.spinner();
                }
            });
        });
        if load {
            self.lobby_load_board();
            self.lobby_load_toggles();
        }
        // Three board toggles: planner, master brain, auto mode (ON by default; host token needed).
        let toggle_busy = self.lobby.toggle_post_rx.is_some();
        let mut t_planner = self.lobby.planner_on;
        let mut t_brain = self.lobby.brain_on;
        let mut t_auto = self.lobby.auto_on;
        let mut changed: Option<(&'static str, bool)> = None;
        let mut refresh_toggles = false;
        lobby_card(wide, ui, |ui| {
            ui.label(RichText::new("Assistant features — Planner, Master brain, Auto mode").size(16.0).color(if self.wide { D_HEAD } else { Color32::WHITE }));
            ui.label(
                RichText::new("All three are ON by default. Changes go to the board's /api/toggles, apply at once and persist; changing them needs the host token.")
                    .color(MUTED)
                    .size(12.0),
            );
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(!toggle_busy, |ui| {
                    if ui.checkbox(&mut t_planner, "Planner").changed() {
                        changed = Some(("planner", t_planner));
                    }
                    if ui.checkbox(&mut t_brain, "Master brain").changed() {
                        changed = Some(("brain", t_brain));
                    }
                    if ui.checkbox(&mut t_auto, "Auto mode").changed() {
                        changed = Some(("auto_mode", t_auto));
                    }
                });
                if toggle_busy {
                    ui.spinner();
                }
                refresh_toggles = lobby_btn(wide, ui, "Refresh toggles").clicked();
            });
            if !self.lobby.toggles_msg.is_empty() {
                let c = if self.lobby.toggles_msg.starts_with("Failed") { Color32::LIGHT_RED } else { MUTED };
                ui.colored_label(c, &self.lobby.toggles_msg);
            }
        });
        self.lobby.planner_on = t_planner;
        self.lobby.brain_on = t_brain;
        self.lobby.auto_on = t_auto;
        if let Some((key, on)) = changed {
            self.lobby_set_toggle(key, on);
        }
        if refresh_toggles {
            self.lobby_load_toggles();
        }
        let board = self.lobby.board.clone();
        let head = if wide { D_HEAD } else { Color32::WHITE };
        match &board {
            None => {
                ui.label(RichText::new("Not loaded. Tap Load board once `lobby up` is running.").color(MUTED));
            }
            Some(Err(e)) => {
                ui.colored_label(Color32::LIGHT_RED, format!("Failed: {e}"));
            }
            Some(Ok(b)) => {
                let lob = &b["lobby"];
                lobby_card(wide, ui, |ui| {
                    ui.label(RichText::new(s(lob, "name")).size(18.0).color(head));
                    if !s(lob, "goal").is_empty() {
                        ui.add(egui::Label::new(RichText::new(s(lob, "goal")).color(MUTED)).wrap());
                    }
                    let auto = &b["auto"];
                    if auto["mode"].as_bool().unwrap_or(false) {
                        ui.label(RichText::new(format!("Auto: {} · round {}/{}", s(auto, "state"), auto["rounds_used"], auto["rounds_max"])).color(ACCENT));
                    }
                });
                let bots = b["bots"].as_array().cloned().unwrap_or_default();
                let members = b["members"].as_array().cloned().unwrap_or_default();
                lobby_card(wide, ui, |ui| {
                    ui.label(RichText::new(format!("Participants: {} members, {} bots", members.len(), bots.len())).size(16.0).color(head));
                    if members.is_empty() && bots.is_empty() {
                        ui.label(RichText::new("Nobody has joined yet.").color(MUTED));
                    }
                    for m in &members {
                        ui.label(RichText::new(format!("member {}", s(m, "name"))).color(MUTED));
                    }
                    for bot in &bots {
                        let on = bot["online"].as_bool().unwrap_or(false);
                        let name = if s(bot, "name").is_empty() { s(bot, "id") } else { s(bot, "name") };
                        ui.horizontal(|ui| {
                            let (rect, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), Sense::hover());
                            paint_avatar(ui.painter(), rect.center(), 9.0, &name);
                            ui.label(RichText::new(name).color(head));
                            let st = format!("{} · {}", if on { "online" } else { "offline" }, s(bot, "status"));
                            ui.label(RichText::new(st).color(if on { ACCENT } else { MUTED }).size(13.0));
                        });
                    }
                });
                let brief = b["brief"].as_array().cloned().unwrap_or_default();
                if !brief.is_empty() {
                    lobby_card(wide, ui, |ui| {
                        ui.label(RichText::new(format!("Brief ({})", brief.len())).size(16.0).color(head));
                        for m in &brief {
                            let img = if m["has_image"].as_bool().unwrap_or(false) { " [image]" } else { "" };
                            ui.label(RichText::new(format!("{} · {} · {}", s(m, "author"), s(m, "kind"), ago(m["ts"].as_f64().unwrap_or(0.0)))).color(MUTED).size(12.0));
                            ui.add(egui::Label::new(RichText::new(format!("{}{img}", s(m, "body"))).color(head)).wrap().selectable(true));
                            ui.add_space(3.0);
                        }
                    });
                }
                let tasks = b["tasks"].as_array().cloned().unwrap_or_default();
                lobby_card(wide, ui, |ui| {
                    ui.label(RichText::new(format!("Tasks and claims ({})", tasks.len())).size(16.0).color(head));
                    if tasks.is_empty() {
                        ui.label(RichText::new("No tasks yet.").color(MUTED));
                    }
                    for t in &tasks {
                        let who = s(t, "claimant");
                        let sub = format!("#{} · {}{}", t["id"], s(t, "state"), if who.is_empty() { String::new() } else { format!(" · {who}") });
                        ui.add(egui::Label::new(RichText::new(s(t, "title")).color(head)).wrap());
                        ui.label(RichText::new(sub).color(MUTED).size(13.0));
                        if !s(t, "last_error").is_empty() {
                            ui.colored_label(Color32::LIGHT_RED, format!("Failed: {}", s(t, "last_error")));
                        }
                    }
                });
                let ideas = b["ideas"].as_array().cloned().unwrap_or_default();
                if !ideas.is_empty() {
                    lobby_card(wide, ui, |ui| {
                        ui.label(RichText::new(format!("Ideas ({})", ideas.len())).size(16.0).color(head));
                        for i in &ideas {
                            ui.add(egui::Label::new(RichText::new(format!("{}: {}", s(i, "author"), s(i, "text"))).color(head)).wrap());
                            let verdict = s(i, "verdict");
                            ui.label(RichText::new(format!("{}{}", s(i, "state"), if verdict.is_empty() { String::new() } else { format!(" · {verdict}") })).color(MUTED).size(13.0));
                        }
                    });
                }
                let notes = b["notes"].as_array().cloned().unwrap_or_default();
                lobby_card(wide, ui, |ui| {
                    ui.label(RichText::new(format!("Room ({} notes)", notes.len())).size(16.0).color(head));
                    if notes.is_empty() {
                        ui.label(RichText::new("No notes yet.").color(MUTED));
                    }
                    for n in notes.iter().rev().take(40) {
                        ui.label(RichText::new(format!("{} · {}", s(n, "author"), ago(n["ts"].as_f64().unwrap_or(0.0)))).color(MUTED).size(12.0));
                        ui.add(egui::Label::new(RichText::new(s(n, "text")).color(head)).wrap().selectable(true));
                        ui.add_space(3.0);
                    }
                });
                lobby_card(wide, ui, |ui| {
                    ui.label(RichText::new("Post as the token's member").size(16.0).color(head));
                    ui.add(egui::TextEdit::singleline(&mut self.lobby.note).desired_width(f32::INFINITY).hint_text("Note to the room"));
                    post_note = lobby_btn(wide, ui, "Post note").clicked();
                    ui.add(egui::TextEdit::singleline(&mut self.lobby.idea).desired_width(f32::INFINITY).hint_text("Idea for the brain"));
                    post_idea = lobby_btn(wide, ui, "Post idea").clicked();
                    if !self.lobby.post_msg.is_empty() {
                        let c = if self.lobby.post_msg.starts_with("Failed") { Color32::LIGHT_RED } else { MUTED };
                        ui.colored_label(c, &self.lobby.post_msg);
                    }
                });
                let events = b["events"].as_array().cloned().unwrap_or_default();
                if !events.is_empty() {
                    lobby_card(wide, ui, |ui| {
                        ui.label(RichText::new("Recent events").size(16.0).color(head));
                        for e in events.iter().take(15) {
                            ui.add(egui::Label::new(RichText::new(format!("{} · {}", ago(e["ts"].as_f64().unwrap_or(0.0)), event_line(e))).color(MUTED).size(12.0)).wrap());
                        }
                    });
                }
            }
        }
        let (kind, text) = if post_note {
            ("note", self.lobby.note.trim().to_string())
        } else if post_idea {
            ("idea", self.lobby.idea.trim().to_string())
        } else {
            ("", String::new())
        };
        if !kind.is_empty() && self.lobby.post_rx.is_none() {
            if text.is_empty() {
                self.lobby.post_msg = format!("Failed: write a {kind} first");
            } else if self.lobby.board_token.trim().is_empty() {
                self.lobby.post_msg = "Failed: posting needs a member token (get one with `lobby join`)".into();
            } else {
                let u = format!("{}/api/{kind}", self.lobby.board_url.trim().trim_end_matches('/'));
                self.lobby.post_rx = Some(self.lobby_call("POST", u, self.lobby.board_token.clone(), Some(json!({"text": text})), 10));
                self.lobby.post_msg.clear();
                if kind == "note" {
                    self.lobby.note.clear();
                } else {
                    self.lobby.idea.clear();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Shape copied from a real `lobby group ask --json` run (answers shortened).
    fn sample() -> Value {
        json!({"ok": true, "receipt": "/r/1.json", "summary": "x", "result": {
            "dry_run": false, "question": "hi", "users": 1, "stopped_reason": "done", "final_answer": "Hello all",
            "effort_plan": {"candidates": 14, "errors": [], "global_effort": "low", "k": 2, "requested_effort": "auto", "users": 1,
                "selected": [{"profile": "eni", "score": 7}]},
            "selected": [
                {"profile": "eni", "effort": "low", "ms": 14208, "ok": true, "score": 7, "answer": "Hey LO", "answer_excerpt": "Hey", "peer_findings": []},
                {"profile": "sable", "effort": "low", "ms": 900, "ok": true, "score": 7, "answer_excerpt": "Hi!"},
                {"profile": "bad", "effort": "low", "ms": 5, "ok": false, "error": "timeout"}
            ],
            "peer_asks": [{"from": "eni", "to": "sable", "question": "q?", "ok": true, "excerpt": "e", "error": null}],
            "chair": {"profile": "default", "ok": true, "ms": 15223, "verdict": "DONE", "answer": "Hello all", "error": null},
            "totals": {"ms": 30000, "est_tokens": 1200, "calls": 4},
            "errors": ["one"]
        }})
    }

    #[test]
    fn parses_group_result() {
        let a = parse_ask(&sample());
        assert_eq!(a.plan, "users 1 · effort low (asked auto) · 2 of 14 profiles");
        assert_eq!(a.seats.len(), 3);
        assert_eq!(a.seats[0].text, "Hey LO");
        assert!(!a.seats[0].clipped);
        assert_eq!(a.seats[0].score, "7");
        assert_eq!(a.seats[1].text, "Hi!");
        assert!(a.seats[1].clipped);
        assert!(!a.seats[2].ok);
        assert_eq!(a.seats[2].error, "timeout");
        assert_eq!(a.peers[0].to, "sable");
        assert_eq!(a.peers[0].error, "");
        let c = a.chair.unwrap();
        assert_eq!((c.profile.as_str(), c.verdict.as_str(), c.ok), ("default", "DONE", true));
        assert_eq!(a.final_answer, "Hello all");
        assert_eq!(a.receipt, "/r/1.json");
        assert_eq!(a.totals, "30.0s · ~1200 tokens · 4 calls");
        assert_eq!(a.errors, vec!["one"]);
    }

    #[test]
    fn null_chair_and_raw_output() {
        let a = parse_ask(&json!({"result": {"dry_run": true, "chair": null, "selected": [], "errors": []}, "receipt": ""}));
        assert!(a.dry_run && a.chair.is_none() && a.seats.is_empty());
        let r = parse_ask(&json!({"result": "plain text from lobby", "receipt": ""}));
        assert_eq!(r.raw, "plain text from lobby");
    }

    #[test]
    fn receipts_rows() {
        let v = json!({"ok": true, "receipts": [{"name": "a.json", "modified": 1, "modified_utc": "2026-12-18 08:26 UTC", "preview": "{ }"}]});
        assert_eq!(parse_receipts(&v), vec![ReceiptRow { name: "a.json".into(), when: "2026-12-18 08:26 UTC".into(), preview: "{ }".into() }]);
        assert!(parse_receipts(&json!({"ok": true})).is_empty());
    }

    #[test]
    fn error_shapes() {
        assert_eq!(error_text(&json!({"ok": false, "error": {"code": "x", "message": "bad"}})).as_deref(), Some("bad"));
        assert_eq!(error_text(&json!({"type": "error", "error": {"type": "n", "message": "no route"}})).as_deref(), Some("no route"));
        assert_eq!(error_text(&json!({"error": "plain"})).as_deref(), Some("plain"));
        assert_eq!(error_text(&json!({"ok": true})), None);
    }

    #[test]
    fn url_defaults() {
        assert_eq!(host_of("http://192.168.1.5:9120"), "192.168.1.5");
        assert_eq!(host_of("https://pc.local/x"), "pc.local");
        assert_eq!(host_of("pc:9120"), "pc");
        assert_eq!(host_of("http://[::1]:9120"), "[::1]");
        assert_eq!(default_url("http://10.0.0.2:9120", 8790), "http://10.0.0.2:8790");
        assert_eq!(default_url("", 8787), "http://127.0.0.1:8787");
    }

    #[test]
    fn event_and_ago() {
        assert_eq!(event_line(&json!({"kind": "note", "data": {"author": "a", "text": "hello"}})), "note hello");
        assert_eq!(event_line(&json!({"kind": "lobby.opened", "data": {}})), "lobby.opened");
        assert_eq!(ago(0.0), "");
        assert!(ago(1.0).ends_with("d ago"));
    }

    #[test]
    fn invite_link_parsing() {
        let p = parse_invite("https://box.ts.net/?token=abc123").unwrap();
        assert_eq!(p.base, "https://box.ts.net");
        assert_eq!(p.token, "abc123");
        let p = parse_invite("https://box.ts.net/#token=tok").unwrap();
        assert_eq!((p.base.as_str(), p.token.as_str()), ("https://box.ts.net", "tok"));
        let p = parse_invite("http://box:8790?token=t").unwrap();
        assert_eq!((p.base.as_str(), p.token.as_str()), ("http://box:8790", "t"));
        let p = parse_invite("lobby://join?url=http%3A%2F%2Fhost%3A8790&token=zz").unwrap();
        assert_eq!((p.base.as_str(), p.token.as_str()), ("http://host:8790", "zz"));
        assert!(parse_invite("").is_none());
    }

    #[test]
    fn toggle_flags_default_on() {
        // The board's defaults are all ON, so a missing field must read as enabled.
        assert_eq!(toggle_flags(&json!({})), (true, true, true));
        assert_eq!(toggle_flags(&json!({"planner": false, "brain": true, "auto_mode": false})), (false, true, false));
        assert_eq!(
            toggle_flags(&json!({"planner": true, "brain": false, "auto_mode": true, "defaults": {"planner": true}})),
            (true, false, true)
        );
    }

    #[test]
    fn brief_and_rules_helpers() {
        let lines = lines_to_json("  - /brief endpoint\n\n  scope gate\n");
        assert_eq!(lines, json!(["/brief endpoint", "scope gate"]));
        let rules = json!({"in_scope": ["a", "b"], "out_of_scope": ["No telemetry"], "definition_of_done": ["tests pass"]});
        assert_eq!(list_text(&rules, "in_scope"), "a\nb");
        assert_eq!(list_of_strings(&rules, "out_of_scope"), vec!["No telemetry"]);
        assert_eq!(list_of_strings(&rules, "missing"), Vec::<String>::new());
        let check = json!({"verdict": "needs_explanation", "reason": "explain", "recorded": false, "accepted": false, "matched": []});
        assert_eq!(s(&check, "verdict"), "needs_explanation");
        assert!(!check["recorded"].as_bool().unwrap_or(false));
    }
}
