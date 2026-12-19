//! Tool-call and reasoning cards (collapsible, vector icons, diff + terminal styling).
//! WORKER-OWNED FILE (see WORKERS.md). Pure functions: no app state; expand/collapse state lives in
//! egui's per-id memory so cards keep their open state while the transcript streams.
#![allow(dead_code)] // read through transcript.rs (another worker's file); unused until it calls us
use super::markdown::Look;
use super::*;

use std::hash::{Hash, Hasher};

// ── tool metadata ───────────────────────────────────────────────────────────────────────────
#[derive(Clone, Copy, PartialEq)]
enum Status {
    Running,
    Done,
    Failed,
}

#[derive(Clone, Copy, PartialEq)]
enum Glyph {
    Terminal,
    File,
    Edit,
    Search,
    Files,
    Globe,
    Brain,
    Tools,
    Eye,
    Question,
    Watch,
    Media,
}

/// Icon per tool name, following the official desktop `TOOL_META` mapping (fallback: heuristic by substring).
fn glyph_for(name: &str) -> Glyph {
    let lower = name.to_ascii_lowercase();
    // `mcp__server__tool` -> look at the tool part.
    let n = lower.rsplit("__").next().unwrap_or(&lower).to_string();
    match n.as_str() {
        "terminal" | "shell" | "bash" | "execute_code" | "run_command" | "shell_exec"
        | "run_shell" => Glyph::Terminal,
        "edit_file" | "write_file" | "patch" | "apply_patch" | "edit" | "create_file"
        | "replace_in_file" | "str_replace" | "str_replace_editor" => Glyph::Edit,
        "read_file" | "view_file" | "open_file" | "read" => Glyph::File,
        "search_files"
        | "search"
        | "grep"
        | "find"
        | "glob"
        | "web_search"
        | "session_search_recall"
        | "session_search" => Glyph::Search,
        "list_files" | "ls" | "files" | "tree" => Glyph::Files,
        "web_extract" | "web_fetch" | "fetch" | "http_get" | "browser_navigate"
        | "browser_click" | "browser_snapshot" | "browser_type" | "browser_fill" => Glyph::Globe,
        "memory" | "remember" | "reason" => Glyph::Brain,
        "todo" | "todo_write" | "todos" | "todo_list" | "plan" => Glyph::Tools,
        "vision_analyze" | "screenshot" => Glyph::Eye,
        "clarify" | "ask" | "question" => Glyph::Question,
        "cronjob" | "cron" | "schedule" => Glyph::Watch,
        "image_generate" | "generate_image" | "generate_video" | "video_generate"
        | "transcribe" | "audio_transcribe" | "tts" | "text_to_speech" => Glyph::Media,
        _ => {
            if n.starts_with("browser_") {
                Glyph::Globe
            } else if n.starts_with("media.")
                || n.contains("image_generation")
                || n.contains("video_generation")
                || n.contains("transcrib")
                || n.contains("text_to_speech")
            {
                Glyph::Media
            } else if n.starts_with("web_") || n.contains("search") {
                Glyph::Search
            } else if n.contains("edit")
                || n.contains("write")
                || n.contains("patch")
                || n.contains("replace")
            {
                Glyph::Edit
            } else if n.contains("shell") || n.contains("exec") || n.contains("term") {
                Glyph::Terminal
            } else if n.contains("file") {
                Glyph::File
            } else {
                Glyph::Tools
            }
        }
    }
}

fn is_edit_tool(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    let n = n.rsplit("__").next().unwrap_or(&n);
    n.contains("edit")
        || n.contains("write")
        || n.contains("patch")
        || n.contains("replace")
        || n.contains("create_file")
}

/// "read_file" -> "Read File", "web_search" -> "Web Search".
fn title_of(name: &str) -> String {
    let n = name.rsplit("__").next().unwrap_or(name);
    let words: Vec<String> = n
        .split(['_', '-', ' '])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut cs = w.chars();
            match cs.next() {
                Some(f) => f.to_uppercase().collect::<String>() + cs.as_str(),
                None => String::new(),
            }
        })
        .collect();
    if words.is_empty() {
        "Tool".to_string()
    } else {
        words.join(" ")
    }
}

// ── payload helpers ─────────────────────────────────────────────────────────────────────────
fn args_obj(payload: &Value) -> Option<Value> {
    match payload.get("args") {
        Some(v @ Value::Object(_)) => Some(v.clone()),
        Some(Value::String(s)) => serde_json::from_str::<Value>(s)
            .ok()
            .filter(|v| v.is_object()),
        _ => None,
    }
}

fn arg_str<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for k in keys {
        if let Some(s) = args.get(*k).and_then(Value::as_str) {
            if !s.trim().is_empty() {
                return Some(s);
            }
        }
    }
    None
}

fn one_line(s: &str) -> String {
    let flat: String = s
        .chars()
        .map(|c| {
            if c == '\n' || c == '\t' || c == '\r' {
                ' '
            } else {
                c
            }
        })
        .collect();
    let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    clip(&flat, 120)
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::String(s) => !s.trim().is_empty() && s.trim() != "null",
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        Value::Number(_) => true,
    }
}

/// Mirrors the gateway's `_detect_tool_failure`: shell exit code, `success: false`, or a truthy `error`.
fn result_failed(name: &str, result: &Value) -> bool {
    match result {
        Value::Null => false,
        Value::String(s) => {
            if s.starts_with("Error") || s.starts_with("error:") {
                return true;
            }
            let head: String = s.chars().take(500).collect();
            has_failure_marker(&head)
        }
        Value::Object(map) => {
            if map.get("success").and_then(Value::as_bool) == Some(false) {
                return true;
            }
            if map.get("error").is_some_and(truthy) {
                return true;
            }
            if map
                .get("status")
                .and_then(Value::as_str)
                .is_some_and(|s| matches!(s, "failed" | "error"))
            {
                return true;
            }
            if glyph_for(name) == Glyph::Terminal {
                if let Some(code) = map.get("exit_code").and_then(Value::as_i64) {
                    if code != 0 {
                        return true;
                    }
                }
            }
            false
        }
        _ => false,
    }
}

