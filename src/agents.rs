//! Agents page (official `app/agents` + `app/profiles`): profile list with shaded portrait avatars, detail
//! editor (`profiles.describe` + `profiles.configure`), create, rename, delete, export/import and
//! avatar asset handling. WORKER-OWNED FILE (see WORKERS.md). Everything in the parent module is
//! reachable via `super::*`.
use super::*;

use std::collections::HashMap;
use std::sync::mpsc::channel;
use std::time::Duration;

const ERR_RED: Color32 = Color32::LIGHT_RED;

// ── model of the gateway data ────────────────────────────────────────────────────────────────

#[derive(Clone, Default)]
struct Row {
    name: String,
    display: String,
    description: String,
    model: String,
    provider: String,
    skill_count: u64,
    is_default: bool,
    path: String,
}

#[derive(Clone, Default)]
struct Toolset {
    name: String,
    label: String,
    tool_count: u64,
    enabled: bool,
}

/// Snapshot from `profiles.describe`; the edit buffer is a second copy the user mutates.
#[derive(Clone, Default)]
struct Describe {
    description: String,
    soul: String,
    provider: String,
    model: String,
    skills: Vec<(String, bool)>,
    toolsets: Vec<Toolset>,
    /// (name, transport, enabled)
    mcp: Vec<(String, String, bool)>,
}

fn parse_profiles(v: &Value) -> Vec<Row> {
    v["profiles"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| {
            let name = text_of(&p["name"]);
            let display = match text_of(&p["display_name"]) {
                d if d.is_empty() => name.clone(),
                d => d,
            };
            Row {
                display,
                description: text_of(&p["description"]),
                model: text_of(&p["model"]),
                provider: text_of(&p["provider"]),
                skill_count: p["skill_count"].as_u64().unwrap_or(0),
                is_default: p["is_default"].as_bool().unwrap_or(false),
                path: text_of(&p["path"]),
                name,
            }
        })
        .filter(|r| !r.name.is_empty())
        .collect()
}

fn parse_describe(v: &Value) -> Describe {
    let skills = v["skills"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| (text_of(&s["name"]), s["enabled"].as_bool().unwrap_or(true)))
        .filter(|(n, _)| !n.is_empty())
        .collect();
    let toolsets = v["toolsets"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|t| Toolset {
            name: text_of(&t["name"]),
            label: match text_of(&t["label"]) {
                l if l.is_empty() => text_of(&t["name"]),
                l => l,
            },
            tool_count: t["tool_count"].as_u64().unwrap_or(0),
            enabled: t["enabled"].as_bool().unwrap_or(true),
        })
        .filter(|t| !t.name.is_empty())
        .collect();
    let mcp = v["mcp_servers"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| {
            (
                text_of(&m["name"]),
                text_of(&m["transport"]),
                m["enabled"].as_bool().unwrap_or(true),
            )
        })
        .filter(|(n, _, _)| !n.is_empty())
        .collect();
    Describe {
        description: text_of(&v["description"]),
        soul: text_of(&v["soul"]),
        provider: text_of(&v["model"]["provider"]),
        model: text_of(&v["model"]["default"]),
        skills,
        toolsets,
        mcp,
    }
}

/// `profile_totals` from `GET /api/profiles/sessions`: chats per profile, one REST read for all.
fn parse_totals(v: &Value) -> HashMap<String, u64> {
    v["profile_totals"]
        .as_object()
        .map(|m| {
            m.iter()
                .map(|(k, x)| (k.clone(), x.as_u64().unwrap_or(0)))
                .collect()
        })
        .unwrap_or_default()
}

/// Mirrors `PROFILE_ID_ARG_RE` in apps/shared/src/profile-id.ts: `^[a-z0-9][a-z0-9_-]{0,63}$`.
fn valid_profile_name(raw: &str) -> bool {
    let n = raw.trim();
    if n.is_empty() || n.len() > 64 {
        return false;
    }
    let mut b = n.bytes();
    match b.next() {
        Some(c) if c.is_ascii_lowercase() || c.is_ascii_digit() => {}
        _ => return false,
    }
    b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
}

/// Default profile renames set a presentation-only display name (Unicode allowed).
fn validate_rename(current: &str, is_default: bool, raw: &str) -> Result<String, String> {
    let new = raw.trim().to_string();
    if new.is_empty() {
        return Err("Name required".into());
    }
    if is_default {
        return Ok(new);
    }
    if !valid_profile_name(&new) {
        return Err("Name must be a-z, 0-9, - or _ (max 64, starts with a letter or digit)".into());
    }
    if new == current {
        return Err("Unchanged".into());
    }
    Ok(new)
}

fn can_delete(name: &str) -> Result<(), String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("Profile name required".into());
    }
    if n.eq_ignore_ascii_case("default") {
        return Err("The default profile cannot be deleted.".into());
    }
    Ok(())
}

/// Path segment encoding for `/api/profiles/<name>` (same set `encodeURIComponent` leaves alone).
fn url_seg(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn toolsets_dirty(l: &Describe, e: &Describe) -> bool {
    l.toolsets.len() != e.toolsets.len()
        || l.toolsets
            .iter()
            .zip(&e.toolsets)
            .any(|(a, b)| a.name != b.name || a.enabled != b.enabled)
}

fn mcp_dirty(l: &Describe, e: &Describe) -> bool {
    l.mcp.len() != e.mcp.len()
        || l.mcp
            .iter()
            .zip(&e.mcp)
            .any(|(a, b)| a.0 != b.0 || a.2 != b.2)
}

fn describe_dirty(loaded: &Describe, edit: &Describe) -> bool {
    loaded.soul != edit.soul
        || loaded.description.trim() != edit.description.trim()
        || loaded.model.trim() != edit.model.trim()
        || loaded.provider.trim() != edit.provider.trim()
        || loaded.skills != edit.skills
        || toolsets_dirty(loaded, edit)
        || mcp_dirty(loaded, edit)
}

/// `profiles.configure` body: only the sections the user changed (desktop sends one key per dirty
/// section). Returns None when nothing changed.
fn build_configure(name: &str, loaded: &Describe, edit: &Describe) -> Option<Value> {
    let mut p = serde_json::Map::new();
    if edit.soul != loaded.soul {
        p.insert("soul".into(), json!(edit.soul));
    }
    if edit.description.trim() != loaded.description.trim() {
        p.insert("description".into(), json!(edit.description.trim()));
    }
    let (m, pr) = (edit.model.trim(), edit.provider.trim());
    if m != loaded.model.trim() || pr != loaded.provider.trim() {
        // The gateway writes model+provider only as a pair; clearing a pin has no RPC (desktop uses cli.exec).
        if !m.is_empty() && !pr.is_empty() {
            p.insert("model".into(), json!(m));
            p.insert("provider".into(), json!(pr));
        }
    }
    if loaded.skills != edit.skills {
        let disabled: Vec<String> = edit
            .skills
            .iter()
            .filter(|(_, on)| !*on)
            .map(|(n, _)| n.clone())
            .collect();
        p.insert("disabled_skills".into(), json!(disabled));
    }
    if toolsets_dirty(loaded, edit) {
        let all = edit.toolsets.len();
        let enabled: Vec<String> = edit
            .toolsets
            .iter()
            .filter(|t| t.enabled)
            .map(|t| t.name.clone())
            .collect();
        // Desktop rule: all on or none on clears the pin (the platform default applies again).
        let pin: Vec<String> = if enabled.is_empty() || enabled.len() == all {
            Vec::new()
        } else {
            enabled
        };
        p.insert("enabled_toolsets".into(), json!(pin));
    }
    if mcp_dirty(loaded, edit) {
        let enabled: Vec<String> = edit
            .mcp
            .iter()
            .filter(|(_, _, on)| *on)
            .map(|(n, _, _)| n.clone())
            .collect();
        p.insert("enabled_mcp_servers".into(), json!(enabled));
    }
    if p.is_empty() {
        None
    } else {
        p.insert("name".into(), json!(name));
        Some(Value::Object(p))
    }
}

fn detail_text(v: &Value) -> String {
    match &v["detail"] {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn parse_http(status: u16, body: &str) -> Result<Value, String> {
    let ok = (200..300).contains(&status);
    let parsed = serde_json::from_str::<Value>(body);
    match (ok, parsed) {
        (true, Ok(v)) => Ok(v),
        (true, Err(_)) if body.trim().is_empty() => Ok(json!({})),
        (true, Err(_)) => Ok(json!({"raw": body})),
        (false, Ok(v)) => Err(format!("HTTP {status}: {}", detail_text(&v))),
        (false, Err(_)) => Err(format!("HTTP {status}: {}", body.trim())),
    }
}

/// REST helper with DELETE/PUT/PATCH/POST — lib.rs's rest_call only covers GET/POST/PATCH, and
/// profile rename/delete are `PATCH|DELETE /api/profiles/<name>` (apps/desktop/src/api/profiles.ts).
fn http_json(
    base: &str,
    token: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Result<Value, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(180)))
        .http_status_as_error(false)
        .build()
        .into();
    let url = format!("{}{path}", base.trim().trim_end_matches('/'));
    let auth = |r: ureq::RequestBuilder<ureq::typestate::WithoutBody>| {
        r.header("X-Hermes-Session-Token", token)
    };
    let resp = match (method, body) {
        ("GET", _) => auth(agent.get(&url)).call(),
        ("POST", Some(b)) => agent
            .post(&url)
            .header("X-Hermes-Session-Token", token)
            .send_json(&b),
        ("PATCH", Some(b)) => agent
            .patch(&url)
            .header("X-Hermes-Session-Token", token)
            .send_json(&b),
        ("PUT", Some(b)) => agent
            .put(&url)
            .header("X-Hermes-Session-Token", token)
            .send_json(&b),
        ("DELETE", _) => auth(agent.delete(&url)).call(),
        _ => return Err(format!("unsupported request {method} {path}")),
    };
    let mut resp = resp.map_err(|e| format!("network: {e}"))?;
    let status = resp.status().as_u16();
    let text = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("HTTP {status}: unreadable body ({e})"))?;
    parse_http(status, &text)
}

