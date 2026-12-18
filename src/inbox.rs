//! Inbox screen: finished scheduled-job (cron) runs filed with deliver=inbox, newest first.
//! Source of truth is the gateway: `inbox.list {limit}` and `inbox.read {session_id, read}`
//! (tui_gateway/contracts/canonical.py, gateway/session_inbox.py; official UI app/inbox + store/inbox.ts).
//! WORKER-OWNED FILE: edit only this file (see WORKERS.md).
use super::*;
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// The server only looks at the newest 200 runs and counts unread over that same window.
const LIST_LIMIT: u32 = 200;
/// Older backends broadcast no change events; the official app polls every 60 s too.
const POLL_EVERY: Duration = Duration::from_secs(60);
/// The official no-preview line (en_inbox.ts).
const NO_PREVIEW: &str = "Finished without a response.";

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Item {
    session_id: String,
    job_name: String,
    /// Unix seconds.
    delivered_at: f64,
    preview: String,
    unread: bool,
    running: bool,
}

#[derive(Default)]
pub(crate) struct State {
    items: Vec<Item>,
    unread: usize,
    loaded: bool,
    /// Last list failure while nothing is loaded yet (shown with Retry).
    load_err: Option<String>,
    /// Last refresh failure once a list has landed (shown inline, never a global "Failed").
    refresh_err: Option<String>,
    /// Gateway answered "method not found": an older backend without an inbox.
    unsupported: bool,
    list_rx: Option<Answer>,
    /// In-flight inbox.read writes: (session_id, wanted unread value, answer).
    read_rx: Vec<(String, bool, Answer)>,
    last_poll: Option<Instant>,
    /// Finished runs already seen. None = no baseline yet, so nothing replays on launch.
    settled: Option<HashSet<String>>,
    /// Connection generation guard: reset when the client goes away.
    had_client: bool,
    /// Attention notifications (approval / response ready / error) trackers.
    attn_ready: bool,
    seen_approval: Option<String>,
    was_busy: bool,
    seen_status: String,
    /// Android only: background poller that can notify while the UI loop is paused.
    #[cfg(target_os = "android")]
    bg: Option<std::sync::Arc<Watch>>,
}

#[cfg(target_os = "android")]
impl Drop for State {
    fn drop(&mut self) {
        if let Some(w) = &self.bg {
            w.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// Parses an `inbox.list` result. Errors name the real problem.
fn parse_list(v: &Value) -> Result<(Vec<Item>, usize), String> {
    let arr = v
        .get("items")
        .and_then(Value::as_array)
        .ok_or("inbox.list: no \"items\" array in answer")?;
    let items: Vec<Item> = arr
        .iter()
        .filter_map(|o| {
            let sid = o.get("session_id")?.as_str()?.to_string();
            Some(Item {
                job_name: o
                    .get("job_name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Scheduled run")
                    .to_string(),
                delivered_at: o.get("delivered_at").and_then(Value::as_f64).unwrap_or(0.0),
                preview: o
                    .get("preview")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string(),
                unread: o.get("unread").and_then(Value::as_bool).unwrap_or(false),
                running: o.get("running").and_then(Value::as_bool).unwrap_or(false),
                session_id: sid,
            })
        })
        .collect();
    let unread = v
        .get("unread_count")
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .unwrap_or_else(|| items.iter().filter(|i| i.unread).count());
    Ok((items, unread))
}

/// "now", "5m", "3h", "2d" like the official relativeTime; empty for a missing stamp.
fn rel_time(now: f64, then: f64) -> String {
    if then <= 0.0 {
        return String::new();
    }
    let s = (now - then).max(0.0) as u64;
    match s {
        0..=59 => "now".into(),
        60..=3599 => format!("{}m", s / 60),
        3600..=86399 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86400),
    }
}

fn unix_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// A one-line, bounded body for a system notification.
fn inbox_preview(text: &str, max_chars: usize) -> String {
    let one = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if one.chars().count() <= max_chars {
        return one.to_string();
    }
    let mut out: String = one.chars().take(max_chars).collect();
    out.push('…');
    out
}

/// Runs that FINISHED since the baseline AND are unread: the only ones worth a notification.
/// Official store: `finished.filter(item => item.unread && !settled.has(id))`.
fn fresh_finished<'a>(settled: &HashSet<String>, items: &'a [Item]) -> Vec<&'a Item> {
    items
        .iter()
        .filter(|i| !i.running && i.unread && !settled.contains(&i.session_id))
        .collect()
}

