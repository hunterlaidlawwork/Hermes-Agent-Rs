//! Center screen: Command center (live overview + pause/resume), Starmap (skills/memory/agents
//! graph drawn with the egui painter), Session import (Claude Code / Codex histories via the
//! `session.foreign.*` RPCs + `hermes migrate` dry-run). WORKER-OWNED FILE (see WORKERS.md).
//!
//! Data sources (all real; implemented from the gateway source under `~/.hermes/hermes-agent`):
//!   RPC  session.list {limit}                         -> live sessions (running flag)
//!   RPC  profiles.list {include_sessions:false}       -> agents
//!   RPC  cli.exec {argv:["status"]}                   -> emergency-stop banner (PAUSED)
//!   RPC  cli.exec {argv:["pause"[,"--reason",R]]}     -> global pause (button only)
//!   RPC  cli.exec {argv:["resume"]}                   -> lift pause (button only)
//!   RPC  cli.exec {argv:["insights"], timeout}        -> `hermes insights` report
//!   RPC  cli.exec {argv:["migrate",agent,"--dry-run"]}-> per-agent import preview (button only)
//!   RPC  session.foreign.list {source, offset, limit} -> foreign chats
//!   RPC  session.foreign.preview {id}                 -> message preview
//!   RPC  session.foreign.import {id}                  -> import into Hermes (button only)
//!   REST GET  /api/status                             -> gateway health/version/counts
//!   REST GET  /api/analytics/usage?days=N             -> totals, daily tokens, by model, skills, tools
//!   REST GET  /api/curator                            -> curator state
//!   REST PUT  /api/curator/paused {paused}            -> pause/resume curator (button only)
//!   REST POST /api/curator/run                        -> run curator now (button only)
//!   REST GET  /api/actions/{name}/status?lines=40     -> spawned action status
//!   REST GET  /api/learning/graph                     -> learned skills + memory + edges (starmap)
use super::*;

use std::collections::HashMap;
use std::sync::mpsc::TryRecvError;
use std::time::Instant;

/// More nodes than this on the map hurts the phone and the O(n^2) relaxation; the API's full
/// counts are still shown in the stats line.
const CT_MAX_NODES: usize = 120;

#[derive(Default, Clone, Copy, PartialEq)]
enum Tab {
    #[default]
    Cc,
    Star,
    Import,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Src {
    #[default]
    All,
    Claude,
    Codex,
}

impl Src {
    fn param(self) -> Option<&'static str> {
        match self {
            Src::All => None,
            Src::Claude => Some("claude"),
            Src::Codex => Some("codex"),
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
enum Estop {
    #[default]
    Unknown,
    Running,
    Paused,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum Kind {
    #[default]
    Skill,
    Memory,
    Agent,
}

fn ct_kind_label(k: Kind) -> &'static str {
    match k {
        Kind::Skill => "skill",
        Kind::Memory => "memory note",
        Kind::Agent => "agent",
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Filter {
    All,
    Agents,
    Skills,
    Memory,
}

struct Pal {
    card: Color32,
    bg: Color32,
    canvas: Color32,
    border: Color32,
    text: Color32,
    head: Color32,
    sub: Color32,
    accent: Color32,
    ok: Color32,
    warn: Color32,
    bad: Color32,
}

fn ct_pal(wide: bool) -> Pal {
    if wide {
        Pal {
            card: D_CARD,
            bg: D_ACTIVE,
            canvas: Color32::from_rgb(0x0b, 0x07, 0x14),
            border: D_BORDER,
            text: D_FG,
            head: D_HEAD,
            sub: D_SUB,
            accent: D_PRIMARY,
            ok: Color32::from_rgb(0x3f, 0xb9, 0x50),
            warn: Color32::from_rgb(0xd2, 0x99, 0x22),
            bad: Color32::from_rgb(0xf8, 0x51, 0x49),
        }
    } else {
        Pal {
            card: CARD,
            bg: Color32::from_gray(26),
            canvas: Color32::from_gray(14),
            border: Color32::from_gray(52),
            text: Color32::WHITE,
            head: Color32::WHITE,
            sub: MUTED,
            accent: ACCENT,
            ok: Color32::from_rgb(0x2e, 0xa0, 0x43),
            warn: Color32::from_rgb(0xd2, 0x99, 0x22),
            bad: Color32::from_rgb(0xf8, 0x51, 0x49),
        }
    }
}

/// Touch targets are 44px on phone; desktop keeps the compact 32px.
fn ct_tap(wide: bool) -> f32 {
    if wide {
        32.0
    } else {
        44.0
    }
}

fn ct_card(ui: &mut egui::Ui, p: &Pal, wide: bool, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(p.card)
        .corner_radius(if wide { 12 } else { 18 })
        .stroke(Stroke::new(1.0, p.border))
        .inner_margin(if wide { 14 } else { 12 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !title.is_empty() {
                ui.add(
                    egui::Label::new(
                        RichText::new(title)
                            .font(FontId::new(if wide { 17.0 } else { 19.0 }, bold()))
                            .color(p.head),
                    )
                    .wrap(),
                );
                ui.add_space(4.0);
            }
            add(ui);
        });
    ui.add_space(10.0);
}

// ── state ──────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Default)]
struct StatusInfo {
    version: String,
    release: String,
    running: bool,
    state: String,
    active_sessions: u64,
    active_agents: u64,
    busy: bool,
    stale: Option<f64>,
    exit_reason: String,
}

#[derive(Clone, Default)]
struct AgentRow {
    name: String,
    display: String,
    model: String,
    provider: String,
    skill_count: u64,
    is_default: bool,
    description: String,
}

#[derive(Clone, Default)]
struct LiveSession {
    id: String,
    title: String,
    preview: String,
    source: String,
    model: String,
    messages: u64,
    started_at: f64,
    running: bool,
}

#[derive(Clone, Default)]
struct CtDay {
    day: String,
    input: f64,
    output: f64,
}

#[derive(Clone, Default)]
struct ModelUse {
    model: String,
    sessions: u64,
    input: f64,
    output: f64,
    est_cost: f64,
}

#[derive(Clone, Default)]
struct Usage {
    sessions: u64,
    api_calls: Option<u64>,
    input: Option<u64>,
    output: Option<u64>,
    cache_read: Option<u64>,
    est_cost: f64,
    actual_cost: f64,
    daily: Vec<CtDay>,
    by_model: Vec<ModelUse>,
    top_skills: Vec<(String, u64, u64)>,
    top_tools: Vec<(String, u64, f64)>,
}

#[derive(Clone, Default)]
struct Curator {
    enabled: bool,
    paused: bool,
    interval_hours: Option<f64>,
    last_run_at: Option<f64>,
    min_idle_hours: Option<f64>,
    stale_after_days: Option<f64>,
    archive_after_days: Option<f64>,
}

#[derive(Clone, Default)]
struct GNode {
    id: String,
    label: String,
    kind: Kind,
    category: String,
    uses: u64,
    state: String,
    created_by: String,
    ts: Option<f64>,
    sub: String,
    pinned: bool,
    body: String,
}

#[derive(Clone, Default)]
struct Graph {
    nodes: Vec<GNode>,
    edges: Vec<(usize, usize)>,
    clusters: Vec<(String, u64)>,
    stats_skills: u64,
    stats_mem: u64,
    stats_edges: u64,
    omitted: usize,
}

struct MapState {
    zoom: f32,
    pan: egui::Vec2,
    pos: Vec<(f32, f32)>,
    sel: Option<usize>,
    filt: Filter,
}

impl Default for MapState {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            pan: egui::Vec2::ZERO,
            pos: vec![],
            sel: None,
            filt: Filter::All,
        }
    }
}

#[derive(Clone, Default)]
struct ForeignRow {
    id: String,
    source: String,
    label: String,
    title: String,
    cwd: String,
    mtime: f64,
    turns: u64,
    excerpt: String,
}

#[derive(Clone, Default)]
struct PreviewMsg {
    role: String,
    content: String,
}

#[derive(Clone, Default)]
struct Preview {
    messages: Vec<PreviewMsg>,
    total: u64,
    truncated: bool,
    already: String,
    cwd: String,
}

struct Detail {
    label: String,
    kind: Kind,
    lines: Vec<String>,
    neighbors: Vec<String>,
}

enum ListAct {
    Pick(String),
    More,
}

enum PrevAct {
    Import,
    Back,
    Retry,
}

/// All state for this screen lives here.
#[derive(Default)]
pub(crate) struct State {
    tab: Tab,
    // command center
    cc_started: bool,
    last_live: Option<Instant>,
    status: Option<StatusInfo>,
    status_rx: Option<Answer>,
    status_err: Option<String>,
    sessions: Vec<LiveSession>,
    sessions_rx: Option<Answer>,
    sessions_err: Option<String>,
    agents: Vec<AgentRow>,
    agents_rx: Option<Answer>,
    agents_err: Option<String>,
    usage: Option<Usage>,
    usage_rx: Option<Answer>,
    usage_err: Option<String>,
    usage_days: u32,
    insights: Option<String>,
    insights_rx: Option<Answer>,
    insights_err: Option<String>,
    show_insights: bool,
    curator: Option<Curator>,
    curator_rx: Option<Answer>,
    curator_err: Option<String>,
    cur_rx: Option<(Answer, u8)>,
    action_name: String,
    action_rx: Option<Answer>,
    action_txt: String,
    estop: Estop,
    estop_line: String,
    estop_rx: Option<(Answer, u8)>,
    reason: String,
    confirm_pause: bool,
    // starmap
    graph: Graph,
    graph_loaded: bool,
    graph_rx: Option<Answer>,
    graph_err: Option<String>,
    map: MapState,
    // session import
    src: Src,
    foreign: Vec<ForeignRow>,
    foreign_rx: Option<Answer>,
    foreign_err: Option<String>,
    foreign_next: Option<u64>,
    foreign_loaded: bool,
    foreign_loading_more: bool,
    foreign_host: String,
    foreign_unreadable: u64,
    fquery: String,
    fsel: Option<String>,
    preview: Option<Preview>,
    preview_rx: Option<Answer>,
    preview_err: Option<String>,
    importing: bool,
    import_rx: Option<Answer>,
    import_err: Option<String>,
    imported_msg: Option<String>,
    mig_confirm: String,
    mig_agent: String,
    mig_rx: Option<Answer>,
    mig_out: String,
    mig_err: Option<String>,
    // logs
    logs_file: u8,
    logs_level: u8,
    logs_q: String,
    logs_open: bool,
    logs: Vec<String>,
    logs_rx: Option<Answer>,
    logs_err: Option<String>,
}

impl State {
    /// 0 means "not chosen yet" -> 30 days (the official default period).
    fn days(&self) -> u32 {
        if self.usage_days == 0 {
            30
        } else {
            self.usage_days
        }
    }
}

// ── formatting / parsing helpers (pure, tested) ────────────────────────────────────────────

fn ct_s(v: &Value, k: &str) -> String {
    match &v[k] {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn ct_f(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or(0.0)
}

fn ct_trunc(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let t: String = s.chars().take(max).collect();
    format!("{t}…")
}

fn ct_num(n: f64) -> String {
    let a = n.abs();
    if a >= 1e9 {
        format!("{:.1}B", n / 1e9)
    } else if a >= 1e6 {
        format!("{:.1}M", n / 1e6)
    } else if a >= 1e3 {
        format!("{:.1}k", n / 1e3)
    } else {
        format!("{:.0}", n)
    }
}

fn ct_cost(v: f64) -> String {
    if v <= 0.0 {
        "$0".into()
    } else if v < 0.01 {
        format!("${v:.4}")
    } else if v < 1.0 {
        format!("${v:.3}")
    } else {
        format!("${v:.2}")
    }
}

fn ct_trim_num(v: f64) -> String {
    if (v.fract()).abs() < 0.05 {
        format!("{}", v.round() as i64)
    } else {
        format!("{v:.1}")
    }
}

/// Epoch seconds -> (year, month, day, hour, minute) in UTC. No tz database in the app.
fn ct_civil(secs: i64) -> (i64, u32, u32, u32, u32) {
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    // civil-from-days (Howard Hinnant)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y0 = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y0 + 1 } else { y0 };
    (
        y,
        m as u32,
        d as u32,
        (rem / 3600) as u32,
        ((rem % 3600) / 60) as u32,
    )
}

fn ct_when(ts: f64) -> String {
    if !ts.is_finite() || ts <= 0.0 {
        return String::new();
    }
    let (y, mo, d, h, mi) = ct_civil(ts as i64);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}")
}

fn ct_day(ts: f64) -> String {
    if !ts.is_finite() || ts <= 0.0 {
        return String::new();
    }
    let (y, mo, d, _, _) = ct_civil(ts as i64);
    format!("{y:04}-{mo:02}-{d:02}")
}

fn ct_rel(ts: f64, now: f64) -> String {
    if !ts.is_finite() || ts <= 0.0 {
        return String::new();
    }
    let d = (now - ts).max(0.0);
    if d < 60.0 {
        "just now".into()
    } else if d < 3600.0 {
        format!("{}m ago", (d / 60.0) as u64)
    } else if d < 86400.0 {
        format!("{}h ago", (d / 3600.0) as u64)
    } else if d < 7.0 * 86400.0 {
        format!("{}d ago", (d / 86400.0) as u64)
    } else {
        ct_day(ts)
    }
}

fn ct_days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 }.div_euclid(400);
    let yoe = y - era * 400;
    let mp = ((m + 9) % 12) as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// `2026-12-18T13:30:48Z` / `...+00:00` -> epoch seconds.
fn ct_epoch_from_iso(s: &str) -> Option<f64> {
    let b = s.as_bytes();
    if b.len() < 16 || b[10] != b'T' {
        return None;
    }
    let y: i64 = s.get(0..4)?.parse().ok()?;
    let mo: u32 = s.get(5..7)?.parse().ok()?;
    let d: u32 = s.get(8..10)?.parse().ok()?;
    let h: u32 = s.get(11..13)?.parse().ok()?;
    let mi: u32 = s.get(14..16)?.parse().ok()?;
    let se: u32 = s.get(17..19).and_then(|x| x.parse().ok()).unwrap_or(0);
    let mut t = ct_days_from_civil(y, mo, d) as f64 * 86400.0 + (h * 3600 + mi * 60 + se) as f64;
    let tail = s.get(19..).unwrap_or("");
    if tail.starts_with('+') || tail.starts_with('-') {
        let sign = if tail.starts_with('-') { -1.0 } else { 1.0 };
        let hh: f64 = tail.get(1..3).and_then(|x| x.parse().ok()).unwrap_or(0.0);
        let mm: f64 = tail.get(4..6).and_then(|x| x.parse().ok()).unwrap_or(0.0);
        t -= sign * (hh * 3600.0 + mm * 60.0);
    }
    Some(t)
}

fn ct_ts_any(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => ct_epoch_from_iso(s),
        _ => None,
    }
}

fn ct_now() -> f64 {
    nanos() as f64 / 1e9
}

fn ct_session_title(s: &LiveSession) -> String {
    if !s.title.is_empty() {
        s.title.clone()
    } else if !s.preview.is_empty() {
        s.preview.clone()
    } else {
        "Untitled".into()
    }
}

fn ct_parse_status(v: &Value) -> StatusInfo {
    StatusInfo {
        version: ct_s(v, "version"),
        release: ct_s(v, "release_date"),
        running: v["gateway_running"].as_bool().unwrap_or(false),
        state: ct_s(v, "gateway_state"),
        active_sessions: v["active_sessions"].as_u64().unwrap_or(0),
        active_agents: v["active_agents"].as_u64().unwrap_or(0),
        busy: v["gateway_busy"].as_bool().unwrap_or(false),
        stale: v["gateway_heartbeat_stale_s"].as_f64(),
        exit_reason: ct_s(v, "gateway_exit_reason"),
    }
}

fn ct_parse_sessions(v: &Value) -> Vec<LiveSession> {
    v["sessions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| {
            let id = r["id"]
                .as_str()
                .or_else(|| r["session_id"].as_str())
                .unwrap_or("")
                .to_string();
            LiveSession {
                id,
                title: ct_s(r, "title"),
                preview: ct_s(r, "preview"),
                source: ct_s(r, "source"),
                model: ct_s(r, "model"),
                messages: r["message_count"].as_u64().unwrap_or(0),
                started_at: r["started_at"].as_f64().unwrap_or(0.0),
                running: r["running"].as_bool().unwrap_or(false),
            }
        })
        .filter(|x| !x.id.is_empty())
        .collect()
}

fn ct_parse_agents(v: &Value) -> Vec<AgentRow> {
    v["profiles"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| {
            let name = ct_s(p, "name");
            let display_name = ct_s(p, "display_name");
            AgentRow {
                display: if display_name.is_empty() {
                    name.clone()
                } else {
                    display_name
                },
                name,
                model: ct_s(p, "model"),
                provider: ct_s(p, "provider"),
                skill_count: p["skill_count"].as_u64().unwrap_or(0),
                is_default: p["is_default"].as_bool().unwrap_or(false),
                description: ct_s(p, "description"),
            }
        })
        .filter(|a| !a.name.is_empty())
        .collect()
}

fn ct_parse_usage(v: &Value) -> Usage {
    let t = &v["totals"];
    let daily = v["daily"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|d| CtDay {
            day: ct_s(d, "day"),
            input: ct_f(d, "input_tokens"),
            output: ct_f(d, "output_tokens"),
        })
        .collect();
    let mut by_model: Vec<ModelUse> = v["by_model"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| ModelUse {
            model: ct_s(m, "model"),
            sessions: m["sessions"].as_u64().unwrap_or(0),
            input: ct_f(m, "input_tokens"),
            output: ct_f(m, "output_tokens"),
            est_cost: ct_f(m, "estimated_cost"),
        })
        .collect();
    by_model.sort_by(|a, b| {
        (b.input + b.output)
            .partial_cmp(&(a.input + a.output))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut top_skills: Vec<(String, u64, u64)> = v["skills"]["top_skills"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| {
            (
                ct_s(s, "skill"),
                s["total_count"].as_u64().unwrap_or(0),
                s["manage_count"].as_u64().unwrap_or(0),
            )
        })
        .collect();
    top_skills.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut top_tools: Vec<(String, u64, f64)> = v["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| {
            (
                ct_s(s, "tool"),
                s["count"].as_u64().unwrap_or(0),
                ct_f(s, "percentage"),
            )
        })
        .collect();
    top_tools.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    Usage {
        sessions: t["total_sessions"].as_u64().unwrap_or(0),
        api_calls: t["total_api_calls"].as_u64(),
        input: t["total_input"].as_u64(),
        output: t["total_output"].as_u64(),
        cache_read: t["total_cache_read"].as_u64(),
        est_cost: ct_f(t, "total_estimated_cost"),
        actual_cost: ct_f(t, "total_actual_cost"),
        daily,
        by_model,
        top_skills,
        top_tools,
    }
}

fn ct_parse_curator(v: &Value) -> Curator {
    Curator {
        enabled: v["enabled"].as_bool().unwrap_or(true),
        paused: v["paused"].as_bool().unwrap_or(false),
        interval_hours: v["interval_hours"].as_f64(),
        last_run_at: ct_ts_any(&v["last_run_at"]),
        min_idle_hours: v["min_idle_hours"].as_f64(),
        stale_after_days: v["stale_after_days"].as_f64(),
        archive_after_days: v["archive_after_days"].as_f64(),
    }
}

fn ct_parse_foreign(v: &Value) -> Vec<ForeignRow> {
    v["sessions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| {
            let title = ct_s(r, "title");
            ForeignRow {
                id: ct_s(r, "id"),
                source: ct_s(r, "source"),
                label: ct_s(r, "label"),
                title: if title.is_empty() {
                    "Untitled".into()
                } else {
                    title
                },
                cwd: ct_s(r, "cwd"),
                mtime: r["mtime"].as_f64().unwrap_or(0.0),
                turns: r["turn_count"].as_u64().unwrap_or(0),
                excerpt: ct_s(r, "excerpt"),
            }
        })
        .filter(|r| !r.id.is_empty())
        .collect()
}

fn ct_parse_preview(v: &Value) -> Preview {
    Preview {
        messages: v["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|m| PreviewMsg {
                role: ct_s(m, "role"),
                content: ct_s(m, "content"),
            })
            .collect(),
        total: v["total"].as_u64().unwrap_or(0),
        truncated: v["truncated"].as_bool().unwrap_or(false),
        already: match &v["already_imported"] {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        },
        cwd: ct_s(v, "cwd"),
    }
}

