//! Chat transcript: messages, tool cards, reasoning, notices and streaming reply.
//! WORKER-OWNED FILE (see WORKERS.md). Everything in the parent module is reachable via `super::*`.
//!
//! Design: `HermesApp.messages` stays the plain user/assistant text list (lib.rs owns it). Everything
//! else (tool cards, reasoning, notices, interim text) lives in `State`, keyed by the index of the
//! message it belongs to: `before[i]` renders above message `i` (and `before[messages.len()]` at the
//! very end), so turn order is kept without touching lib.rs.
use super::*;
use std::collections::HashMap;

/// One non-plain-message item of a turn, shown above the assistant text it led to.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Extra {
    Reasoning(String),
    /// Assistant commentary sealed by `message.interim` (streamed text that preceded a tool call).
    Text(String),
    /// Merged `tool.start` + `tool.complete` payload (+ `"status": "running"|"complete"`), fed to `toolcards::render_tool`.
    Tool(Value),
    /// level: "info" | "warn" | "error".
    Notice {
        level: String,
        text: String,
    },
}

enum Pending {
    Retry(String),
    Edit(String),
}

enum Act {
    Copy(usize, String),
    Retry(String),
    Edit(String),
    Branch,
}

#[derive(Default)]
pub(crate) struct State {
    /// Items of the turn that is streaming right now (moved into `before` on `message.complete`).
    live: Vec<Extra>,
    before: HashMap<usize, Vec<Extra>>,
    /// Assistant message index -> usage object from `message.complete`.
    usage: HashMap<usize, Value>,
    /// Cumulative usage from `session.usage`, shown only when no per-message usage exists.
    session_usage: Option<Value>,
    /// Session whose stored history was already requested (so we load it once per chat).
    history_sid: Option<String>,
    hist_rx: Option<Answer>,
    undo_rx: Option<Answer>,
    /// Stored session id of the open chat: `session.branch_stored` names the parent by that id, while
    /// the app tracks the runtime session id.
    key: Option<String>,
    key_rx: Option<Answer>,
    branch_rx: Option<Answer>,
    pending: Option<Pending>,
    /// Latest `thinking.delta` line (spinner / "waiting on provider" status, NOT reasoning).
    wait: String,
    jump: bool,
    copied: Option<(usize, std::time::Instant)>,
}

// ── pure helpers (unit-tested) ───────────────────────────────────────────────────────────────

fn num(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}

fn short_count(n: f64) -> String {
    if n >= 1_000_000.0 {
        format!("{:.1}M", n / 1_000_000.0)
    } else if n >= 1000.0 {
        format!("{:.1}k", n / 1000.0)
    } else {
        format!("{}", n as u64)
    }
}

/// "model · 1.2k in · 340 out · $0.0123" from the gateway's usage object. Empty when it carries nothing real.
pub(crate) fn usage_line(u: &Value) -> String {
    let mut parts: Vec<String> = vec![];
    if let Some(m) = u["model"].as_str().filter(|m| !m.is_empty()) {
        parts.push(m.to_string());
    }
    let input = num(&u["input"])
        .or_else(|| num(&u["prompt"]))
        .filter(|n| *n > 0.0);
    let output = num(&u["output"])
        .or_else(|| num(&u["completion"]))
        .filter(|n| *n > 0.0);
    match (input, output) {
        (Some(i), Some(o)) => {
            parts.push(format!("{} in", short_count(i)));
            parts.push(format!("{} out", short_count(o)));
        }
        _ => {
            if let Some(t) = num(&u["total"]).filter(|n| *n > 0.0) {
                parts.push(format!("{} tokens", short_count(t)));
            }
        }
    }
    if let Some(c) = num(&u["cost_usd"]).filter(|c| *c > 0.0) {
        parts.push(if c < 0.01 {
            format!("${c:.4}")
        } else {
            format!("${c:.2}")
        });
    }
    parts.join(" · ")
}

fn notice_level(l: &str) -> &'static str {
    match l {
        "error" => "error",
        "warn" | "warning" => "warn",
        _ => "info",
    }
}

/// Tools still marked running when a turn ends were cut off; do not leave spinners behind.
fn finish_running(items: &mut [Extra]) {
    for e in items {
        if let Extra::Tool(v) = e {
            if v["status"].as_str() == Some("running") {
                v["status"] = json!("complete");
            }
        }
    }
}