/// Union of finished ids seen so far (official store: `new Set([...settled, ...finished])`).
fn merge_finished(settled: &mut HashSet<String>, items: &[Item]) {
    for i in items.iter().filter(|i| !i.running) {
        settled.insert(i.session_id.clone());
    }
}

/// (title, body) for one or several fresh results, worded like the official store.
fn notice_text(fresh: &[&Item]) -> (String, String) {
    match fresh {
        [one] => (
            one.job_name.clone(),
            if one.preview.is_empty() {
                NO_PREVIEW.into()
            } else {
                one.preview.clone()
            },
        ),
        many => (
            format!("{} new scheduled job results", many.len()),
            "Open the Inbox to read them.".into(),
        ),
    }
}

/// True when the window is not focused (the official app only alerts in the background).
fn inbox_away(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().focused) == Some(false)
}

impl HermesApp {
    /// Badge count for the shell (cached; no I/O).
    /// The shell must call `inbox_tick()` once per frame so this and notifications stay live.
    #[allow(dead_code)]
    pub(crate) fn unread_count(&self) -> usize {
        self.inbox.unread
    }

    /// False until the backend answers `inbox.list`, and again on an older backend (-32601).
    /// The shell can hide the Inbox entry while false, as the official sidebar does.
    #[allow(dead_code)]
    pub(crate) fn inbox_available(&self) -> bool {
        self.inbox.loaded && !self.inbox.unsupported
    }

    /// Called each time the user navigates to this screen.
    pub(crate) fn inbox_open(&mut self) {
        self.inbox_fetch();
    }

    fn inbox_fetch(&mut self) {
        if self.inbox.list_rx.is_some() || self.inbox.unsupported {
            return;
        }
        if let Some(c) = &self.client {
            self.inbox.list_rx = Some(c.call("inbox.list", json!({"limit": LIST_LIMIT})));
            self.inbox.last_poll = Some(Instant::now());
        }
    }

    /// Drives polling, answers and notifications. The shell should call this once per frame
    /// (it is cheap) so the badge and the notifications work off the Inbox screen too.
    /// `inbox_ui` calls it as well, so the screen works even if the shell does not.
    pub(crate) fn inbox_tick(&mut self) {
        if self.client.is_none() {
            // Disconnected: forget the baseline so a reconnect (maybe another profile) does not replay.
            if self.inbox.had_client {
                self.inbox = State::default();
            }
            return;
        }
        self.inbox.had_client = true;
        if !self.inbox.unsupported
            && self
                .inbox
                .last_poll
                .is_none_or(|t| t.elapsed() >= POLL_EVERY)
        {
            self.inbox_fetch();
        }
        if let Some(rx) = &self.inbox.list_rx {
            if let Ok(r) = rx.try_recv() {
                self.inbox.list_rx = None;
                match r.and_then(|v| parse_list(&v)) {
                    Ok((items, unread)) => self.inbox_apply(items, unread),
                    Err(e)
                        if e.contains("-32601")
                            || e.to_lowercase().contains("method not found")
                            || e.to_lowercase().contains("unknown method") =>
                    {
                        self.inbox.unsupported = true;
                        self.inbox.loaded = true;
                        self.inbox.refresh_err = None;
                    }
                    Err(e) => {
                        // Keep what we have; only the first load shows the error page.
                        if !self.inbox.loaded {
                            self.inbox.load_err = Some(e);
                        } else {
                            self.inbox.refresh_err = Some(e);
                        }
                    }
                }
            }
        }
        let mut done = Vec::new();
        for (i, (sid, want, rx)) in self.inbox.read_rx.iter().enumerate() {
            if let Ok(r) = rx.try_recv() {
                done.push((i, sid.clone(), *want, r));
            }
        }
        let mut changed = false;
        for (i, sid, want, r) in done.into_iter().rev() {
            self.inbox.read_rx.remove(i);
            // A newer write to the same row wins over this answer.
            if self.inbox.read_rx.iter().any(|(s, _, _)| s == &sid) {
                continue;
            }
            match r {
                Ok(v) => {
                    if let Some(it) = self.inbox.items.iter_mut().find(|x| x.session_id == sid) {
                        it.unread = v.get("unread").and_then(Value::as_bool).unwrap_or(want);
                        changed = true;
                    }
                }
                Err(e) => {
                    // Roll the optimistic write back.
                    if let Some(it) = self.inbox.items.iter_mut().find(|x| x.session_id == sid) {
                        it.unread = !want;
                        changed = true;
                    }
                    self.status = format!("Failed: mark read: {e}");
                }
            }
        }
        if changed {
            self.inbox.unread = self.inbox.items.iter().filter(|x| x.unread).count();
        }
        self.inbox_attention();
        #[cfg(target_os = "android")]
        self.inbox_bg_watch();
        // The poll is time based: make sure a frame arrives when it is due (the socket only
        // wakes us for answers).
        if !self.inbox.unsupported {
            let wait = self
                .inbox
                .last_poll
                .map(|t| POLL_EVERY.saturating_sub(t.elapsed()))
                .unwrap_or(Duration::ZERO);
            #[cfg(target_os = "android")]
            let wait = wait.min(Duration::from_secs(15)); // foreground heartbeat for the background watcher
            self.ctx.request_repaint_after(wait);
        }
    }