// ── state ────────────────────────────────────────────────────────────────────────────────────

#[derive(Default)]
pub(crate) struct State {
    rows: Vec<Row>,
    list_rx: Option<Answer>,
    counts: Option<HashMap<String, u64>>,
    counts_err: bool,
    counts_rx: Option<Answer>,
    query: String,
    sel: Option<String>,
    describe_rx: Option<Answer>,
    loaded: Option<Describe>,
    edit: Describe,
    skill_q: String,
    save_rx: Option<Answer>,
    saving: bool,
    pending_model: Option<(String, String, String)>,
    /// (profile, model, provider, confirm_message) from profiles.configure confirm_required.
    confirm_model: Option<(String, String, String, String)>,
    err: String,
    // create
    show_create: bool,
    c_name: String,
    c_desc: String,
    c_clone: String,
    c_soul: String,
    c_model: String,
    c_provider: String,
    create_rx: Option<Answer>,
    creating: bool,
    // rename
    show_rename: bool,
    r_name: String,
    rename_rx: Option<Answer>,
    renaming: bool,
    // delete
    show_delete: bool,
    d_name: String,
    d_typed: String,
    delete_rx: Option<Answer>,
    deleting: bool,
    // export / import
    export_output: String,
    export_archive: String,
    export_rx: Option<Answer>,
    exporting: bool,
    show_import: bool,
    i_archive: String,
    i_name: String,
    import_rx: Option<Answer>,
    importing: bool,
    // avatar
    asset_rx: Option<Answer>,
    asset_note: String,
    set_asset_rx: Option<Answer>,
    setting_asset: bool,
}

#[derive(Default)]
struct DetailAct {
    back: bool,
    start_chat: bool,
    rename: bool,
    delete: bool,
    revert: bool,
    save: bool,
    export: bool,
    set_ink: bool,
    clear_avatar: bool,
}

// ── painting helpers ─────────────────────────────────────────────────────────────────────────

fn uv() -> egui::Rect {
    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0))
}

fn paint_ink(p: &egui::Painter, ctx: &egui::Context, rect: egui::Rect, name: &str) {
    if let Some(tex) = avatars::texture(ctx, name, (rect.width() * 2.0).ceil() as u32) {
        p.image(tex.id(), rect, uv(), Color32::WHITE);
    } else {
        paint_avatar(p, rect.center(), rect.width() * 0.5, name);
    }
}

fn avatar_widget(ui: &mut egui::Ui, ctx: &egui::Context, name: &str, size: f32) {
    let (r, p) = ui.allocate_painter(egui::vec2(size, size), Sense::hover());
    paint_ink(&p, ctx, r.rect, name);
}

/// One agent row: shaded portrait avatar, display name, description / model / counts. Touch height on phone.
fn agent_row(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    r: &Row,
    chats_txt: &str,
    selected: bool,
    wide: bool,
) -> egui::Response {
    let h = if wide { 76.0 } else { 86.0 };
    let (resp, p) = ui.allocate_painter(egui::vec2(ui.available_width(), h), Sense::click());
    let rect = resp.rect;
    if selected {
        p.rect_filled(
            rect,
            12.0,
            if wide {
                D_ACTIVE
            } else {
                Color32::from_white_alpha(26)
            },
        );
    } else if resp.hovered() {
        p.rect_filled(
            rect,
            12.0,
            if wide {
                D_CARD
            } else {
                Color32::from_white_alpha(10)
            },
        );
    }
    let av = if wide { 46.0 } else { 48.0 };
    let av_rect = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 8.0, rect.center().y - av * 0.5),
        egui::vec2(av, av),
    );
    paint_ink(&p, ctx, av_rect, &r.name);
    let x = av_rect.right() + 12.0;
    let right_res = if r.is_default { 68.0 } else { 4.0 };
    let w = (rect.right() - x - right_res - 6.0).max(40.0);
    let line = |text: &str, size: f32, color: Color32, fam: FontFamily, y: f32| {
        let mut job =
            egui::text::LayoutJob::simple(text.to_string(), FontId::new(size, fam), color, w);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let g = p.layout_job(job);
        p.galley(egui::pos2(x, rect.top() + y), g, color);
    };
    let title = if r.display.is_empty() {
        r.name.as_str()
    } else {
        r.display.as_str()
    };
    let (ty, sy1, sy2, t_, s1_, s2_) = if wide {
        (8.0, 32.0, 51.0, 18.0, 13.0, 12.0)
    } else {
        (7.0, 33.0, 55.0, 19.0, 14.0, 12.0)
    };
    line(title, t_, Color32::WHITE, bold(), ty);
    let sub1 = if !r.description.is_empty() {
        r.description.clone()
    } else if !r.model.is_empty() {
        match (r.model.is_empty(), r.provider.is_empty()) {
            (false, false) => format!("{} · {}", r.model, r.provider),
            _ => r.model.clone(),
        }
    } else {
        "No description".to_string()
    };
    line(&sub1, s1_, MUTED, FontFamily::Proportional, sy1);
    let model_txt = if r.model.is_empty() {
        "no model pin".to_string()
    } else if r.provider.is_empty() {
        r.model.clone()
    } else {
        format!("{} · {}", r.model, r.provider)
    };
    let sub2 = format!("{chats_txt} · {} skills · {model_txt}", r.skill_count);
    line(&sub2, s2_, MUTED, FontFamily::Proportional, sy2);
    if r.is_default {
        p.text(
            egui::pos2(rect.right() - 10.0, rect.top() + 14.0),
            Align2::RIGHT_TOP,
            "Default",
            FontId::new(12.0, FontFamily::Proportional),
            if wide { D_HEAD } else { ACCENT },
        );
    }
    resp
}

/// Toggle row with a 46px touch target on phone; returns the click response.
fn toggle_row(
    ui: &mut egui::Ui,
    label: &str,
    sub: &str,
    on: &mut bool,
    wide: bool,
) -> egui::Response {
    let h = if wide { 34.0 } else { 46.0 };
    let (r, p) = ui.allocate_painter(egui::vec2(ui.available_width(), h), Sense::click());
    if r.hovered() {
        p.rect_filled(r.rect, 8.0, Color32::from_white_alpha(8));
    }
    let box_r = egui::Rect::from_min_size(
        egui::pos2(r.rect.left() + 6.0, r.rect.center().y - 10.0),
        egui::vec2(20.0, 20.0),
    );
    let tone = if *on {
        if wide {
            D_PRIMARY
        } else {
            ACCENT
        }
    } else {
        Color32::from_gray(96)
    };
    p.rect(
        box_r,
        4.0,
        if *on { tone } else { Color32::TRANSPARENT },
        Stroke::new(1.5, tone),
        egui::StrokeKind::Inside,
    );
    if *on {
        let check = vec![
            egui::pos2(box_r.left() + 4.0, box_r.center().y),
            egui::pos2(box_r.left() + 8.5, box_r.bottom() - 5.0),
            egui::pos2(box_r.right() - 4.0, box_r.top() + 5.0),
        ];
        p.add(egui::Shape::line(check, Stroke::new(2.4, Color32::WHITE)));
    }
    let tx = box_r.right() + 10.0;
    let w = (r.rect.right() - tx - if sub.is_empty() { 6.0 } else { 78.0 }).max(40.0);
    let mut job = egui::text::LayoutJob::simple(
        label.to_string(),
        FontId::new(if wide { 16.0 } else { 18.0 }, FontFamily::Proportional),
        Color32::from_gray(232),
        w,
    );
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let g = p.layout_job(job);
    p.galley(
        egui::pos2(tx, r.rect.center().y - g.size().y / 2.0),
        g,
        Color32::from_gray(232),
    );
    if !sub.is_empty() {
        p.text(
            egui::pos2(r.rect.right() - 6.0, r.rect.center().y),
            Align2::RIGHT_CENTER,
            sub,
            FontId::new(12.0, FontFamily::Proportional),
            MUTED,
        );
    }
    if r.clicked() {
        *on = !*on;
    }
    r
}