fn ct_parse_graph(v: &Value, agents: &[AgentRow]) -> Graph {
    let cards: Vec<Value> = v["memory"].as_array().cloned().unwrap_or_default();
    let mut all: Vec<GNode> = v["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|n| {
            let kind = if ct_s(n, "kind") == "memory" {
                Kind::Memory
            } else {
                Kind::Skill
            };
            let id = ct_s(n, "id");
            let label = {
                let l = ct_s(n, "label");
                if l.is_empty() {
                    id.clone()
                } else {
                    l
                }
            };
            let body = if kind == Kind::Memory {
                cards
                    .iter()
                    .find(|c| ct_s(c, "title") == label)
                    .map(|c| ct_trunc(&ct_s(c, "body"), 400))
                    .unwrap_or_default()
            } else {
                String::new()
            };
            GNode {
                id,
                label,
                kind,
                category: ct_s(n, "category"),
                uses: n["useCount"].as_u64().unwrap_or(0),
                state: ct_s(n, "state"),
                created_by: ct_s(n, "createdBy"),
                ts: ct_ts_any(&n["timestamp"]),
                sub: String::new(),
                pinned: n["pinned"].as_bool().unwrap_or(false),
                body,
            }
        })
        .collect();
    let agents_kept = agents.len().min(CT_MAX_NODES);
    let mut omitted = agents.len().saturating_sub(agents_kept);
    let budget = CT_MAX_NODES.saturating_sub(agents_kept);
    if all.len() > budget {
        // Keep the most-used / freshest nodes on the map; the stats line still carries totals.
        all.sort_by(|a, b| {
            b.uses
                .cmp(&a.uses)
                .then(
                    b.ts.unwrap_or(0.0)
                        .partial_cmp(&a.ts.unwrap_or(0.0))
                        .unwrap_or(std::cmp::Ordering::Equal),
                )
                .then(a.id.cmp(&b.id))
        });
        omitted += all.len() - budget;
        all.truncate(budget);
    }
    let mut graph = Graph {
        omitted,
        ..Default::default()
    };
    let mut index: HashMap<String, usize> = HashMap::new();
    for n in all {
        index.insert(n.id.clone(), graph.nodes.len());
        graph.nodes.push(n);
    }
    for a in agents.iter().take(agents_kept) {
        let id = format!("agent:{}", a.name);
        if index.contains_key(&id) {
            continue;
        }
        let sub = if a.model.is_empty() {
            String::new()
        } else if a.provider.is_empty() {
            a.model.clone()
        } else {
            format!("{} · {}", a.model, a.provider)
        };
        index.insert(id.clone(), graph.nodes.len());
        graph.nodes.push(GNode {
            id,
            label: if a.display.is_empty() {
                a.name.clone()
            } else {
                a.display.clone()
            },
            kind: Kind::Agent,
            category: "agents".into(),
            uses: a.skill_count,
            state: if a.is_default {
                "default".into()
            } else {
                String::new()
            },
            created_by: String::new(),
            ts: None,
            sub,
            pinned: a.is_default,
            body: a.description.clone(),
        });
    }
    for e in v["edges"].as_array().into_iter().flatten() {
        if let (Some(a), Some(b)) = (index.get(&ct_s(e, "source")), index.get(&ct_s(e, "target"))) {
            if a != b {
                graph.edges.push((*a, *b));
            }
        }
    }
    graph.clusters = v["clusters"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| (ct_s(c, "category"), c["count"].as_u64().unwrap_or(0)))
        .collect();
    graph.stats_skills = v["stats"]["learned_skills"].as_u64().unwrap_or(0);
    graph.stats_mem = v["stats"]["memory_nodes"].as_u64().unwrap_or(0);
    graph.stats_edges = v["stats"]["memory_skill_edges"].as_u64().unwrap_or(0);
    graph
}

fn ct_estop_from_status(out: &str) -> (Estop, String) {
    match out.lines().find(|l| l.contains("PAUSED")) {
        Some(l) => (
            Estop::Paused,
            l.trim().trim_start_matches("⏸️").trim().to_string(),
        ),
        None => (Estop::Running, String::new()),
    }
}

fn ct_action_text(v: &Value) -> String {
    let running = v["running"].as_bool().unwrap_or(false);
    let exit = v["exit_code"].as_i64();
    let name = ct_s(v, "name");
    let state = if running {
        "running".to_string()
    } else {
        match exit {
            Some(0) => "done".into(),
            Some(c) => format!("failed (exit {c})"),
            None => "finished".into(),
        }
    };
    let mut o = if name.is_empty() {
        state
    } else {
        format!("{name} · {state}")
    };
    if let Some(lines) = v["lines"].as_array() {
        let mut all: Vec<String> = lines
            .iter()
            .filter_map(|l| l.as_str())
            .map(str::to_string)
            .collect();
        let start = all.len().saturating_sub(12);
        let tail: Vec<String> = all.drain(start..).collect();
        if !tail.is_empty() {
            o.push('\n');
            o.push_str(&tail.join("\n"));
        }
    }
    o
}

const CT_LOG_FILES: [&str; 4] = ["agent", "errors", "gateway", "desktop"];
const CT_LOG_LEVELS: [&str; 4] = ["ALL", "INFO", "WARNING", "ERROR"];

/// `GET /api/logs` path as the official `getLogs` builds it (level only when not ALL).
fn ct_logs_path(file: u8, level: u8, q: &str) -> String {
    let mut p = format!(
        "/api/logs?file={}&lines=200",
        CT_LOG_FILES[file as usize % 4]
    );
    if !level.is_multiple_of(4) {
        p.push_str(&format!("&level={}", CT_LOG_LEVELS[level as usize % 4]));
    }
    if !q.trim().is_empty() {
        p.push_str(&format!("&search={}", ct_enc(q.trim())));
    }
    p
}

fn ct_enc(v: &str) -> String {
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

/// One blocking HTTP call with the same auth header as lib.rs `rest_call`. Adds PUT/DELETE and a
/// caller-selected timeout (usage/insights/graph scans can exceed the 30 s default).
fn ct_call(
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
    let resp = match (method, body) {
        ("GET", _) => agent
            .get(&url)
            .header("X-Hermes-Session-Token", token)
            .call(),
        ("DELETE", _) => agent
            .delete(&url)
            .header("X-Hermes-Session-Token", token)
            .call(),
        ("POST", Some(b)) => agent
            .post(&url)
            .header("X-Hermes-Session-Token", token)
            .send_json(&b),
        ("POST", None) => agent
            .post(&url)
            .header("X-Hermes-Session-Token", token)
            .send_empty(),
        ("PUT", Some(b)) => agent
            .put(&url)
            .header("X-Hermes-Session-Token", token)
            .send_json(&b),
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

fn ct_take(rx: &mut Option<Answer>) -> Option<Result<Value, String>> {
    let got = rx.as_ref().map(|a| a.try_recv());
    match got {
        Some(Ok(r)) => {
            *rx = None;
            Some(r)
        }
        Some(Err(TryRecvError::Disconnected)) => {
            *rx = None;
            Some(Err("answer channel closed".into()))
        }
        _ => None,
    }
}

fn ct_take_tagged(rx: &mut Option<(Answer, u8)>) -> Option<(Result<Value, String>, u8)> {
    let got = rx.as_ref().map(|(a, k)| (a.try_recv(), *k));
    match got {
        Some((Ok(r), k)) => {
            *rx = None;
            Some((r, k))
        }
        Some((Err(TryRecvError::Disconnected), k)) => {
            *rx = None;
            Some((Err("answer channel closed".into()), k))
        }
        _ => None,
    }
}

fn ct_line_job(
    text: String,
    size: f32,
    fam: FontFamily,
    color: Color32,
    width: f32,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::simple(text, FontId::new(size, fam), color, width);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job
}

fn ct_stat(ui: &mut egui::Ui, p: &Pal, wide: bool, label: &str, value: &str) {
    let w = if wide {
        150.0
    } else {
        ((ui.available_width() - 10.0) / 2.0).clamp(110.0, 170.0)
    };
    egui::Frame::new()
        .fill(p.bg)
        .corner_radius(8)
        .inner_margin(8)
        .show(ui, |ui| {
            ui.set_width(w);
            ui.label(RichText::new(label).color(p.sub).size(11.5));
            ui.add(
                egui::Label::new(
                    RichText::new(value)
                        .color(p.head)
                        .font(FontId::new(if wide { 16.0 } else { 17.0 }, bold())),
                )
                .wrap(),
            );
        });
}

fn ct_chart(ui: &mut egui::Ui, p: &Pal, daily: &[CtDay]) {
    if daily.is_empty() {
        ui.label(
            RichText::new("No token activity in this period.")
                .color(p.sub)
                .size(13.0),
        );
        return;
    }
    let (r, painter) = ui.allocate_painter(egui::vec2(ui.available_width(), 96.0), Sense::hover());
    let max = daily
        .iter()
        .map(|d| d.input + d.output)
        .fold(0.0f64, f64::max)
        .max(1.0);
    let n = daily.len();
    let gap = if n > 60 { 0.5 } else { 1.5 };
    let w = ((r.rect.width() - gap * (n as f32 - 1.0)) / n as f32).max(1.0);
    let base = r.rect.bottom();
    for (i, d) in daily.iter().enumerate() {
        let x = r.rect.left() + i as f32 * (w + gap);
        let h_out = ((d.output / max) as f32 * 92.0).max(if d.output > 0.0 { 1.0 } else { 0.0 });
        let h_in = ((d.input / max) as f32 * 92.0).max(if d.input > 0.0 { 1.0 } else { 0.0 });
        if h_out > 0.0 {
            painter.rect_filled(
                egui::Rect::from_min_max(egui::pos2(x, base - h_out), egui::pos2(x + w, base)),
                1.0,
                Color32::from_rgba_unmultiplied(0x5c, 0xc8, 0x6b, 200),
            );
        }
        if h_in > 0.0 {
            painter.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(x, base - h_out - h_in),
                    egui::pos2(x + w, base - h_out),
                ),
                1.0,
                Color32::from_rgba_unmultiplied(0xb3, 0x8c, 0xff, 190),
            );
        }
    }
    let idx = r.hover_pos().map(|q| {
        ((q.x - r.rect.left()) / (w + gap))
            .floor()
            .clamp(0.0, n as f32 - 1.0) as usize
    });
    ui.horizontal(|ui| {
        ui.label(RichText::new(&daily[0].day).color(p.sub).size(11.0));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(&daily[n - 1].day).color(p.sub).size(11.0));
        });
    });
    match idx {
        Some(i) => {
            let d = &daily[i];
            ui.label(
                RichText::new(format!(
                    "{} · input {} · output {}",
                    d.day,
                    ct_num(d.input),
                    ct_num(d.output)
                ))
                .color(p.sub)
                .size(11.5),
            );
        }
        None => {
            ui.label(
                RichText::new("violet: input tokens · green: output tokens")
                    .color(p.sub)
                    .size(11.0),
            );
        }
    }
}

const CT_CAT: [Color32; 8] = [
    Color32::from_rgb(0x8b, 0x6c, 0xff),
    Color32::from_rgb(0x4f, 0x9c, 0xf5),
    Color32::from_rgb(0x3f, 0xc1, 0xb0),
    Color32::from_rgb(0x5c, 0xc8, 0x6b),
    Color32::from_rgb(0xe0, 0xb3, 0x4a),
    Color32::from_rgb(0xe0, 0x72, 0xa8),
    Color32::from_rgb(0xe8, 0x8a, 0x4a),
    Color32::from_rgb(0x5a, 0xc8, 0xe0),
];

fn ct_cat_color(cat: &str) -> Color32 {
    let h = cat
        .bytes()
        .fold(0usize, |a, b| a.wrapping_mul(31).wrapping_add(b as usize));
    CT_CAT[h % CT_CAT.len()]
}

fn ct_node_r(kind: Kind, wide: bool) -> f32 {
    match kind {
        Kind::Agent => {
            if wide {
                15.0
            } else {
                11.0
            }
        }
        _ => {
            if wide {
                6.0
            } else {
                4.5
            }
        }
    }
}