impl State {
    fn push_notice(&mut self, level: &str, text: String) {
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        // The gateway can repeat a notice every retry; show it once.
        if matches!(self.live.last(), Some(Extra::Notice { text: t, .. }) if *t == text) {
            return;
        }
        self.live.push(Extra::Notice {
            level: notice_level(level).into(),
            text,
        });
    }

    fn tool_pos(&self, id: &str, name: &str) -> Option<usize> {
        self.live.iter().rposition(|e| match e {
            Extra::Tool(v) => {
                if !id.is_empty() {
                    v["tool_id"].as_str() == Some(id)
                } else {
                    v["status"].as_str() == Some("running") && v["name"].as_str() == Some(name)
                }
            }
            _ => false,
        })
    }

    /// Records one gateway event of the open chat. `next_idx` = index the next message will get.
    pub(crate) fn record(&mut self, kind: &str, p: &Value, next_idx: usize) {
        match kind {
            "message.start" => {
                self.wait.clear();
                // A new turn is starting: anything still in `live` came from a turn that was cut off
                // (interrupt, lost frame). Park it so no spinner outlives its turn.
                let mut items = std::mem::take(&mut self.live);
                finish_running(&mut items);
                if !items.is_empty() {
                    self.before.entry(next_idx).or_default().extend(items);
                }
            }
            "thinking.delta" => {
                // Spinner rewrites and "waiting on the provider" lines: status text, not reasoning.
                // The official desktop keeps these out of the transcript and shows only the wait line.
                if let Some(line) = text_of(&p["text"])
                    .lines()
                    .map(str::trim)
                    .rfind(|l| !l.is_empty())
                {
                    self.wait = line
                        .trim_start_matches(|c: char| !c.is_alphanumeric())
                        .chars()
                        .take(140)
                        .collect();
                }
            }
            "message.delta" => self.wait.clear(),
            "message.interim" => {
                // Commentary the agent streamed before a tool call: keep it as its own block, else the
                // final answer pushed by lib.rs on `message.complete` would overwrite it.
                let t = text_of(&p["text"]);
                if !t.trim().is_empty() {
                    self.live.push(Extra::Text(t));
                }
            }
            "reasoning.delta" => {
                let t = text_of(&p["text"]);
                if t.is_empty() {
                    return;
                }
                if let Some(Extra::Reasoning(r)) = self.live.last_mut() {
                    r.push_str(&t);
                } else {
                    self.live.push(Extra::Reasoning(t));
                }
            }
            "reasoning.available" => {
                let t = text_of(&p["text"]);
                if !t.is_empty()
                    && !matches!(self.live.last(), Some(Extra::Reasoning(r)) if *r == t)
                {
                    self.live.push(Extra::Reasoning(t));
                }
            }
            "tool.start" => {
                self.wait.clear();
                let id = text_of(&p["tool_id"]);
                let name = text_of(&p["name"]);
                if self.tool_pos(&id, &name).is_some() && !id.is_empty() {
                    return;
                }
                let mut v = p.clone();
                v["status"] = json!("running");
                self.live.push(Extra::Tool(v));
            }
            "tool.progress" => {
                if let Some(i) = self.tool_pos(&text_of(&p["tool_id"]), &text_of(&p["name"])) {
                    if let Extra::Tool(v) = &mut self.live[i] {
                        v["progress"] = p.clone();
                    }
                }
            }
            "tool.complete" => {
                self.wait.clear();
                let id = text_of(&p["tool_id"]);
                let name = text_of(&p["name"]);
                match self.tool_pos(&id, &name) {
                    Some(i) => {
                        if let (Extra::Tool(v), Some(o)) = (&mut self.live[i], p.as_object()) {
                            for (k, val) in o {
                                // `args` can be absent on mirrored rows: keep what tool.start sent.
                                if !(k == "args" && val.is_null()) {
                                    v[k.as_str()] = val.clone();
                                }
                            }
                            v["status"] = json!("complete");
                        }
                    }
                    None => {
                        let mut v = p.clone();
                        v["status"] = json!("complete");
                        self.live.push(Extra::Tool(v));
                    }
                }
            }
            "notice" => self.push_notice("info", text_of(&p["message"])),
            "notification.show" => {
                let level = p["level"].as_str().unwrap_or("info");
                // Info toasts (slow agent start etc.) are transient noise; warnings and errors belong in the chat.
                if level != "info" && level != "success" {
                    let mut t = text_of(&p["text"]);
                    if let Some(d) = p["detail"].as_str().filter(|d| !d.is_empty()) {
                        t = format!("{t}\n{d}");
                    }
                    self.push_notice(level, t);
                }
            }
            "status.update" => {
                if p["kind"].as_str() == Some("fallback") {
                    let t = text_of(&p["text"]);
                    let t = if t.to_lowercase().contains("fallback") {
                        t
                    } else {
                        format!("Model fallback: {t}")
                    };
                    self.push_notice("warn", t);
                }
            }
            "session.usage" => {
                if !usage_line(&p["usage"]).is_empty() {
                    self.session_usage = Some(p["usage"].clone());
                }
            }
            "error" => {
                self.wait.clear();
                self.push_notice("error", text_of(&p["message"]));
                // No message.complete follows a session-level error: park the card before the next message.
                let mut items = std::mem::take(&mut self.live);
                finish_running(&mut items);
                self.before.entry(next_idx).or_default().extend(items);
            }
            "message.complete" => {
                self.wait.clear();
                let failed = p["status"].as_str() == Some("error")
                    || p["outcome"]
                        .as_str()
                        .is_some_and(|o| o != "completed" && o != "complete");
                if self.live.iter().all(|e| !matches!(e, Extra::Reasoning(_))) {
                    if let Some(r) = p["reasoning"].as_str().filter(|r| !r.trim().is_empty()) {
                        self.live.insert(0, Extra::Reasoning(r.to_string()));
                    }
                }
                if let Some(w) = p["warning"].as_str() {
                    self.push_notice("warn", w.to_string());
                }
                if failed {
                    let t = ["error", "failure_reason", "text"]
                        .iter()
                        .map(|k| text_of(&p[*k]))
                        .find(|s| !s.trim().is_empty());
                    self.push_notice("error", t.unwrap_or_else(|| "The turn failed.".into()));
                } else if p["usage"].is_object() && !usage_line(&p["usage"]).is_empty() {
                    self.usage.insert(next_idx, p["usage"].clone());
                }
                finish_running(&mut self.live);
                let items = std::mem::take(&mut self.live);
                if !items.is_empty() {
                    self.before.entry(next_idx).or_default().extend(items);
                }
            }
            _ => {}
        }
    }
}