fn heading_color(wide: bool) -> Color32 {
    if wide {
        D_HEAD
    } else {
        Color32::WHITE
    }
}

fn chats_label(st: &State, name: &str) -> String {
    match &st.counts {
        None => "chats: …".to_string(),
        Some(_) if st.counts_err => "chats: n/a".to_string(),
        Some(m) => format!("{} chats", m.get(name).copied().unwrap_or(0)),
    }
}

// ── list ─────────────────────────────────────────────────────────────────────────────────────

fn render_list(
    ui: &mut egui::Ui,
    st: &mut State,
    ctx: &egui::Context,
    wide: bool,
    pick: &mut Option<String>,
) {
    let q = st.query.trim().to_lowercase();
    if st.rows.is_empty() {
        if st.list_rx.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Loading agents…").color(MUTED));
            });
        } else {
            ui.label(RichText::new("No agents yet.").color(MUTED));
            ui.label(
                RichText::new("Create one with New agent.")
                    .color(MUTED)
                    .size(14.0),
            );
        }
        return;
    }
    let idxs: Vec<usize> = st
        .rows
        .iter()
        .enumerate()
        .filter(|(_, r)| {
            q.is_empty()
                || r.name.to_lowercase().contains(&q)
                || r.display.to_lowercase().contains(&q)
                || r.description.to_lowercase().contains(&q)
                || r.model.to_lowercase().contains(&q)
        })
        .map(|(i, _)| i)
        .collect();
    if idxs.is_empty() {
        ui.label(RichText::new(format!("No agents match \"{}\".", st.query.trim())).color(MUTED));
        return;
    }
    ui.label(
        RichText::new(format!("{} agents", idxs.len()))
            .color(MUTED)
            .size(13.0),
    );
    for i in idxs {
        let r = st.rows[i].clone();
        let chats_txt = chats_label(st, &r.name);
        let selected = st.sel.as_deref() == Some(r.name.as_str());
        if agent_row(ui, ctx, &r, &chats_txt, selected, wide).clicked() {
            *pick = Some(r.name.clone());
        }
    }
    if st.list_rx.is_some() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("Refreshing…").color(MUTED).size(13.0));
        });
    }
}

// ── detail editor ────────────────────────────────────────────────────────────────────────────

fn render_detail(
    ui: &mut egui::Ui,
    st: &mut State,
    ctx: &egui::Context,
    wide: bool,
    act: &mut DetailAct,
) {
    let Some(name) = st.sel.clone() else {
        ui.label(RichText::new("Select an agent to edit it.").color(MUTED));
        return;
    };
    let btn_h = if wide { 32.0 } else { 44.0 };
    if !wide
        && ui
            .add(egui::Button::new("‹ Back to agents").min_size(egui::vec2(0.0, 44.0)))
            .clicked()
    {
        act.back = true;
    }
    let row = st
        .rows
        .iter()
        .find(|r| r.name == name)
        .cloned()
        .unwrap_or_else(|| Row {
            display: name.clone(),
            ..Row {
                name: name.clone(),
                ..Default::default()
            }
        });
    let display = if row.display.is_empty() {
        name.clone()
    } else {
        row.display.clone()
    };
    let chats_txt = chats_label(st, &name);

    ui.horizontal(|ui| {
        let size = if wide { 76.0 } else { 64.0 };
        avatar_widget(ui, ctx, &name, size);
        ui.vertical(|ui| {
            ui.label(
                RichText::new(&display)
                    .font(FontId::new(if wide { 24.0 } else { 22.0 }, bold()))
                    .color(heading_color(wide)),
            );
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(&name).color(MUTED).size(13.0));
                if row.is_default {
                    ui.label(
                        RichText::new("Default")
                            .color(if wide { D_HEAD } else { ACCENT })
                            .size(13.0),
                    );
                }
            });
            ui.label(RichText::new(&row.path).color(MUTED).size(12.0));
            ui.label(RichText::new(&chats_txt).color(MUTED).size(13.0));
        });
    });

    let dirty = st
        .loaded
        .as_ref()
        .map(|l| describe_dirty(l, &st.edit))
        .unwrap_or(false);
    let can_save = dirty && !st.saving && st.loaded.is_some();
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        if ui
            .add(egui::Button::new("Start chat").min_size(egui::vec2(0.0, btn_h)))
            .clicked()
        {
            act.start_chat = true;
        }
        if ui
            .add(egui::Button::new("Rename…").min_size(egui::vec2(0.0, btn_h)))
            .clicked()
        {
            act.rename = true;
        }
        let save_label = if st.saving {
            "Saving…"
        } else {
            "Save changes"
        };
        if ui
            .add_enabled(
                can_save,
                egui::Button::new(save_label).min_size(egui::vec2(0.0, btn_h)),
            )
            .clicked()
        {
            act.save = true;
        }
        if ui
            .add_enabled(
                dirty && !st.saving,
                egui::Button::new("Revert").min_size(egui::vec2(0.0, btn_h)),
            )
            .clicked()
        {
            act.revert = true;
        }
        if row.is_default {
            ui.add_enabled(
                false,
                egui::Button::new("Delete").min_size(egui::vec2(0.0, btn_h)),
            );
        } else if ui
            .add(egui::Button::new("Delete…").min_size(egui::vec2(0.0, btn_h)))
            .clicked()
        {
            act.delete = true;
        }
    });
    if !st.err.is_empty() {
        ui.add(egui::Label::new(RichText::new(&st.err).color(ERR_RED).size(14.0)).wrap());
    }
    if dirty && !st.saving {
        ui.label(RichText::new("Unsaved changes").color(MUTED).size(12.0));
    }

    if st.loaded.is_none() {
        if st.describe_rx.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Loading profile…").color(MUTED));
            });
        } else {
            ui.label(
                RichText::new("Profile snapshot not loaded. Press Refresh to try again.")
                    .color(MUTED),
            );
        }
    } else {
        ui.add_space(8.0);
        ui.label(RichText::new("Description").color(MUTED).size(13.0));
        ui.add(
            egui::TextEdit::multiline(&mut st.edit.description)
                .desired_rows(2)
                .desired_width(f32::INFINITY)
                .hint_text("One-line description shown in the agent list"),
        );
        ui.add_space(6.0);
        ui.label(
            RichText::new("Model pin (provider + model)")
                .color(MUTED)
                .size(13.0),
        );
        if wide {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut st.edit.provider)
                        .desired_width(140.0)
                        .hint_text("provider"),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut st.edit.model)
                        .desired_width(ui.available_width())
                        .hint_text("model id"),
                );
            });
        } else {
            ui.add(
                egui::TextEdit::singleline(&mut st.edit.provider)
                    .desired_width(f32::INFINITY)
                    .hint_text("provider"),
            );
            ui.add(
                egui::TextEdit::singleline(&mut st.edit.model)
                    .desired_width(f32::INFINITY)
                    .hint_text("model id"),
            );
        }
        if st.edit.model.trim().is_empty()
            && st.edit.provider.trim().is_empty()
            && !st
                .loaded
                .as_ref()
                .map(|l| l.model.is_empty() && l.provider.is_empty())
                .unwrap_or(true)
        {
            ui.label(
                RichText::new("Clearing both fields does not unset a model pin: the gateway RPC only sets model+provider (use the CLI).")
                    .color(MUTED)
                    .size(12.0),
            );
        }
        ui.add_space(6.0);
        ui.label(RichText::new("SOUL.md").color(MUTED).size(13.0));
        ui.add(
            egui::TextEdit::multiline(&mut st.edit.soul)
                .code_editor()
                .desired_rows(10)
                .desired_width(f32::INFINITY)
                .hint_text("Persona and instructions for this agent"),
        );

        ui.add_space(8.0);
        let (on, total) = (
            st.edit.skills.iter().filter(|(_, on)| *on).count(),
            st.edit.skills.len(),
        );
        egui::CollapsingHeader::new(format!("Skills ({on}/{total} enabled)")).show(ui, |ui| {
            if total == 0 {
                ui.label(
                    RichText::new("No installed skills found for this profile.")
                        .color(MUTED)
                        .size(14.0),
                );
                return;
            }
            ui.add(
                egui::TextEdit::singleline(&mut st.skill_q)
                    .hint_text("Filter skills")
                    .desired_width(f32::INFINITY),
            );
            let q = st.skill_q.trim().to_lowercase();
            let idxs: Vec<usize> = st
                .edit
                .skills
                .iter()
                .enumerate()
                .filter(|(_, (n, _))| q.is_empty() || n.to_lowercase().contains(&q))
                .map(|(i, _)| i)
                .collect();
            if idxs.is_empty() {
                ui.label(
                    RichText::new("No skills match the filter.")
                        .color(MUTED)
                        .size(13.0),
                );
            }
            for i in idxs {
                let label = st.edit.skills[i].0.clone();
                toggle_row(ui, &label, "", &mut st.edit.skills[i].1, wide);
            }
        });

        let ts_on = st.edit.toolsets.iter().filter(|t| t.enabled).count();
        egui::CollapsingHeader::new(format!("Toolsets ({ts_on}/{})", st.edit.toolsets.len())).show(
            ui,
            |ui| {
                if st.edit.toolsets.is_empty() {
                    ui.label(
                        RichText::new("No configurable toolsets reported for this profile.")
                            .color(MUTED)
                            .size(14.0),
                    );
                    return;
                }
                for i in 0..st.edit.toolsets.len() {
                    let label = format!(
                        "{} ({})",
                        st.edit.toolsets[i].label, st.edit.toolsets[i].name
                    );
                    let sub = format!("{} tools", st.edit.toolsets[i].tool_count);
                    toggle_row(ui, &label, &sub, &mut st.edit.toolsets[i].enabled, wide);
                }
            },
        );

        let mcp_on = st.edit.mcp.iter().filter(|(_, _, on)| *on).count();
        egui::CollapsingHeader::new(format!("MCP servers ({mcp_on}/{})", st.edit.mcp.len())).show(
            ui,
            |ui| {
                if st.edit.mcp.is_empty() {
                    ui.label(
                        RichText::new("No MCP servers configured for this profile.")
                            .color(MUTED)
                            .size(14.0),
                    );
                    return;
                }
                for i in 0..st.edit.mcp.len() {
                    let label = st.edit.mcp[i].0.clone();
                    let transport = st.edit.mcp[i].1.clone();
                    toggle_row(ui, &label, &transport, &mut st.edit.mcp[i].2, wide);
                }
            },
        );
    }

    // Avatar asset (profiles.get_asset shows what is stored; set_asset writes the generated portrait PNG).
    ui.add_space(14.0);
    ui.label(
        RichText::new("Avatar")
            .font(FontId::new(18.0, bold()))
            .color(heading_color(wide)),
    );
    ui.label(RichText::new(&st.asset_note).color(MUTED).size(13.0));
    ui.horizontal_wrapped(|ui| {
        let ink_label = if st.setting_asset {
            "Setting…"
        } else {
            "Use generated portrait avatar"
        };
        if ui
            .add_enabled(
                !st.setting_asset,
                egui::Button::new(ink_label).min_size(egui::vec2(0.0, btn_h)),
            )
            .clicked()
        {
            act.set_ink = true;
        }
        if ui
            .add_enabled(
                !st.setting_asset,
                egui::Button::new("Clear avatar").min_size(egui::vec2(0.0, btn_h)),
            )
            .clicked()
        {
            act.clear_avatar = true;
        }
    });

    // Export (REST POST /api/profiles/<name>/export writes the archive on the gateway machine).
    ui.add_space(14.0);
    ui.label(
        RichText::new("Share")
            .font(FontId::new(18.0, bold()))
            .color(heading_color(wide)),
    );
    ui.label(
        RichText::new("Export writes a .tar.gz on the gateway machine (credentials excluded).")
            .color(MUTED)
            .size(13.0),
    );
    ui.add(
        egui::TextEdit::singleline(&mut st.export_output)
            .hint_text("Output path (blank = gateway export folder)")
            .desired_width(f32::INFINITY),
    );
    let exp_label = if st.exporting {
        "Exporting…"
    } else {
        "Export .tar.gz"
    };
    if ui
        .add_enabled(
            !st.exporting,
            egui::Button::new(exp_label).min_size(egui::vec2(0.0, btn_h)),
        )
        .clicked()
    {
        act.export = true;
    }
    if !st.export_archive.is_empty() {
        ui.add(
            egui::Label::new(
                RichText::new(format!("Archive: {}", st.export_archive))
                    .color(MUTED)
                    .size(13.0),
            )
            .wrap(),
        );
    }
}