    fn inbox_apply(&mut self, mut items: Vec<Item>, unread: usize) {
        // A list that lands mid-write must not repaint the old value over an optimistic one.
        for (sid, want, _) in &self.inbox.read_rx {
            if let Some(it) = items.iter_mut().find(|x| &x.session_id == sid) {
                it.unread = *want;
            }
        }
        let unread = if self.inbox.read_rx.is_empty() {
            unread
        } else {
            items.iter().filter(|x| x.unread).count()
        };
        match self.inbox.settled.take() {
            None => {
                // First list: baseline only, nothing replays on launch/reconnect.
                let mut s = HashSet::new();
                merge_finished(&mut s, &items);
                self.inbox.settled = Some(s);
            }
            Some(mut settled) => {
                let fresh = fresh_finished(&settled, &items);
                if !fresh.is_empty() && inbox_away(&self.ctx) {
                    let (title, body) = notice_text(&fresh);
                    android::notify(&title, &body);
                }
                merge_finished(&mut settled, &items);
                self.inbox.settled = Some(settled);
            }
        }
        self.inbox.items = items;
        self.inbox.unread = unread;
        self.inbox.loaded = true;
        self.inbox.load_err = None;
        self.inbox.refresh_err = None;
    }

    fn inbox_set_read(&mut self, sid: &str, read: bool) {
        let Some(c) = &self.client else { return };
        if let Some(it) = self.inbox.items.iter_mut().find(|x| x.session_id == sid) {
            it.unread = !read;
        }
        self.inbox.unread = self.inbox.items.iter().filter(|x| x.unread).count();
        let rx = c.call("inbox.read", json!({"session_id": sid, "read": read}));
        self.inbox.read_rx.push((sid.to_string(), !read, rx));
    }

    fn inbox_mark_all_read(&mut self) {
        let sids: Vec<String> = self
            .inbox
            .items
            .iter()
            .filter(|i| i.unread)
            .map(|i| i.session_id.clone())
            .collect();
        for sid in sids {
            self.inbox_set_read(&sid, true);
        }
    }