/// Plain `(role, text)` messages plus extras keyed by message index.
pub(crate) type History = (Vec<(String, String)>, HashMap<usize, Vec<Extra>>);

/// Stored history (`session.history` result) -> plain messages + the extras that go with them.
pub(crate) fn parse_history(v: &Value) -> History {
    let mut msgs: Vec<(String, String)> = vec![];
    let mut before: HashMap<usize, Vec<Extra>> = HashMap::new();
    let mut pending: Vec<Extra> = vec![];
    for m in v["messages"].as_array().into_iter().flatten() {
        let role = m["role"].as_str().unwrap_or("");
        let text = if m["text"].is_null() {
            text_of(&m["content"])
        } else {
            text_of(&m["text"])
        };
        let kind = m["display_kind"].as_str().unwrap_or("");
        match role {
            "tool" => {
                let mut t = json!({
                    "name": m["name"], "args": m["args"], "context": m["context"], "labels": m["labels"],
                    "tool_id": m["tool_call_id"], "status": "complete",
                });
                if !m["content"].is_null() {
                    t["result"] = m["content"].clone();
                }
                pending.push(Extra::Tool(t));
            }
            "system" => {
                if !text.trim().is_empty() {
                    pending.push(Extra::Notice {
                        level: "info".into(),
                        text,
                    });
                }
            }
            "user" | "assistant" => {
                if matches!(kind, "model_switch" | "personality_switch") {
                    pending.push(Extra::Notice {
                        level: "info".into(),
                        text,
                    });
                    continue;
                }
                if kind == "failed_turn" {
                    pending.push(Extra::Notice {
                        level: "error".into(),
                        text,
                    });
                    continue;
                }
                if role == "assistant" {
                    let r = ["reasoning", "reasoning_content"]
                        .iter()
                        .find_map(|k| m[*k].as_str().filter(|s| !s.trim().is_empty()));
                    if let Some(r) = r {
                        pending.push(Extra::Reasoning(r.to_string()));
                    }
                }
                if text.trim().is_empty() {
                    continue; // tool-only assistant row: its extras wait for the next text
                }
                if !pending.is_empty() {
                    before.entry(msgs.len()).or_default().append(&mut pending);
                }
                msgs.push((role.to_string(), text));
            }
            _ => {}
        }
    }
    if !pending.is_empty() {
        before.entry(msgs.len()).or_default().append(&mut pending);
    }
    (msgs, before)
}