fn has_failure_marker(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    if let Some(pos) = lower.find("\"error\"") {
        let rest = lower[pos + 7..].trim_start_matches([' ', '\t', ':']);
        if !(rest.starts_with("null") || rest.starts_with("false")) {
            return true;
        }
    }
    if let Some(pos) = lower.find("\"success\"") {
        let rest = lower[pos + 9..].trim_start_matches([' ', '\t', ':']);
        if rest.starts_with("false") {
            return true;
        }
    }
    false
}

fn status_of(payload: &Value, name: &str) -> Status {
    if let Some(s) = payload.get("status").and_then(Value::as_str) {
        match s.to_ascii_lowercase().as_str() {
            "running" | "pending" | "started" | "in_progress" | "streaming" => {
                return Status::Running
            }
            "error" | "failed" | "fail" | "failure" => return Status::Failed,
            "ok" | "done" | "success" | "succeeded" | "complete" | "completed" => {
                return Status::Done
            }
            _ => {}
        }
    }
    if payload.get("is_error").and_then(Value::as_bool) == Some(true)
        || payload.get("ok").and_then(Value::as_bool) == Some(false)
        || payload.get("error").is_some_and(truthy)
    {
        return Status::Failed;
    }
    // A completion payload carries result/summary/duration/inline_diff/todos; a tool.start carries only args.
    let complete = [
        "result",
        "result_text",
        "summary",
        "duration_s",
        "inline_diff",
        "todos",
        "image_path",
    ]
    .iter()
    .any(|k| payload.get(*k).is_some_and(|v| !v.is_null()));
    if !complete {
        return Status::Running;
    }
    if let Some(r) = payload.get("result") {
        if result_failed(name, r) {
            return Status::Failed;
        }
    }
    Status::Done
}

fn args_summary(name: &str, payload: &Value, args: Option<&Value>) -> String {
    let n = name.to_ascii_lowercase();
    let ctx = payload
        .get("context")
        .and_then(Value::as_str)
        .or_else(|| payload.get("preview").and_then(Value::as_str))
        .unwrap_or("");
    if let Some(a) = args {
        if glyph_for(name) == Glyph::Terminal {
            if let Some(c) = arg_str(a, &["command", "cmd", "code"]) {
                return format!("$ {}", one_line(c));
            }
        }
        if n == "web_search" || n == "web_extract" || n == "web_fetch" || n.starts_with("browser_")
        {
            if let Some(q) = arg_str(a, &["query", "search_term", "url"]) {
                return one_line(q);
            }
        }
        if n == "search_files" || n == "grep" || n == "search" {
            if let Some(p) = arg_str(a, &["pattern", "query"]) {
                if let Some(path) = arg_str(a, &["path", "directory", "dir"]) {
                    return clip(&format!("\"{p}\" in {path}"), 120);
                }
                return clip(&format!("\"{p}\""), 120);
            }
        }
        if let Some(p) = arg_str(a, &["path", "file", "filepath", "filename", "target_file"]) {
            return one_line(p);
        }
        if n == "todo" || n == "todo_write" {
            if let Some(todos) = a.get("todos").and_then(Value::as_array) {
                return format!("{} items", todos.len());
            }
        }
        if let Value::Object(map) = a {
            let mut parts: Vec<String> = Vec::new();
            for (k, v) in map {
                if v.is_null() {
                    continue;
                }
                let val = match v {
                    Value::String(s) => one_line(s),
                    other => one_line(&other.to_string()),
                };
                if val.is_empty() {
                    continue;
                }
                parts.push(format!("{k}={val}"));
                if parts.len() == 2 {
                    break;
                }
            }
            if !parts.is_empty() {
                return clip(&parts.join(" "), 120);
            }
        }
    }
    if !ctx.trim().is_empty() {
        return one_line(ctx);
    }
    if let Some(s) = payload.get("summary").and_then(Value::as_str) {
        if !s.trim().is_empty() {
            return one_line(s);
        }
    }
    String::new()
}

fn result_text(payload: &Value) -> String {
    if let Some(s) = payload.get("result_text").and_then(Value::as_str) {
        if !s.trim().is_empty() {
            return s.to_string();
        }
    }
    match payload.get("result") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
    }
}

fn shell_output(payload: &Value, result: &Value) -> String {
    if let Value::Object(m) = result {
        let pick = |keys: &[&str]| {
            keys.iter()
                .find_map(|k| m.get(*k).and_then(Value::as_str))
                .map(str::to_string)
        };
        let stdout = pick(&["stdout", "output"]);
        let stderr = pick(&["stderr"]);
        if let Some(o) = stdout {
            let mut s = o.trim_end_matches('\n').to_string();
            if let Some(e) = stderr {
                let e = e.trim_end_matches('\n');
                if !e.is_empty() {
                    if !s.is_empty() {
                        s.push('\n');
                    }
                    s.push_str(e);
                }
            }
            return s;
        }
        if let Some(e) = stderr {
            let e = e.trim_end_matches('\n');
            if !e.is_empty() {
                return e.to_string();
            }
        }
        if let Some(e) = pick(&["error", "message"]) {
            if !e.trim().is_empty() {
                return e;
            }
        }
    }
    result_text(payload)
}

fn fmt_duration(s: f64) -> String {
    if s < 0.05 {
        "0.0s".to_string()
    } else if s < 60.0 {
        format!("{s:.1}s")
    } else {
        format!("{}m {:02}s", (s / 60.0) as u64, (s % 60.0) as u64)
    }
}

fn line_count(text: &str) -> usize {
    if text.is_empty() {
        0
    } else {
        text.lines().count()
    }
}

fn card_id(ui: &egui::Ui, tag: &str, content: &str) -> egui::Id {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    tag.hash(&mut h);
    content.hash(&mut h);
    let y = ui.cursor().top().max(0.0) as i32;
    ui.make_persistent_id((tag, h.finish(), y))
}

fn open_state(ui: &egui::Ui, id: egui::Id) -> bool {
    ui.ctx().data(|d| d.get_temp::<bool>(id).unwrap_or(false))
}

fn set_state(ui: &egui::Ui, id: egui::Id, v: bool) {
    ui.ctx().data_mut(|d| d.insert_temp(id, v));
}

// ── painting helpers ────────────────────────────────────────────────────────────────────────
fn lighten(c: Color32, amount: f32) -> Color32 {
    let f = |v: u8| (v as f32 + (255.0 - v as f32) * amount) as u8;
    Color32::from_rgb(f(c.r()), f(c.g()), f(c.b()))
}