    /// OS notifications for things the user must know while the app is not focused: a pending
    /// approval, a finished reply, or an error. Official desktop notification kinds
    /// (en_notifications.ts: approval / turnDone / turnError).
    fn inbox_attention(&mut self) {
        let away = inbox_away(&self.ctx);
        let approval = self.approval.as_ref().map(|a| a.request_id.clone());
        let failed = self.status.starts_with("Failed");
        if !self.inbox.attn_ready || !away || self.conn != Conn::On {
            if self.inbox.attn_ready || self.client.is_some() {
                self.inbox.attn_ready = true;
                self.inbox.seen_approval = approval;
                self.inbox.was_busy = self.busy;
                self.inbox.seen_status = if failed {
                    self.status.clone()
                } else {
                    String::new()
                };
            }
            return;
        }
        if let Some(a) = &self.approval {
            if approval.is_some() && self.inbox.seen_approval != approval {
                android::notify("Approval needed", &inbox_preview(&a.text, 160));
                self.inbox.seen_approval = approval.clone();
            }
        }
        let finished = self.inbox.was_busy && !self.busy;
        if failed {
            if self.inbox.seen_status != self.status {
                android::notify(
                    if finished {
                        "Turn failed"
                    } else {
                        "Hermes error"
                    },
                    &inbox_preview(&self.status, 160),
                );
                self.inbox.seen_status = self.status.clone();
            }
        } else if finished {
            if let Some(m) = self.messages.last() {
                if m.role == "assistant" {
                    android::notify("Response ready", &inbox_preview(&m.content, 160));
                }
            }
        }
        self.inbox.was_busy = self.busy;
        self.inbox.seen_approval = approval;
    }