// ── HermesApp glue ───────────────────────────────────────────────────────────────────────────

impl HermesApp {
    /// Called each time the user navigates to this screen: kick off loads here.
    pub(crate) fn agents_open(&mut self) {
        if !self.wide {
            // Phone opens on the list; the detail replaces it after a tap.
            self.agents.sel = None;
        }
        self.agents.err.clear();
        self.agents_reload();
    }

    fn agents_reload(&mut self) {
        if let Some(c) = &self.client {
            let list = c.call("profiles.list", json!({"include_sessions": false}));
            self.agents.list_rx = Some(list);
            let counts = self.rest(
                "GET",
                "/api/profiles/sessions?limit=1&archived=exclude".into(),
                None,
            );
            self.agents.counts_rx = Some(counts);
        }
    }

    fn agents_load_detail(&mut self, name: &str) {
        self.agents.loaded = None;
        self.agents.describe_rx = None;
        self.agents.skill_q.clear();
        self.agents.asset_note = "Loading stored avatar…".into();
        self.agents.asset_rx = None;
        if let Some(c) = &self.client {
            let d = c.call("profiles.describe", json!({"name": name}));
            let a = c.call(
                "profiles.get_asset",
                json!({"name": name, "asset": "avatar"}),
            );
            self.agents.describe_rx = Some(d);
            self.agents.asset_rx = Some(a);
        }
    }

    /// REST call with GET/POST/PATCH/PUT/DELETE and the auth header.
    fn agents_rest(&self, method: &'static str, path: String, body: Option<Value>) -> Answer {
        let (tx, rx) = channel();
        let (base, token, ctx) = (
            self.settings.base_url.clone(),
            self.settings.token.trim().to_string(),
            self.ctx.clone(),
        );
        std::thread::spawn(move || {
            let _ = tx.send(http_json(&base, &token, method, &path, body));
            ctx.request_repaint();
        });
        rx
    }