fn draw_chevron(p: &egui::Painter, c: egui::Pos2, open: bool, color: Color32) {
    let st = Stroke::new(1.7, color);
    let pts = if open {
        vec![
            egui::pos2(c.x - 4.0, c.y - 2.0),
            egui::pos2(c.x, c.y + 3.0),
            egui::pos2(c.x + 4.0, c.y - 2.0),
        ]
    } else {
        vec![
            egui::pos2(c.x - 2.5, c.y - 4.0),
            egui::pos2(c.x + 2.5, c.y),
            egui::pos2(c.x - 2.5, c.y + 4.0),
        ]
    };
    p.add(egui::Shape::line(pts, st));
}

fn draw_spinner(p: &egui::Painter, c: egui::Pos2, t: f64, color: Color32) {
    let start = (t * 4.0) % std::f64::consts::TAU;
    let sweep = 4.4f64;
    let steps = 12;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let a = start + sweep * (i as f64 / steps as f64);
        pts.push(egui::pos2(
            c.x + (6.0 * a.cos()) as f32,
            c.y + (6.0 * a.sin()) as f32,
        ));
    }
    p.add(egui::Shape::line(pts, Stroke::new(2.0, color)));
}

fn draw_check(p: &egui::Painter, c: egui::Pos2, color: Color32) {
    p.add(egui::Shape::line(
        vec![
            egui::pos2(c.x - 4.5, c.y + 0.5),
            egui::pos2(c.x - 1.5, c.y + 3.5),
            egui::pos2(c.x + 5.0, c.y - 4.0),
        ],
        Stroke::new(2.0, color),
    ));
}

fn draw_cross(p: &egui::Painter, c: egui::Pos2, color: Color32) {
    let st = Stroke::new(2.0, color);
    p.line_segment(
        [
            egui::pos2(c.x - 4.0, c.y - 4.0),
            egui::pos2(c.x + 4.0, c.y + 4.0),
        ],
        st,
    );
    p.line_segment(
        [
            egui::pos2(c.x + 4.0, c.y - 4.0),
            egui::pos2(c.x - 4.0, c.y + 4.0),
        ],
        st,
    );
}

/// Small vector icon (no icon font): drawn in a 14x14 box around `c`.
fn draw_glyph(p: &egui::Painter, c: egui::Pos2, g: Glyph, color: Color32) {
    let st = Stroke::new(1.5, color);
    let at = |dx: f32, dy: f32| egui::pos2(c.x + dx, c.y + dy);
    match g {
        Glyph::Terminal => {
            p.add(egui::Shape::line(
                vec![at(-6.0, -4.0), at(-1.5, 0.0), at(-6.0, 4.0)],
                st,
            ));
            p.line_segment([at(1.0, 4.0), at(6.0, 4.0)], st);
        }
        Glyph::File => {
            p.add(egui::Shape::line(
                vec![
                    at(-5.0, -6.0),
                    at(2.0, -6.0),
                    at(5.0, -3.0),
                    at(5.0, 6.0),
                    at(-5.0, 6.0),
                    at(-5.0, -6.0),
                ],
                st,
            ));
            p.add(egui::Shape::line(
                vec![at(2.0, -6.0), at(2.0, -3.0), at(5.0, -3.0)],
                st,
            ));
        }
        Glyph::Edit => {
            p.line_segment([at(-5.0, 5.0), at(4.5, -4.5)], Stroke::new(3.0, color));
            p.add(egui::Shape::convex_polygon(
                vec![at(-6.5, 6.5), at(-6.0, 3.0), at(-3.0, 6.0)],
                color,
                Stroke::NONE,
            ));
        }
        Glyph::Search => {
            p.circle_stroke(at(-1.5, -1.5), 4.5, st);
            p.line_segment([at(2.0, 2.0), at(6.0, 6.0)], Stroke::new(1.8, color));
        }
        Glyph::Files => {
            p.add(egui::Shape::line(
                vec![at(-3.0, -7.0), at(6.0, -7.0), at(6.0, 3.0)],
                st,
            ));
            p.add(egui::Shape::line(
                vec![
                    at(-6.0, -4.0),
                    at(2.0, -4.0),
                    at(2.0, 7.0),
                    at(-6.0, 7.0),
                    at(-6.0, -4.0),
                ],
                st,
            ));
        }
        Glyph::Globe => {
            p.circle_stroke(c, 6.0, st);
            p.line_segment([at(-6.0, 0.0), at(6.0, 0.0)], st);
            let mut ellipse = Vec::new();
            for i in 0..=16 {
                let a = i as f32 / 16.0 * std::f32::consts::TAU;
                ellipse.push(at(2.8 * a.sin(), -6.0 * a.cos()));
            }
            p.add(egui::Shape::line(ellipse, st));
        }
        Glyph::Brain => {
            p.circle_stroke(at(-3.0, -1.0), 4.0, st);
            p.circle_stroke(at(3.0, -1.0), 4.0, st);
            p.line_segment([at(0.0, 3.0), at(0.0, 6.5)], st);
        }
        Glyph::Tools => {
            p.line_segment([at(-5.5, 5.5), at(2.0, -2.0)], Stroke::new(3.0, color));
            p.circle_stroke(at(4.0, -4.0), 3.0, Stroke::new(1.8, color));
        }
        Glyph::Eye => {
            p.add(egui::Shape::line(
                vec![
                    at(-7.0, 0.0),
                    at(-3.0, -4.0),
                    at(3.0, -4.0),
                    at(7.0, 0.0),
                    at(3.0, 4.0),
                    at(-3.0, 4.0),
                    at(-7.0, 0.0),
                ],
                st,
            ));
            p.circle_filled(c, 2.0, color);
        }
        Glyph::Question => {
            p.text(
                c,
                Align2::CENTER_CENTER,
                "?",
                FontId::new(17.0, bold()),
                color,
            );
        }
        Glyph::Watch => {
            p.circle_stroke(c, 6.0, st);
            p.line_segment([at(0.0, 0.0), at(0.0, -3.5)], st);
            p.line_segment([at(0.0, 0.0), at(2.5, 1.5)], st);
        }
        Glyph::Media => {
            p.rect(
                egui::Rect::from_center_size(c, egui::vec2(13.0, 11.0)),
                2.0,
                Color32::TRANSPARENT,
                st,
                egui::StrokeKind::Inside,
            );
            p.add(egui::Shape::line(
                vec![
                    at(-5.0, 3.5),
                    at(-1.5, -0.5),
                    at(1.5, 2.5),
                    at(3.0, 1.0),
                    at(5.0, 3.5),
                ],
                st,
            ));
            p.circle_filled(at(-3.0, -3.0), 1.3, color);
        }
    }
}