// ── drawing ──────────────────────────────────────────────────────────────────────────────────

fn notice_card(ui: &mut egui::Ui, level: &str, text: &str, wide: bool) {
    let (fill, edge) = match level {
        "error" => (
            Color32::from_rgb(48, 20, 24),
            Color32::from_rgb(150, 60, 66),
        ),
        "warn" => (
            Color32::from_rgb(46, 36, 16),
            Color32::from_rgb(150, 112, 40),
        ),
        _ => (
            if wide { D_CARD } else { CARD },
            if wide { D_BORDER } else { BUBBLE },
        ),
    };
    egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0, edge))
        .corner_radius(10)
        .inner_margin(egui::Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                egui::Label::new(
                    RichText::new(text)
                        .size(if wide { 13.5 } else { 15.0 })
                        .color(if wide { D_FG } else { Color32::WHITE }),
                )
                .wrap()
                .selectable(true),
            );
        });
}

fn draw_extra(ui: &mut egui::Ui, e: &Extra, wide: bool) {
    match e {
        Extra::Reasoning(t) => toolcards::render_reasoning(ui, t),
        Extra::Text(t) => markdown::render(ui, t),
        Extra::Tool(v) => toolcards::render_tool(ui, v),
        Extra::Notice { level, text } => notice_card(ui, level, text, wide),
    }
    ui.add_space(6.0);
}

/// Small muted text button; 44px tall on phone so it is touchable.
fn act_btn(ui: &mut egui::Ui, label: &str, wide: bool) -> bool {
    let h = if wide { 24.0 } else { 44.0 };
    let w = if wide { 0.0 } else { 56.0 };
    ui.add(
        egui::Button::new(
            RichText::new(label)
                .size(if wide { 12.5 } else { 15.0 })
                .color(if wide { D_SUB } else { MUTED }),
        )
        .frame(false)
        .min_size(egui::vec2(w, h)),
    )
    .clicked()
}