    fn agents_poll(&mut self) {
        let mut reload_list = false;
        let mut load_detail_for: Option<String> = None;

        if let Some(rx) = &self.agents.list_rx {
            if let Ok(res) = rx.try_recv() {
                self.agents.list_rx = None;
                match res {
                    Ok(v) => {
                        self.agents.rows = parse_profiles(&v);
                        let valid = self
                            .agents
                            .sel
                            .as_ref()
                            .map(|s| self.agents.rows.iter().any(|r| &r.name == s))
                            .unwrap_or(false);
                        if !valid {
                            let pick = if self.wide {
                                self.agents
                                    .rows
                                    .iter()
                                    .find(|r| r.is_default)
                                    .or_else(|| self.agents.rows.first())
                                    .map(|r| r.name.clone())
                            } else {
                                None
                            };
                            self.agents.sel = pick.clone();
                            if let Some(n) = pick {
                                load_detail_for = Some(n);
                            }
                        }
                    }
                    Err(e) => self.status = format!("Failed: profiles.list: {e}"),
                }
            }
        }
        if let Some(rx) = &self.agents.counts_rx {
            if let Ok(res) = rx.try_recv() {
                self.agents.counts_rx = None;
                match res {
                    Ok(v) => {
                        self.agents.counts = Some(parse_totals(&v));
                        self.agents.counts_err = false;
                    }
                    Err(_) => {
                        self.agents.counts = Some(HashMap::new());
                        self.agents.counts_err = true;
                    }
                }
            }
        }
        if let Some(rx) = &self.agents.describe_rx {
            if let Ok(res) = rx.try_recv() {
                self.agents.describe_rx = None;
                match res {
                    Ok(v) => {
                        let d = parse_describe(&v);
                        self.agents.edit = d.clone();
                        self.agents.loaded = Some(d);
                    }
                    Err(e) => self.status = format!("Failed: profiles.describe: {e}"),
                }
            }
        }
        if let Some(rx) = &self.agents.asset_rx {
            if let Ok(res) = rx.try_recv() {
                self.agents.asset_rx = None;
                match res {
                    Ok(v) => {
                        if v["found"].as_bool() == Some(true) {
                            let mime = text_of(&v["mime"]);
                            let size = v["size"].as_u64().unwrap_or(0);
                            self.agents.asset_note = format!(
                                "Stored avatar file: {} ({:.1} KB). The portrait shown here is generated from the agent name.",
                                if mime.is_empty() { "image" } else { &mime },
                                size as f64 / 1024.0
                            );
                        } else {
                            self.agents.asset_note =
                                "No stored avatar file; showing the generated portrait.".into();
                        }
                    }
                    Err(e) => self.agents.asset_note = format!("Avatar lookup failed: {e}"),
                }
            }
        }
        if let Some(rx) = &self.agents.set_asset_rx {
            if let Ok(res) = rx.try_recv() {
                self.agents.set_asset_rx = None;
                self.agents.setting_asset = false;
                match res {
                    Ok(v) => {
                        let size = v["size"].as_u64().unwrap_or(0);
                        if size == 0 {
                            self.agents.asset_note =
                                "No stored avatar file; showing the generated portrait.".into();
                            self.status = "Avatar cleared".into();
                        } else {
                            self.agents.asset_note = format!(
                                "Stored avatar file: image/png ({:.1} KB).",
                                size as f64 / 1024.0
                            );
                            self.status = format!("Avatar saved ({size} bytes)");
                        }
                    }
                    Err(e) => {
                        self.agents.err = format!("Failed: profiles.set_asset: {e}");
                        self.status = format!("Failed: profiles.set_asset: {e}");
                    }
                }
            }
        }
        if let Some(rx) = &self.agents.save_rx {
            if let Ok(res) = rx.try_recv() {
                self.agents.save_rx = None;
                self.agents.saving = false;
                match res {
                    Ok(v) => {
                        if v["confirm_required"].as_bool() == Some(true) {
                            let msg = text_of(&v["confirm_message"]);
                            if let Some((name, model, provider)) = self.agents.pending_model.clone()
                            {
                                self.agents.confirm_model = Some((name, model, provider, msg));
                                self.status = "Model switch needs confirmation".into();
                            } else {
                                self.status = format!(
                                    "Failed: {}",
                                    if msg.is_empty() {
                                        "confirmation required".to_string()
                                    } else {
                                        msg
                                    }
                                );
                            }
                        } else {
                            let applied_ok = v["applied"]
                                .as_object()
                                .map(|m| m.values().all(|b| b.as_bool().unwrap_or(false)))
                                .unwrap_or_else(|| v["ok"].as_bool().unwrap_or(true));
                            self.agents.pending_model = None;
                            if applied_ok {
                                let n = self.agents.sel.clone().unwrap_or_default();
                                self.status = format!("Saved {n}");
                                load_detail_for = self.agents.sel.clone();
                            } else {
                                self.status = format!(
                                    "Failed: some sections were not applied: {}",
                                    v["applied"]
                                );
                            }
                        }
                    }
                    Err(e) => self.status = format!("Failed: profiles.configure: {e}"),
                }
            }
        }
        if let Some(rx) = &self.agents.create_rx {
            if let Ok(res) = rx.try_recv() {
                self.agents.create_rx = None;
                self.agents.creating = false;
                match res {
                    Ok(v) => {
                        let n = text_of(&v["name"]);
                        let name = if n.is_empty() {
                            self.agents.c_name.trim().to_string()
                        } else {
                            n
                        };
                        self.agents.show_create = false;
                        self.agents.c_name.clear();
                        self.agents.c_desc.clear();
                        self.agents.c_clone.clear();
                        self.agents.c_soul.clear();
                        self.agents.c_model.clear();
                        self.agents.c_provider.clear();
                        self.status = format!("Created {name}");
                        self.agents.sel = Some(name.clone());
                        reload_list = true;
                        load_detail_for = Some(name);
                    }
                    Err(e) => {
                        let msg = format!("Failed: profiles.create: {e}");
                        self.agents.err = msg.clone();
                        self.status = msg;
                    }
                }
            }
        }
        if let Some(rx) = &self.agents.rename_rx {
            if let Ok(res) = rx.try_recv() {
                self.agents.rename_rx = None;
                self.agents.renaming = false;
                match res {
                    Ok(v) => {
                        let n = text_of(&v["name"]);
                        let name = if n.is_empty() {
                            self.agents.r_name.trim().to_string()
                        } else {
                            n
                        };
                        self.agents.show_rename = false;
                        self.status = format!("Renamed to {name}");
                        self.agents.sel = Some(name.clone());
                        reload_list = true;
                        load_detail_for = Some(name);
                    }
                    Err(e) => {
                        let msg = format!("Failed: rename: {e}");
                        self.agents.err = msg.clone();
                        self.status = msg;
                    }
                }
            }
        }
        if let Some(rx) = &self.agents.delete_rx {
            if let Ok(res) = rx.try_recv() {
                self.agents.delete_rx = None;
                self.agents.deleting = false;
                match res {
                    Ok(v) => {
                        let name = self.agents.d_name.clone();
                        self.agents.show_delete = false;
                        self.agents.d_typed.clear();
                        self.agents.d_name.clear();
                        if v["settlement_pending"].as_bool() == Some(true) {
                            self.status = format!(
                                "Deleted {name}; identity settlement pending (retry: {})",
                                text_of(&v["retry_command"])
                            );
                        } else {
                            self.status = format!("Deleted {name}");
                        }
                        self.agents.sel = None;
                        reload_list = true;
                    }
                    Err(e) => {
                        let msg = format!("Failed: delete: {e}");
                        self.agents.err = msg.clone();
                        self.status = msg;
                    }
                }
            }
        }
        if let Some(rx) = &self.agents.export_rx {
            if let Ok(res) = rx.try_recv() {
                self.agents.export_rx = None;
                self.agents.exporting = false;
                match res {
                    Ok(v) => {
                        let archive = text_of(&v["archive"]);
                        self.agents.export_archive = archive.clone();
                        self.status = if archive.is_empty() {
                            "Export finished".into()
                        } else {
                            format!("Exported to {archive}")
                        };
                    }
                    Err(e) => {
                        let msg = format!("Failed: export: {e}");
                        self.agents.err = msg.clone();
                        self.status = msg;
                    }
                }
            }
        }
        if let Some(rx) = &self.agents.import_rx {
            if let Ok(res) = rx.try_recv() {
                self.agents.import_rx = None;
                self.agents.importing = false;
                match res {
                    Ok(v) => {
                        let name = text_of(&v["name"]);
                        self.agents.show_import = false;
                        self.agents.i_archive.clear();
                        self.agents.i_name.clear();
                        self.status = format!("Imported {name}");
                        self.agents.sel = Some(name.clone());
                        reload_list = true;
                        load_detail_for = Some(name);
                    }
                    Err(e) => {
                        let msg = format!("Failed: import: {e}");
                        self.agents.err = msg.clone();
                        self.status = msg;
                    }
                }
            }
        }
        if reload_list {
            self.agents_reload();
        }
        if let Some(n) = load_detail_for {
            self.agents_load_detail(&n);
        }
    }

    fn agents_do_save(&mut self) {
        let Some(name) = self.agents.sel.clone() else {
            return;
        };
        let Some(loaded) = self.agents.loaded.clone() else {
            self.status = "Failed: profile snapshot not loaded".into();
            return;
        };
        let Some(payload) = build_configure(&name, &loaded, &self.agents.edit) else {
            self.status = "No changes to save".into();
            return;
        };
        let Some(c) = &self.client else {
            self.status = "Failed: not connected".into();
            return;
        };
        let rx = c.call("profiles.configure", payload.clone());
        self.agents.pending_model = match (payload["model"].as_str(), payload["provider"].as_str())
        {
            (Some(m), Some(p)) => Some((name.clone(), m.to_string(), p.to_string())),
            _ => None,
        };
        self.agents.saving = true;
        self.agents.err.clear();
        self.status = format!("Saving {name}…");
        self.agents.save_rx = Some(rx);
    }

    fn agents_confirm_model(&mut self) {
        let Some((name, model, provider, _)) = self.agents.confirm_model.take() else {
            return;
        };
        let Some(c) = &self.client else {
            self.status = "Failed: not connected".into();
            return;
        };
        let rx = c.call(
            "profiles.configure",
            json!({"name": name, "model": model, "provider": provider, "confirm_expensive_model": true}),
        );
        self.agents.pending_model = Some((name.clone(), model.clone(), provider));
        self.agents.saving = true;
        self.agents.err.clear();
        self.status = format!("Setting {model} on {name}…");
        self.agents.save_rx = Some(rx);
    }

    fn agents_do_create(&mut self) {
        let name = self.agents.c_name.trim().to_string();
        if !valid_profile_name(&name) {
            self.agents.err =
                "Failed: name must be a-z, 0-9, - or _ (max 64, starts with a letter or digit)"
                    .into();
            return;
        }
        let (m, p) = (
            self.agents.c_model.trim().to_string(),
            self.agents.c_provider.trim().to_string(),
        );
        if m.is_empty() != p.is_empty() {
            self.agents.err = "Failed: model and provider must both be set, or both blank".into();
            return;
        }
        let mut params = serde_json::Map::new();
        params.insert("name".into(), json!(name));
        if !self.agents.c_desc.trim().is_empty() {
            params.insert("description".into(), json!(self.agents.c_desc.trim()));
        }
        if !self.agents.c_clone.is_empty() {
            params.insert("clone_from".into(), json!(self.agents.c_clone));
        }
        if !self.agents.c_soul.trim().is_empty() {
            params.insert("soul".into(), json!(self.agents.c_soul));
        }
        if !m.is_empty() {
            params.insert("model".into(), json!(m));
            params.insert("provider".into(), json!(p));
        }
        let Some(c) = &self.client else {
            self.agents.err = "Failed: not connected".into();
            return;
        };
        let rx = c.call("profiles.create", Value::Object(params));
        self.agents.creating = true;
        self.agents.err.clear();
        self.status = format!("Creating {name}…");
        self.agents.create_rx = Some(rx);
    }