/// What a card header shows, besides the shared `ui` and `look`.
struct Header<'a> {
    id: egui::Id,
    open: bool,
    glyph: Option<Glyph>,
    title: &'a str,
    summary: &'a str,
    status: Option<Status>,
    duration: Option<f64>,
}

/// Paints a collapsible header row: chevron, glyph, title, muted args summary, status glyph + duration.
/// Returns the new open state (toggles on click, stored in egui memory under `id`).
fn header_row(ui: &mut egui::Ui, look: &Look, h: Header<'_>) -> bool {
    let Header {
        id,
        open,
        glyph,
        title,
        summary,
        status,
        duration,
    } = h;
    let h = if look.desktop { 34.0 } else { 46.0 };
    let (resp, p) = ui.allocate_painter(egui::vec2(ui.available_width(), h), Sense::click());
    let rect = resp.rect;
    let fill = if resp.hovered() {
        lighten(look.card, 0.07)
    } else {
        look.card
    };
    p.rect(
        rect,
        9.0,
        fill,
        Stroke::new(1.0, look.border),
        egui::StrokeKind::Inside,
    );
    let cy = rect.center().y;

    draw_chevron(&p, egui::pos2(rect.left() + 15.0, cy), open, look.muted);
    if let Some(g) = glyph {
        draw_glyph(&p, egui::pos2(rect.left() + 36.0, cy), g, look.muted);
    }
    let x_title = if glyph.is_some() {
        rect.left() + 54.0
    } else {
        rect.left() + 34.0
    };
    let reserve = if status.is_some() || duration.is_some() {
        104.0
    } else {
        20.0
    };

    let title_font = FontId::new(if look.desktop { 14.5 } else { 15.5 }, bold());
    let title_max = ((rect.right() - reserve - x_title) * 0.55).max(70.0);
    let mut tjob = egui::text::LayoutJob::simple(title.to_string(), title_font, look.fg, title_max);
    tjob.wrap.max_rows = 1;
    tjob.wrap.break_anywhere = true;
    let tg = p.layout_job(tjob);
    p.galley(
        egui::pos2(x_title, cy - tg.size().y / 2.0),
        tg.clone(),
        look.fg,
    );

    if !summary.is_empty() {
        let sx = x_title + tg.size().x + 10.0;
        let sw = (rect.right() - reserve - sx).max(0.0);
        if sw > 28.0 {
            let mut sjob = egui::text::LayoutJob::simple(
                summary.to_string(),
                FontId::new(
                    if look.desktop { 13.0 } else { 13.5 },
                    FontFamily::Proportional,
                ),
                look.muted,
                sw,
            );
            sjob.wrap.max_rows = 1;
            sjob.wrap.break_anywhere = true;
            let sg = p.layout_job(sjob);
            p.galley(
                egui::pos2(sx, cy - sg.size().y / 2.0),
                sg.clone(),
                look.muted,
            );
        }
    }

    if let (Some(d), Some(st)) = (duration, status) {
        if st != Status::Running {
            p.text(
                egui::pos2(rect.right() - 34.0, cy),
                Align2::RIGHT_CENTER,
                fmt_duration(d),
                FontId::new(12.0, FontFamily::Proportional),
                look.muted,
            );
        }
    }
    if let Some(st) = status {
        let sc = egui::pos2(rect.right() - 18.0, cy);
        match st {
            Status::Running => {
                draw_spinner(&p, sc, ui.input(|i| i.time), look.accent);
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(80));
            }
            Status::Done => draw_check(&p, sc, look.ok),
            Status::Failed => draw_cross(&p, sc, look.err),
        }
    }
    if resp.clicked() {
        set_state(ui, id, !open);
        return !open;
    }
    open
}

fn expand_toggle(
    ui: &mut egui::Ui,
    id: egui::Id,
    open: bool,
    total: usize,
    max_lines: usize,
    look: &Look,
) {
    if total <= max_lines {
        return;
    }
    let hidden = total - max_lines;
    let label = if open {
        "Show less".to_string()
    } else {
        format!(
            "Show {hidden} more line{}",
            if hidden == 1 { "" } else { "s" }
        )
    };
    let h = if look.desktop { 24.0 } else { 40.0 };
    let btn = egui::Button::new(RichText::new(label).size(13.0).color(look.fg))
        .fill(look.card)
        .stroke(Stroke::new(1.0, look.border))
        .corner_radius(6)
        .min_size(egui::vec2(0.0, h));
    if ui.add(btn).clicked() {
        set_state(ui, id, !open);
    }
}

// ── public: tool card ───────────────────────────────────────────────────────────────────────
/// Renders one tool-call card from a gateway `tool.start` or `tool.complete` payload. Pure function.
pub(crate) fn render_tool(ui: &mut egui::Ui, payload: &Value) {
    let look = markdown::look(ui);
    let name = payload
        .get("name")
        .and_then(Value::as_str)
        .or_else(|| payload.get("tool").and_then(Value::as_str))
        .unwrap_or("tool");
    let args = args_obj(payload);
    let status = status_of(payload, name);
    let summary = args_summary(name, payload, args.as_ref());
    let duration = payload.get("duration_s").and_then(Value::as_f64);
    let tool_id = payload.get("tool_id").and_then(Value::as_str).unwrap_or("");
    let id = card_id(ui, "tool", &format!("{tool_id}|{name}|{summary}"));

    let open = open_state(ui, id);
    let glyph = glyph_for(name);
    let open = header_row(
        ui,
        &look,
        Header {
            id,
            open,
            glyph: Some(glyph),
            title: &title_of(name),
            summary: &summary,
            status: Some(status),
            duration,
        },
    );

    if open {
        egui::Frame::new()
            .fill(look.code_bg)
            .stroke(Stroke::new(1.0, look.border))
            .corner_radius(10)
            .inner_margin(egui::Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                render_body(ui, payload, name, args.as_ref(), status, &look, id);
            });
    }
    ui.add_space(if look.desktop { 2.0 } else { 4.0 });
}