/// Radial seed (agents on an inner ring, skills/memory in category sectors ordered by recency)
/// followed by a bounded spring relaxation over the declared edges. Deterministic.
fn ct_layout_graph(nodes: &[GNode], edges: &[(usize, usize)]) -> Vec<(f32, f32)> {
    let n = nodes.len();
    if n == 0 {
        return vec![];
    }
    let mut seed = vec![(0.0f32, 0.0f32); n];
    let agents: Vec<usize> = (0..n).filter(|&i| nodes[i].kind == Kind::Agent).collect();
    let na = agents.len();
    for (k, &i) in agents.iter().enumerate() {
        let a = std::f32::consts::TAU * k as f32 / na as f32 - std::f32::consts::FRAC_PI_2;
        let (s, c) = a.sin_cos();
        seed[i] = (c * 0.42, s * 0.42);
    }
    let mut cats: Vec<(String, Vec<usize>)> = Vec::new();
    for (i, nd) in nodes.iter().enumerate() {
        if nd.kind == Kind::Agent {
            continue;
        }
        let key = if nd.kind == Kind::Memory {
            "memory".to_string()
        } else if nd.category.is_empty() {
            "general".to_string()
        } else {
            nd.category.clone()
        };
        match cats.iter_mut().find(|(k, _)| *k == key) {
            Some((_, v)) => v.push(i),
            None => cats.push((key, vec![i])),
        }
    }
    let total_slots: usize = cats.iter().map(|(_, v)| v.len()).sum::<usize>().max(1);
    let mut start = -std::f32::consts::FRAC_PI_2;
    for (_, v) in cats.iter_mut() {
        let m = v.len();
        let span = std::f32::consts::TAU * (m as f32 / total_slots as f32);
        // Newest first so recent work sits on the inner band and older work drifts outward.
        v.sort_by(|&a, &b| {
            nodes[b]
                .ts
                .unwrap_or(0.0)
                .partial_cmp(&nodes[a].ts.unwrap_or(0.0))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| nodes[a].id.cmp(&nodes[b].id))
        });
        for (j, &i) in v.iter().enumerate() {
            let f = if m <= 1 {
                0.5
            } else {
                j as f32 / (m - 1) as f32
            };
            let a = start + span * ((j as f32 + 0.5) / m as f32);
            let rad = 0.60 + 0.36 * f;
            let (s, c) = a.sin_cos();
            seed[i] = (c * rad, s * rad);
        }
        start += span;
    }
    let mut pos = seed.clone();
    let iters = if n > 80 { 36 } else { 90 };
    for _ in 0..iters {
        let old = pos.clone();
        // pairwise repulsion so labels/circles do not pile up
        for i in 0..n {
            for j in (i + 1)..n {
                let (mut dx, mut dy) = (old[i].0 - old[j].0, old[i].1 - old[j].1);
                if dx.abs() < 1e-5 && dy.abs() < 1e-5 {
                    dx = 0.001 * ((i % 7) as f32 + 1.0);
                    dy = 0.001 * ((j % 5) as f32 + 1.0);
                }
                let min = 0.11f32;
                let d2 = dx * dx + dy * dy;
                if d2 < min * min {
                    let d = d2.sqrt().max(0.001);
                    let push = (min - d) * 0.35 / d;
                    pos[i].0 += dx * push;
                    pos[i].1 += dy * push;
                    pos[j].0 -= dx * push;
                    pos[j].1 -= dy * push;
                }
            }
        }
        // springs along the real declared edges
        for &(a, b) in edges {
            if a >= n || b >= n {
                continue;
            }
            let (dx, dy) = (old[b].0 - old[a].0, old[b].1 - old[a].1);
            let d = (dx * dx + dy * dy).sqrt().max(0.001);
            let k = 0.04 * (d - 0.26);
            let (fx, fy) = (dx / d * k, dy / d * k);
            pos[a].0 += fx;
            pos[a].1 += fy;
            pos[b].0 -= fx;
            pos[b].1 -= fy;
        }
        // anchor pull keeps the radial reading; clamp to the map radius
        for i in 0..n {
            pos[i].0 += (seed[i].0 - old[i].0) * 0.02;
            pos[i].1 += (seed[i].1 - old[i].1) * 0.02;
            let (x, y) = (pos[i].0, pos[i].1);
            let d = (x * x + y * y).sqrt();
            if d > 1.12 {
                pos[i].0 = x / d * 1.12;
                pos[i].1 = y / d * 1.12;
            }
        }
    }
    pos
}

fn ct_node_detail(g: &Graph, i: usize) -> Detail {
    let n = &g.nodes[i];
    let mut lines = Vec::new();
    match n.kind {
        Kind::Agent => {
            lines.push(format!(
                "Model: {}",
                if n.sub.is_empty() {
                    "no model set"
                } else {
                    &n.sub
                }
            ));
            if n.uses > 0 {
                lines.push(format!("{} skills", n.uses));
            }
            if !n.state.is_empty() {
                lines.push("Default agent".into());
            }
            if !n.body.is_empty() {
                lines.push(n.body.clone());
            }
        }
        Kind::Skill => {
            lines.push(format!(
                "Category: {}",
                if n.category.is_empty() {
                    "general"
                } else {
                    &n.category
                }
            ));
            lines.push(format!(
                "Used {} time{}",
                n.uses,
                if n.uses == 1 { "" } else { "s" }
            ));
            if !n.state.is_empty() {
                lines.push(format!("State: {}", n.state));
            }
            if !n.created_by.is_empty() {
                lines.push(format!("Created by: {}", n.created_by));
            }
            if let Some(ts) = n.ts {
                let w = ct_when(ts);
                if !w.is_empty() {
                    lines.push(format!("Updated: {w}"));
                }
            }
            if n.pinned {
                lines.push("Pinned".into());
            }
        }
        Kind::Memory => {
            lines.push("Memory note".into());
            if let Some(ts) = n.ts {
                let w = ct_when(ts);
                if !w.is_empty() {
                    lines.push(format!("Written: {w}"));
                }
            }
            if !n.body.is_empty() {
                lines.push(n.body.clone());
            }
        }
    }
    let mut neighbors: Vec<String> = Vec::new();
    for &(a, b) in &g.edges {
        if a == i && b < g.nodes.len() {
            neighbors.push(g.nodes[b].label.clone());
        } else if b == i && a < g.nodes.len() {
            neighbors.push(g.nodes[a].label.clone());
        }
    }
    neighbors.sort();
    neighbors.dedup();
    Detail {
        label: n.label.clone(),
        kind: n.kind,
        lines,
        neighbors,
    }
}

// ── starmap painting ───────────────────────────────────────────────────────────────────────

fn ct_draw_map(ui: &mut egui::Ui, p: &Pal, wide: bool, g: &Graph, map: &mut MapState) {
    let h = if wide { 460.0 } else { 360.0 };
    let (resp, painter) =
        ui.allocate_painter(egui::vec2(ui.available_width(), h), Sense::click_and_drag());
    let rect = resp.rect;
    if rect.width() < 10.0 {
        return;
    }
    if resp.dragged() {
        map.pan += resp.drag_delta();
    }
    if resp.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll.abs() > 0.01 {
            map.zoom = (map.zoom * (1.0 + scroll * 0.0015)).clamp(0.5, 4.0);
        }
    }
    let center = rect.center() + map.pan;
    let base_r = (rect.width().min(rect.height()) * 0.5 - 20.0).max(40.0);
    let scale = base_r * map.zoom;
    let painter = painter.with_clip_rect(rect);
    painter.rect_filled(rect, 12.0, p.canvas);
    // ring hints: inner = recent, outer = older (the official map is a radial time axis)
    for (rr, alpha) in [(0.42f32, 24u8), (0.74, 18), (1.06, 14)] {
        painter.circle_stroke(
            center,
            rr * scale,
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, alpha)),
        );
    }
    let to_screen = |x: f32, y: f32| egui::pos2(center.x + x * scale, center.y + y * scale);
    let visible = |n: &GNode| match map.filt {
        Filter::All => true,
        Filter::Agents => n.kind == Kind::Agent,
        Filter::Skills => n.kind == Kind::Skill,
        Filter::Memory => n.kind == Kind::Memory,
    };
    let pos_of = |i: usize| map.pos.get(i).copied().unwrap_or((0.0, 0.0));
    // edges (declared `related_skills` + lexical memory links, from the gateway graph)
    for &(a, b) in &g.edges {
        if a >= g.nodes.len()
            || b >= g.nodes.len()
            || !visible(&g.nodes[a])
            || !visible(&g.nodes[b])
        {
            continue;
        }
        let (pa, pb) = (pos_of(a), pos_of(b));
        let on = map.sel == Some(a) || map.sel == Some(b);
        let col = if on {
            Color32::from_rgba_unmultiplied(0xe8, 0xc8, 0xff, 210)
        } else if g.nodes[a].kind == Kind::Memory || g.nodes[b].kind == Kind::Memory {
            Color32::from_rgba_unmultiplied(0x6f, 0xd8, 0xc8, 90)
        } else {
            Color32::from_rgba_unmultiplied(0xb3, 0x8c, 0xff, 110)
        };
        painter.line_segment(
            [to_screen(pa.0, pa.1), to_screen(pb.0, pb.1)],
            Stroke::new(if on { 1.8 } else { 1.0 }, col),
        );
    }
    // agents hang off the hub: they are in this profile's roster, not linked by skill edges
    for (i, n) in g.nodes.iter().enumerate() {
        if n.kind == Kind::Agent && visible(n) {
            let (x, y) = pos_of(i);
            painter.line_segment(
                [center, to_screen(x, y)],
                Stroke::new(1.0, Color32::from_rgba_unmultiplied(0x9a, 0x92, 0xa8, 70)),
            );
        }
    }
    let hover = resp.hover_pos().filter(|q| rect.contains(*q));
    let mut hit: Option<usize> = None;
    if let Some(q) = hover {
        let mut best = f32::INFINITY;
        for (i, n) in g.nodes.iter().enumerate() {
            if !visible(n) {
                continue;
            }
            let (x, y) = pos_of(i);
            let sp = to_screen(x, y);
            let d = sp.distance(q);
            if d <= ct_node_r(n.kind, wide) + 7.0 && d < best {
                best = d;
                hit = Some(i);
            }
        }
    }
    for (i, n) in g.nodes.iter().enumerate() {
        if !visible(n) {
            continue;
        }
        let (x, y) = pos_of(i);
        let sp = to_screen(x, y);
        if !rect.expand(40.0).contains(sp) {
            continue;
        }
        let sel = map.sel == Some(i);
        let hov = hit == Some(i);
        let r = ct_node_r(n.kind, wide) + if hov || sel { 2.0 } else { 0.0 };
        match n.kind {
            Kind::Agent => {
                paint_avatar(&painter, sp, r, &n.label);
                if sel || hov {
                    painter.circle_stroke(sp, r + 4.0, Stroke::new(1.6, Color32::WHITE));
                }
            }
            Kind::Skill => {
                let col = ct_cat_color(&n.category);
                painter.circle_filled(sp, r, col);
                if n.pinned {
                    painter.circle_stroke(sp, r + 2.5, Stroke::new(1.2, col));
                }
                if sel || hov {
                    painter.circle_stroke(sp, r + 4.0, Stroke::new(1.6, Color32::WHITE));
                }
            }
            Kind::Memory => {
                let col = Color32::from_rgb(0x4f, 0xc3, 0xb0);
                let pts = vec![
                    sp + egui::vec2(0.0, -r),
                    sp + egui::vec2(r, 0.0),
                    sp + egui::vec2(0.0, r),
                    sp + egui::vec2(-r, 0.0),
                ];
                painter.add(egui::Shape::convex_polygon(pts, col, Stroke::NONE));
                if sel || hov {
                    painter.circle_stroke(sp, r + 4.0, Stroke::new(1.6, Color32::WHITE));
                }
            }
        }
        if n.kind == Kind::Agent || sel || hov || map.zoom >= 1.7 {
            let fam = if n.kind == Kind::Agent {
                bold()
            } else {
                FontFamily::Proportional
            };
            let dy = r + if n.kind == Kind::Agent { 10.0 } else { 8.0 };
            painter.text(
                sp + egui::vec2(0.0, dy),
                Align2::CENTER_CENTER,
                ct_trunc(&n.label, 22),
                FontId::new(if wide { 11.0 } else { 10.0 }, fam),
                if n.kind == Kind::Agent { p.head } else { p.sub },
            );
        }
    }
    painter.text(
        egui::pos2(center.x, center.y - 1.06 * scale - 4.0),
        Align2::CENTER_BOTTOM,
        "older",
        FontId::new(10.0, FontFamily::Proportional),
        p.sub,
    );
    painter.text(
        egui::pos2(center.x, center.y - 0.42 * scale + 2.0),
        Align2::CENTER_TOP,
        "recent",
        FontId::new(10.0, FontFamily::Proportional),
        p.sub,
    );
    if resp.clicked() {
        map.sel = hit;
    }
    if let Some(i) = hit {
        if let Some(n) = g.nodes.get(i) {
            resp.clone()
                .on_hover_text(format!("{} · {}", n.label, ct_kind_label(n.kind)));
        }
    }
}

fn ct_detail_ui(ui: &mut egui::Ui, p: &Pal, wide: bool, d: &Detail) {
    egui::Frame::new()
        .fill(p.card)
        .corner_radius(if wide { 12 } else { 18 })
        .stroke(Stroke::new(1.0, p.border))
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(&d.label)
                            .font(FontId::new(if wide { 18.0 } else { 20.0 }, bold()))
                            .color(p.head),
                    )
                    .wrap(),
                );
                ui.label(RichText::new(ct_kind_label(d.kind)).color(p.sub).size(12.0));
            });
            for l in &d.lines {
                ui.add(
                    egui::Label::new(RichText::new(l).color(p.text).size(13.0))
                        .wrap()
                        .selectable(true),
                );
            }
            if !d.neighbors.is_empty() {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!("Linked to ({}):", d.neighbors.len()))
                        .color(p.sub)
                        .size(12.0),
                );
                ui.add(
                    egui::Label::new(
                        RichText::new(d.neighbors.join(", "))
                            .color(p.sub)
                            .size(12.5),
                    )
                    .wrap(),
                );
            }
        });
}

// ── import list / preview (free fns so the page scroll closure stays simple) ───────────────

#[allow(clippy::too_many_arguments)]
fn ct_foreign_list(
    ui: &mut egui::Ui,
    p: &Pal,
    wide: bool,
    rows: &[ForeignRow],
    loading: bool,
    loading_more: bool,
    err: Option<&str>,
    next: Option<u64>,
    unreadable: u64,
    selected: Option<&str>,
    host: &str,
) -> Option<ListAct> {
    let mut act = None;
    if !host.is_empty() {
        ui.label(
            RichText::new(format!("Reading from {host}"))
                .color(p.sub)
                .size(12.0),
        );
    }
    if let Some(e) = err {
        ui.label(
            RichText::new(format!("Failed: {e}"))
                .color(p.bad)
                .size(12.5),
        );
    }
    if loading && rows.is_empty() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(
                RichText::new("Scanning other agents' chats…")
                    .color(p.sub)
                    .size(13.0),
            );
        });
    }
    if !loading && rows.is_empty() && err.is_none() {
        ui.label(
            RichText::new("No Claude Code or Codex chats found on this computer.")
                .color(p.sub)
                .size(13.0),
        );
    }
    let mut last_day = String::new();
    for r in rows {
        let day = ct_day(r.mtime);
        if day != last_day && !day.is_empty() {
            ui.label(RichText::new(&day).color(p.sub).size(11.0));
            last_day = day;
        }
        let sel = selected == Some(r.id.as_str());
        let bg = if sel {
            if wide {
                D_ACTIVE
            } else {
                Color32::from_gray(34)
            }
        } else {
            p.card
        };
        let label = if r.label.is_empty() {
            r.source.clone()
        } else {
            r.label.clone()
        };
        let resp = egui::Frame::new()
            .fill(bg)
            .corner_radius(10)
            .stroke(Stroke::new(1.0, if sel { p.accent } else { p.border }))
            .inner_margin(10)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(label).color(p.sub).size(12.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{} messages", r.turns))
                                .color(p.sub)
                                .size(12.0),
                        );
                    });
                });
                ui.add(
                    egui::Label::new(
                        RichText::new(&r.title)
                            .color(p.head)
                            .font(FontId::new(if wide { 15.0 } else { 17.0 }, bold())),
                    )
                    .wrap(),
                );
                let sub = if r.cwd.is_empty() {
                    r.excerpt.replace('\n', " ")
                } else {
                    r.cwd.clone()
                };
                if !sub.is_empty() {
                    ui.add(
                        egui::Label::new(
                            RichText::new(ct_trunc(&sub, 120)).color(p.sub).size(12.0),
                        )
                        .wrap(),
                    );
                }
            });
        if resp.response.interact(Sense::click()).clicked() {
            act = Some(ListAct::Pick(r.id.clone()));
        }
        ui.add_space(4.0);
    }
    if unreadable > 0 {
        ui.label(
            RichText::new(format!(
                "{unreadable} chat(s) could not be read and were skipped."
            ))
            .color(p.sub)
            .size(12.0),
        );
    }
    if next.is_some()
        && ui
            .add_enabled(
                !loading,
                egui::Button::new(if loading_more {
                    "Loading more…"
                } else {
                    "More"
                })
                .min_size(egui::vec2(0.0, ct_tap(wide))),
            )
            .clicked()
    {
        act = Some(ListAct::More);
    }
    act
}