    fn agents_do_rename(&mut self) {
        let Some(cur) = self.agents.sel.clone() else {
            return;
        };
        let is_default = self
            .agents
            .rows
            .iter()
            .find(|r| r.name == cur)
            .map(|r| r.is_default)
            .unwrap_or(false);
        let new = match validate_rename(&cur, is_default, &self.agents.r_name) {
            Ok(n) => n,
            Err(e) => {
                self.agents.err = format!("Failed: {e}");
                return;
            }
        };
        let rx = self.agents_rest(
            "PATCH",
            format!("/api/profiles/{}", url_seg(&cur)),
            Some(json!({"new_name": new})),
        );
        self.agents.renaming = true;
        self.agents.err.clear();
        self.status = format!("Renaming {cur}…");
        self.agents.rename_rx = Some(rx);
    }

    fn agents_do_delete(&mut self) {
        let name = self.agents.d_name.clone();
        if let Err(e) = can_delete(&name) {
            self.agents.err = format!("Failed: {e}");
            return;
        }
        if self.agents.d_typed.trim() != name {
            self.agents.err = "Failed: type the agent name to confirm the delete".into();
            return;
        }
        let rx = self.agents_rest("DELETE", format!("/api/profiles/{}", url_seg(&name)), None);
        self.agents.deleting = true;
        self.agents.err.clear();
        self.status = format!("Deleting {name}…");
        self.agents.delete_rx = Some(rx);
    }

    fn agents_do_export(&mut self) {
        let Some(name) = self.agents.sel.clone() else {
            return;
        };
        if self.agents.exporting {
            return;
        }
        let output = self.agents.export_output.trim().to_string();
        let rx = self.agents_rest(
            "POST",
            format!("/api/profiles/{}/export", url_seg(&name)),
            Some(json!({"extra_files": {}, "output": output})),
        );
        self.agents.exporting = true;
        self.agents.err.clear();
        self.status = format!("Exporting {name}…");
        self.agents.export_rx = Some(rx);
    }

    fn agents_do_import(&mut self) {
        let archive = self.agents.i_archive.trim().to_string();
        if archive.is_empty() {
            self.agents.err = "Failed: archive path is required".into();
            return;
        }
        let name = self.agents.i_name.trim().to_string();
        if !name.is_empty() && !valid_profile_name(&name) {
            self.agents.err = "Failed: new name must be a-z, 0-9, - or _ (max 64)".into();
            return;
        }
        let body = json!({
            "archive": archive,
            "name": if name.is_empty() { Value::Null } else { json!(name) },
        });
        let rx = self.agents_rest("POST", "/api/profiles/import".into(), Some(body));
        self.agents.importing = true;
        self.agents.err.clear();
        self.status = "Importing archive…".into();
        self.agents.import_rx = Some(rx);
    }

    fn agents_do_set_ink(&mut self) {
        let Some(name) = self.agents.sel.clone() else {
            return;
        };
        if self.agents.setting_asset {
            return;
        }
        let bytes = match avatars::png(&name, 256) {
            Ok(b) => b,
            Err(e) => {
                self.agents.err = format!("Failed: render avatar: {e}");
                return;
            }
        };
        if bytes.len() > 2_000_000 {
            self.agents.err = format!(
                "Failed: avatar PNG too large ({} bytes, max 2 MB)",
                bytes.len()
            );
            return;
        }
        let data = format!("data:image/png;base64,{}", avatars::b64(&bytes));
        let Some(c) = &self.client else {
            self.agents.err = "Failed: not connected".into();
            return;
        };
        let rx = c.call(
            "profiles.set_asset",
            json!({"name": name, "asset": "avatar", "data": data}),
        );
        self.agents.setting_asset = true;
        self.agents.err.clear();
        self.status = format!("Saving avatar for {name}…");
        self.agents.set_asset_rx = Some(rx);
    }

    fn agents_do_clear_avatar(&mut self) {
        let Some(name) = self.agents.sel.clone() else {
            return;
        };
        if self.agents.setting_asset {
            return;
        }
        let Some(c) = &self.client else {
            self.agents.err = "Failed: not connected".into();
            return;
        };
        let rx = c.call(
            "profiles.set_asset",
            json!({"name": name, "asset": "avatar", "clear": true}),
        );
        self.agents.setting_asset = true;
        self.agents.err.clear();
        self.status = format!("Clearing avatar for {name}…");
        self.agents.set_asset_rx = Some(rx);
    }