fn render_body(
    ui: &mut egui::Ui,
    payload: &Value,
    name: &str,
    args: Option<&Value>,
    status: Status,
    look: &Look,
    id: egui::Id,
) {
    let result = payload.get("result").cloned().unwrap_or(Value::Null);
    if glyph_for(name) == Glyph::Terminal {
        render_shell(ui, payload, args, &result, look, id);
        return;
    }
    if is_edit_tool(name) {
        let from_payload = payload
            .get("inline_diff")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string);
        let from_result = result
            .get("diff")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string);
        let from_args = args.map(synth_diff).filter(|s| !s.trim().is_empty());
        if let Some(diff) = from_payload.or(from_result).or(from_args) {
            render_diff(ui, &diff, look, id.with("diff"));
            let text = result_text(payload);
            let short = if text.trim().is_empty() {
                String::new()
            } else {
                text
            };
            if !short.trim().is_empty() && !short.contains("@@") && short.len() < 300 {
                ui.add_space(6.0);
                render_plain(ui, &short, look, id.with("edited"), 4);
            }
            return;
        }
    }
    if render_todos(ui, payload, look) {
        return;
    }
    let text = result_text(payload);
    if !text.trim().is_empty() {
        render_plain(ui, &text, look, id.with("result"), 14);
        return;
    }
    if let Some(e) = payload
        .get("error")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        render_error(ui, e, look);
        return;
    }
    if let Some(a) = args {
        let pretty = serde_json::to_string_pretty(a).unwrap_or_else(|_| a.to_string());
        render_plain(ui, &pretty, look, id.with("args"), 10);
    } else if status == Status::Running {
        ui.label(
            RichText::new("Waiting for result…")
                .color(look.muted)
                .size(14.0),
        );
    } else {
        ui.label(RichText::new("No output").color(look.muted).size(14.0));
    }
}

/// Full todo snapshot (`tool.complete.todos`: `[{id, content, status}]`) as a checklist. False when absent/empty.
fn render_todos(ui: &mut egui::Ui, payload: &Value, look: &Look) -> bool {
    let Some(todos) = payload
        .get("todos")
        .and_then(Value::as_array)
        .filter(|t| !t.is_empty())
    else {
        return false;
    };
    for t in todos {
        let status = t.get("status").and_then(Value::as_str).unwrap_or("pending");
        let content = t.get("content").and_then(Value::as_str).unwrap_or("");
        let (mark, color) = match status {
            "completed" => ("\u{2713}", look.ok),
            "in_progress" => ("\u{25B6}", look.accent),
            "cancelled" => ("\u{2715}", look.muted),
            _ => ("\u{25CB}", look.muted),
        };
        ui.horizontal_top(|ui| {
            ui.label(RichText::new(mark).color(color).size(14.0));
            let mut r = RichText::new(content).size(14.5).color(
                if status == "completed" || status == "cancelled" {
                    look.muted
                } else {
                    look.fg
                },
            );
            if status == "completed" || status == "cancelled" {
                r = r.strikethrough();
            }
            ui.add(egui::Label::new(r).wrap());
        });
    }
    true
}

fn render_plain(ui: &mut egui::Ui, text: &str, look: &Look, id: egui::Id, max_lines: usize) {
    let total = line_count(text);
    let open = open_state(ui, id.with("exp"));
    let limit = if open { total } else { total.min(max_lines) }.max(1);
    let shown: Vec<&str> = text.lines().take(limit).collect();
    let font = FontId::new(
        if look.desktop { 13.0 } else { 13.5 },
        FontFamily::Monospace,
    );
    let job = egui::text::LayoutJob::simple(shown.join("\n"), font, look.fg, ui.available_width());
    ui.add(egui::Label::new(job).wrap().selectable(true));
    expand_toggle(ui, id.with("exp"), open, total, max_lines, look);
}

fn render_error(ui: &mut egui::Ui, text: &str, look: &Look) {
    let job = egui::text::LayoutJob::simple(
        text.to_string(),
        FontId::new(
            if look.desktop { 13.0 } else { 13.5 },
            FontFamily::Monospace,
        ),
        look.err,
        ui.available_width(),
    );
    ui.add(egui::Label::new(job).wrap().selectable(true));
}

fn render_shell(
    ui: &mut egui::Ui,
    payload: &Value,
    args: Option<&Value>,
    result: &Value,
    look: &Look,
    id: egui::Id,
) {
    let cmd = args
        .and_then(|a| arg_str(a, &["command", "cmd", "code"]))
        .or_else(|| payload.get("context").and_then(Value::as_str))
        .unwrap_or("")
        .trim()
        .to_string();
    let exit = result
        .as_object()
        .and_then(|m| m.get("exit_code"))
        .and_then(Value::as_i64);
    let out = shell_output(payload, result);
    let mono = FontId::new(
        if look.desktop { 13.0 } else { 13.5 },
        FontFamily::Monospace,
    );
    egui::Frame::new()
        .fill(Color32::from_rgb(8, 8, 10))
        .corner_radius(8)
        .stroke(Stroke::new(1.0, look.border))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut job = egui::text::LayoutJob::default();
            job.wrap.max_width = ui.available_width().max(80.0);
            job.append(
                "$ ",
                0.0,
                egui::text::TextFormat::simple(mono.clone(), look.accent),
            );
            job.append(
                &cmd,
                0.0,
                egui::text::TextFormat::simple(mono.clone(), Color32::from_rgb(236, 236, 240)),
            );
            ui.add(egui::Label::new(job).wrap().selectable(true));
            if !out.trim().is_empty() {
                ui.add_space(4.0);
                let total = line_count(&out);
                let open = open_state(ui, id.with("term"));
                let max_lines = if look.desktop { 12 } else { 10 };
                let limit = if open { total } else { total.min(max_lines) }.max(1);
                let shown: Vec<&str> = out.lines().take(limit).collect();
                let ojob = egui::text::LayoutJob::simple(
                    shown.join("\n"),
                    mono.clone(),
                    Color32::from_rgb(204, 204, 210),
                    ui.available_width(),
                );
                ui.add(egui::Label::new(ojob).wrap().selectable(true));
                expand_toggle(ui, id.with("term"), open, total, max_lines, look);
            } else if let Some(e) = result
                .get("error")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                ui.label(RichText::new(e).color(look.err).size(13.5).monospace());
            } else if cmd.is_empty() && out.trim().is_empty() {
                ui.label(RichText::new("No output yet").color(look.muted).size(14.0));
            }
            if let Some(code) = exit {
                if code != 0 {
                    ui.label(
                        RichText::new(format!("exit {code}"))
                            .color(look.err)
                            .size(13.0)
                            .monospace(),
                    );
                }
            }
        });
}