    pub(crate) fn inbox_ui(&mut self, ui: &mut egui::Ui) {
        self.inbox_tick();
        if self.header(ui, "Inbox") {
            return;
        }
        self.status_line(ui);
        let wide = self.wide;
        if self.client.is_none() {
            ui.label(
                RichText::new(
                    "Not connected. Connect to your gateway to see finished scheduled runs.",
                )
                .color(MUTED),
            );
            return;
        }
        let mut mark_all = false;
        ui.horizontal(|ui| {
            let sub = if self.inbox.loaded && !self.inbox.unsupported {
                format!("{} unread of {}", self.inbox.unread, self.inbox.items.len())
            } else {
                String::new()
            };
            ui.label(RichText::new(sub).color(if wide { D_SUB } else { MUTED }));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let busy = self.inbox.list_rx.is_some();
                let b = ui.add_enabled(
                    !busy,
                    egui::Button::new(if busy { "Refreshing…" } else { "Refresh" })
                        .min_size(egui::vec2(88.0, if wide { 28.0 } else { 44.0 })),
                );
                if b.clicked() {
                    self.inbox_fetch();
                }
            });
        });
        if self.inbox.unread > 0 && !self.inbox.unsupported {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new("Mark all read")
                            .min_size(egui::vec2(0.0, if wide { 28.0 } else { 44.0 })),
                    )
                    .clicked()
                {
                    mark_all = true;
                }
            });
        }
        if mark_all {
            self.inbox_mark_all_read();
        }
        if let Some(e) = &self.inbox.refresh_err {
            if self.inbox.loaded && !self.inbox.unsupported {
                ui.label(
                    RichText::new(format!("Last refresh failed: {e}"))
                        .color(Color32::LIGHT_RED)
                        .size(13.0),
                );
            }
        }
        ui.add_space(4.0);

        if self.inbox.unsupported {
            ui.label(RichText::new("This gateway has no inbox (inbox.list is not available). Update Hermes to use it.").color(MUTED));
            return;
        }
        if !self.inbox.loaded {
            if let Some(e) = self.inbox.load_err.clone() {
                ui.label(
                    RichText::new("Couldn't load the inbox")
                        .size(18.0)
                        .color(if wide { D_FG } else { Color32::WHITE }),
                );
                ui.label(RichText::new(format!("Failed: {e}")).color(Color32::LIGHT_RED));
                if ui
                    .add(egui::Button::new("Retry").min_size(egui::vec2(88.0, 44.0)))
                    .clicked()
                {
                    self.inbox.load_err = None;
                    self.inbox_fetch();
                }
            } else {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Loading inbox…").color(MUTED));
                });
            }
            return;
        }
        if self.inbox.items.is_empty() {
            ui.add_space(24.0);
            ui.label(RichText::new("No results yet").size(18.0).color(if wide {
                D_FG
            } else {
                Color32::WHITE
            }));
            ui.label(RichText::new("This Inbox shows results that this profile's scheduled jobs send here. Check a job's delivery settings and recent runs in Routines.").color(if wide { D_SUB } else { MUTED }));
            ui.add_space(8.0);
            if ui
                .add(egui::Button::new("Open Routines").min_size(egui::vec2(120.0, 44.0)))
                .clicked()
            {
                self.open_screen(Screen::Routines);
            }
            return;
        }

        let now = unix_now();
        let mut open: Option<Item> = None;
        let mut toggle: Option<(String, bool)> = None;
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                for it in &self.inbox.items {
                    let (fill, border, fg, sub) = if wide {
                        (D_CARD, D_BORDER, D_FG, D_SUB)
                    } else {
                        (CARD, CARD, Color32::WHITE, MUTED)
                    };
                    let w = ui.available_width();
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 76.0), Sense::click());
                    let p = ui.painter_at(rect);
                    p.rect_filled(
                        rect,
                        12.0,
                        if resp.is_pointer_button_down_on() || resp.hovered() {
                            if wide {
                                D_ACTIVE
                            } else {
                                BUBBLE
                            }
                        } else {
                            fill
                        },
                    );
                    p.rect_stroke(
                        rect,
                        12.0,
                        Stroke::new(1.0, border),
                        egui::StrokeKind::Inside,
                    );
                    if it.unread {
                        p.circle_filled(
                            egui::pos2(rect.left() + 14.0, rect.top() + 22.0),
                            4.0,
                            if wide { D_PRIMARY } else { ACCENT },
                        );
                    }
                    let left = rect.left() + 28.0;
                    let when = rel_time(now, it.delivered_at);
                    let when_g = p.layout_no_wrap(when, FontId::proportional(13.0), sub);
                    let when_w = when_g.size().x;
                    p.galley(
                        egui::pos2(rect.right() - 12.0 - when_w, rect.top() + 12.0),
                        when_g,
                        sub,
                    );
                    let mut name_right = rect.right() - 20.0 - when_w;
                    if it.running {
                        let g = p.layout_no_wrap(
                            "Running".into(),
                            FontId::proportional(12.0),
                            Color32::from_rgb(240, 190, 80),
                        );
                        name_right -= g.size().x + 14.0;
                        let r = egui::Rect::from_min_size(
                            egui::pos2(name_right + 6.0, rect.top() + 11.0),
                            egui::vec2(g.size().x + 10.0, 18.0),
                        );
                        p.rect_stroke(
                            r,
                            9.0,
                            Stroke::new(1.0, Color32::from_rgb(240, 190, 80)),
                            egui::StrokeKind::Inside,
                        );
                        p.galley(egui::pos2(r.left() + 5.0, r.top() + 2.0), g, Color32::WHITE);
                    }
                    let mut name = egui::text::LayoutJob::simple(
                        it.job_name.clone(),
                        FontId::proportional(16.0),
                        if it.unread { fg } else { sub },
                        (name_right - left).max(40.0),
                    );
                    name.wrap.max_rows = 1;
                    name.wrap.break_anywhere = true;
                    p.galley(egui::pos2(left, rect.top() + 10.0), p.layout_job(name), fg);
                    let text = if it.preview.is_empty() {
                        NO_PREVIEW.to_string()
                    } else {
                        it.preview.clone()
                    };
                    let mut prev = egui::text::LayoutJob::simple(
                        text,
                        FontId::proportional(13.5),
                        sub,
                        (rect.right() - 12.0 - left).max(40.0),
                    );
                    prev.wrap.max_rows = 2;
                    prev.wrap.break_anywhere = true;
                    p.galley(egui::pos2(left, rect.top() + 34.0), p.layout_job(prev), sub);
                    if resp.clicked() {
                        open = Some(it.clone());
                    }
                    resp.context_menu(|ui| {
                        if ui
                            .button(if it.unread {
                                "Mark read"
                            } else {
                                "Mark unread"
                            })
                            .clicked()
                        {
                            toggle = Some((it.session_id.clone(), it.unread));
                            ui.close();
                        }
                    });
                    ui.add_space(6.0);
                }
            });
        if let Some((sid, was_unread)) = toggle {
            self.inbox_set_read(&sid, was_unread);
        }
        if let Some(it) = open {
            if it.unread {
                self.inbox_set_read(&it.session_id, true);
            }
            if it.running {
                // The gateway refuses a prompt on a still-executing cron run (cron_session_read_only).
                self.status =
                    "This scheduled run is still going; it stays read-only until it finishes."
                        .into();
            }
            // Same door as the sidebar: resume the run's session. A finished run continues as a chat.
            let row = SessionRow {
                id: it.session_id.clone(),
                title: it.job_name.clone(),
                preview: it.preview.clone(),
                count: 0,
                profile: String::new(),
                last_active: 0.0,
            };
            self.resume(&row);
        }
    }
}