#[allow(clippy::too_many_arguments)]
fn ct_preview_ui(
    ui: &mut egui::Ui,
    p: &Pal,
    wide: bool,
    row: &ForeignRow,
    prev: Option<&Preview>,
    err: Option<&str>,
    pending: bool,
    importing: bool,
    import_err: Option<&str>,
    imported: Option<&str>,
    touch: f32,
) -> Option<PrevAct> {
    let mut act = None;
    if !wide
        && ui
            .add(egui::Button::new("‹ Back to list").min_size(egui::vec2(0.0, touch)))
            .clicked()
    {
        act = Some(PrevAct::Back);
    }
    if !wide {
        ui.add_space(4.0);
    }
    ui.add(
        egui::Label::new(
            RichText::new(&row.title)
                .color(p.head)
                .font(FontId::new(if wide { 20.0 } else { 21.0 }, bold())),
        )
        .wrap(),
    );
    ui.label(
        RichText::new(format!("{} · {} messages", row.label, row.turns))
            .color(p.sub)
            .size(13.0),
    );
    let cwd = prev
        .map(|x| x.cwd.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| row.cwd.clone());
    if !cwd.is_empty() {
        ui.add(
            egui::Label::new(
                RichText::new(format!("Folder: {cwd}"))
                    .color(p.sub)
                    .size(12.0),
            )
            .wrap(),
        );
    }
    if let Some(e) = err {
        ui.label(
            RichText::new(format!("Failed: {e}"))
                .color(p.bad)
                .size(12.5),
        );
        if ui
            .add(egui::Button::new("Retry").min_size(egui::vec2(0.0, touch)))
            .clicked()
        {
            act = Some(PrevAct::Retry);
        }
    }
    if pending {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("Loading preview…").color(p.sub).size(13.0));
        });
    }
    if let Some(pv) = prev {
        if pv.truncated {
            ui.label(
                RichText::new(format!(
                    "Preview limited — {} messages total, last 40 (capped) shown.",
                    pv.total
                ))
                .color(p.sub)
                .size(12.0),
            );
        }
        for m in &pv.messages {
            let who = if m.role == "user" {
                "You"
            } else {
                row.label.as_str()
            };
            ui.add_space(4.0);
            ui.label(
                RichText::new(who)
                    .color(p.sub)
                    .font(FontId::new(12.0, bold())),
            );
            ui.add(
                egui::Label::new(
                    RichText::new(ct_trunc(&m.content, 4000))
                        .color(p.text)
                        .size(if wide { 14.0 } else { 15.0 }),
                )
                .wrap()
                .selectable(true),
            );
        }
        ui.add_space(6.0);
        egui::Frame::new().fill(p.bg).corner_radius(8).inner_margin(8).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let note = if !pv.already.is_empty() {
                format!("Already imported as {} — opalphang continues that snapshot; the source file is left untouched.", pv.already)
            } else {
                "Copies this conversation into Hermes. The source tool's history is left untouched.".to_string()
            };
            ui.add(egui::Label::new(RichText::new(note).color(p.sub).size(12.0)).wrap());
            let label = if importing { "Importing…" } else if !pv.already.is_empty() { "Open imported chat" } else { "Continue in Hermes" };
            if ui.add_enabled(!importing, egui::Button::new(RichText::new(label).color(Color32::WHITE)).fill(p.accent).corner_radius(8).min_size(egui::vec2(0.0, touch))).clicked() {
                act = Some(PrevAct::Import);
            }
        });
    }
    if let Some(e) = import_err {
        ui.label(
            RichText::new(format!("Failed: {e}"))
                .color(p.bad)
                .size(12.5),
        );
    }
    if let Some(m) = imported {
        ui.label(RichText::new(m).color(p.sub).size(12.0));
    }
    act
}

// ── HermesApp: loading + polling ───────────────────────────────────────────────────────────

impl HermesApp {
    fn ct_req(&self, method: &'static str, path: String, body: Option<Value>, secs: u64) -> Answer {
        let (tx, rx) = channel();
        let (base, token, ctx) = (
            self.settings.base_url.clone(),
            self.settings.token.trim().to_string(),
            self.ctx.clone(),
        );
        std::thread::spawn(move || {
            let _ = tx.send(ct_call(&base, &token, method, &path, body, secs));
            ctx.request_repaint();
        });
        rx
    }

    fn center_load_agents(&mut self) {
        if self.center.agents_rx.is_some() {
            return;
        }
        if let Some(c) = &self.client {
            self.center.agents_rx =
                Some(c.call("profiles.list", json!({"include_sessions": false})));
        }
    }

    fn center_load_status(&mut self) {
        if self.center.status_rx.is_none() {
            self.center.status_rx = Some(self.ct_req("GET", "/api/status".into(), None, 15));
        }
    }

    fn center_reload_status(&mut self) {
        self.center.status_rx = Some(self.ct_req("GET", "/api/status".into(), None, 15));
    }

    fn center_load_estop(&mut self) {
        if self.center.estop_rx.is_some() {
            return;
        }
        if let Some(c) = &self.client {
            self.center.estop_rx = Some((
                c.call("cli.exec", json!({"argv": ["status"], "timeout": 30})),
                0,
            ));
        }
    }

    /// The cheap live half (health, sessions, agents, pause state): re-asked every 5 s on the CC tab.
    fn center_load_live(&mut self) {
        self.center_load_status();
        if self.center.sessions_rx.is_none() {
            if let Some(c) = &self.client {
                self.center.sessions_rx = Some(c.call("session.list", json!({"limit": 200})));
            }
        }
        self.center_load_agents();
        self.center_load_estop();
    }

    fn center_load_usage(&mut self) {
        if self.center.usage_rx.is_some() {
            return;
        }
        let days = self.center.days();
        self.center.usage_rx =
            Some(self.ct_req("GET", format!("/api/analytics/usage?days={days}"), None, 60));
    }

    fn center_load_insights(&mut self) {
        if self.center.insights_rx.is_some() || self.center.insights.is_some() {
            return;
        }
        if let Some(c) = &self.client {
            self.center.insights_rx =
                Some(c.call("cli.exec", json!({"argv": ["insights"], "timeout": 60})));
        }
    }

    fn center_load_curator(&mut self) {
        if self.center.curator_rx.is_some() {
            return;
        }
        self.center.curator_rx = Some(self.ct_req("GET", "/api/curator".into(), None, 15));
    }

    fn center_load_logs(&mut self) {
        if self.center.logs_rx.is_some() {
            return;
        }
        let path = ct_logs_path(
            self.center.logs_file,
            self.center.logs_level,
            &self.center.logs_q,
        );
        self.center.logs_rx = Some(self.ct_req("GET", path, None, 20));
    }

    fn center_load_graph(&mut self) {
        if self.center.graph_rx.is_some() {
            return;
        }
        if self.client.is_none() && self.settings.token.trim().is_empty() {
            self.center.graph_err = Some("not configured".into());
            self.center.graph_loaded = true;
            return;
        }
        self.center.graph_rx = Some(self.ct_req("GET", "/api/learning/graph".into(), None, 60));
    }

    fn center_load_foreign(&mut self, offset: u64, more: bool) {
        if self.center.foreign_rx.is_some() {
            return;
        }
        let src = self
            .center
            .src
            .param()
            .map(|s| Value::String(s.to_string()))
            .unwrap_or(Value::Null);
        let Some(c) = self.client.as_ref() else {
            if !more {
                self.center.foreign.clear();
                self.center.foreign_err = Some("not connected".into());
                self.center.foreign_loaded = true;
            }
            return;
        };
        let rx = c.call(
            "session.foreign.list",
            json!({"source": src, "offset": offset, "limit": 25}),
        );
        self.center.foreign_rx = Some(rx);
        self.center.foreign_loading_more = more;
        if !more {
            self.center.foreign_err = None;
        }
    }

    fn center_load_preview(&mut self, id: &str) {
        self.center.preview_rx = None;
        match self.client.as_ref() {
            Some(c) => {
                let rx = c.call("session.foreign.preview", json!({"id": id}));
                self.center.preview_rx = Some(rx);
            }
            None => self.center.preview_err = Some("not connected".into()),
        }
    }

    /// Mutation: copies the foreign chat into Hermes. Only called on an explicit button press.
    fn center_import(&mut self, id: &str) {
        if self.center.importing {
            return;
        }
        match self.client.as_ref() {
            Some(c) => {
                let rx = c.call("session.foreign.import", json!({"id": id}));
                self.center.import_rx = Some(rx);
                self.center.importing = true;
                self.center.import_err = None;
            }
            None => self.center.import_err = Some("not connected".into()),
        }
    }

    /// Mutation: global emergency stop via `hermes pause [--reason R]`. Button only.
    fn center_pause_all(&mut self) {
        if self.center.estop_rx.is_some() {
            return;
        }
        let reason = self.center.reason.trim().to_string();
        let argv: Vec<String> = if reason.is_empty() {
            vec!["pause".into()]
        } else {
            vec!["pause".into(), "--reason".into(), reason]
        };
        if let Some(c) = &self.client {
            let rx = c.call("cli.exec", json!({"argv": argv, "timeout": 60}));
            self.center.estop_rx = Some((rx, 1));
        }
    }

    /// Mutation: `hermes resume`. Button only.
    fn center_resume_all(&mut self) {
        if self.center.estop_rx.is_some() {
            return;
        }
        if let Some(c) = &self.client {
            let rx = c.call("cli.exec", json!({"argv": ["resume"], "timeout": 60}));
            self.center.estop_rx = Some((rx, 2));
        }
    }

    /// Mutation: PUT /api/curator/paused. Button only.
    fn center_curator_pause(&mut self, paused: bool) {
        if self.center.cur_rx.is_some() {
            return;
        }
        self.center.cur_rx = Some((
            self.ct_req(
                "PUT",
                "/api/curator/paused".into(),
                Some(json!({"paused": paused})),
                20,
            ),
            1,
        ));
    }

    /// Mutation: POST /api/curator/run (spawns a background action). Button only.
    fn center_curator_run(&mut self) {
        if self.center.cur_rx.is_some() {
            return;
        }
        self.center.cur_rx = Some((
            self.ct_req("POST", "/api/curator/run".into(), Some(json!({})), 30),
            3,
        ));
    }

    fn center_action_status(&mut self) {
        let name = self.center.action_name.clone();
        if name.is_empty() || self.center.action_rx.is_some() {
            return;
        }
        self.center.action_rx = Some(self.ct_req(
            "GET",
            format!("/api/actions/{}/status?lines=40", ct_enc(&name)),
            None,
            20,
        ));
    }

    fn center_refresh_all(&mut self) {
        self.center_reload_status();
        self.center_load_live();
        self.center_load_usage();
        self.center_load_curator();
        if self.center.show_insights {
            self.center.insights = None;
            self.center.insights_err = None;
            self.center_load_insights();
        }
        self.center.last_live = Some(Instant::now());
    }

    /// Called each time the user navigates to this screen.
    pub(crate) fn center_open(&mut self) {
        self.center.cc_started = true;
        self.center.last_live = Some(Instant::now());
        self.center_load_live();
        self.center_load_usage();
        self.center_load_curator();
        if self.center.show_insights {
            self.center_load_insights();
        }
        match self.center.tab {
            Tab::Cc => {}
            Tab::Star => {
                self.center_load_agents();
                if !self.center.graph_loaded {
                    self.center_load_graph();
                }
            }
            Tab::Import => {
                if !self.center.foreign_loaded {
                    self.center_load_foreign(0, false);
                }
            }
        }
    }

    fn center_tab_open(&mut self) {
        match self.center.tab {
            Tab::Cc => {
                if !self.center.cc_started {
                    self.center.cc_started = true;
                    self.center.last_live = Some(Instant::now());
                    self.center_load_live();
                    self.center_load_usage();
                    self.center_load_curator();
                }
            }
            Tab::Star => {
                self.center_load_agents();
                if !self.center.graph_loaded {
                    self.center_load_graph();
                }
            }
            Tab::Import => {
                if !self.center.foreign_loaded && self.center.foreign_rx.is_none() {
                    self.center_load_foreign(0, false);
                }
            }
        }
    }

    fn center_poll(&mut self) {
        if let Some(r) = ct_take(&mut self.center.status_rx) {
            match r {
                Ok(v) => {
                    self.center.status = Some(ct_parse_status(&v));
                    self.center.status_err = None;
                }
                Err(e) => self.center.status_err = Some(e),
            }
        }
        if let Some(r) = ct_take(&mut self.center.sessions_rx) {
            match r {
                Ok(v) => {
                    self.center.sessions = ct_parse_sessions(&v);
                    self.center.sessions_err = None;
                }
                Err(e) => self.center.sessions_err = Some(e),
            }
        }
        if let Some(r) = ct_take(&mut self.center.agents_rx) {
            match r {
                Ok(v) => {
                    self.center.agents = ct_parse_agents(&v);
                    self.center.agents_err = None;
                }
                Err(e) => self.center.agents_err = Some(e),
            }
        }
        if let Some(r) = ct_take(&mut self.center.usage_rx) {
            match r {
                Ok(v) => {
                    self.center.usage = Some(ct_parse_usage(&v));
                    self.center.usage_err = None;
                }
                Err(e) => self.center.usage_err = Some(e),
            }
        }
        if let Some(r) = ct_take(&mut self.center.insights_rx) {
            match r {
                Ok(v) => {
                    if v["blocked"].as_bool() == Some(true) {
                        self.center.insights_err =
                            Some(format!("blocked by the gateway: {}", ct_s(&v, "hint")));
                    } else {
                        let code = v["code"].as_i64().unwrap_or(0);
                        self.center.insights = Some(ct_s(&v, "output"));
                        self.center.insights_err = if code != 0 {
                            Some(format!("hermes insights exited {code}"))
                        } else {
                            None
                        };
                    }
                }
                Err(e) => self.center.insights_err = Some(e),
            }
        }
        if let Some(r) = ct_take(&mut self.center.logs_rx) {
            match r {
                Ok(v) => {
                    self.center.logs = v["lines"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|l| l.as_str())
                                .map(|l| l.trim_end().to_string())
                                .collect()
                        })
                        .unwrap_or_default();
                    self.center.logs_err = None;
                }
                Err(e) => self.center.logs_err = Some(e),
            }
        }
        if let Some(r) = ct_take(&mut self.center.curator_rx) {
            match r {
                Ok(v) => {
                    self.center.curator = Some(ct_parse_curator(&v));
                    self.center.curator_err = None;
                }
                Err(e) => self.center.curator_err = Some(e),
            }
        }
        if let Some((r, kind)) = ct_take_tagged(&mut self.center.cur_rx) {
            match r {
                Ok(v) => {
                    if kind == 3 {
                        let name = ct_s(&v, "name");
                        let pid = ct_s(&v, "pid");
                        self.center.action_name = name.clone();
                        self.center.action_txt = if name.is_empty() {
                            "Curator run started.".into()
                        } else {
                            format!(
                                "Started {name} (pid {pid}) — Check run status to see its output."
                            )
                        };
                    } else {
                        self.center.action_txt.clear();
                    }
                    self.center.curator_rx = None;
                    self.center_load_curator();
                }
                Err(e) => self.status = format!("Failed: {e}"),
            }
        }
        if let Some(r) = ct_take(&mut self.center.action_rx) {
            match r {
                Ok(v) => self.center.action_txt = ct_action_text(&v),
                Err(e) => self.center.action_txt = format!("Failed: {e}"),
            }
        }
        if let Some((r, kind)) = ct_take_tagged(&mut self.center.estop_rx) {
            match r {
                Ok(v) => {
                    if kind == 0 {
                        if v["blocked"].as_bool() == Some(true) {
                            self.center.estop = Estop::Unknown;
                            self.center.estop_line = ct_s(&v, "hint");
                        } else if v["code"].as_i64().unwrap_or(0) != 0 {
                            self.center.estop = Estop::Unknown;
                            self.center.estop_line = commands::render_reply(&v)
                                .lines()
                                .last()
                                .unwrap_or("hermes status failed")
                                .to_string();
                        } else {
                            let (e, line) = ct_estop_from_status(&ct_s(&v, "output"));
                            self.center.estop = e;
                            self.center.estop_line = line;
                        }
                    } else {
                        if v["blocked"].as_bool() == Some(true) {
                            self.status = format!("Failed: {}", ct_s(&v, "hint"));
                        } else if v["code"].as_i64().unwrap_or(0) != 0 {
                            let text = commands::render_reply(&v);
                            self.status = format!(
                                "Failed: {}",
                                text.lines().last().unwrap_or("pause/resume failed")
                            );
                        } else {
                            self.status = if kind == 1 {
                                "Paused all new work.".into()
                            } else {
                                "Resumed all new work.".into()
                            };
                        }
                        self.center.confirm_pause = false;
                        self.center_load_estop();
                    }
                }
                Err(e) => {
                    self.status = format!("Failed: {e}");
                    self.center.confirm_pause = false;
                }
            }
        }
        if let Some(r) = ct_take(&mut self.center.preview_rx) {
            match r {
                Ok(v) => {
                    self.center.preview = Some(ct_parse_preview(&v));
                    self.center.preview_err = None;
                }
                Err(e) => {
                    self.center.preview = None;
                    self.center.preview_err = Some(e);
                }
            }
        }
        if let Some(r) = ct_take(&mut self.center.import_rx) {
            self.center.importing = false;
            match r {
                Ok(v) => {
                    let sid = ct_s(&v, "session_id");
                    if sid.is_empty() {
                        self.center.import_err = Some("the gateway returned no session id".into());
                    } else {
                        let already = v["already_imported"].as_bool().unwrap_or(false);
                        let title = self
                            .center
                            .fsel
                            .as_ref()
                            .and_then(|id| self.center.foreign.iter().find(|f| &f.id == id))
                            .map(|f| f.title.clone())
                            .unwrap_or_default();
                        self.center.import_err = None;
                        self.center.imported_msg = Some(format!(
                            "{} {sid}",
                            if already {
                                "Opened already-imported chat"
                            } else {
                                "Imported as"
                            }
                        ));
                        // Same as the official view: open the imported chat after the import lands.
                        let row = SessionRow {
                            id: sid,
                            title: if title.is_empty() {
                                "Imported chat".into()
                            } else {
                                title
                            },
                            preview: String::new(),
                            count: 0,
                            profile: String::new(),
                            last_active: 0.0,
                        };
                        self.resume(&row);
                    }
                }
                Err(e) => self.center.import_err = Some(e),
            }
        }
        if let Some(r) = ct_take(&mut self.center.foreign_rx) {
            self.center.foreign_loading_more = false;
            match r {
                Ok(v) => {
                    self.center.foreign.extend(ct_parse_foreign(&v));
                    self.center.foreign_next = v["next_offset"].as_u64();
                    let host = ct_s(&v, "host");
                    if !host.is_empty() {
                        self.center.foreign_host = host;
                    }
                    self.center.foreign_unreadable += v["unreadable"].as_u64().unwrap_or(0);
                    self.center.foreign_err = None;
                    self.center.foreign_loaded = true;
                }
                Err(e) => {
                    self.center.foreign_err = Some(e);
                    self.center.foreign_loaded = true;
                }
            }
        }
        if let Some(r) = ct_take(&mut self.center.graph_rx) {
            self.center.graph_loaded = true;
            match r {
                Ok(v) => {
                    let g = ct_parse_graph(&v, &self.center.agents);
                    self.center.map.pos = ct_layout_graph(&g.nodes, &g.edges);
                    self.center.map.sel = None;
                    self.center.graph = g;
                    self.center.graph_err = None;
                }
                Err(e) => self.center.graph_err = Some(e),
            }
        }
        if let Some(r) = ct_take(&mut self.center.mig_rx) {
            match r {
                Ok(v) => {
                    if v["blocked"].as_bool() == Some(true) {
                        self.center.mig_out =
                            format!("Blocked by the gateway.\n{}", ct_s(&v, "hint"));
                        self.center.mig_err = Some("blocked".into());
                    } else {
                        let code = v["code"].as_i64().unwrap_or(0);
                        self.center.mig_out = ct_s(&v, "output");
                        self.center.mig_err = if code != 0 {
                            Some(format!("exit {code}"))
                        } else {
                            None
                        };
                    }
                }
                Err(e) => self.center.mig_err = Some(e),
            }
        }
    }

    fn center_tick(&mut self) {
        let now = Instant::now();
        let due = self
            .center
            .last_live
            .map(|t| now.duration_since(t) >= Duration::from_secs(5))
            .unwrap_or(true);
        let idle = self.center.status_rx.is_none()
            && self.center.sessions_rx.is_none()
            && self.center.agents_rx.is_none()
            && self.center.estop_rx.is_none();
        if due && idle {
            self.center.last_live = Some(now);
            self.center_load_live();
        }
    }
}