/// Synthesises a unified-ish diff from edit-tool arguments when the gateway sent no `inline_diff`.
fn synth_diff(args: &Value) -> String {
    if let Some(d) = arg_str(args, &["diff", "patch", "input"]) {
        if d.contains("@@") || d.starts_with("diff ") || (d.contains("\n+") && d.contains("\n-")) {
            return d.to_string();
        }
    }
    let mut out = String::new();
    let push_pair = |out: &mut String, old: Option<&str>, new: Option<&str>| {
        if let Some(o) = old {
            for l in o.lines() {
                out.push('-');
                out.push_str(l);
                out.push('\n');
            }
        }
        if let Some(n) = new {
            for l in n.lines() {
                out.push('+');
                out.push_str(l);
                out.push('\n');
            }
        }
    };
    push_pair(
        &mut out,
        arg_str(args, &["old_string", "old_str", "old_text", "old"]),
        arg_str(args, &["new_string", "new_str", "new_text", "new"]),
    );
    if out.trim().is_empty() {
        if let Some(Value::Array(edits)) = args.get("edits") {
            for e in edits {
                push_pair(
                    &mut out,
                    arg_str(e, &["old_string", "old_str", "old_text", "old"]),
                    arg_str(e, &["new_string", "new_str", "new_text", "new"]),
                );
            }
        }
    }
    if out.trim().is_empty() {
        if let Some(content) = arg_str(args, &["content", "text", "new_file"]) {
            for l in content.lines() {
                out.push('+');
                out.push_str(l);
                out.push('\n');
            }
        }
    }
    out
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(ch);
    }
    out
}

fn is_git_header(line: &str) -> bool {
    line.starts_with("diff --git")
        || line.starts_with("index ")
        || line.starts_with("--- ")
        || line.starts_with("+++ ")
        || line.starts_with("new file mode")
        || line.starts_with("deleted file mode")
        || line.starts_with("old mode")
        || line.starts_with("new mode")
}

/// Unified-diff renderer: green/red rows for +/- and an accent hunk header; ANSI codes stripped.
fn render_diff(ui: &mut egui::Ui, diff: &str, look: &Look, id: egui::Id) {
    let lines: Vec<String> = diff
        .lines()
        .map(|l| strip_ansi(l.trim_end_matches('\r')))
        .filter(|l| !is_git_header(l))
        .collect();
    let total = lines.len();
    let monospace = FontId::new(
        if look.desktop { 12.5 } else { 13.0 },
        FontFamily::Monospace,
    );
    if total == 0 {
        ui.label(
            RichText::new("No textual diff")
                .color(look.muted)
                .size(14.0),
        );
        return;
    }
    let max_lines = if look.desktop { 50 } else { 36 };
    let open = open_state(ui, id.with("exp"));
    let limit = if open { total } else { total.min(max_lines) };
    let add_fg = Color32::from_rgb(0x8f, 0xe0, 0xa0);
    let del_fg = Color32::from_rgb(0xf2, 0x9b, 0x96);
    let add_bg = if look.desktop {
        Color32::from_rgb(0x14, 0x2a, 0x20)
    } else {
        Color32::from_rgb(0x12, 0x2c, 0x18)
    };
    let del_bg = if look.desktop {
        Color32::from_rgb(0x30, 0x17, 0x1d)
    } else {
        Color32::from_rgb(0x32, 0x16, 0x16)
    };

    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = ui.available_width();
    for line in lines.iter().take(limit) {
        let (fg, bg) = if line.starts_with('+') {
            (add_fg, Some(add_bg))
        } else if line.starts_with('-') {
            (del_fg, Some(del_bg))
        } else if line.starts_with("@@") {
            (look.accent, None)
        } else {
            (look.muted, None)
        };
        let mut f = egui::text::TextFormat::simple(monospace.clone(), fg);
        if let Some(bg) = bg {
            f.background = bg;
        }
        job.append(line, 0.0, f);
        job.append(
            "\n",
            0.0,
            egui::text::TextFormat::simple(monospace.clone(), fg),
        );
    }
    egui::Frame::new()
        .fill(look.code_bg)
        .corner_radius(8)
        .stroke(Stroke::new(1.0, look.border))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(job).wrap().selectable(true));
            expand_toggle(ui, id.with("exp"), open, total, max_lines, look);
        });
}

// ── public: reasoning block ─────────────────────────────────────────────────────────────────
/// Renders a reasoning/thinking block, collapsed by default. Pure function.
pub(crate) fn render_reasoning(ui: &mut egui::Ui, text: &str) {
    if text.trim().is_empty() {
        return;
    }
    let look = markdown::look(ui);
    // Key on a prefix so the open state survives streaming appends (the text grows each delta).
    let key: String = text.chars().take(64).collect();
    let id = card_id(ui, "reasoning", &key);
    let preview = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let open = open_state(ui, id);
    let open = header_row(
        ui,
        &look,
        Header {
            id,
            open,
            glyph: Some(Glyph::Brain),
            title: "Reasoning",
            summary: preview,
            status: None,
            duration: None,
        },
    );
    if open {
        let top = ui.cursor().top();
        let left = ui.cursor().left();
        ui.horizontal_top(|ui| {
            ui.add_space(14.0);
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                let size = if look.desktop { 15.0 } else { 16.0 };
                if text.lines().count() > 40 {
                    let job = egui::text::LayoutJob::simple(
                        text.to_string(),
                        FontId::new(size, FontFamily::Proportional),
                        look.muted,
                        ui.available_width(),
                    );
                    egui::ScrollArea::vertical()
                        .id_salt(id.with("scroll"))
                        .max_height(320.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.add(egui::Label::new(job).wrap().selectable(true));
                        });
                } else {
                    // Official app renders reasoning as markdown too.
                    markdown::render(ui, text);
                }
            });
        });
        let bottom = ui.cursor().top() - 6.0;
        if bottom > top {
            let bar = egui::Rect::from_min_max(
                egui::pos2(left + 3.0, top),
                egui::pos2(left + 6.0, bottom),
            );
            ui.painter()
                .rect_filled(bar, 1.5, look.accent.gamma_multiply(0.55));
        }
    }
    ui.add_space(if look.desktop { 2.0 } else { 4.0 });
}