    pub(crate) fn agents_ui(&mut self, ui: &mut egui::Ui) {
        if self.header(ui, "Agents") {
            return;
        }
        self.agents_poll();
        self.status_line(ui);
        let wide = self.wide;
        let ctx = ui.ctx().clone();

        let mut reload = false;
        let mut new_agent = false;
        let mut import_open = false;
        let mut pick: Option<String> = None;
        let mut dact = DetailAct::default();

        ui.horizontal_wrapped(|ui| {
            if !(!wide && self.agents.sel.is_some()) {
                let w = if wide { 260.0 } else { 170.0 };
                ui.add(
                    egui::TextEdit::singleline(&mut self.agents.query)
                        .hint_text("Search agents")
                        .desired_width(w),
                );
            }
            if ui.button("Refresh").clicked() {
                reload = true;
            }
            if ui.button("New agent").clicked() {
                new_agent = true;
            }
            if ui.button("Import…").clicked() {
                import_open = true;
            }
        });
        ui.separator();

        if wide {
            ui.horizontal_top(|ui| {
                let left_w = (ui.available_width() * 0.40).clamp(260.0, 360.0);
                let h = ui.available_height().max(160.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(left_w, h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("agents-list")
                            .auto_shrink(false)
                            .show(ui, |ui| {
                                render_list(ui, &mut self.agents, &ctx, wide, &mut pick)
                            });
                    },
                );
                ui.separator();
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("agents-detail")
                            .auto_shrink(false)
                            .show(ui, |ui| {
                                render_detail(ui, &mut self.agents, &ctx, wide, &mut dact)
                            });
                    },
                );
            });
        } else if self.agents.sel.is_some() {
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| {
                    render_detail(ui, &mut self.agents, &ctx, wide, &mut dact)
                });
        } else {
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| {
                    render_list(ui, &mut self.agents, &ctx, wide, &mut pick)
                });
        }

        if reload {
            self.agents_reload();
        }
        if new_agent {
            self.agents.show_create = true;
            self.agents.c_name.clear();
            self.agents.c_desc.clear();
            self.agents.c_clone.clear();
            self.agents.c_soul.clear();
            self.agents.c_model.clear();
            self.agents.c_provider.clear();
            self.agents.err.clear();
        }
        if import_open {
            self.agents.show_import = true;
            self.agents.i_archive.clear();
            self.agents.i_name.clear();
            self.agents.err.clear();
        }
        if let Some(name) = pick {
            let changed = self.agents.sel.as_deref() != Some(name.as_str());
            self.agents.sel = Some(name.clone());
            if changed {
                self.agents_load_detail(&name);
            }
        }
        if dact.back {
            self.agents.sel = None;
            self.agents.err.clear();
        }
        if dact.revert {
            if let Some(l) = self.agents.loaded.clone() {
                self.agents.edit = l;
            }
            self.agents.err.clear();
        }
        if dact.save {
            self.agents_do_save();
        }
        if dact.start_chat {
            if let Some(name) = self.agents.sel.clone() {
                if self.client.is_some() {
                    self.open_new_chat(Some(name));
                    return;
                }
                self.status = "Failed: not connected".into();
            }
        }
        if dact.rename {
            if let Some(name) = self.agents.sel.clone() {
                let row = self.agents.rows.iter().find(|r| r.name == name);
                self.agents.r_name = match row {
                    Some(r) if r.is_default => r.display.clone(),
                    _ => name,
                };
                self.agents.err.clear();
                self.agents.show_rename = true;
            }
        }
        if dact.delete {
            if let Some(name) = self.agents.sel.clone() {
                self.agents.d_name = name;
                self.agents.d_typed.clear();
                self.agents.err.clear();
                self.agents.show_delete = true;
            }
        }
        if dact.export {
            self.agents_do_export();
        }
        if dact.set_ink {
            self.agents_do_set_ink();
        }
        if dact.clear_avatar {
            self.agents_do_clear_avatar();
        }
        self.agents_dialogs(&ctx);
    }

    fn agents_dialogs(&mut self, ctx: &egui::Context) {
        let wide = self.wide;
        let max_w =
            (ctx.content_rect().width() - 32.0).clamp(260.0, if wide { 480.0 } else { 420.0 });
        let btn_h = if wide { 34.0 } else { 46.0 };
        let names: Vec<String> = self.agents.rows.iter().map(|r| r.name.clone()).collect();
        let sel = self.agents.sel.clone();

        if self.agents.show_create {
            let mut submit = false;
            let mut cancel = false;
            egui::Window::new("New agent")
                .collapsible(false)
                .resizable(false)
                .default_width(max_w)
                .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .show(ctx, |ui| {
                    ui.set_max_width(max_w);
                    egui::ScrollArea::vertical()
                        .max_height(if wide { 540.0 } else { 420.0 })
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("Name (a-z, 0-9, - and _, max 64)")
                                    .color(MUTED)
                                    .size(13.0),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut self.agents.c_name)
                                    .hint_text("my-agent")
                                    .desired_width(f32::INFINITY),
                            );
                            ui.add_space(6.0);
                            ui.label(RichText::new("Description").color(MUTED).size(13.0));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.agents.c_desc)
                                    .hint_text("What this agent does")
                                    .desired_width(f32::INFINITY),
                            );
                            ui.add_space(6.0);
                            ui.label(RichText::new("Clone from").color(MUTED).size(13.0));
                            egui::ComboBox::from_id_salt("agents-clone")
                                .width((ui.available_width() - 8.0).max(120.0))
                                .selected_text(if self.agents.c_clone.is_empty() {
                                    "Fresh profile".to_string()
                                } else {
                                    self.agents.c_clone.clone()
                                })
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut self.agents.c_clone,
                                        String::new(),
                                        "Fresh profile",
                                    );
                                    for n in &names {
                                        ui.selectable_value(&mut self.agents.c_clone, n.clone(), n);
                                    }
                                });
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("Model pin (optional, provider + model)")
                                    .color(MUTED)
                                    .size(13.0),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut self.agents.c_provider)
                                    .hint_text("provider")
                                    .desired_width(f32::INFINITY),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut self.agents.c_model)
                                    .hint_text("model id")
                                    .desired_width(f32::INFINITY),
                            );
                            ui.add_space(6.0);
                            ui.label(RichText::new("SOUL.md (optional)").color(MUTED).size(13.0));
                            ui.add(
                                egui::TextEdit::multiline(&mut self.agents.c_soul)
                                    .code_editor()
                                    .desired_rows(5)
                                    .desired_width(f32::INFINITY)
                                    .hint_text(
                                        "Persona and instructions (blank keeps the cloned persona)",
                                    ),
                            );
                            if !self.agents.err.is_empty() {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&self.agents.err).color(ERR_RED).size(14.0),
                                    )
                                    .wrap(),
                                );
                            }
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                if ui
                                    .add(
                                        egui::Button::new("Cancel")
                                            .min_size(egui::vec2(0.0, btn_h)),
                                    )
                                    .clicked()
                                {
                                    cancel = true;
                                }
                                let ok = valid_profile_name(self.agents.c_name.trim())
                                    && !self.agents.creating;
                                let label = if self.agents.creating {
                                    "Creating…"
                                } else {
                                    "Create agent"
                                };
                                if ui
                                    .add_enabled(
                                        ok,
                                        egui::Button::new(label).min_size(egui::vec2(0.0, btn_h)),
                                    )
                                    .clicked()
                                {
                                    submit = true;
                                }
                            });
                        });
                });
            if cancel {
                self.agents.show_create = false;
                self.agents.err.clear();
            }
            if submit {
                self.agents_do_create();
            }
        }

        if self.agents.show_rename {
            let cur = sel.clone().unwrap_or_default();
            let is_default = self
                .agents
                .rows
                .iter()
                .find(|r| r.name == cur)
                .map(|r| r.is_default)
                .unwrap_or(false);
            let mut submit = false;
            let mut cancel = false;
            let title = if is_default {
                "Rename default agent"
            } else {
                "Rename agent"
            };
            egui::Window::new(title)
                .collapsible(false)
                .resizable(false)
                .default_width(max_w)
                .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .show(ctx, |ui| {
                    ui.set_max_width(max_w);
                    ui.label(
                        RichText::new(if is_default {
                            "Display name (presentation only; the profile id stays default)."
                        } else {
                            "New profile name: a-z, 0-9, - and _ (max 64). The profile folder and chats move with it."
                        })
                        .color(MUTED)
                        .size(13.0),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut self.agents.r_name)
                            .desired_width(f32::INFINITY),
                    );
                    if !self.agents.err.is_empty() {
                        ui.add(egui::Label::new(RichText::new(&self.agents.err).color(ERR_RED).size(14.0)).wrap());
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add(egui::Button::new("Cancel").min_size(egui::vec2(0.0, btn_h))).clicked() {
                            cancel = true;
                        }
                        let new = self.agents.r_name.trim();
                        let ok = !self.agents.renaming
                            && if is_default {
                                !new.is_empty()
                            } else {
                                valid_profile_name(new) && new != cur
                            };
                        let label = if self.agents.renaming { "Renaming…" } else { "Rename" };
                        if ui.add_enabled(ok, egui::Button::new(label).min_size(egui::vec2(0.0, btn_h))).clicked() {
                            submit = true;
                        }
                    });
                });
            if cancel {
                self.agents.show_rename = false;
                self.agents.err.clear();
            }
            if submit {
                self.agents_do_rename();
            }
        }

        if self.agents.show_delete {
            let target = self.agents.d_name.clone();
            let deletable = can_delete(&target).is_ok();
            let mut submit = false;
            let mut cancel = false;
            egui::Window::new("Delete agent")
                .collapsible(false)
                .resizable(false)
                .default_width(max_w)
                .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .show(ctx, |ui| {
                    ui.set_max_width(max_w);
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!(
                                "Delete agent \"{target}\"? This removes its profile folder (chats, SOUL.md, config) from the gateway machine."
                            ))
                            .size(15.0),
                        )
                        .wrap(),
                    );
                    if !deletable {
                        ui.label(RichText::new("The default profile cannot be deleted.").color(ERR_RED).size(14.0));
                    } else {
                        ui.add_space(6.0);
                        ui.label(RichText::new(format!("Type {target} to confirm:")).color(MUTED).size(13.0));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.agents.d_typed)
                                .hint_text(&target)
                                .desired_width(f32::INFINITY),
                        );
                    }
                    if !self.agents.err.is_empty() {
                        ui.add(egui::Label::new(RichText::new(&self.agents.err).color(ERR_RED).size(14.0)).wrap());
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add(egui::Button::new("Cancel").min_size(egui::vec2(0.0, btn_h))).clicked() {
                            cancel = true;
                        }
                        if deletable {
                            let ok = self.agents.d_typed.trim() == target && !self.agents.deleting;
                            let label = if self.agents.deleting { "Deleting…" } else { "Delete agent" };
                            let b = egui::Button::new(RichText::new(label).color(Color32::WHITE))
                                .fill(Color32::from_rgb(170, 44, 44))
                                .min_size(egui::vec2(0.0, btn_h));
                            if ui.add_enabled(ok, b).clicked() {
                                submit = true;
                            }
                        }
                    });
                });
            if cancel {
                self.agents.show_delete = false;
                self.agents.err.clear();
            }
            if submit {
                self.agents_do_delete();
            }
        }

        if self.agents.show_import {
            let mut submit = false;
            let mut cancel = false;
            egui::Window::new("Import agent archive")
                .collapsible(false)
                .resizable(false)
                .default_width(max_w)
                .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .show(ctx, |ui| {
                    ui.set_max_width(max_w);
                    ui.label(
                        RichText::new("Path to a profile .tar.gz on the gateway machine (from Export or `hermes profile export`).")
                            .color(MUTED)
                            .size(13.0),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut self.agents.i_archive)
                            .hint_text("/path/to/agent.tar.gz")
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(6.0);
                    ui.label(RichText::new("New agent name (optional; blank uses the archive name)").color(MUTED).size(13.0));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.agents.i_name)
                            .hint_text("imported-agent")
                            .desired_width(f32::INFINITY),
                    );
                    if !self.agents.err.is_empty() {
                        ui.add(egui::Label::new(RichText::new(&self.agents.err).color(ERR_RED).size(14.0)).wrap());
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add(egui::Button::new("Cancel").min_size(egui::vec2(0.0, btn_h))).clicked() {
                            cancel = true;
                        }
                        let ok = !self.agents.i_archive.trim().is_empty() && !self.agents.importing;
                        let label = if self.agents.importing { "Importing…" } else { "Import" };
                        if ui.add_enabled(ok, egui::Button::new(label).min_size(egui::vec2(0.0, btn_h))).clicked() {
                            submit = true;
                        }
                    });
                });
            if cancel {
                self.agents.show_import = false;
                self.agents.err.clear();
            }
            if submit {
                self.agents_do_import();
            }
        }

        if let Some((name, model, provider, msg)) = self.agents.confirm_model.clone() {
            let mut go = false;
            let mut cancel = false;
            egui::Window::new("Confirm model switch")
                .collapsible(false)
                .resizable(false)
                .default_width(max_w)
                .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .show(ctx, |ui| {
                    ui.set_max_width(max_w);
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("Switch {name} to {model} ({provider})?"))
                                .font(FontId::new(17.0, bold())),
                        )
                        .wrap(),
                    );
                    ui.add(
                        egui::Label::new(RichText::new(if msg.is_empty() {
                            "This model may be expensive or restricted.".to_string()
                        } else {
                            msg
                        }))
                        .wrap(),
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(egui::Button::new("Cancel").min_size(egui::vec2(0.0, btn_h)))
                            .clicked()
                        {
                            cancel = true;
                        }
                        if ui
                            .add(
                                egui::Button::new("Set model anyway")
                                    .min_size(egui::vec2(0.0, btn_h)),
                            )
                            .clicked()
                        {
                            go = true;
                        }
                    });
                });
            if cancel {
                self.agents.confirm_model = None;
            }
            if go {
                self.agents_confirm_model();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_profiles_reads_real_shape() {
        let v = json!({"profiles": [
            {"name": "default", "display_name": "", "description": "", "model": "deepseek/deepseek-v4.1-flash-1214",
             "provider": "openrouter", "skill_count": 0, "is_default": true, "path": "/home/user/.hermes"},
            {"name": "writer", "display_name": "Novelist", "description": "Writes copy", "model": "", "provider": "",
             "skill_count": 12, "is_default": false, "path": "/home/user/.hermes/profiles/writer"}
        ]});
        let rows = parse_profiles(&v);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].display, "default");
        assert!(rows[0].is_default);
        assert_eq!(rows[0].provider, "openrouter");
        assert_eq!(rows[1].display, "Novelist");
        assert_eq!(rows[1].description, "Writes copy");
        assert_eq!(rows[1].skill_count, 12);
        assert!(!rows[1].is_default);
        assert!(parse_profiles(&json!({})).is_empty());
    }

    #[test]
    fn parse_describe_defaults_and_sections() {
        let v = json!({
            "name": "alpha", "description": "desc", "soul": "You are Alpha",
            "model": {"provider": "openrouter", "default": "deepseek/x"},
            "skills": [{"name": "a", "enabled": true}, {"name": "b", "enabled": false}, {"name": "c"}],
            "toolsets": [{"name": "web", "label": "Web", "description": "x", "tool_count": 3, "enabled": true},
                         {"name": "code", "label": "Code", "tool_count": 5, "enabled": false}],
            "mcp_servers": [{"name": "context7", "enabled": true, "transport": "http"}]
        });
        let d = parse_describe(&v);
        assert_eq!(d.soul, "You are Alpha");
        assert_eq!(d.description, "desc");
        assert_eq!(
            (d.provider.as_str(), d.model.as_str()),
            ("openrouter", "deepseek/x")
        );
        assert_eq!(
            d.skills,
            vec![("a".into(), true), ("b".into(), false), ("c".into(), true)]
        );
        assert_eq!(d.toolsets.len(), 2);
        assert_eq!(d.toolsets[1].tool_count, 5);
        assert!(!d.toolsets[1].enabled);
        assert_eq!(d.mcp, vec![("context7".into(), "http".into(), true)]);
        let empty = parse_describe(&json!({"name": "x"}));
        assert!(empty.skills.is_empty() && empty.toolsets.is_empty() && empty.mcp.is_empty());
    }

    #[test]
    fn parse_totals_maps_profiles_to_chat_counts() {
        let m = parse_totals(&json!({"profile_totals": {"default": 46, "alpha": 1, "writer": 0}}));
        assert_eq!(m.get("default"), Some(&46));
        assert_eq!(m.get("alpha"), Some(&1));
        assert_eq!(m.get("writer"), Some(&0));
        assert!(parse_totals(&json!({})).is_empty());
    }

    #[test]
    fn profile_name_matches_desktop_regex() {
        assert!(valid_profile_name("default"));
        assert!(valid_profile_name("3d-print_lab"));
        assert!(valid_profile_name(&"a".repeat(64)));
        assert!(!valid_profile_name(&"a".repeat(65)));
        assert!(!valid_profile_name(""));
        assert!(!valid_profile_name("Upper"));
        assert!(!valid_profile_name("-lead"));
        assert!(!valid_profile_name("has space"));
        assert!(!valid_profile_name("dot.name"));
    }

    #[test]
    fn rename_rules_allow_unicode_only_for_default() {
        assert_eq!(
            validate_rename("default", true, "  My Alpha ⚡ "),
            Ok("My Alpha ⚡".into())
        );
        assert_eq!(
            validate_rename("writer", false, "author"),
            Ok("author".into())
        );
        assert!(validate_rename("writer", false, "Writer").is_err());
        assert!(validate_rename("writer", false, "writer").is_err());
        assert!(validate_rename("writer", false, "   ").is_err());
        assert!(can_delete("default").is_err());
        assert!(can_delete("DEFAULT").is_err());
        assert!(can_delete("alpha").is_ok());
    }

    #[test]
    fn url_seg_escapes_like_encode_uri_component() {
        assert_eq!(url_seg("alpha"), "alpha");
        assert_eq!(url_seg("a b/c"), "a%20b%2Fc");
    }

    fn base() -> (Describe, Describe) {
        let d = Describe {
            description: "desc".into(),
            soul: "soul".into(),
            provider: "openrouter".into(),
            model: "m1".into(),
            skills: vec![("a".into(), true), ("b".into(), true)],
            toolsets: vec![
                Toolset {
                    name: "web".into(),
                    label: "Web".into(),
                    tool_count: 1,
                    enabled: true,
                },
                Toolset {
                    name: "code".into(),
                    label: "Code".into(),
                    tool_count: 2,
                    enabled: false,
                },
            ],
            mcp: vec![
                ("context7".into(), "http".into(), true),
                ("local".into(), "stdio".into(), false),
            ],
        };
        (d.clone(), d)
    }

    #[test]
    fn configure_payload_is_dirty_sections_only() {
        let (loaded, edit) = base();
        assert!(
            build_configure("alpha", &loaded, &edit).is_none(),
            "no change => no call"
        );

        let mut e = edit.clone();
        e.soul = "new soul".into();
        let p = build_configure("alpha", &loaded, &e).unwrap();
        assert_eq!(p, json!({"name": "alpha", "soul": "new soul"}));

        let mut e = edit.clone();
        e.description = "  new desc  ".into();
        let p = build_configure("alpha", &loaded, &e).unwrap();
        assert_eq!(p, json!({"name": "alpha", "description": "new desc"}));

        let mut e = edit.clone();
        e.model = "m2".into();
        let p = build_configure("alpha", &loaded, &e).unwrap();
        assert_eq!(
            p,
            json!({"name": "alpha", "model": "m2", "provider": "openrouter"})
        );

        // Clearing model+provider sends no model key (RPC cannot unset a pin).
        let mut e = edit.clone();
        e.model.clear();
        e.provider.clear();
        assert!(build_configure("alpha", &loaded, &e).is_none());
    }

    #[test]
    fn configure_payload_skills_toolsets_mcp() {
        let (loaded, edit) = base();

        let mut e = edit.clone();
        e.skills[1].1 = false;
        let p = build_configure("alpha", &loaded, &e).unwrap();
        assert_eq!(p, json!({"name": "alpha", "disabled_skills": ["b"]}));
        assert!(!describe_dirty(&edit, &edit));

        // All toolsets on clears the pin ([]) like the desktop editor.
        let mut e = edit.clone();
        e.toolsets[1].enabled = true;
        let p = build_configure("alpha", &loaded, &e).unwrap();
        assert_eq!(p, json!({"name": "alpha", "enabled_toolsets": []}));

        // Partial selection pins the enabled names.
        let mut e = edit.clone();
        e.toolsets[0].enabled = false;
        e.toolsets[1].enabled = true;
        let p = build_configure("alpha", &loaded, &e).unwrap();
        assert_eq!(p, json!({"name": "alpha", "enabled_toolsets": ["code"]}));

        // MCP sends the enabled server names only.
        let mut e = edit.clone();
        e.mcp[1].2 = true;
        let p = build_configure("alpha", &loaded, &e).unwrap();
        assert_eq!(
            p,
            json!({"name": "alpha", "enabled_mcp_servers": ["context7", "local"]})
        );
    }

    #[test]
    fn http_status_and_body_handling() {
        assert_eq!(
            parse_http(200, "{\"ok\": true}").unwrap(),
            json!({"ok": true})
        );
        assert_eq!(parse_http(200, "").unwrap(), json!({}));
        assert_eq!(parse_http(200, "<html>").unwrap(), json!({"raw": "<html>"}));
        let err = parse_http(400, "{\"detail\": \"profile already exists\"}").unwrap_err();
        assert_eq!(err, "HTTP 400: profile already exists");
        let err = parse_http(404, "Not Found").unwrap_err();
        assert_eq!(err, "HTTP 404: Not Found");
    }
}