// ── HermesApp: screen entry + tabs ─────────────────────────────────────────────────────────

impl HermesApp {
    pub(crate) fn center_ui(&mut self, ui: &mut egui::Ui) {
        self.center_poll();
        if self.header(ui, "Command center") {
            return;
        }
        let wide = self.wide;
        let p = ct_pal(wide);
        if self.center.tab == Tab::Cc && self.center.cc_started {
            self.center_tick();
            ui.ctx().request_repaint_after(Duration::from_millis(1000));
        }
        ui.horizontal_wrapped(|ui| {
            for (t, label) in [
                (Tab::Cc, "Command center"),
                (Tab::Star, "Starmap"),
                (Tab::Import, "Session import"),
            ] {
                let sel = self.center.tab == t;
                let b = egui::Button::new(
                    RichText::new(label)
                        .color(if sel { Color32::WHITE } else { p.sub })
                        .font(FontId::new(
                            if wide { 15.5 } else { 16.5 },
                            if sel {
                                bold()
                            } else {
                                FontFamily::Proportional
                            },
                        )),
                )
                .fill(if sel { p.accent } else { p.card })
                .corner_radius(10)
                .min_size(egui::vec2(0.0, ct_tap(wide)));
                if ui.add(b).clicked() && !sel {
                    self.center.tab = t;
                    self.center_tab_open();
                }
            }
        });
        ui.add_space(6.0);
        self.status_line(ui);
        match self.center.tab {
            Tab::Cc => self.ct_cc_ui(ui),
            Tab::Star => self.ct_star_ui(ui),
            Tab::Import => self.ct_import_ui(ui),
        }
    }
}

// ── command center tab ─────────────────────────────────────────────────────────────────────