// ── Android background watcher ───────────────────────────────────────────────────────────────
// eframe stops rendering while the activity is paused, so inbox_tick cannot poll there. This
// thread keeps a second read-only websocket to the same gateway and posts a notification when a
// new unread result lands while no frame has been drawn for a while (the app is backgrounded).
#[cfg(target_os = "android")]
const WATCH_IDLE_MS: u64 = 45_000;

#[cfg(target_os = "android")]
struct Watch {
    stop: std::sync::atomic::AtomicBool,
    start: Instant,
    last_tick_ms: std::sync::atomic::AtomicU64,
}

#[cfg(target_os = "android")]
impl Watch {
    fn idle_for(&self) -> bool {
        let now = self.start.elapsed().as_millis() as u64;
        now.saturating_sub(self.last_tick_ms.load(std::sync::atomic::Ordering::Relaxed))
            >= WATCH_IDLE_MS
    }
}

#[cfg(target_os = "android")]
fn watch_nap(w: &Watch, secs: u64) {
    use std::sync::atomic::Ordering;
    for _ in 0..secs * 4 {
        if w.stop.load(Ordering::Relaxed) {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

#[cfg(target_os = "android")]
fn inbox_bg_loop(base: String, token: String, w: std::sync::Arc<Watch>) {
    use std::sync::atomic::Ordering;
    let mut settled: Option<HashSet<String>> = None;
    while !w.stop.load(Ordering::Relaxed) {
        let url = crate::rpc::ws_url(&base, &token);
        let Ok((client, in_rx)) = Client::connect(&url, || {}) else {
            watch_nap(&w, 30);
            continue;
        };
        let mut next_poll = Instant::now();
        let mut closed = false;
        while !w.stop.load(Ordering::Relaxed) && !closed {
            while let Ok(ev) = in_rx.try_recv() {
                if matches!(ev, Incoming::Closed(_)) {
                    closed = true;
                }
            }
            if closed {
                break;
            }
            if Instant::now() >= next_poll {
                next_poll = Instant::now() + POLL_EVERY;
                match client.call_wait(
                    "inbox.list",
                    json!({"limit": LIST_LIMIT}),
                    Duration::from_secs(20),
                ) {
                    Ok(v) => {
                        if let Ok((items, _)) = parse_list(&v) {
                            if let Some(prev) = &settled {
                                let fresh = fresh_finished(prev, &items);
                                if !fresh.is_empty() && w.idle_for() {
                                    let (title, body) = notice_text(&fresh);
                                    android::notify(&title, &body);
                                }
                            }
                            let mut s = settled.take().unwrap_or_default();
                            merge_finished(&mut s, &items);
                            settled = Some(s);
                        }
                    }
                    Err(e) => {
                        if e.contains("-32601") {
                            w.stop.store(true, Ordering::Relaxed);
                        }
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        watch_nap(&w, 10);
    }
}

impl HermesApp {
    #[cfg(target_os = "android")]
    fn inbox_bg_watch(&mut self) {
        use std::sync::atomic::Ordering;
        if self.inbox.unsupported {
            if let Some(w) = self.inbox.bg.take() {
                w.stop.store(true, Ordering::Relaxed);
            }
            return;
        }
        if let Some(w) = &self.inbox.bg {
            w.last_tick_ms
                .store(w.start.elapsed().as_millis() as u64, Ordering::Relaxed);
            return;
        }
        let w = std::sync::Arc::new(Watch {
            stop: std::sync::atomic::AtomicBool::new(false),
            start: Instant::now(),
            last_tick_ms: std::sync::atomic::AtomicU64::new(0),
        });
        self.inbox.bg = Some(w.clone());
        let (base, token) = (self.settings.base_url.clone(), self.settings.token.clone());
        std::thread::spawn(move || inbox_bg_loop(base, token, w));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, running: bool) -> Item {
        Item {
            session_id: id.into(),
            job_name: "job".into(),
            delivered_at: 1.0,
            preview: "p".into(),
            unread: true,
            running,
        }
    }

    #[test]
    fn parses_gateway_shape() {
        let v = json!({"items": [
            {"session_id": "s1", "job_id": "j", "job_name": "Daily", "delivered_at": 1700000000.5, "preview": " hi ", "unread": true, "running": false},
            {"session_id": "s2", "job_id": "j", "job_name": "", "delivered_at": 5, "preview": "", "unread": false, "running": true},
            {"job_name": "no id, dropped"}
        ], "unread_count": 1});
        let (items, unread) = parse_list(&v).unwrap();
        assert_eq!(unread, 1);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].preview, "hi");
        assert!(items[0].unread && !items[0].running);
        assert_eq!(items[1].job_name, "Scheduled run");
        assert!(items[1].running);
    }

    #[test]
    fn parses_live_empty_answer() {
        let (items, unread) = parse_list(&json!({"items": [], "unread_count": 0})).unwrap();
        assert!(items.is_empty());
        assert_eq!(unread, 0);
    }

    #[test]
    fn bad_answer_is_an_error() {
        assert!(parse_list(&json!({"nope": 1})).is_err());
    }

    #[test]
    fn unread_falls_back_to_counting() {
        let (_, unread) = parse_list(
            &json!({"items": [{"session_id": "a", "unread": true}, {"session_id": "b"}]}),
        )
        .unwrap();
        assert_eq!(unread, 1);
    }

    #[test]
    fn relative_times() {
        assert_eq!(rel_time(100.0, 100.0), "now");
        assert_eq!(rel_time(400.0, 100.0), "5m");
        assert_eq!(rel_time(100.0 + 3.0 * 3600.0, 100.0), "3h");
        assert_eq!(rel_time(100.0 + 2.0 * 86400.0, 100.0), "2d");
        assert_eq!(rel_time(100.0, 0.0), "");
        assert_eq!(rel_time(50.0, 100.0), "now"); // clock skew never goes negative
    }

    #[test]
    fn only_newly_finished_unread_runs_are_fresh() {
        let settled: HashSet<String> = ["a".to_string()].into();
        let mut read = item("d", false);
        read.unread = false;
        let items = vec![item("a", false), item("b", false), item("c", true), read];
        let f = fresh_finished(&settled, &items);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].session_id, "b");
        // c finishes later: it was never settled, so it becomes fresh then.
        let later = vec![item("a", false), item("b", false), item("c", false)];
        let settled2: HashSet<String> = ["a".to_string(), "b".to_string()].into();
        assert_eq!(fresh_finished(&settled2, &later)[0].session_id, "c");
    }

    #[test]
    fn settled_keeps_old_ids() {
        let mut s: HashSet<String> = ["a".into()].into();
        merge_finished(
            &mut s,
            &[item("a", false), item("b", true), item("c", false)],
        );
        assert!(s.contains("a") && s.contains("c"));
        assert!(!s.contains("b")); // still running: not settled until it finishes
    }

    #[test]
    fn notice_text_single_and_many() {
        let mut a = item("a", false);
        assert_eq!(notice_text(&[&a]), ("job".to_string(), "p".to_string()));
        a.preview.clear();
        assert_eq!(notice_text(&[&a]).1, NO_PREVIEW);
        let b = item("b", false);
        assert_eq!(
            notice_text(&[&a, &b]),
            (
                "2 new scheduled job results".to_string(),
                "Open the Inbox to read them.".to_string()
            )
        );
    }

    #[test]
    fn preview_is_one_bounded_line() {
        assert_eq!(inbox_preview("\n  first line  \nsecond", 20), "first line");
        assert_eq!(inbox_preview("héllo wörld", 5), "héllo…");
    }
}