fn down_button(ui: &mut egui::Ui, rect: egui::Rect, wide: bool) -> bool {
    let size = if wide { 36.0 } else { 48.0 };
    let pos = egui::pos2(rect.right() - size - 14.0, rect.bottom() - size - 14.0);
    let mut hit = false;
    egui::Area::new(egui::Id::unique("tr_down"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .show(ui.ctx(), |ui| {
            let (r, p) = ui.allocate_painter(egui::vec2(size, size), Sense::click());
            let bg = if wide { D_ACTIVE } else { BUBBLE };
            p.circle_filled(
                r.rect.center(),
                size / 2.0,
                if r.hovered() {
                    D_PRIMARY.gamma_multiply(0.8)
                } else {
                    bg
                },
            );
            p.circle_stroke(
                r.rect.center(),
                size / 2.0,
                egui::Stroke::new(1.0, if wide { D_BORDER } else { MUTED }),
            );
            let c = r.rect.center();
            let s = size * 0.16;
            let st = egui::Stroke::new(2.0, Color32::WHITE);
            p.line_segment(
                [
                    egui::pos2(c.x - s, c.y - s * 0.5),
                    egui::pos2(c.x, c.y + s * 0.5),
                ],
                st,
            );
            p.line_segment(
                [
                    egui::pos2(c.x, c.y + s * 0.5),
                    egui::pos2(c.x + s, c.y - s * 0.5),
                ],
                st,
            );
            hit = r.clicked();
        });
    hit
}

impl HermesApp {
    /// Called for EVERY gateway event of the open chat (kind e.g. "message.delta", "tool.start", "reasoning.delta"),
    /// before the built-in handling. Record tool calls, reasoning, usage etc. here; `messages`/`streaming` keep working.
    pub(crate) fn transcript_event(&mut self, kind: &str, payload: &Value) {
        let next = self.messages.len();
        if kind == "message.interim" {
            // The interim text was streamed into `streaming`; seal it here and start the next answer clean.
            let text = text_of(&payload["text"]);
            let text = if text.trim().is_empty() {
                std::mem::take(&mut self.streaming)
            } else {
                self.streaming.clear();
                text
            };
            self.tr
                .record("message.interim", &json!({ "text": text }), next);
            return;
        }
        self.tr.record(kind, payload, next);
    }

    /// `session.branch_stored` names the parent by its STORED id while the app tracks the runtime id,
    /// so resolve the stored id once through `session.active_list` (read-only) before branching.
    fn tr_branch(&mut self) {
        let (Some(c), Some(sid)) = (self.client.as_ref(), self.sid.clone()) else {
            return;
        };
        let (rx, is_branch) = match self.tr.key.clone() {
            Some(k) => {
                let p = json!({ "parent_session_id": k, "idempotency_key": format!("branch-{}", nanos()) });
                (c.call("session.branch_stored", p), true)
            }
            None => (
                c.call("session.active_list", json!({ "current_session_id": sid })),
                false,
            ),
        };
        self.status = "Branching…".into();
        if is_branch {
            self.tr.branch_rx = Some(rx);
        } else {
            self.tr.key_rx = Some(rx);
        }
    }

    fn tr_poll(&mut self) {
        if let Some(rx) = &self.tr.hist_rx {
            if let Ok(r) = rx.try_recv() {
                self.tr.hist_rx = None;
                match r {
                    // A turn that started meanwhile owns the list; do not overwrite it with older storage.
                    Ok(v) if !self.busy => {
                        let (msgs, before) = parse_history(&v);
                        if !msgs.is_empty() {
                            self.messages = msgs
                                .into_iter()
                                .map(|(role, content)| Msg { role, content })
                                .collect();
                            self.tr.before = before;
                            self.tr.usage.clear();
                        }
                    }
                    Ok(_) => {}
                    Err(e) => self.status = format!("Failed: load history: {e}"),
                }
            }
        }
        if let Some(rx) = &self.tr.key_rx {
            if let Ok(r) = rx.try_recv() {
                self.tr.key_rx = None;
                let sid = self.sid.clone().unwrap_or_default();
                let key = match r {
                    Ok(v) => v["sessions"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|s| {
                            s["id"].as_str() == Some(sid.as_str())
                                || s["session_id"].as_str() == Some(sid.as_str())
                        })
                        .and_then(|s| {
                            s["session_key"]
                                .as_str()
                                .filter(|k| !k.is_empty())
                                .map(str::to_string)
                        }),
                    Err(e) => {
                        self.status = format!("Failed: branch: {e}");
                        None
                    }
                };
                match key {
                    Some(k) => {
                        self.tr.key = Some(k);
                        self.tr_branch();
                    }
                    None if !self.status.starts_with("Failed") => {
                        self.status =
                            "Failed: branch: the gateway did not report a stored id for this chat."
                                .into();
                    }
                    None => {}
                }
            }
        }
        if let Some(rx) = &self.tr.undo_rx {
            if let Ok(r) = rx.try_recv() {
                self.tr.undo_rx = None;
                let pending = self.tr.pending.take();
                match r {
                    Ok(v) if v["removed"].as_u64().unwrap_or(0) > 0 => {
                        // The gateway dropped the last user turn: drop it here too.
                        if let Some(lu) = self.messages.iter().rposition(|m| m.role == "user") {
                            self.messages.truncate(lu);
                            self.tr.before.retain(|k, _| *k < lu);
                            self.tr.usage.retain(|k, _| *k < lu);
                        }
                        self.tr.live.clear();
                        match pending {
                            Some(Pending::Retry(t)) => {
                                self.input = t;
                                self.send();
                            }
                            Some(Pending::Edit(t)) => self.input = t,
                            None => {}
                        }
                    }
                    Ok(_) => self.status = "Failed: nothing to undo.".into(),
                    Err(e) => self.status = format!("Failed: {e}"),
                }
            }
        }
        if let Some(rx) = &self.tr.branch_rx {
            if let Ok(r) = rx.try_recv() {
                self.tr.branch_rx = None;
                match r {
                    Ok(v) => match v["stored_session_id"]
                        .as_str()
                        .or_else(|| v["session_id"].as_str())
                    {
                        Some(id) => {
                            let id = id.to_string();
                            let title = v["info"]["title"]
                                .as_str()
                                .filter(|t| !t.is_empty())
                                .unwrap_or("Branch")
                                .to_string();
                            let self_key = id.clone();
                            self.resume(&SessionRow {
                                id,
                                title,
                                preview: String::new(),
                                count: 0,
                                profile: String::new(),
                                last_active: 0.0,
                            });
                            // resume() resets the transcript state; keep the stored id so a second branch skips the lookup.
                            self.tr.key = Some(self_key);
                        }
                        None => self.status = "Failed: branch returned no session id.".into(),
                    },
                    Err(e) => self.status = format!("Failed: branch: {e}"),
                }
            }
        }
        // Load stored history once per chat: that is what brings tool rows and reasoning back on resume.
        if let Some(sid) = self.sid.clone() {
            if self.tr.history_sid.as_deref() != Some(&sid) && !self.busy {
                if let Some(rx) = self
                    .client
                    .as_ref()
                    .map(|c| c.call("session.history", json!({ "session_id": sid })))
                {
                    self.tr.history_sid = Some(sid);
                    self.tr.hist_rx = Some(rx);
                }
            }
        }
    }

    fn tr_act(&mut self, a: Act) {
        if self.busy && !matches!(a, Act::Copy(..)) {
            return;
        }
        match a {
            Act::Copy(i, t) => {
                self.ctx.copy_text(t);
                self.tr.copied = Some((i, std::time::Instant::now()));
            }
            Act::Retry(t) => {
                // Retry = undo the last turn + resend the same user text (what Ink /retry does; `intent` is telemetry).
                if let (Some(c), Some(sid)) = (&self.client, &self.sid) {
                    self.tr.undo_rx = Some(c.call(
                        "session.undo",
                        json!({ "session_id": sid, "intent": "retry" }),
                    ));
                    self.tr.pending = Some(Pending::Retry(t));
                }
            }
            Act::Edit(t) => {
                // Edit of the last turn: undo it and put the text back in the composer.
                if let (Some(c), Some(sid)) = (&self.client, &self.sid) {
                    self.tr.undo_rx = Some(c.call("session.undo", json!({ "session_id": sid })));
                    self.tr.pending = Some(Pending::Edit(t));
                }
            }
            Act::Branch => self.tr_branch(),
        }
    }

    /// Scrolling message list. Call after `composer_ui`.
    pub(crate) fn transcript_ui(&mut self, ui: &mut egui::Ui) {
        self.tr_poll();
        let wide = self.wide;
        let idle = !self.busy
            && self.tr.undo_rx.is_none()
            && self.tr.branch_rx.is_none()
            && self.tr.key_rx.is_none();
        let last_user = self.messages.iter().rposition(|m| m.role == "user");
        let last_asst = self.messages.iter().rposition(|m| m.role != "user");
        let mut act: Option<Act> = None;
        let jump = std::mem::take(&mut self.tr.jump);
        let copied = self
            .tr
            .copied
            .filter(|(_, t)| t.elapsed().as_secs_f32() < 1.6)
            .map(|(i, _)| i);
        if copied.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(400));
        }
        let (msgs, tr, streaming, busy) = (&self.messages, &self.tr, &self.streaming, self.busy);
        // Session-level usage (session.usage event) only stands in when the gateway sent no per-message usage.
        let foot = if tr.usage.is_empty() {
            tr.session_usage
                .as_ref()
                .map(usage_line)
                .filter(|l| !l.is_empty())
        } else {
            None
        };

        let out = egui::ScrollArea::vertical()
            .auto_shrink(false)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                // Desktop reads in a centred column; phone uses the full width.
                let full = ui.available_rect_before_wrap();
                let colw = if wide {
                    full.width().min(820.0)
                } else {
                    full.width()
                };
                let col = egui::Rect::from_min_max(
                    egui::pos2(full.center().x - colw / 2.0, full.top()),
                    egui::pos2(full.center().x + colw / 2.0, full.bottom()),
                );
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(col)
                        .layout(Layout::top_down(Align::Min)),
                    |ui| {
                        let w = ui.available_width();
                        ui.add_space(8.0);
                        for (i, m) in msgs.iter().enumerate() {
                            for e in tr.before.get(&i).into_iter().flatten() {
                                draw_extra(ui, e, wide);
                            }
                            if m.role == "user" {
                                ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                                    let (fill, size, r) = if wide {
                                        (hex(0x07, 0x16, 0x2c), 15.5, 16)
                                    } else {
                                        (BUBBLE, 19.0, 26)
                                    };
                                    egui::Frame::new()
                                        .fill(fill)
                                        .corner_radius(r)
                                        .inner_margin(if wide {
                                            egui::Margin::symmetric(14, 10)
                                        } else {
                                            egui::Margin::symmetric(18, 14)
                                        })
                                        .show(ui, |ui| {
                                            ui.set_max_width(w * 0.8);
                                            let c = if wide { D_FG } else { Color32::WHITE };
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&m.content).size(size).color(c),
                                                )
                                                .wrap()
                                                .selectable(true),
                                            );
                                        });
                                });
                                ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                                    if idle && Some(i) == last_user && act_btn(ui, "Edit", wide) {
                                        act = Some(Act::Edit(m.content.clone()));
                                    }
                                    if act_btn(
                                        ui,
                                        if copied == Some(i) { "Copied" } else { "Copy" },
                                        wide,
                                    ) {
                                        act = Some(Act::Copy(i, m.content.clone()));
                                    }
                                });
                            } else {
                                markdown::render(ui, &m.content);
                                ui.horizontal(|ui| {
                                    if act_btn(
                                        ui,
                                        if copied == Some(i) { "Copied" } else { "Copy" },
                                        wide,
                                    ) {
                                        act = Some(Act::Copy(i, m.content.clone()));
                                    }
                                    if idle && Some(i) == last_asst {
                                        if let Some(lu) = last_user.filter(|lu| *lu < i) {
                                            if act_btn(ui, "Retry", wide) {
                                                act = Some(Act::Retry(msgs[lu].content.clone()));
                                            }
                                        }
                                        if act_btn(ui, "Branch", wide) {
                                            act = Some(Act::Branch);
                                        }
                                    }
                                    if let Some(u) = tr.usage.get(&i) {
                                        ui.label(
                                            RichText::new(usage_line(u))
                                                .size(12.0)
                                                .color(if wide { D_SUB } else { MUTED }),
                                        );
                                    }
                                });
                            }
                            ui.add_space(if wide { 10.0 } else { 14.0 });
                        }
                        // Items parked after the last message (failed turn, session error) and the live turn.
                        for e in tr
                            .before
                            .get(&msgs.len())
                            .into_iter()
                            .flatten()
                            .chain(tr.live.iter())
                        {
                            draw_extra(ui, e, wide);
                        }
                        if !streaming.is_empty() {
                            markdown::render(ui, streaming);
                        }
                        if busy {
                            let what = if !streaming.is_empty() {
                                "Writing…".to_string()
                            } else if !tr.wait.is_empty() {
                                tr.wait.clone()
                            } else {
                                match tr.live.last() {
                                    Some(Extra::Reasoning(_)) => "Thinking…".to_string(),
                                    Some(Extra::Tool(v))
                                        if v["status"].as_str() == Some("running") =>
                                    {
                                        format!("Running {}…", v["name"].as_str().unwrap_or("tool"))
                                    }
                                    _ => "Working…".to_string(),
                                }
                            };
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(
                                    RichText::new(what)
                                        .color(if wide { D_SUB } else { MUTED })
                                        .size(14.0),
                                );
                            });
                        }
                        if let Some(f) = &foot {
                            ui.label(
                                RichText::new(format!("Session · {f}"))
                                    .size(12.0)
                                    .color(if wide { D_SUB } else { MUTED }),
                            );
                        }
                        ui.add_space(8.0);
                        if jump {
                            ui.scroll_to_cursor(Some(Align::BOTTOM));
                        }
                    },
                );
            });

        let below = out.content_size.y - (out.state.clamped_offset().y + out.inner_rect.height());
        if below > 60.0 && down_button(ui, out.inner_rect, wide) {
            self.tr.jump = true;
            ui.ctx().request_repaint();
        }
        if let Some(a) = act {
            self.tr_act(a);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_line_formats_real_fields() {
        let u = json!({"model":"m1","input":1234,"output":340,"cost_usd":0.0123});
        assert_eq!(usage_line(&u), "m1 · 1.2k in · 340 out · $0.01");
        assert_eq!(usage_line(&json!({"total": 900})), "900 tokens");
        assert_eq!(usage_line(&json!({"input":0,"output":0,"total":0})), "");
    }

    #[test]
    fn tool_start_then_complete_merges_and_moves_to_message() {
        let mut s = State::default();
        s.record("reasoning.delta", &json!({"text":"hm "}), 1);
        s.record("reasoning.delta", &json!({"text":"ok"}), 1);
        s.record(
            "tool.start",
            &json!({"tool_id":"t1","name":"read_file","args":{"path":"a"}}),
            1,
        );
        s.record(
            "tool.complete",
            &json!({"tool_id":"t1","name":"read_file","summary":"done","duration_s":0.2}),
            1,
        );
        s.record(
            "message.complete",
            &json!({"text":"hi","usage":{"input":10,"output":5,"model":"x"}}),
            1,
        );
        assert!(s.live.is_empty());
        let ex = &s.before[&1];
        assert_eq!(ex[0], Extra::Reasoning("hm ok".into()));
        let Extra::Tool(t) = &ex[1] else { panic!() };
        assert_eq!(t["status"], "complete");
        assert_eq!(t["args"]["path"], "a");
        assert_eq!(t["summary"], "done");
        assert_eq!(usage_line(&s.usage[&1]), "x · 10 in · 5 out");
    }

    #[test]
    fn fallback_status_is_a_warn_notice_and_failure_is_an_error_card() {
        let mut s = State::default();
        s.record(
            "status.update",
            &json!({"kind":"fallback","text":"switched to B: key limit exceeded"}),
            0,
        );
        s.record(
            "status.update",
            &json!({"kind":"fallback","text":"switched to B: key limit exceeded"}),
            0,
        );
        s.record(
            "status.update",
            &json!({"kind":"lifecycle","text":"noise"}),
            0,
        );
        assert_eq!(s.live.len(), 1);
        assert_eq!(
            s.live[0],
            Extra::Notice {
                level: "warn".into(),
                text: "Model fallback: switched to B: key limit exceeded".into()
            }
        );
        s.record(
            "message.complete",
            &json!({"status":"error","text":"boom"}),
            4,
        );
        assert!(s.usage.is_empty());
        assert!(
            matches!(&s.before[&4][1], Extra::Notice { level, text } if level == "error" && text == "boom")
        );
    }

    #[test]
    fn info_toasts_are_skipped_and_errors_parked() {
        let mut s = State::default();
        s.record(
            "notification.show",
            &json!({"text":"Still starting","level":"info"}),
            2,
        );
        assert!(s.live.is_empty());
        s.record("error", &json!({"message":"agent init failed"}), 2);
        assert!(s.live.is_empty());
        assert_eq!(s.before[&2].len(), 1);
    }

    #[test]
    fn thinking_is_a_wait_line_not_reasoning_and_interim_text_is_kept() {
        let mut s = State::default();
        s.record("thinking.delta", &json!({"text":"⠋ thinking…"}), 1);
        assert!(s.live.is_empty());
        assert_eq!(s.wait, "thinking…");
        s.record("reasoning.delta", &json!({"text":"why"}), 1);
        s.record("message.delta", &json!({"text":"partial"}), 1);
        assert_eq!(s.wait, "");
        s.record("message.interim", &json!({"text":"checking files"}), 1);
        s.record(
            "tool.start",
            &json!({"tool_id":"t1","name":"ls","args":{}}),
            1,
        );
        s.record(
            "tool.complete",
            &json!({"tool_id":"t1","name":"ls","summary":"ok"}),
            1,
        );
        s.record("message.complete", &json!({"text":"done"}), 1);
        let ex = &s.before[&1];
        assert_eq!(ex[0], Extra::Reasoning("why".into()));
        assert_eq!(ex[1], Extra::Text("checking files".into()));
        assert!(matches!(&ex[2], Extra::Tool(t) if t["status"] == "complete"));
    }

    #[test]
    fn new_turn_parks_cut_off_tools_without_spinners() {
        let mut s = State::default();
        s.record("tool.start", &json!({"tool_id":"t1","name":"shell"}), 1);
        s.record("message.start", &json!({}), 1);
        assert!(s.live.is_empty());
        assert!(matches!(&s.before[&1][0], Extra::Tool(t) if t["status"] == "complete"));
    }

    #[test]
    fn history_keeps_turn_order() {
        let h = json!({"messages":[
            {"role":"user","text":"q"},
            {"role":"assistant","text":"","reasoning":"think"},
            {"role":"tool","name":"ls","args":{"p":"."},"tool_call_id":"c1"},
            {"role":"assistant","text":"a"},
            {"role":"user","text":"switched","display_kind":"model_switch"},
            {"role":"user","text":"q2"}
        ]});
        let (m, b) = parse_history(&h);
        assert_eq!(
            m,
            vec![
                ("user".into(), "q".into()),
                ("assistant".into(), "a".into()),
                ("user".into(), "q2".into())
            ]
        );
        assert_eq!(b[&1].len(), 2);
        assert!(matches!(&b[&1][0], Extra::Reasoning(r) if r == "think"));
        assert!(matches!(&b[&1][1], Extra::Tool(t) if t["name"] == "ls"));
        assert!(matches!(&b[&2][0], Extra::Notice { text, .. } if text == "switched"));
    }
}