impl HermesApp {
    fn ct_cc_ui(&mut self, ui: &mut egui::Ui) {
        let wide = self.wide;
        let p = ct_pal(wide);
        let touch = ct_tap(wide);
        let mut refresh = false;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    self.client.is_some(),
                    egui::Button::new("Refresh").min_size(egui::vec2(0.0, touch)),
                )
                .clicked()
            {
                refresh = true;
            }
            ui.label(
                RichText::new(
                    "Live: gateway health, sessions, agents and pause state refresh every 5 s.",
                )
                .color(p.sub)
                .size(11.5),
            );
        });
        if refresh {
            self.center_refresh_all();
        }
        ui.add_space(4.0);
        let width = if wide {
            ui.available_width().min(860.0)
        } else {
            ui.available_width()
        };
        ui.allocate_ui_with_layout(
            egui::vec2(width, ui.available_height()),
            Layout::top_down(Align::Min),
            |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        self.ct_cc_health(ui, &p, wide);
                        self.ct_cc_estop(ui, &p, wide);
                        self.ct_cc_agents(ui, &p, wide);
                        self.ct_cc_sessions(ui, &p, wide);
                        self.ct_cc_usage(ui, &p, wide);
                        self.ct_cc_curator(ui, &p, wide);
                        self.ct_cc_logs(ui, &p, wide);
                        ui.add_space(40.0);
                    });
            },
        );
    }

    fn ct_cc_health(&mut self, ui: &mut egui::Ui, p: &Pal, wide: bool) {
        let touch = ct_tap(wide);
        let st = self.center.status.clone();
        let err = self.center.status_err.clone();
        let mut retry = false;
        ct_card(ui, p, wide, "Gateway health", |ui| {
            if let Some(st) = &st {
                let (dot, word) = if st.running {
                    (p.ok, "Gateway running")
                } else {
                    (p.bad, "Gateway stopped")
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new("●").color(dot).size(15.0));
                    ui.label(
                        RichText::new(word)
                            .font(FontId::new(if wide { 16.0 } else { 18.0 }, bold()))
                            .color(p.head),
                    );
                });
                let mut line = format!(
                    "Hermes {} · {} active session{} · {} active agent{}",
                    if st.version.is_empty() {
                        "version unknown"
                    } else {
                        st.version.as_str()
                    },
                    st.active_sessions,
                    if st.active_sessions == 1 { "" } else { "s" },
                    st.active_agents,
                    if st.active_agents == 1 { "" } else { "s" },
                );
                if !st.state.is_empty() {
                    line.push_str(&format!(" · {}", st.state));
                }
                ui.add(egui::Label::new(RichText::new(line).color(p.sub).size(13.0)).wrap());
                if st.busy {
                    ui.label(
                        RichText::new("Busy: an agent turn is running.")
                            .color(p.warn)
                            .size(12.5),
                    );
                }
                if let Some(s) = st.stale {
                    if s > 0.0 {
                        ui.label(
                            RichText::new(format!(
                                "Heartbeat stale for {}s — housekeeping may be wedged.",
                                s.round() as i64
                            ))
                            .color(p.warn)
                            .size(12.5),
                        );
                    }
                }
                if !st.exit_reason.is_empty() {
                    ui.label(
                        RichText::new(format!("Last exit: {}", st.exit_reason))
                            .color(p.warn)
                            .size(12.5),
                    );
                }
                if !st.release.is_empty() {
                    ui.label(
                        RichText::new(format!("Released {}", st.release))
                            .color(p.sub)
                            .size(11.5),
                    );
                }
            } else if let Some(e) = &err {
                ui.label(
                    RichText::new(format!("Failed: {e}"))
                        .color(p.bad)
                        .size(12.5),
                );
                if ui
                    .add(egui::Button::new("Retry").min_size(egui::vec2(0.0, touch)))
                    .clicked()
                {
                    retry = true;
                }
            } else {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        RichText::new("Loading gateway health…")
                            .color(p.sub)
                            .size(13.0),
                    );
                });
            }
            if st.is_some() {
                if let Some(e) = &err {
                    ui.label(
                        RichText::new(format!("Last refresh failed: {e}"))
                            .color(p.bad)
                            .size(12.0),
                    );
                }
            }
        });
        if retry {
            self.center_reload_status();
        }
    }

    fn ct_cc_estop(&mut self, ui: &mut egui::Ui, p: &Pal, wide: bool) {
        let touch = ct_tap(wide);
        let busy = self.center.estop_rx.is_some();
        let mut ask = false;
        let mut cancel = false;
        let mut pause = false;
        let mut resume = false;
        ct_card(ui, p, wide, "Pause / resume (emergency stop)", |ui| {
            match self.center.estop {
                Estop::Unknown => {
                    ui.label(
                        RichText::new(if busy {
                            "Checking pause state…"
                        } else {
                            "Emergency stop state unknown — hermes status could not be read."
                        })
                        .color(p.sub)
                        .size(13.0),
                    );
                    if !self.center.estop_line.is_empty() {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&self.center.estop_line)
                                    .color(p.bad)
                                    .size(12.0),
                            )
                            .wrap(),
                        );
                    }
                }
                Estop::Running => {
                    ui.label(
                        RichText::new("Off. New work runs normally.")
                            .color(p.sub)
                            .size(13.0),
                    );
                    if self.center.confirm_pause {
                        ui.add(egui::Label::new(RichText::new("Pause cron, kanban dispatch and new chat turns on every surface? Running work finishes.").color(p.warn).size(13.0)).wrap());
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .add_enabled(
                                    !busy,
                                    egui::Button::new("Confirm pause")
                                        .fill(p.warn)
                                        .corner_radius(8)
                                        .min_size(egui::vec2(0.0, touch)),
                                )
                                .clicked()
                            {
                                pause = true;
                            }
                            if ui
                                .add(egui::Button::new("Cancel").min_size(egui::vec2(0.0, touch)))
                                .clicked()
                            {
                                cancel = true;
                            }
                        });
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.center.reason)
                                    .hint_text("Reason (optional)")
                                    .desired_width(if wide { 220.0 } else { 150.0 }),
                            );
                            if ui
                                .add_enabled(
                                    !busy,
                                    egui::Button::new("Pause all new work")
                                        .min_size(egui::vec2(0.0, touch)),
                                )
                                .clicked()
                            {
                                ask = true;
                            }
                        });
                    }
                }
                Estop::Paused => {
                    if !self.center.estop_line.is_empty() {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&self.center.estop_line)
                                    .color(p.warn)
                                    .size(13.5),
                            )
                            .wrap(),
                        );
                    }
                    ui.label(
                        RichText::new(
                            "Cron, kanban and new chat turns are held. Running work finishes.",
                        )
                        .color(p.sub)
                        .size(13.0),
                    );
                    if ui
                        .add_enabled(
                            !busy,
                            egui::Button::new("Resume")
                                .fill(p.accent)
                                .corner_radius(8)
                                .min_size(egui::vec2(0.0, touch)),
                        )
                        .clicked()
                    {
                        resume = true;
                    }
                }
            }
            if busy {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Talking to hermes…").color(p.sub).size(12.0));
                });
            }
        });
        if ask {
            self.center.confirm_pause = true;
        }
        if cancel {
            self.center.confirm_pause = false;
        }
        if pause {
            self.center_pause_all();
        }
        if resume {
            self.center_resume_all();
        }
    }

    fn ct_cc_agents(&mut self, ui: &mut egui::Ui, p: &Pal, wide: bool) {
        let agents = self.center.agents.clone();
        let err = self.center.agents_err.clone();
        let pending = self.center.agents_rx.is_some();
        let mut open: Option<String> = None;
        ct_card(ui, p, wide, &format!("Agents ({})", agents.len()), |ui| {
            if let Some(e) = &err {
                ui.label(
                    RichText::new(format!("Refresh failed: {e}"))
                        .color(p.bad)
                        .size(12.0),
                );
            }
            if agents.is_empty() {
                ui.label(
                    RichText::new(if pending {
                        "Loading…"
                    } else {
                        "No agents yet — create one on the Agents page."
                    })
                    .color(p.sub)
                    .size(13.0),
                );
            }
            for a in &agents {
                let (r, painter) = ui.allocate_painter(
                    egui::vec2(ui.available_width(), if wide { 48.0 } else { 56.0 }),
                    Sense::click(),
                );
                if r.hovered() {
                    painter.rect_filled(r.rect, 8.0, p.bg);
                }
                let cy = r.rect.center().y;
                paint_avatar(
                    &painter,
                    egui::pos2(r.rect.left() + 20.0, cy),
                    15.0,
                    &a.name,
                );
                let x = r.rect.left() + 44.0;
                let w = (r.rect.width() - 52.0).max(40.0);
                let title = if a.display.is_empty() {
                    a.name.clone()
                } else {
                    a.display.clone()
                };
                let mut sub = if a.model.is_empty() {
                    "no model set".to_string()
                } else if a.provider.is_empty() {
                    a.model.clone()
                } else {
                    format!("{} · {}", a.model, a.provider)
                };
                if a.skill_count > 0 {
                    sub.push_str(&format!(" · {} skills", a.skill_count));
                }
                if a.is_default {
                    sub.push_str(" · default");
                }
                let tg = painter.layout_job(ct_line_job(
                    title,
                    if wide { 15.0 } else { 17.0 },
                    bold(),
                    p.head,
                    w,
                ));
                painter.galley(egui::pos2(x, cy - tg.size().y - 1.0), tg, p.head);
                let sg =
                    painter.layout_job(ct_line_job(sub, 12.0, FontFamily::Proportional, p.sub, w));
                painter.galley(egui::pos2(x, cy + 1.0), sg, p.sub);
                if r.clicked() {
                    open = Some(a.name.clone());
                }
            }
        });
        if let Some(name) = open {
            self.open_new_chat(Some(name));
        }
    }

    fn ct_cc_sessions(&mut self, ui: &mut egui::Ui, p: &Pal, wide: bool) {
        let mut rows = self.center.sessions.clone();
        rows.sort_by(|a, b| {
            b.running.cmp(&a.running).then(
                b.started_at
                    .partial_cmp(&a.started_at)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
        });
        let total = rows.len();
        let running = rows.iter().filter(|r| r.running).count();
        let err = self.center.sessions_err.clone();
        let pending = self.center.sessions_rx.is_some();
        let now = ct_now();
        let mut open: Option<SessionRow> = None;
        ct_card(
            ui,
            p,
            wide,
            &format!("Running sessions · {running} running / {total} total"),
            |ui| {
                if let Some(e) = &err {
                    ui.label(
                        RichText::new(format!("Refresh failed: {e}"))
                            .color(p.bad)
                            .size(12.0),
                    );
                }
                if rows.is_empty() {
                    ui.label(
                        RichText::new(if pending {
                            "Loading…"
                        } else {
                            "No sessions yet."
                        })
                        .color(p.sub)
                        .size(13.0),
                    );
                }
                for s in rows.iter().take(24) {
                    let title = ct_session_title(s);
                    let mut bits: Vec<String> = Vec::new();
                    if s.running {
                        bits.push("running".into());
                    }
                    if !s.source.is_empty() {
                        bits.push(s.source.clone());
                    }
                    if s.messages > 0 {
                        bits.push(format!("{} msgs", s.messages));
                    }
                    if !s.model.is_empty() {
                        bits.push(s.model.clone());
                    }
                    let rel = ct_rel(s.started_at, now);
                    if !rel.is_empty() {
                        bits.push(rel);
                    }
                    let sub = bits.join(" · ");
                    let (r, painter) = ui.allocate_painter(
                        egui::vec2(ui.available_width(), if wide { 48.0 } else { 56.0 }),
                        Sense::click(),
                    );
                    if r.hovered() {
                        painter.rect_filled(r.rect, 8.0, p.bg);
                    }
                    let cy = r.rect.center().y;
                    painter.text(
                        egui::pos2(r.rect.left() + 10.0, cy),
                        Align2::CENTER_CENTER,
                        "●",
                        FontId::new(11.0, FontFamily::Proportional),
                        if s.running { p.ok } else { p.sub },
                    );
                    let x = r.rect.left() + 26.0;
                    let w = (r.rect.width() - 34.0).max(40.0);
                    let fam = if s.running {
                        bold()
                    } else {
                        FontFamily::Proportional
                    };
                    let tg = painter.layout_job(ct_line_job(
                        title.clone(),
                        if wide { 14.5 } else { 16.0 },
                        fam,
                        p.head,
                        w,
                    ));
                    painter.galley(egui::pos2(x, cy - tg.size().y - 1.0), tg, p.head);
                    let sg = painter.layout_job(ct_line_job(
                        sub,
                        11.5,
                        FontFamily::Proportional,
                        p.sub,
                        w,
                    ));
                    painter.galley(egui::pos2(x, cy + 1.0), sg, p.sub);
                    if r.clicked() {
                        open = Some(SessionRow {
                            id: s.id.clone(),
                            title,
                            preview: String::new(),
                            count: s.messages,
                            profile: String::new(),
                            last_active: 0.0,
                        });
                    }
                }
                if rows.len() > 24 {
                    ui.label(
                        RichText::new(format!(
                            "+ {} more — newest 24 shown; open Chats to browse all.",
                            rows.len() - 24
                        ))
                        .color(p.sub)
                        .size(12.0),
                    );
                }
            },
        );
        if let Some(row) = open {
            self.resume(&row);
        }
    }

    fn ct_cc_usage(&mut self, ui: &mut egui::Ui, p: &Pal, wide: bool) {
        let touch = ct_tap(wide);
        let cur_days = self.center.days();
        let pending = self.center.usage_rx.is_some();
        let err = self.center.usage_err.clone();
        let usage = self.center.usage.clone();
        let show_ins = self.center.show_insights;
        let ins = self.center.insights.clone();
        let ins_err = self.center.insights_err.clone();
        let ins_pending = self.center.insights_rx.is_some();
        let mut new_days: Option<u32> = None;
        let mut retry = false;
        let mut toggle = false;
        ct_card(ui, p, wide, "Usage & cost", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Last").color(p.sub).size(12.0));
                for d in [7u32, 30, 90] {
                    let sel = cur_days == d;
                    let b = egui::Button::new(RichText::new(format!("{d} days")).color(if sel {
                        Color32::WHITE
                    } else {
                        p.sub
                    }))
                    .fill(if sel { p.accent } else { p.bg })
                    .corner_radius(8)
                    .min_size(egui::vec2(0.0, if wide { 28.0 } else { 40.0 }));
                    if ui.add(b).clicked() && !sel {
                        new_days = Some(d);
                    }
                }
            });
            if let Some(e) = &err {
                ui.label(
                    RichText::new(format!("Failed: {e}"))
                        .color(p.bad)
                        .size(12.5),
                );
            }
            match &usage {
                Some(u) => {
                    ui.add_space(2.0);
                    ui.horizontal_wrapped(|ui| {
                        ct_stat(ui, p, wide, "Sessions", &format!("{}", u.sessions));
                        ct_stat(
                            ui,
                            p,
                            wide,
                            "API calls",
                            &u.api_calls
                                .map(|n| ct_num(n as f64))
                                .unwrap_or_else(|| "—".into()),
                        );
                        ct_stat(
                            ui,
                            p,
                            wide,
                            "Tokens",
                            &format!(
                                "{} in / {} out",
                                ct_num(u.input.unwrap_or(0) as f64),
                                ct_num(u.output.unwrap_or(0) as f64)
                            ),
                        );
                        ct_stat(ui, p, wide, "Est. cost", &ct_cost(u.est_cost));
                        if u.actual_cost > 0.0 {
                            ct_stat(ui, p, wide, "Actual cost", &ct_cost(u.actual_cost));
                        }
                    });
                    if let Some(cr) = u.cache_read {
                        if cr > 0 {
                            ui.label(
                                RichText::new(format!("Cache read: {} tokens", ct_num(cr as f64)))
                                    .color(p.sub)
                                    .size(12.0),
                            );
                        }
                    }
                    ui.add_space(4.0);
                    ct_chart(ui, p, &u.daily);
                    if !u.by_model.is_empty() {
                        ui.add_space(4.0);
                        ui.label(RichText::new("By model").color(p.sub).size(12.0));
                        for m in u.by_model.iter().take(6) {
                            ui.horizontal_wrapped(|ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(if m.model.is_empty() {
                                            "(no model)"
                                        } else {
                                            &m.model
                                        })
                                        .color(p.head)
                                        .size(if wide {
                                            13.5
                                        } else {
                                            14.5
                                        }),
                                    )
                                    .wrap(),
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "{} sessions · {} tokens · {}",
                                        m.sessions,
                                        ct_num(m.input + m.output),
                                        ct_cost(m.est_cost)
                                    ))
                                    .color(p.sub)
                                    .size(12.0),
                                );
                            });
                        }
                    }
                    if !u.top_skills.is_empty() {
                        ui.add_space(4.0);
                        ui.label(RichText::new("Top skills").color(p.sub).size(12.0));
                        for (name, loads, edits) in u.top_skills.iter().take(5) {
                            ui.label(
                                RichText::new(format!("{name} · {loads} loads · {edits} edits"))
                                    .color(p.text)
                                    .size(12.5),
                            );
                        }
                    }
                    if !u.top_tools.is_empty() {
                        ui.add_space(4.0);
                        ui.label(RichText::new("Top tools").color(p.sub).size(12.0));
                        for (name, count, pct) in u.top_tools.iter().take(5) {
                            ui.label(
                                RichText::new(format!("{name} · {count} calls · {pct:.0}%"))
                                    .color(p.text)
                                    .size(12.5),
                            );
                        }
                    }
                    if pending {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new("Refreshing…").color(p.sub).size(11.5));
                        });
                    }
                }
                None if pending => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("Loading usage…").color(p.sub).size(13.0));
                    });
                }
                None => {
                    ui.label(
                        RichText::new(format!("No usage data for the last {cur_days} days."))
                            .color(p.sub)
                            .size(13.0),
                    );
                    if ui
                        .add(egui::Button::new("Retry").min_size(egui::vec2(0.0, touch)))
                        .clicked()
                    {
                        retry = true;
                    }
                }
            }
            ui.add_space(6.0);
            if ui
                .add(
                    egui::Button::new(
                        RichText::new(if show_ins {
                            "Hide hermes insights"
                        } else {
                            "Show hermes insights"
                        })
                        .size(13.0),
                    )
                    .min_size(egui::vec2(0.0, touch)),
                )
                .clicked()
            {
                toggle = true;
            }
            if show_ins {
                if let Some(e) = &ins_err {
                    ui.label(
                        RichText::new(format!("Failed: {e}"))
                            .color(p.bad)
                            .size(12.0),
                    );
                }
                if let Some(t) = &ins {
                    egui::Frame::new()
                        .fill(p.bg)
                        .corner_radius(8)
                        .inner_margin(8)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(
                                egui::Label::new(RichText::new(t).monospace().size(if wide {
                                    11.5
                                } else {
                                    9.5
                                }))
                                .wrap()
                                .selectable(true),
                            );
                        });
                } else if ins_pending {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new("Running hermes insights…")
                                .color(p.sub)
                                .size(12.0),
                        );
                    });
                }
            }
        });
        if let Some(d) = new_days {
            self.center.usage_days = d;
            self.center.usage_rx =
                Some(self.ct_req("GET", format!("/api/analytics/usage?days={d}"), None, 60));
        }
        if retry {
            self.center.usage_rx = Some(self.ct_req(
                "GET",
                format!("/api/analytics/usage?days={cur_days}"),
                None,
                60,
            ));
        }
        if toggle {
            self.center.show_insights = !self.center.show_insights;
            if self.center.show_insights {
                self.center_load_insights();
            }
        }
    }

    /// Log tail (official command-center "System" logs: agent/errors/gateway/desktop + level + search).
    fn ct_cc_logs(&mut self, ui: &mut egui::Ui, p: &Pal, wide: bool) {
        let touch = ct_tap(wide);
        let (mut file, mut level) = (self.center.logs_file, self.center.logs_level);
        let mut q = self.center.logs_q.clone();
        let mut open = self.center.logs_open;
        let (lines, err, pending) = (
            self.center.logs.clone(),
            self.center.logs_err.clone(),
            self.center.logs_rx.is_some(),
        );
        let mut load = false;
        ct_card(ui, p, wide, "Logs", |ui| {
            if ui
                .add(
                    egui::Button::new(if open { "Hide logs" } else { "Show logs" })
                        .min_size(egui::vec2(0.0, touch)),
                )
                .clicked()
            {
                open = !open;
                load = open && lines.is_empty();
            }
            if !open {
                return;
            }
            ui.horizontal_wrapped(|ui| {
                for (i, f) in CT_LOG_FILES.iter().enumerate() {
                    if ui.selectable_label(file as usize == i, *f).clicked() {
                        file = i as u8;
                        load = true;
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                for (i, l) in CT_LOG_LEVELS.iter().enumerate() {
                    if ui.selectable_label(level as usize == i, *l).clicked() {
                        level = i as u8;
                        load = true;
                    }
                }
            });
            ui.horizontal(|ui| {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut q)
                        .hint_text("Search logs")
                        .desired_width(ui.available_width() - 80.0),
                );
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui
                    .add(egui::Button::new("Search").min_size(egui::vec2(0.0, touch)))
                    .clicked()
                    || enter
                {
                    load = true;
                }
            });
            if pending {
                ui.spinner();
            }
            if let Some(e) = &err {
                ui.label(
                    RichText::new(format!("Failed: {e}"))
                        .color(p.bad)
                        .size(12.5),
                );
            } else if lines.is_empty() && !pending {
                ui.label(RichText::new("No log lines match.").color(p.sub).size(12.5));
            }
            egui::ScrollArea::both()
                .id_salt("ct_logs")
                .max_height(260.0)
                .show(ui, |ui| {
                    for l in &lines {
                        let c = if l.contains(" ERROR ") {
                            p.bad
                        } else if l.contains(" WARNING ") {
                            p.warn
                        } else {
                            p.text
                        };
                        ui.add(
                            egui::Label::new(RichText::new(l).monospace().size(11.0).color(c))
                                .extend(),
                        );
                    }
                });
        });
        self.center.logs_file = file;
        self.center.logs_level = level;
        self.center.logs_q = q;
        self.center.logs_open = open;
        if load {
            self.center.logs_rx = None;
            self.center_load_logs();
        }
    }

    fn ct_cc_curator(&mut self, ui: &mut egui::Ui, p: &Pal, wide: bool) {
        let touch = ct_tap(wide);
        let cur = self.center.curator.clone();
        let err = self.center.curator_err.clone();
        let pending = self.center.curator_rx.is_some();
        let busy = self.center.cur_rx.is_some();
        let action = self.center.action_name.clone();
        let action_txt = self.center.action_txt.clone();
        let checking = self.center.action_rx.is_some();
        let now = ct_now();
        let mut pause: Option<bool> = None;
        let mut run = false;
        let mut check = false;
        let mut retry = false;
        ct_card(ui, p, wide, "Maintenance · skill curator", |ui| {
            if let Some(e) = &err {
                ui.label(
                    RichText::new(format!("Failed: {e}"))
                        .color(p.bad)
                        .size(12.5),
                );
            }
            match &cur {
                Some(c) => {
                    let (word, col) = if !c.enabled {
                        ("disabled", p.sub)
                    } else if c.paused {
                        ("paused", p.warn)
                    } else {
                        ("active", p.ok)
                    };
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("●").color(col).size(15.0));
                        ui.label(
                            RichText::new(format!("Curator {word}"))
                                .color(p.head)
                                .font(FontId::new(if wide { 16.0 } else { 18.0 }, bold())),
                        );
                    });
                    let mut bits: Vec<String> = Vec::new();
                    if let Some(h) = c.interval_hours {
                        bits.push(format!("every {}h", ct_trim_num(h)));
                    }
                    if let Some(t) = c.last_run_at {
                        let r = ct_rel(t, now);
                        bits.push(format!(
                            "last run {}",
                            if r.is_empty() { ct_when(t) } else { r }
                        ));
                    } else {
                        bits.push("no run recorded".into());
                    }
                    if let Some(h) = c.min_idle_hours {
                        bits.push(format!("min idle {}h", ct_trim_num(h)));
                    }
                    if let Some(d) = c.stale_after_days {
                        bits.push(format!("stale after {}d", ct_trim_num(d)));
                    }
                    if let Some(d) = c.archive_after_days {
                        bits.push(format!("archive after {}d", ct_trim_num(d)));
                    }
                    ui.add(
                        egui::Label::new(RichText::new(bits.join(" · ")).color(p.sub).size(12.5))
                            .wrap(),
                    );
                    if c.enabled && c.paused {
                        ui.label(
                            RichText::new("Background skill maintenance is on hold.")
                                .color(p.warn)
                                .size(12.5),
                        );
                    }
                }
                None => {
                    ui.label(
                        RichText::new(if pending {
                            "Loading curator state…"
                        } else {
                            "Curator status unavailable."
                        })
                        .color(p.sub)
                        .size(13.0),
                    );
                    if !pending
                        && ui
                            .add(egui::Button::new("Retry").min_size(egui::vec2(0.0, touch)))
                            .clicked()
                    {
                        retry = true;
                    }
                }
            }
            ui.horizontal_wrapped(|ui| {
                if let Some(c) = &cur {
                    if c.enabled {
                        let label = if c.paused {
                            "Resume curator"
                        } else {
                            "Pause curator"
                        };
                        if ui
                            .add_enabled(
                                !busy,
                                egui::Button::new(label).min_size(egui::vec2(0.0, touch)),
                            )
                            .clicked()
                        {
                            pause = Some(!c.paused);
                        }
                    }
                    if ui
                        .add_enabled(
                            !busy,
                            egui::Button::new("Run curator now").min_size(egui::vec2(0.0, touch)),
                        )
                        .clicked()
                    {
                        run = true;
                    }
                }
                if !action.is_empty()
                    && ui
                        .add_enabled(
                            !checking,
                            egui::Button::new("Check run status").min_size(egui::vec2(0.0, touch)),
                        )
                        .clicked()
                {
                    check = true;
                }
            });
            if busy {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Working…").color(p.sub).size(12.0));
                });
            }
            if !action_txt.is_empty() {
                egui::Frame::new()
                    .fill(p.bg)
                    .corner_radius(8)
                    .inner_margin(8)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(
                                RichText::new(&action_txt).monospace().size(if wide {
                                    12.0
                                } else {
                                    10.5
                                }),
                            )
                            .wrap()
                            .selectable(true),
                        );
                    });
            }
        });
        if retry {
            self.center_load_curator();
        }
        if let Some(paused) = pause {
            self.center_curator_pause(paused);
        }
        if run {
            self.center_curator_run();
        }
        if check {
            self.center_action_status();
        }
    }
}

// ── starmap tab ────────────────────────────────────────────────────────────────────────────