// ── tests ───────────────────────────────────────────────────────────────────────────────────
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn glyphs_follow_official_mapping() {
        assert!(glyph_for("terminal") == Glyph::Terminal);
        assert!(glyph_for("shell") == Glyph::Terminal);
        assert!(glyph_for("read_file") == Glyph::File);
        assert!(glyph_for("edit_file") == Glyph::Edit);
        assert!(glyph_for("write_file") == Glyph::Edit);
        assert!(glyph_for("search_files") == Glyph::Search);
        assert!(glyph_for("web_search") == Glyph::Search);
        assert!(glyph_for("web_extract") == Glyph::Globe);
        assert!(glyph_for("browser_navigate") == Glyph::Globe);
        assert!(glyph_for("todo") == Glyph::Tools);
        assert!(glyph_for("memory") == Glyph::Brain);
        assert!(glyph_for("mcp__fs__read_file") == Glyph::File);
        assert!(glyph_for("unknown_thing") == Glyph::Tools);
        assert!(glyph_for("generate_image") == Glyph::Media);
        assert!(glyph_for("generate_video") == Glyph::Media);
        assert!(glyph_for("media.tts") == Glyph::Media);
        assert!(glyph_for("media.transcribe") == Glyph::Media);
        assert!(glyph_for("transcribe") == Glyph::Media);
    }

    #[test]
    fn todos_render_headless() {
        let ctx = egui::Context::default();
        let p = json!({"name":"todo","result":"{}","todos":[{"id":"1","content":"a","status":"completed"},{"id":"2","content":"b","status":"in_progress"}]});
        let mut drawn = false;
        let mut out = ctx.run_ui(Default::default(), |ui| {
            drawn = render_todos(ui, &p, &markdown::look(ui));
            assert!(!render_todos(
                ui,
                &json!({"todos": []}),
                &markdown::look(ui)
            ));
        });
        out.textures_delta.clear();
        assert!(drawn);
    }

    #[test]
    fn titles_are_humanised() {
        assert_eq!(title_of("read_file"), "Read File");
        assert_eq!(title_of("web_search"), "Web Search");
        assert_eq!(title_of("terminal"), "Terminal");
        assert_eq!(title_of("mcp__fs__list_files"), "List Files");
    }

    #[test]
    fn start_payload_is_running_complete_is_done() {
        let start = json!({"tool_id": "t1", "name": "read_file", "context": "a.rs", "args": {"path": "a.rs"}});
        assert!(status_of(&start, "read_file") == Status::Running);
        let complete = json!({"tool_id": "t1", "name": "read_file", "args": {"path": "a.rs"}, "result": "hello", "duration_s": 0.2});
        assert!(status_of(&complete, "read_file") == Status::Done);
        // explicit status wins
        assert!(
            status_of(&json!({"status": "running", "result": "x"}), "read_file") == Status::Running
        );
    }

    #[test]
    fn failures_are_detected_like_the_gateway() {
        let terminal_fail = json!({"name": "terminal", "args": {"command": "false"}, "result": {"output": "", "exit_code": 1}});
        assert!(status_of(&terminal_fail, "terminal") == Status::Failed);
        let terminal_ok = json!({"name": "terminal", "args": {"command": "true"}, "result": {"output": "ok", "exit_code": 0}});
        assert!(status_of(&terminal_ok, "terminal") == Status::Done);
        let err_obj =
            json!({"name": "read_file", "result": {"success": false, "error": "File not found"}});
        assert!(status_of(&err_obj, "read_file") == Status::Failed);
        let err_str = json!({"name": "read_file", "result": "Error: nope"});
        assert!(status_of(&err_str, "read_file") == Status::Failed);
        let ok_obj =
            json!({"name": "web_extract", "result": {"url": "https://x.y", "error": null}});
        assert!(status_of(&ok_obj, "web_extract") == Status::Done);
    }

    #[test]
    fn args_summaries_by_tool() {
        let p = json!({"name": "terminal", "args": {"command": "ls -la"}});
        assert_eq!(args_summary("terminal", &p, Some(&p["args"])), "$ ls -la");
        let p = json!({"name": "read_file", "args": {"path": "src/lib.rs"}});
        assert_eq!(
            args_summary("read_file", &p, Some(&p["args"])),
            "src/lib.rs"
        );
        let p = json!({"name": "web_search", "args": {"query": "egui collapse"}});
        assert_eq!(
            args_summary("web_search", &p, Some(&p["args"])),
            "egui collapse"
        );
        let p = json!({"name": "search_files", "args": {"pattern": "todo", "path": "src"}});
        assert_eq!(
            args_summary("search_files", &p, Some(&p["args"])),
            "\"todo\" in src"
        );
        // no args: falls back to gateway preview
        let p = json!({"name": "read_file", "context": "lib.rs"});
        assert_eq!(args_summary("read_file", &p, None), "lib.rs");
        // long command clipped
        let long = "x".repeat(400);
        let p = json!({"name": "terminal", "args": {"command": long}});
        let s = args_summary("terminal", &p, Some(&p["args"]));
        assert!(
            s.chars().count() <= 123,
            "clipped length {}",
            s.chars().count()
        );
        assert!(s.ends_with('…'));
    }

    #[test]
    fn args_string_payload_is_parsed() {
        let p = json!({"name": "read_file", "args": "{\"path\":\"a.rs\"}"});
        let a = args_obj(&p).expect("string args parsed as object");
        assert_eq!(a["path"], json!("a.rs"));
        let p2 = json!({"name": "read_file", "args": "not json"});
        assert!(args_obj(&p2).is_none());
    }

    #[test]
    fn shell_output_splices_stdout_and_stderr() {
        let p = json!({"name": "terminal", "result": {"stdout": "out\n", "stderr": "err\n", "exit_code": 0}});
        assert_eq!(shell_output(&p, &p["result"]), "out\nerr");
        let p = json!({"name": "terminal", "result": {"output": "only out", "exit_code": 0}});
        assert_eq!(shell_output(&p, &p["result"]), "only out");
        let p = json!({"name": "terminal", "result": "plain text"});
        assert_eq!(shell_output(&p, &p["result"]), "plain text");
    }

    #[test]
    fn synth_diff_from_old_new_args() {
        let args = json!({"path": "a.rs", "old_string": "a\nb", "new_string": "a\nc"});
        let d = synth_diff(&args);
        assert_eq!(d, "-a\n-b\n+a\n+c\n");
        let args = json!({"path": "new.rs", "content": "one\ntwo"});
        assert_eq!(synth_diff(&args), "+one\n+two\n");
        let args = json!({"diff": "diff --git a/x b/x\n@@ -1 +1 @@\n-a\n+b"});
        assert!(synth_diff(&args).starts_with("diff --git"));
    }

    #[test]
    fn ansi_escape_codes_are_stripped_from_diffs() {
        assert_eq!(strip_ansi("\u{1b}[32m+added\u{1b}[0m"), "+added");
        let args = json!({"old_string": "x", "new_string": "y"});
        let d = synth_diff(&args);
        assert_eq!(d.lines().collect::<Vec<_>>(), vec!["-x", "+y"]);
    }

    #[test]
    fn result_text_prefers_result_text_then_json() {
        let p = json!({"result": "raw", "result_text": "verbose"});
        assert_eq!(result_text(&p), "verbose");
        let p = json!({"result": {"a": 1}});
        assert!(result_text(&p).contains("\"a\": 1"));
        let p = json!({"result": null});
        assert_eq!(result_text(&p), "");
    }

    #[test]
    fn duration_formatting() {
        assert_eq!(fmt_duration(0.0), "0.0s");
        assert_eq!(fmt_duration(1.24), "1.2s");
        assert_eq!(fmt_duration(75.0), "1m 15s");
    }

    // Headless egui frames: real layout/paint without a window (no GUI run, no screenshots).
    fn shape_text(out: &egui::FullOutput) -> String {
        fn walk(shape: &egui::Shape, s: &mut String) {
            match shape {
                egui::Shape::Text(t) => {
                    s.push_str(t.galley.text());
                    s.push('\n');
                }
                egui::Shape::Vec(v) => {
                    for sh in v {
                        walk(sh, s);
                    }
                }
                _ => {}
            }
        }
        let mut s = String::new();
        for cs in &out.shapes {
            walk(&cs.shape, &mut s);
        }
        s
    }

    /// Topmost tall card rect painted this frame (the tool header); used as a click target.
    fn first_header_center(out: &egui::FullOutput) -> Option<egui::Pos2> {
        fn walk(shape: &egui::Shape, best: &mut Option<egui::Rect>) {
            match shape {
                egui::Shape::Rect(r) => {
                    let rect = r.rect;
                    if rect.width() > 250.0
                        && (38.0..60.0).contains(&rect.height())
                        && best.is_none_or(|b| rect.top() < b.top())
                    {
                        *best = Some(rect);
                    }
                }
                egui::Shape::Vec(v) => {
                    for sh in v {
                        walk(sh, best);
                    }
                }
                _ => {}
            }
        }
        let mut best: Option<egui::Rect> = None;
        for cs in &out.shapes {
            walk(&cs.shape, &mut best);
        }
        best.map(|r| r.center())
    }

    fn run_card_frame(
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        payload: &Value,
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(390.0, 900.0),
            )),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            render_tool(ui, payload);
            render_reasoning(ui, "thinking about it\nsecond line of thought");
        });
        out.textures_delta.clear();
        out
    }

    #[test]
    fn renders_cards_headless_and_expands_on_click() {
        let ctx = egui::Context::default();
        crate::install_theme(&ctx);
        let payload = json!({
            "tool_id": "t9",
            "name": "terminal",
            "args": {"command": "false"},
            "result": {"stdout": "", "stderr": "boom", "exit_code": 1},
            "duration_s": 0.4
        });
        let out = run_card_frame(&ctx, vec![], &payload);
        let text = shape_text(&out);
        assert!(text.contains("Terminal"), "title rendered: {text:?}");
        assert!(text.contains("$ false"), "args summary rendered");
        assert!(text.contains("Reasoning"), "reasoning header rendered");
        assert!(
            text.contains("thinking about it"),
            "reasoning preview rendered"
        );
        assert!(!text.contains("boom"), "tool card starts collapsed");
        assert!(
            !text.contains("second line of thought"),
            "reasoning starts collapsed"
        );

        let pos = first_header_center(&out).expect("tool header rect painted");
        let _ = run_card_frame(&ctx, vec![egui::Event::PointerMoved(pos)], &payload);
        let _ = run_card_frame(
            &ctx,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            }],
            &payload,
        );
        let _ = run_card_frame(
            &ctx,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            }],
            &payload,
        );
        let out = run_card_frame(&ctx, vec![], &payload);
        let text = shape_text(&out);
        assert!(
            text.contains("boom"),
            "expanded card shows shell output: {text:?}"
        );
        assert!(
            text.contains("exit 1"),
            "expanded card shows the failing exit code"
        );
    }

    #[test]
    fn renders_edit_diff_and_generic_results_headless() {
        for wide in [false, true] {
            let ctx = egui::Context::default();
            if wide {
                ctx.set_visuals(crate::desktop_visuals());
                crate::install_fonts(&ctx, true);
            } else {
                crate::install_theme(&ctx);
            }
            let edit = json!({
                "tool_id": "e1",
                "name": "edit_file",
                "args": {"path": "src/a.rs", "old_string": "let a = 1;", "new_string": "let a = 2;"},
                "inline_diff": "\u{1b}[32m+let a = 2;\u{1b}[0m\n\u{1b}[31m-let a = 1;\u{1b}[0m",
                "result": "Edited src/a.rs",
                "duration_s": 0.1
            });
            let _ = run_card_frame(&ctx, vec![], &edit);
            let generic = json!({"tool_id": "g1", "name": "web_search", "args": {"query": "egui"}, "result": {"hits": [1, 2, 3]}, "summary": "3 results"});
            let _ = run_card_frame(&ctx, vec![], &generic);
            let running = json!({"tool_id": "r1", "name": "read_file", "context": "src/lib.rs", "args": {"path": "src/lib.rs"}});
            let _ = run_card_frame(&ctx, vec![], &running);
        }
    }
}