impl HermesApp {
    fn ct_star_ui(&mut self, ui: &mut egui::Ui) {
        let wide = self.wide;
        let p = ct_pal(wide);
        let touch = ct_tap(wide);
        if !self.center.graph_loaded && self.center.graph_rx.is_none() && self.client.is_some() {
            self.center_load_graph();
            self.center_load_agents();
        }
        let loading = self.center.graph_rx.is_some();
        let err = self.center.graph_err.clone();
        let mut reload = false;
        let mut fit = false;
        let mut filt = self.center.map.filt;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    self.client.is_some() && !loading,
                    egui::Button::new("Refresh").min_size(egui::vec2(0.0, touch)),
                )
                .clicked()
            {
                reload = true;
            }
            if ui
                .add(egui::Button::new("Fit").min_size(egui::vec2(0.0, touch)))
                .clicked()
            {
                fit = true;
            }
            for (f, label) in [
                (Filter::All, "All"),
                (Filter::Agents, "Agents"),
                (Filter::Skills, "Skills"),
                (Filter::Memory, "Memory"),
            ] {
                let sel = filt == f;
                let b = egui::Button::new(RichText::new(label).color(if sel {
                    Color32::WHITE
                } else {
                    p.sub
                }))
                .fill(if sel { p.accent } else { p.card })
                .corner_radius(8)
                .min_size(egui::vec2(0.0, touch));
                if ui.add(b).clicked() && !sel {
                    filt = f;
                }
            }
        });
        self.center.map.filt = filt;
        if reload {
            self.center.graph_rx = None;
            self.center.graph_loaded = false;
            self.center.graph_err = None;
            self.center_load_agents();
            self.center_load_graph();
        }
        if fit {
            self.center.map.zoom = 1.0;
            self.center.map.pan = egui::Vec2::ZERO;
        }
        if let Some(e) = &err {
            ui.label(
                RichText::new(format!("Failed: {e}"))
                    .color(p.bad)
                    .size(12.5),
            );
        }
        if loading && self.center.graph.nodes.is_empty() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new("Scanning skills and memory…")
                        .color(p.sub)
                        .size(13.0),
                );
            });
            return;
        }
        if self.center.graph.nodes.is_empty() {
            if err.is_none() {
                ui.label(RichText::new("Nothing learned yet. Skills this agent has used and its memory notes appear here as a map.").color(p.sub).size(13.0));
            }
            return;
        }
        if self.center.map.pos.len() != self.center.graph.nodes.len() {
            self.center.map.pos =
                ct_layout_graph(&self.center.graph.nodes, &self.center.graph.edges);
            self.center.map.sel = None;
        }
        let width = if wide {
            ui.available_width().min(980.0)
        } else {
            ui.available_width()
        };
        ui.allocate_ui_with_layout(egui::vec2(width, ui.available_height()), Layout::top_down(Align::Min), |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                let g = &self.center.graph;
                let skills_total = if g.stats_skills > 0 { g.stats_skills } else { g.nodes.iter().filter(|n| n.kind == Kind::Skill).count() as u64 };
                let mem_total = if g.stats_mem > 0 { g.stats_mem } else { g.nodes.iter().filter(|n| n.kind == Kind::Memory).count() as u64 };
                let links = g.edges.len().max(g.stats_edges as usize);
                let mut line = format!("{skills_total} skills · {mem_total} memory notes · {links} links · {} nodes on map", g.nodes.len());
                if g.omitted > 0 {
                    line.push_str(&format!(" ({} more not drawn)", g.omitted));
                }
                let clusters = g.clusters.clone();
                ui.add(egui::Label::new(RichText::new(line).color(p.sub).size(12.0)).wrap());
                let detail = {
                    let g = &self.center.graph;
                    let map = &mut self.center.map;
                    ct_draw_map(ui, &p, wide, g, map);
                    map.sel.and_then(|i| if i < g.nodes.len() { Some(ct_node_detail(g, i)) } else { None })
                };
                if !wide {
                    ui.label(RichText::new("Drag to pan · scroll to zoom · tap a node for details").color(p.sub).size(11.5));
                } else {
                    ui.label(RichText::new("Drag to pan · scroll to zoom · click a node for details").color(p.sub).size(11.5));
                }
                ui.add_space(6.0);
                if !clusters.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        for (cat, n) in clusters.iter().take(12) {
                            let col = if cat == "memory" { Color32::from_rgb(0x4f, 0xc3, 0xb0) } else { ct_cat_color(cat) };
                            ui.label(RichText::new("●").color(col).size(11.0));
                            ui.label(RichText::new(format!("{cat} ({n})")).color(p.sub).size(11.5));
                        }
                    });
                    ui.add_space(6.0);
                }
                match detail {
                    Some(d) => ct_detail_ui(ui, &p, wide, &d),
                    None => {
                        ui.label(RichText::new("Select a node to see its details. Agents sit on the inner ring; skills are circles coloured by category; memory notes are teal diamonds. Links are the declared related_skills and lexical memory links from the gateway graph.").color(p.sub).size(12.5));
                    }
                }
                ui.add_space(40.0);
            });
        });
    }
}

// ── session import tab ─────────────────────────────────────────────────────────────────────

impl HermesApp {
    fn ct_import_ui(&mut self, ui: &mut egui::Ui) {
        let wide = self.wide;
        let p = ct_pal(wide);
        let touch = ct_tap(wide);
        let client_ok = self.client.is_some();
        let busy = self.center.foreign_rx.is_some();
        let mut new_src: Option<Src> = None;
        let mut refresh = false;
        ui.horizontal_wrapped(|ui| {
            for (s, label) in [
                (Src::All, "All"),
                (Src::Claude, "Claude Code"),
                (Src::Codex, "Codex"),
            ] {
                let sel = self.center.src == s;
                let b = egui::Button::new(RichText::new(label).color(if sel {
                    Color32::WHITE
                } else {
                    p.sub
                }))
                .fill(if sel { p.accent } else { p.card })
                .corner_radius(8)
                .min_size(egui::vec2(0.0, touch));
                if ui.add(b).clicked() && !sel {
                    new_src = Some(s);
                }
            }
            if ui
                .add_enabled(
                    client_ok && !busy,
                    egui::Button::new("Refresh").min_size(egui::vec2(0.0, touch)),
                )
                .clicked()
            {
                refresh = true;
            }
        });
        let reset = |s: &mut State| {
            s.foreign.clear();
            s.foreign_rx = None;
            s.foreign_next = None;
            s.foreign_loaded = false;
            s.foreign_err = None;
            s.foreign_unreadable = 0;
            s.foreign_host.clear();
            s.foreign_loading_more = false;
            s.fsel = None;
            s.preview = None;
            s.preview_rx = None;
            s.preview_err = None;
            s.import_err = None;
            s.imported_msg = None;
        };
        if let Some(s) = new_src {
            self.center.src = s;
            reset(&mut self.center);
            self.center_load_foreign(0, false);
        }
        if refresh {
            reset(&mut self.center);
            self.center_load_foreign(0, false);
        }
        ui.add_space(4.0);
        ui.add(
            egui::TextEdit::singleline(&mut self.center.fquery)
                .hint_text("Search title, folder, excerpt")
                .desired_width(ui.available_width()),
        );
        if !client_ok {
            ui.label(
                RichText::new("Not connected — session import needs the gateway.")
                    .color(p.bad)
                    .size(13.0),
            );
            return;
        }
        let q = self.center.fquery.trim().to_lowercase();
        let rows: Vec<ForeignRow> = self
            .center
            .foreign
            .iter()
            .filter(|r| {
                q.is_empty()
                    || format!("{} {} {}", r.title, r.cwd, r.excerpt)
                        .to_lowercase()
                        .contains(&q)
            })
            .cloned()
            .collect();
        let current: Option<ForeignRow> = self
            .center
            .fsel
            .as_ref()
            .and_then(|id| self.center.foreign.iter().find(|r| &r.id == id))
            .cloned();
        let loading = self.center.foreign_rx.is_some();
        let loading_more = self.center.foreign_loading_more;
        let next = self.center.foreign_next;
        let unreadable = self.center.foreign_unreadable;
        let err = self.center.foreign_err.clone();
        let host = self.center.foreign_host.clone();
        let selected = self.center.fsel.clone();
        let mut list_act: Option<ListAct> = None;
        let mut prev_act: Option<PrevAct> = None;
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                if wide {
                    ui.horizontal_top(|ui| {
                        let total = ui.available_width();
                        let lw = (total * 0.40).clamp(240.0, 420.0);
                        ui.allocate_ui_with_layout(
                            egui::vec2(lw, 0.0),
                            Layout::top_down(Align::Min),
                            |ui| {
                                list_act = ct_foreign_list(
                                    ui,
                                    &p,
                                    wide,
                                    &rows,
                                    loading,
                                    loading_more,
                                    err.as_deref(),
                                    next,
                                    unreadable,
                                    selected.as_deref(),
                                    &host,
                                );
                            },
                        );
                        ui.add_space(10.0);
                        ui.allocate_ui_with_layout(
                            egui::vec2((total - lw - 10.0).max(160.0), 0.0),
                            Layout::top_down(Align::Min),
                            |ui| match &current {
                                None => {
                                    ui.label(
                                        RichText::new("Choose a chat on the left to preview it.")
                                            .color(p.sub)
                                            .size(13.0),
                                    );
                                }
                                Some(row) => {
                                    prev_act = ct_preview_ui(
                                        ui,
                                        &p,
                                        wide,
                                        row,
                                        self.center.preview.as_ref(),
                                        self.center.preview_err.as_deref(),
                                        self.center.preview_rx.is_some(),
                                        self.center.importing,
                                        self.center.import_err.as_deref(),
                                        self.center.imported_msg.as_deref(),
                                        touch,
                                    );
                                }
                            },
                        );
                    });
                } else {
                    let show_preview = current.is_some()
                        && (self.center.preview.is_some()
                            || self.center.preview_rx.is_some()
                            || self.center.preview_err.is_some()
                            || self.center.importing
                            || self.center.import_err.is_some()
                            || self.center.imported_msg.is_some());
                    match (&current, show_preview) {
                        (Some(row), true) => {
                            prev_act = ct_preview_ui(
                                ui,
                                &p,
                                wide,
                                row,
                                self.center.preview.as_ref(),
                                self.center.preview_err.as_deref(),
                                self.center.preview_rx.is_some(),
                                self.center.importing,
                                self.center.import_err.as_deref(),
                                self.center.imported_msg.as_deref(),
                                touch,
                            );
                        }
                        _ => {
                            list_act = ct_foreign_list(
                                ui,
                                &p,
                                wide,
                                &rows,
                                loading,
                                loading_more,
                                err.as_deref(),
                                next,
                                unreadable,
                                selected.as_deref(),
                                &host,
                            );
                        }
                    }
                }
                ui.add_space(16.0);
                self.ct_migrate_ui(ui, &p, wide, touch);
                ui.add_space(40.0);
            });
        if let Some(a) = list_act {
            match a {
                ListAct::Pick(id) => {
                    if self.center.fsel.as_deref() != Some(id.as_str()) {
                        self.center.fsel = Some(id.clone());
                        self.center.preview = None;
                        self.center.preview_err = None;
                        self.center.import_err = None;
                        self.center.imported_msg = None;
                        self.center_load_preview(&id);
                    }
                }
                ListAct::More => {
                    let off = self
                        .center
                        .foreign_next
                        .unwrap_or(self.center.foreign.len() as u64);
                    self.center_load_foreign(off, true);
                }
            }
        }
        if let Some(a) = prev_act {
            match a {
                PrevAct::Back => {
                    self.center.fsel = None;
                    self.center.preview = None;
                    self.center.preview_rx = None;
                    self.center.preview_err = None;
                    self.center.import_err = None;
                    self.center.imported_msg = None;
                }
                PrevAct::Retry => {
                    if let Some(id) = self.center.fsel.clone() {
                        self.center.preview = None;
                        self.center.preview_err = None;
                        self.center_load_preview(&id);
                    }
                }
                PrevAct::Import => {
                    if let Some(id) = self.center.fsel.clone() {
                        self.center_import(&id);
                    }
                }
            }
        }
    }

    fn ct_migrate_ui(&mut self, ui: &mut egui::Ui, p: &Pal, wide: bool, touch: f32) {
        const AGENTS: [(&str, &str); 6] = [
            ("openclaw", "OpenClaw"),
            ("claude-code", "Claude Code"),
            ("codex", "Codex CLI"),
            ("cursor", "Cursor"),
            ("grok-bot", "Grok Bot"),
            ("openbot", "OpenBot"),
        ];
        let pre = self.center.mig_rx.is_some();
        let out = self.center.mig_out.clone();
        let err = self.center.mig_err.clone();
        let last_agent = self.center.mig_agent.clone();
        let connected = self.client.is_some();
        let mut run: Option<String> = None;
        let mut toggle: Option<String> = None;
        let mut clear = false;
        ct_card(
            ui,
            p,
            wide,
            "Move settings from another agent (hermes migrate)",
            |ui| {
                ui.add(egui::Label::new(RichText::new("Previews what `hermes migrate <agent> --dry-run` would import (settings, skills, memory, MCP servers). Read-only check; the real import is interactive and asks in a terminal before changing anything.").color(p.sub).size(12.5)).wrap());
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    for (a, label) in AGENTS {
                        let on = self.center.mig_confirm == a;
                        let b = egui::Button::new(RichText::new(label).color(if on {
                            Color32::WHITE
                        } else {
                            p.sub
                        }))
                        .fill(if on { p.accent } else { p.bg })
                        .corner_radius(8)
                        .min_size(egui::vec2(0.0, touch));
                        if ui.add_enabled(!pre, b).clicked() {
                            toggle = Some(if on { String::new() } else { a.to_string() });
                        }
                    }
                });
                if !self.center.mig_confirm.is_empty() {
                    let a = self.center.mig_confirm.clone();
                    let label = AGENTS
                        .iter()
                        .find(|(k, _)| *k == a)
                        .map(|(_, l)| *l)
                        .unwrap_or(a.as_str());
                    ui.add(egui::Label::new(RichText::new(format!("Run `hermes migrate {a} --dry-run`? It may install the agent-importers plugin first; in dry-run mode it does not change your config.")).color(p.warn).size(12.5)).wrap());
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(
                                !pre && connected,
                                egui::Button::new(format!("Run dry run ({label})"))
                                    .min_size(egui::vec2(0.0, touch)),
                            )
                            .clicked()
                        {
                            run = Some(a.clone());
                        }
                        if ui
                            .add(egui::Button::new("Cancel").min_size(egui::vec2(0.0, touch)))
                            .clicked()
                        {
                            clear = true;
                        }
                    });
                }
                if pre {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new(format!(
                                "Running hermes migrate {last_agent} --dry-run…"
                            ))
                            .color(p.sub)
                            .size(12.5),
                        );
                    });
                }
                if let Some(e) = &err {
                    ui.label(
                        RichText::new(format!("Failed: {e}"))
                            .color(p.bad)
                            .size(12.5),
                    );
                }
                if !out.is_empty() {
                    ui.label(
                        RichText::new(format!("$ hermes migrate {last_agent} --dry-run"))
                            .font(FontId::new(12.0, FontFamily::Monospace))
                            .color(p.sub),
                    );
                    egui::Frame::new()
                        .fill(p.bg)
                        .corner_radius(8)
                        .inner_margin(8)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(
                                egui::Label::new(
                                    RichText::new(ct_trunc(&out, 8000))
                                        .monospace()
                                        .size(if wide { 12.0 } else { 10.5 }),
                                )
                                .wrap()
                                .selectable(true),
                            );
                        });
                }
            },
        );
        if let Some(t) = toggle {
            self.center.mig_confirm = t;
        }
        if clear {
            self.center.mig_confirm.clear();
        }
        if let Some(a) = run {
            self.center.mig_confirm.clear();
            self.center.mig_agent = a.clone();
            self.center.mig_out.clear();
            self.center.mig_err = None;
            if let Some(c) = &self.client {
                let rx = c.call(
                    "cli.exec",
                    json!({"argv": ["migrate", a, "--dry-run"], "timeout": 120}),
                );
                self.center.mig_rx = Some(rx);
            } else {
                self.status = "Failed: not connected".into();
            }
        }
    }
}

// ── tests ──────────────────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_cost() {
        assert_eq!(ct_num(0.0), "0");
        assert_eq!(ct_num(999.0), "999");
        assert_eq!(ct_num(1500.0), "1.5k");
        assert_eq!(ct_num(410120.0), "410.1k");
        assert_eq!(ct_num(2_500_000.0), "2.5M");
        assert_eq!(ct_num(3_000_000_000.0), "3.0B");
        assert_eq!(ct_cost(0.0), "$0");
        assert_eq!(ct_cost(0.0082), "$0.0082");
        assert_eq!(ct_cost(0.042), "$0.042");
        assert_eq!(ct_cost(1.234), "$1.23");
        assert_eq!(ct_trim_num(24.0), "24");
        assert_eq!(ct_trim_num(1.5), "1.5");
    }

    #[test]
    fn times() {
        // value from a real insight row: 1797600648 = 2026-12-18 13:30:48 UTC
        assert_eq!(ct_when(1797600648.0), "2026-12-18 13:30");
        assert_eq!(ct_day(1797613883.257), "2026-12-18");
        assert_eq!(ct_when(0.0), "");
        assert_eq!(ct_days_from_civil(1970, 1, 1), 0);
        assert_eq!(ct_epoch_from_iso("1970-01-01T00:00:00Z"), Some(0.0));
        assert_eq!(
            ct_epoch_from_iso("2026-12-18T13:30:48Z"),
            Some(1797600648.0)
        );
        // -06:00 local == 19:30:48Z
        assert_eq!(
            ct_epoch_from_iso("2026-12-18T13:30:48-06:00"),
            Some(1797600648.0 + 6.0 * 3600.0)
        );
        assert_eq!(ct_epoch_from_iso("nonsense"), None);
        let now = 1797613883.0;
        assert_eq!(ct_rel(now - 10.0, now), "just now");
        assert_eq!(ct_rel(now - 300.0, now), "5m ago");
        assert_eq!(ct_rel(now - 7300.0, now), "2h ago");
        assert_eq!(ct_rel(now - 2.5 * 86400.0, now), "2d ago");
        assert_eq!(ct_rel(now - 20.0 * 86400.0, now), "2026-11-28");
        assert_eq!(ct_rel(0.0, now), "");
    }

    #[test]
    fn status_sample() {
        // shape from hermes_cli/web_routers/status.py GET /api/status
        let v = json!({
            "version": "1.0.7", "release_date": "2026-12-18", "gateway_running": true, "gateway_state": "running",
            "active_sessions": 2, "active_agents": 1, "gateway_busy": true, "gateway_heartbeat_stale_s": null,
            "gateway_exit_reason": "", "config_version": 4, "latest_config_version": 4
        });
        let st = ct_parse_status(&v);
        assert!(st.running && st.busy);
        assert_eq!(st.version, "1.0.7");
        assert_eq!(st.release, "2026-12-18");
        assert_eq!(st.active_sessions, 2);
        assert_eq!(st.active_agents, 1);
        assert_eq!(st.state, "running");
        assert_eq!(st.stale, None);
        let stopped =
            ct_parse_status(&json!({"gateway_running": false, "gateway_exit_reason": "signal 15"}));
        assert!(!stopped.running);
        assert_eq!(stopped.exit_reason, "signal 15");
        assert_eq!(stopped.active_sessions, 0);
    }

    #[test]
    fn sessions_live_sample() {
        // measured live: session.list {"limit":200}
        let v = json!({"scope": "live", "sessions": [
            {"id": "local-f51d", "message_count": 0, "model": "deepseek/deepseek-v4.1-flash-1214", "running": false, "session_id": "local-f51d", "source": "cli", "started_at": 1797613883.257023, "title": ""},
            {"id": "api-e5dd", "message_count": 12, "model": null, "running": true, "session_id": "api-e5dd", "source": "api_server", "started_at": 1797590918.375632, "title": "Fix build"},
            {"title": "no id"}
        ]});
        let rows = ct_parse_sessions(&v);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].title, "");
        assert_eq!(rows[0].model, "deepseek/deepseek-v4.1-flash-1214");
        assert_eq!(rows[0].source, "cli");
        assert!(!rows[0].running);
        assert!(rows[1].running);
        assert_eq!(rows[1].model, "");
        assert_eq!(rows[1].messages, 12);
        assert_eq!(ct_session_title(&rows[0]), "Untitled");
        assert_eq!(ct_session_title(&rows[1]), "Fix build");
        let mut with_preview = rows[0].clone();
        with_preview.preview = "hello".into();
        assert_eq!(ct_session_title(&with_preview), "hello");
        assert!(ct_parse_sessions(&json!({})).is_empty());
    }

    #[test]
    fn agents_sample() {
        // measured live: profiles.list {"include_sessions": false}
        let v = json!({"profiles": [
            {"name": "default", "display_name": "", "description": "", "is_default": true, "model": "deepseek/deepseek-v4.1-flash-1214", "provider": "openrouter", "skill_count": 7},
            {"name": "3d-print-lab", "display_name": "3D Print Lab", "description": "Design, slice, print", "is_default": false, "model": "", "provider": "", "skill_count": 0},
            {"display_name": "no name"}
        ], "bot_mode_protocol": true});
        let a = ct_parse_agents(&v);
        assert_eq!(a.len(), 2);
        assert_eq!(a[0].name, "default");
        assert_eq!(a[0].display, "default");
        assert!(a[0].is_default);
        assert_eq!(a[0].skill_count, 7);
        assert_eq!(a[0].provider, "openrouter");
        assert_eq!(a[1].display, "3D Print Lab");
        assert!(a[1].model.is_empty());
        assert!(!a[1].is_default);
    }

    #[test]
    fn usage_sample() {
        // shape from hermes_cli/web_routers/analytics.py GET /api/analytics/usage
        let v = json!({
            "daily": [
                {"day": "2026-12-17", "input_tokens": 1000, "output_tokens": 500, "estimated_cost": 0.001, "actual_cost": 0, "sessions": 1, "api_calls": 2, "cache_read_tokens": 0, "reasoning_tokens": 0},
                {"day": "2026-12-18", "input_tokens": 409120, "output_tokens": 365, "estimated_cost": 0.0072, "actual_cost": 0, "sessions": 46, "api_calls": 9, "cache_read_tokens": 50, "reasoning_tokens": 0}
            ],
            "by_model": [
                {"model": "gpt-6.2-sol", "sessions": 7, "input_tokens": 558000, "output_tokens": 884, "estimated_cost": 0.005, "api_calls": 4},
                {"model": "deepseek-v4.1-flash-1214", "sessions": 1, "input_tokens": 54665, "output_tokens": 0, "estimated_cost": 0.002, "api_calls": 1}
            ],
            "totals": {"total_sessions": 47, "total_api_calls": null, "total_input": 410120, "total_output": 365, "total_cache_read": 1234, "total_reasoning": null, "total_estimated_cost": 0.0082, "total_actual_cost": 0},
            "period_days": 30,
            "skills": {"summary": {"distinct_skills_used": 2}, "top_skills": [
                {"skill": "rust", "total_count": 3, "view_count": 2, "manage_count": 1, "percentage": 60.0, "last_used_at": null},
                {"skill": "using-superpowers", "total_count": 1, "view_count": 1, "manage_count": 0, "percentage": 40.0, "last_used_at": null}
            ]},
            "tools": [{"tool": "terminal", "count": 2, "percentage": 40.0}, {"tool": "skill_view", "count": 2, "percentage": 40.0}, {"tool": "execute_code", "count": 1, "percentage": 20.0}]
        });
        let u = ct_parse_usage(&v);
        assert_eq!(u.sessions, 47);
        assert_eq!(u.api_calls, None);
        assert_eq!(u.input, Some(410120));
        assert_eq!(u.output, Some(365));
        assert_eq!(u.cache_read, Some(1234));
        assert_eq!(u.est_cost, 0.0082);
        assert_eq!(u.actual_cost, 0.0);
        assert_eq!(u.daily.len(), 2);
        assert_eq!(u.daily[1].day, "2026-12-18");
        assert_eq!(u.by_model[0].model, "gpt-6.2-sol");
        assert_eq!(u.by_model[1].model, "deepseek-v4.1-flash-1214");
        assert_eq!(u.top_skills[0], ("rust".to_string(), 3, 1));
        // ties broken by tool name: skill_view sorts before terminal
        assert_eq!(u.top_tools[0], ("skill_view".to_string(), 2, 40.0));
        assert_eq!(u.top_tools[2], ("execute_code".to_string(), 1, 20.0));
        // empty payload never panics and reports zeros
        let e = ct_parse_usage(&json!({}));
        assert_eq!(e.sessions, 0);
        assert!(e.daily.is_empty());
    }

    #[test]
    fn foreign_list_and_preview() {
        // measured live: session.foreign.list {"source":null,"offset":0,"limit":5}
        let v = json!({"host": "dev", "next_offset": 5, "unreadable": 1, "sessions": [
            {"cwd": "/home/user/.config/Claude/scratch", "excerpt": "(imported conversation begins with an assistant reply)", "id": "ed9b55fe", "label": "Claude Code", "mtime": 1797612884.9428537, "source": "claude", "title": "Yes, restart", "turn_count": 39},
            {"cwd": null, "excerpt": "hi", "id": "81c4bb9e", "label": "Codex CLI", "mtime": 1797611127.211, "source": "codex", "title": "", "turn_count": 2},
            {"title": "no id"}
        ]});
        let rows = ct_parse_foreign(&v);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, "ed9b55fe");
        assert_eq!(rows[0].label, "Claude Code");
        assert_eq!(rows[0].turns, 39);
        assert_eq!(rows[0].cwd, "/home/user/.config/Claude/scratch");
        assert_eq!(rows[1].cwd, "");
        assert_eq!(rows[1].title, "Untitled");
        assert_eq!(ct_day(rows[0].mtime), "2026-12-18");

        // measured live: session.foreign.preview {"id":"81c4..."}
        let p = ct_parse_preview(&json!({
            "already_imported": null, "cwd": "/home/user/Desktop/x",
            "messages": [{"content": "(imported conversation begins with an assistant reply)", "role": "user"}, {"content": "[ran tool: Bash]", "role": "assistant"}],
            "total": 2, "truncated": false
        }));
        assert_eq!(p.messages.len(), 2);
        assert_eq!(p.messages[0].role, "user");
        assert_eq!(p.total, 2);
        assert!(!p.truncated);
        assert!(p.already.is_empty());
        assert_eq!(p.cwd, "/home/user/Desktop/x");
        let already =
            ct_parse_preview(&json!({"already_imported": "sess-1", "messages": [], "total": 0}));
        assert_eq!(already.already, "sess-1");
    }

    #[test]
    fn estop_banner_and_action_text() {
        assert_eq!(
            ct_estop_from_status("Model: x\nGateway: ✓ running").0,
            Estop::Running
        );
        let out = "x\n⏸️  PAUSED (global emergency stop — reason: nap; `hermes resume` to lift)\ny";
        let (e, line) = ct_estop_from_status(out);
        assert_eq!(e, Estop::Paused);
        assert!(line.starts_with("PAUSED") && line.contains("nap"));

        let a = ct_action_text(
            &json!({"name": "curator-run", "running": false, "exit_code": 0, "lines": ["a", "b", "c"]}),
        );
        assert!(a.starts_with("curator-run · done"));
        assert!(a.contains("b\nc"));
        let b = ct_action_text(&json!({"name": "curator-run", "running": true, "lines": []}));
        assert_eq!(b, "curator-run · running");
        let c = ct_action_text(&json!({"running": false, "exit_code": 2}));
        assert_eq!(c, "failed (exit 2)");
    }

    #[test]
    fn curator_sample() {
        let c = ct_parse_curator(
            &json!({"enabled": true, "paused": true, "interval_hours": 24, "last_run_at": "2026-12-18T13:30:48Z", "min_idle_hours": 1, "stale_after_days": 30, "archive_after_days": 90}),
        );
        assert!(c.enabled && c.paused);
        assert_eq!(c.interval_hours, Some(24.0));
        assert_eq!(c.last_run_at, Some(1797600648.0));
        assert_eq!(c.archive_after_days, Some(90.0));
        let missing = ct_parse_curator(&json!({}));
        assert!(missing.enabled && !missing.paused);
        assert_eq!(missing.last_run_at, None);
    }

    fn sample_graph() -> Value {
        // shape from agent/learning_graph.py build_learning_graph()
        json!({
            "nodes": [
                {"id": "rust", "label": "rust", "kind": "skill", "timestamp": 1797610000, "category": "software", "useCount": 5, "state": "active", "createdBy": "agent", "pinned": true},
                {"id": "memory:abc", "label": "Build notes", "kind": "memory", "memorySource": "memory", "timestamp": 1797600000, "category": "memory", "useCount": 0, "state": "active", "createdBy": "memory", "pinned": false}
            ],
            "edges": [{"source": "memory:abc", "target": "rust"}, {"source": "rust", "target": "ghost"}],
            "clusters": [{"category": "software", "count": 1}, {"category": "memory", "count": 1}],
            "memory": [{"source": "memory", "title": "Build notes", "body": "Use cargo check --lib before claiming done."}],
            "stats": {"learned_skills": 1, "memory_nodes": 1, "memory_skill_edges": 1}
        })
    }

    #[test]
    fn graph_sample_and_detail() {
        let agents = vec![
            AgentRow {
                name: "default".into(),
                display: "default".into(),
                model: "deepseek/v4".into(),
                provider: "openrouter".into(),
                skill_count: 7,
                is_default: true,
                description: "Main agent".into(),
            },
            AgentRow {
                name: "alpha".into(),
                display: "Alpha".into(),
                model: String::new(),
                provider: String::new(),
                skill_count: 0,
                is_default: false,
                description: String::new(),
            },
        ];
        let g = ct_parse_graph(&sample_graph(), &agents);
        assert_eq!(g.nodes.len(), 4);
        assert_eq!(g.nodes[0].kind, Kind::Skill);
        assert_eq!(g.nodes[0].label, "rust");
        assert_eq!(g.nodes[1].kind, Kind::Memory);
        assert_eq!(
            g.nodes[1].body,
            "Use cargo check --lib before claiming done."
        );
        assert_eq!(g.nodes[2].kind, Kind::Agent);
        assert_eq!(g.nodes[2].label, "default");
        assert_eq!(g.nodes[2].sub, "deepseek/v4 · openrouter");
        assert_eq!(g.nodes[3].label, "Alpha");
        assert_eq!(g.nodes[3].sub, "");
        assert_eq!(g.edges, vec![(1, 0)]); // ghost edge dropped
        assert_eq!(g.clusters.len(), 2);
        assert_eq!(g.stats_skills, 1);
        assert_eq!(g.stats_mem, 1);
        assert_eq!(g.omitted, 0);

        let d = ct_node_detail(&g, 0);
        assert_eq!(d.label, "rust");
        assert_eq!(d.kind, Kind::Skill);
        assert!(d.lines.iter().any(|l| l.contains("Category: software")));
        assert!(d.lines.iter().any(|l| l.contains("Used 5 times")));
        assert!(d.lines.iter().any(|l| l.contains("Created by: agent")));
        assert_eq!(d.neighbors, vec!["Build notes".to_string()]);
        let m = ct_node_detail(&g, 1);
        assert_eq!(m.kind, Kind::Memory);
        assert!(m.lines.iter().any(|l| l.contains("Use cargo check")));
        let a = ct_node_detail(&g, 2);
        assert_eq!(a.kind, Kind::Agent);
        assert!(a.lines.iter().any(|l| l.contains("Default agent")));
        assert!(a.lines.iter().any(|l| l.contains("Main agent")));
    }

    #[test]
    fn graph_cap_and_layout() {
        // cap: many nodes -> at most CT_MAX_NODES, highest use kept, omitted counted
        let mut nodes = Vec::new();
        for i in 0..(CT_MAX_NODES + 10) {
            nodes.push(json!({"id": format!("s{i:03}"), "label": format!("s{i}"), "kind": "skill", "useCount": i, "category": "c"}));
        }
        let g = ct_parse_graph(
            &json!({"nodes": nodes, "edges": [{"source": "s000", "target": "s129"}]}),
            &[],
        );
        assert_eq!(g.nodes.len(), CT_MAX_NODES);
        assert_eq!(g.omitted, 10);
        assert!(g
            .nodes
            .iter()
            .any(|n| n.id == format!("s{:03}", CT_MAX_NODES + 9)));

        // layout: finite, bounded, deterministic, edge endpoints valid
        let nodes: Vec<GNode> = ["a", "b", "c", "d"]
            .iter()
            .map(|id| GNode {
                id: (*id).into(),
                label: (*id).into(),
                kind: if *id == "a" { Kind::Agent } else { Kind::Skill },
                category: "c".into(),
                ..Default::default()
            })
            .collect();
        let edges = vec![(1, 2), (2, 3)];
        let p1 = ct_layout_graph(&nodes, &edges);
        let p2 = ct_layout_graph(&nodes, &edges);
        assert_eq!(p1.len(), 4);
        for (i, (x, y)) in p1.iter().enumerate() {
            assert!(x.is_finite() && y.is_finite(), "node {i} not finite");
            assert!(
                (x * x + y * y).sqrt() <= 1.13,
                "node {i} outside map radius"
            );
        }
        assert_eq!(p1, p2);
        assert!(ct_layout_graph(&[], &[]).is_empty());
    }

    #[test]
    fn graph_links_capped_and_helpers() {
        assert_eq!(ct_trunc("hello", 4), "hell…");
        assert_eq!(ct_trunc("hi", 4), "hi");
        assert_eq!(ct_enc("a b/c"), "a%20b%2Fc");
        assert_eq!(ct_logs_path(1, 0, ""), "/api/logs?file=errors&lines=200");
        assert_eq!(
            ct_logs_path(3, 3, " a b "),
            "/api/logs?file=desktop&lines=200&level=ERROR&search=a%20b"
        );
        assert_eq!(ct_kind_label(Kind::Memory), "memory note");
        // State::days maps 0 -> 30
        let s = State::default();
        assert_eq!(s.days(), 30);
    }
}
