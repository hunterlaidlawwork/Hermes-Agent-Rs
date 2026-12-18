//! Chats panel: agent cards with their chats underneath, chat search, rename and delete.
//! Same widgets on desktop (bordered cards in the 340px panel) and phone (the Chats tab).
//! WORKER-OWNED FILE (shell worker): edit only this file (see WORKERS.md).
use super::*;

/// Chats across every profile, each tagged with its owning profile — the list the official sidebar
/// uses. `min_messages=1` drops never-used drafts and `exclude_sources=cron` keeps scheduled runs
/// out of recents (same scoping as the official desktop `listAllProfileSessions` call).
pub(crate) const CHATS_PATH: &str = "/api/profiles/sessions?limit=150&offset=0&min_messages=1&archived=exclude&order=recent&profile=all&exclude_sources=cron";

/// The chat list shown in the panel: REST rows when that route answered, else the RPC fallback.
pub(crate) fn rows(app: &HermesApp) -> &[SessionRow] {
    if app.rest_ok {
        &app.sessions
    } else {
        &app.ws_sessions
    }
}

pub(crate) fn now_secs() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Percent-encodes a query value (same rule as `rpc::urlencode`, which is private to rpc.rs).
pub(crate) fn urlenc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Short relative age for a unix-seconds timestamp: "now", "5m ago", "3h ago", "2d ago", "3w ago".
pub(crate) fn rel_time(secs: f64, now_secs: f64) -> String {
    if secs <= 0.0 {
        return String::new();
    }
    let d = (now_secs - secs).max(0.0);
    if d < 45.0 {
        return "now".into();
    }
    let mins = (d / 60.0).round().max(1.0) as u64;
    if mins < 60 {
        return format!("{mins}m ago");
    }
    let hours = (d / 3600.0).round().max(1.0) as u64;
    if hours < 24 && d < 86400.0 {
        return format!("{hours}h ago");
    }
    let days = (d / 86400.0).round().max(1.0) as u64;
    if days < 14 {
        return format!("{days}d ago");
    }
    if days < 60 {
        return format!("{}w ago", (days / 7).max(1));
    }
    if days < 730 {
        return format!("{}mo ago", (days / 30).max(1));
    }
    format!("{}y ago", (days / 365).max(1))
}

/// One-line title from arbitrary text: whitespace collapsed, ellipsis past 48 chars.
pub(crate) fn short_title(text: &str) -> String {
    let one = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= 48 {
        one
    } else {
        format!("{}…", one.chars().take(47).collect::<String>())
    }
}

/// Parses `sessions` rows of `/api/profiles/sessions` (or the `session.list` RPC reply).
pub(crate) fn parse_rows(v: &Value) -> Vec<SessionRow> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let id = text_of(&s["id"]);
            if id.is_empty() {
                return None;
            }
            let profile = match text_of(&s["profile"]) {
                p if p.is_empty() => text_of(&s["profile_name"]),
                p => p,
            };
            let last_active = s["last_active"]
                .as_f64()
                .or_else(|| s["last_activity_at"].as_f64())
                .or_else(|| s["started_at"].as_f64())
                .unwrap_or(0.0);
            Some(SessionRow {
                id,
                title: text_of(&s["title"]),
                preview: text_of(&s["preview"]),
                count: s["message_count"].as_u64().unwrap_or(0),
                profile,
                last_active,
            })
        })
        .collect()
}

/// Parses `profiles.list` rows. `description` is the official agent card's one-line subtitle.
pub(crate) fn parse_profiles(v: &Value) -> Vec<Profile> {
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
            let description = text_of(&p["description"])
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            let model = text_of(&p["model"]);
            let skills = p["skill_count"].as_u64().unwrap_or(0);
            let sub = match (model.is_empty(), skills) {
                (true, 0) => String::new(),
                (true, n) => format!("{n} skills"),
                (false, 0) => model,
                (false, n) => format!("{model} · {n} skills"),
            };
            Profile {
                name,
                display,
                sub,
                description,
            }
        })
        .collect()
}

/// Parses `/api/sessions/search` results, one hit per chat (first match wins). The endpoint returns
/// one row per matching message, so duplicates are expected.
pub(crate) fn parse_hits(v: &Value) -> Vec<SearchHit> {
    let mut out: Vec<SearchHit> = Vec::new();
    for r in v["results"].as_array().into_iter().flatten() {
        let sid = match text_of(&r["session_id"]) {
            s if s.is_empty() => text_of(&r["id"]),
            s => s,
        };
        if sid.is_empty() || out.iter().any(|h| h.sid == sid) {
            continue;
        }
        out.push(SearchHit {
            sid,
            title: text_of(&r["title"]),
            preview: text_of(&r["preview"]),
            snippet: short_title(&text_of(&r["snippet"])),
            profile: text_of(&r["profile"]),
            last_active: r["last_active"]
                .as_f64()
                .or_else(|| r["session_started"].as_f64())
                .unwrap_or(0.0),
        });
    }
    out
}

/// Per-profile chat totals from `/api/profiles/sessions` (`profile_totals`).
pub(crate) fn parse_counts(v: &Value) -> HashMap<String, u64> {
    v["profile_totals"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, c)| c.as_u64().map(|n| (k.clone(), n)))
        .collect()
}

/// Case-insensitive local filter over loaded chats (title, preview, id).
pub(crate) fn filter_rows(rows: &[SessionRow], q: &str) -> Vec<SessionRow> {
    let q = q.trim().to_lowercase();
    if q.is_empty() {
        return rows.to_vec();
    }
    rows.iter()
        .filter(|s| {
            s.title.to_lowercase().contains(&q)
                || s.preview.to_lowercase().contains(&q)
                || s.id.to_lowercase().contains(&q)
        })
        .cloned()
        .collect()
}

// ── gateway answers and timed requests ───────────────────────────────────────────────────────
/// Drains the chat-list/search/rename/delete receivers. Called from `poll` every frame.
pub(crate) fn poll(app: &mut HermesApp) {
    if let Some(rx) = &app.rest_sessions_rx {
        if let Ok(r) = rx.try_recv() {
            app.rest_sessions_rx = None;
            match r {
                Ok(v) => {
                    app.sessions = parse_rows(&v["sessions"]);
                    app.unread_ids = v["sessions"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|s| s["unread"].as_bool() == Some(true))
                        .map(|s| text_of(&s["id"]))
                        .collect();
                    app.rest_ok = true;
                    app.chat_counts = parse_counts(&v);
                    // First load: expand the agent of the chat that is open (or the newest chat),
                    // as the official panel opens on the selected agent.
                    if app.sel_agent.is_none() && !app.profiles.is_empty() {
                        let open_profile = app
                            .tabs
                            .iter()
                            .find(|t| t.key == app.tab_active)
                            .and_then(|t| t.profile.clone());
                        let newest = app
                            .sessions
                            .iter()
                            .find(|s| app.profiles.iter().any(|p| p.name == s.profile))
                            .map(|s| s.profile.clone());
                        app.sel_agent = open_profile
                            .or(newest)
                            .filter(|p| app.profiles.iter().any(|x| &x.name == p));
                    }
                }
                // Keep the RPC list in use; its own answer/error is reported by the caller.
                Err(_) => app.rest_ok = false,
            }
        }
    }
    if let Some(rx) = &app.search_rx {
        if let Ok(r) = rx.try_recv() {
            app.search_rx = None;
            match r {
                Ok(v) => {
                    // Drop an answer the user already typed past.
                    if app.search_sent == app.search_q.trim() {
                        app.search_hits = parse_hits(&v);
                        app.search_failed.clear();
                    }
                }
                Err(e) => {
                    if app.search_sent == app.search_q.trim() {
                        app.search_hits.clear();
                        app.search_failed = format!("Failed: search: {e}");
                    }
                }
            }
        }
    }
    if let Some(rx) = &app.rename_rx {
        if let Ok(r) = rx.try_recv() {
            app.rename_rx = None;
            match r {
                Ok(_) => {
                    if let Some((id, title)) = app.rename_target.take() {
                        for s in app.sessions.iter_mut().chain(app.ws_sessions.iter_mut()) {
                            if s.id == id {
                                s.title = title.clone();
                            }
                        }
                        for t in app.tabs.iter_mut() {
                            if t.stored.as_deref() == Some(id.as_str())
                                || t.sid.as_deref() == Some(id.as_str())
                            {
                                t.title = title.clone();
                            }
                        }
                        if app.tab_active > 0
                            && app.tabs.iter().any(|t| {
                                t.key == app.tab_active
                                    && (t.stored.as_deref() == Some(id.as_str())
                                        || t.sid.as_deref() == Some(id.as_str()))
                            })
                        {
                            app.title = title.clone();
                        }
                    }
                    app.status.clear();
                    app.reload_chats();
                }
                Err(e) => app.status = format!("Failed: rename: {e}"),
            }
        }
    }
    if let Some(rx) = &app.close_rx {
        if let Ok(_r) = rx.try_recv() {
            app.close_rx = None;
            // Delete regardless of the close answer: whatever went wrong is reported by the delete.
            if let Some((id, profile)) = app.close_target.take() {
                app.delete_rpc(&id, &profile);
            }
        }
    }
    if let Some(rx) = &app.delete_rx {
        if let Ok(r) = rx.try_recv() {
            app.delete_rx = None;
            match r {
                Ok(_) => {
                    if let Some((id, _)) = app.delete_target.take() {
                        app.sessions.retain(|s| s.id != id);
                        app.ws_sessions.retain(|s| s.id != id);
                        // Close any tab showing the deleted chat.
                        if let Some(key) = app
                            .tabs
                            .iter()
                            .find(|t| {
                                t.stored.as_deref() == Some(id.as_str())
                                    || t.sid.as_deref() == Some(id.as_str())
                            })
                            .map(|t| t.key)
                        {
                            app.close_tab(key);
                        }
                    }
                    app.status.clear();
                    app.reload_chats();
                }
                // e.g. "cannot delete an active session" — shown as the gateway said it.
                Err(e) => app.status = format!("Failed: delete: {e}"),
            }
        }
    }
}

/// Fires the server-side chat search once the query has been still for 350ms.
pub(crate) fn maybe_search(app: &mut HermesApp) {
    let q = app.search_q.trim().to_string();
    if q.chars().count() < 2 {
        app.search_sent.clear();
        app.search_hits.clear();
        app.search_failed.clear();
        return;
    }
    let due = app
        .search_at
        .is_some_and(|t| t.elapsed() >= Duration::from_millis(350));
    if !due || app.search_sent == q || app.search_rx.is_some() || app.client.is_none() {
        return;
    }
    app.search_sent = q.clone();
    app.search_rx = Some(app.rest(
        "GET",
        format!("/api/sessions/search?q={}&limit=20", urlenc(&q)),
        None,
    ));
}

impl HermesApp {
    fn reload_chats(&mut self) {
        if self.client.is_none() {
            return;
        }
        self.rest_sessions_rx = Some(self.rest("GET", CHATS_PATH.into(), None));
        let rx = self
            .client
            .as_ref()
            .map(|c| c.call("session.list", json!({"limit": 50})));
        self.list_rx = rx;
    }

    /// Renames a chat. The live tab's runtime id goes through `session.title` (the RPC resolves
    /// live sessions and persists a row on demand); any other stored row uses REST
    /// `PATCH /api/sessions/<id>` with its `profile`, which the RPC cannot address.
    fn commit_rename(&mut self, id: &str, title: &str, profile: &str) {
        let live_sid = self
            .tabs
            .iter()
            .find(|t| {
                t.key == self.tab_active
                    && (t.stored.as_deref() == Some(id) || t.sid.as_deref() == Some(id))
            })
            .and_then(|t| t.sid.clone());
        if let Some(sid) = live_sid {
            let rx = self
                .client
                .as_ref()
                .map(|c| c.call("session.title", json!({"session_id": sid, "title": title})));
            if rx.is_some() {
                self.rename_target = Some((id.to_string(), title.to_string()));
                self.rename_rx = rx;
                return;
            }
        }
        let mut body = json!({"title": title});
        if !profile.is_empty() {
            body["profile"] = json!(profile);
        }
        self.rename_target = Some((id.to_string(), title.to_string()));
        self.rename_rx =
            Some(self.rest("PATCH", format!("/api/sessions/{}", urlenc(id)), Some(body)));
    }

    /// Deletes a stored chat through `session.delete`. A chat this app has open is live on the
    /// gateway and refused there, so close its runtime first and delete once that answers.
    fn delete_chat(&mut self, id: &str, profile: &str) {
        let live_sid = self
            .tabs
            .iter()
            .find(|t| t.stored.as_deref() == Some(id) || t.sid.as_deref() == Some(id))
            .and_then(|t| t.sid.clone());
        if let Some(sid) = live_sid {
            let rx = self
                .client
                .as_ref()
                .map(|c| c.call("session.close", json!({"session_id": sid})));
            if let Some(rx) = rx {
                self.close_target = Some((id.to_string(), profile.to_string()));
                self.close_rx = Some(rx);
                return;
            }
        }
        self.delete_rpc(id, profile);
    }

    fn delete_rpc(&mut self, id: &str, profile: &str) {
        let mut params = json!({"session_id": id});
        if !profile.is_empty() {
            params["profile"] = json!(profile);
        }
        let rx = self
            .client
            .as_ref()
            .map(|c| c.call("session.delete", params));
        match rx {
            Some(rx) => {
                self.delete_target = Some((id.to_string(), profile.to_string()));
                self.delete_rx = Some(rx);
            }
            None => self.status = "Failed: not connected".into(),
        }
    }

    /// One chat row: title or preview, relative age, and the ⋯ menu (Rename / Delete).
    /// Returns the row when it was clicked so the caller can open it.
    fn chat_row(&mut self, ui: &mut egui::Ui, s: &SessionRow, indent: f32) -> Option<SessionRow> {
        let wide = self.wide;
        let now = now_secs();
        if self.renaming.as_ref().is_some_and(|(id, _)| id == &s.id) {
            let (mut save, mut cancel) = (false, false);
            ui.horizontal(|ui| {
                if let Some((_, draft)) = self.renaming.as_mut() {
                    let r = ui.add(
                        egui::TextEdit::singleline(draft)
                            .hint_text("Chat title")
                            .desired_width((ui.available_width() - 150.0).max(120.0)),
                    );
                    if !r.has_focus() {
                        r.request_focus();
                    }
                }
                let ok = self
                    .renaming
                    .as_ref()
                    .is_some_and(|(_, d)| !d.trim().is_empty());
                if ui.add_enabled(ok, egui::Button::new("Save")).clicked() {
                    save = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
            if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                save = true;
            }
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                cancel = true;
            }
            if save {
                if let Some((id, draft)) = self.renaming.clone() {
                    let title = draft.trim().to_string();
                    if !title.is_empty() {
                        self.commit_rename(&id, &title, &s.profile);
                    }
                }
                self.renaming = None;
            }
            if cancel {
                self.renaming = None;
            }
            return None;
        }
        let h = if wide { 40.0 } else { 48.0 };
        let active = self.screen == Screen::Chat
            && self.tabs.iter().any(|t| {
                t.key == self.tab_active
                    && (t.stored.as_deref() == Some(s.id.as_str())
                        || t.sid.as_deref() == Some(s.id.as_str()))
            });
        let (r, p) = ui.allocate_painter(egui::vec2(ui.available_width(), h), Sense::click());
        let bg = if wide { D_CARD } else { CARD };
        let fg = if wide { D_FG } else { Color32::WHITE };
        let sub = if wide { D_SUB } else { MUTED };
        if active {
            p.rect_filled(
                r.rect,
                8.0,
                if wide {
                    D_ACTIVE
                } else {
                    Color32::from_gray(32)
                },
            );
        } else if r.hovered() {
            p.rect_filled(r.rect, 8.0, bg);
        }
        // tree stub, as the official app nests chats under an agent
        let left = r.rect.left() + indent;
        let x = left + if indent > 0.0 { 14.0 } else { 10.0 };
        if indent > 0.0 {
            let st = Stroke::new(1.0, sub.gamma_multiply(0.45));
            p.line_segment(
                [
                    egui::pos2(left - 4.0, r.rect.top()),
                    egui::pos2(left - 4.0, r.rect.center().y),
                ],
                st,
            );
            p.line_segment(
                [
                    egui::pos2(left - 4.0, r.rect.center().y),
                    egui::pos2(x - 5.0, r.rect.center().y),
                ],
                st,
            );
        }
        let title = if !s.title.is_empty() {
            s.title.clone()
        } else if !s.preview.is_empty() {
            short_title(&s.preview)
        } else {
            "Untitled chat".into()
        };
        let time = rel_time(s.last_active, now);
        let time_w = if time.is_empty() { 0.0 } else { 56.0 };
        let btn_w = if wide { 28.0 } else { 44.0 };
        let max_w = (r.rect.right() - x - time_w - btn_w - 6.0).max(40.0);
        let mut job = egui::text::LayoutJob::simple(
            title,
            FontId::new(if wide { 15.0 } else { 17.0 }, FontFamily::Proportional),
            fg,
            max_w,
        );
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let g = p.layout_job(job);
        p.galley(egui::pos2(x, r.rect.center().y - g.size().y / 2.0), g, fg);
        if !time.is_empty() {
            p.text(
                egui::pos2(r.rect.right() - btn_w - 4.0, r.rect.center().y),
                Align2::RIGHT_CENTER,
                time,
                FontId::new(12.5, FontFamily::Proportional),
                sub,
            );
        }
        let menu_rect = egui::Rect::from_center_size(
            egui::pos2(r.rect.right() - btn_w / 2.0, r.rect.center().y),
            egui::vec2(btn_w, h.min(if wide { 30.0 } else { 44.0 })),
        );
        let mr = ui.interact(
            menu_rect,
            ui.scope_id().with(("chat-row-menu", &s.id)),
            Sense::click(),
        );
        if mr.hovered() {
            p.rect_filled(
                menu_rect,
                6.0,
                if wide {
                    D_ACTIVE
                } else {
                    Color32::from_gray(40)
                },
            );
        }
        let dot_c = if mr.hovered() { fg } else { sub };
        for dx in [-5.0, 0.0, 5.0] {
            p.circle_filled(
                egui::pos2(menu_rect.center().x + dx, menu_rect.center().y),
                1.6,
                dot_c,
            );
        }
        if mr.clicked() {
            self.row_menu = if self.row_menu.as_deref() == Some(s.id.as_str()) {
                None
            } else {
                Some(s.id.clone())
            };
            self.confirm_del = None;
            return None;
        }
        if r.clicked() {
            self.row_menu = None;
            self.confirm_del = None;
            return Some(s.clone());
        }
        if self.row_menu.as_deref() == Some(s.id.as_str()) {
            ui.horizontal(|ui| {
                if ui.button("Rename").clicked() {
                    self.renaming = Some((s.id.clone(), s.title.clone()));
                    self.row_menu = None;
                }
                if ui.button("Delete").clicked() {
                    self.confirm_del = Some(s.id.clone());
                    self.row_menu = None;
                }
                if ui.button("Close").clicked() {
                    self.row_menu = None;
                }
            });
        }
        if self.confirm_del.as_deref() == Some(s.id.as_str()) {
            let (mut go, mut cancel) = (false, false);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Delete this chat for good?")
                        .color(Color32::LIGHT_RED)
                        .size(13.0),
                );
                if ui.button("Delete").clicked() {
                    go = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
            if go {
                self.delete_chat(&s.id, &s.profile);
                self.confirm_del = None;
            }
            if cancel {
                self.confirm_del = None;
            }
        }
        None
    }

    /// Chats panel (desktop left column) / Chats tab (phone). `wide` picks the look, not the logic.
    pub(crate) fn chats_panel_ui(&mut self, ui: &mut egui::Ui) {
        let wide = self.wide;
        let head_c = if wide { D_HEAD } else { Color32::WHITE };
        let sub_c = if wide { D_SUB } else { MUTED };
        let fg_c = if wide { D_FG } else { Color32::WHITE };
        let card_bg = if wide { D_CARD } else { CARD };
        let border = if wide {
            D_BORDER
        } else {
            Color32::from_gray(44)
        };
        let mut refresh = false;
        let mut open_settings = false;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Chats")
                    .font(FontId::new(if wide { 32.0 } else { 28.0 }, bold()))
                    .color(head_c),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !wide && round_btn(ui, Icon::Gear).clicked() {
                    open_settings = true;
                }
                if round_btn(ui, Icon::Refresh).clicked() {
                    refresh = true;
                }
            });
        });
        let new_chat = if wide {
            let b = egui::Button::new(RichText::new("New chat   Ctrl N").size(15.0))
                .fill(D_CARD)
                .stroke(Stroke::new(1.0, D_BORDER))
                .corner_radius(8)
                .min_size(egui::vec2(ui.available_width(), 36.0));
            ui.add(b).clicked()
        } else {
            let b = egui::Button::new(RichText::new("+  New chat").size(17.0))
                .fill(CARD)
                .corner_radius(22)
                .min_size(egui::vec2(ui.available_width(), 46.0));
            ui.add(b).clicked()
        };
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let w = ui.available_width();
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.search_q)
                    .hint_text("Search chats")
                    .desired_width(w - 44.0),
            );
            if r.changed() {
                self.search_at = Some(Instant::now());
                self.search_failed.clear();
            }
            if self.search_rx.is_some() {
                ui.spinner();
            } else if !self.search_q.is_empty() && ui.button("×").clicked() {
                self.search_q.clear();
                self.search_hits.clear();
                self.search_failed.clear();
                self.search_sent.clear();
            }
        });
        maybe_search(self);
        self.status_line(ui);

        let agents = self.profiles.clone();
        let rows: Vec<SessionRow> = rows(self).to_vec();
        let q = self.search_q.trim().to_lowercase();
        let searching = !q.is_empty();
        let now = now_secs();

        // Avatar textures: keep hits, retry a miss at most once a second (the avatar module may
        // answer later). `avatars::texture` does not cache by itself.
        for p in &agents {
            let hit = self
                .avatar_cache
                .get(&p.name)
                .is_some_and(|(t, _)| t.is_some());
            let stale = self
                .avatar_cache
                .get(&p.name)
                .is_none_or(|(_, t)| now - *t >= 1.0);
            if !hit && stale {
                let tex = avatars::texture(&self.ctx, &p.name, 64);
                self.avatar_cache.insert(p.name.clone(), (tex, now));
            }
        }

        if self.conn == Conn::On {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Agents").color(sub_c).size(15.0));
                let (r, p) = ui.allocate_painter(egui::vec2(30.0, 20.0), Sense::hover());
                p.rect_filled(r.rect, 10.0, if wide { D_BADGE } else { CARD });
                p.text(
                    r.rect.center(),
                    Align2::CENTER_CENTER,
                    agents.len().to_string(),
                    FontId::new(12.0, FontFamily::Proportional),
                    fg_c,
                );
            });
            let (dot, word) = match self.conn {
                Conn::On => (Color32::from_rgb(0x2e, 0xa0, 0x43), "Connected"),
                Conn::Connecting => (Color32::from_rgb(0xd2, 0x99, 0x22), "Connecting"),
                Conn::Off => (Color32::from_rgb(0xf8, 0x51, 0x49), "Offline"),
            };
            ui.horizontal(|ui| {
                ui.colored_label(dot, "●");
                ui.label(RichText::new("This device").color(fg_c).size(14.0));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.colored_label(dot, word);
                });
            });
        }

        let mut open_row: Option<SessionRow> = None;
        let mut toggle_agent: Option<String> = None;
        let mut new_for_agent: Option<String> = None;
        let mut show_all: Option<String> = None;
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .id_salt("chats_panel")
            .show(ui, |ui| {
                if self.conn != Conn::On {
                    egui::Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0, border))
                        .corner_radius(12)
                        .inner_margin(14)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new("Not connected")
                                    .font(FontId::new(19.0, bold()))
                                    .color(fg_c),
                            );
                            ui.add(
                                egui::Label::new(
                                    RichText::new("Add your Hermes address and token in Settings.")
                                        .color(sub_c)
                                        .size(14.0),
                                )
                                .wrap(),
                            );
                            if ui.button("Open Settings").clicked() {
                                open_settings = true;
                            }
                        });
                }
                if self.conn == Conn::On && agents.is_empty() && rows.is_empty() {
                    ui.label(
                        RichText::new("No agents or chats yet.")
                            .color(sub_c)
                            .size(15.0),
                    );
                }
                if searching {
                    // Local matches over the loaded chats first, then server full-text hits.
                    let hits = filter_rows(&rows, &q);
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!("Chats ({})", hits.len()))
                            .color(sub_c)
                            .size(13.0),
                    );
                    if hits.is_empty()
                        && self.search_hits.is_empty()
                        && self.search_failed.is_empty()
                    {
                        ui.label(RichText::new("No matches.").color(sub_c).size(14.0));
                    }
                    for s in &hits {
                        let s = s.clone();
                        if let Some(r) = self.chat_row(ui, &s, 0.0) {
                            open_row = Some(r);
                        }
                    }
                    if !self.search_hits.is_empty() {
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(format!("Messages ({})", self.search_hits.len()))
                                .color(sub_c)
                                .size(13.0),
                        );
                        for h in self.search_hits.clone() {
                            let (r, p) = ui.allocate_painter(
                                egui::vec2(ui.available_width(), 58.0),
                                Sense::click(),
                            );
                            if r.hovered() {
                                p.rect_filled(r.rect, 8.0, card_bg);
                            }
                            let title = if !h.title.is_empty() {
                                h.title.clone()
                            } else {
                                short_title(&h.preview)
                            };
                            let max_w = (r.rect.width() - 20.0).max(60.0);
                            let mut job = egui::text::LayoutJob::simple(
                                title,
                                FontId::new(15.0, bold()),
                                fg_c,
                                max_w,
                            );
                            job.wrap.max_rows = 1;
                            job.wrap.break_anywhere = true;
                            let g = p.layout_job(job);
                            p.galley(
                                egui::pos2(r.rect.left() + 10.0, r.rect.top() + 6.0),
                                g,
                                fg_c,
                            );
                            let mut job = egui::text::LayoutJob::simple(
                                h.snippet.clone(),
                                FontId::new(13.0, FontFamily::Proportional),
                                sub_c,
                                max_w,
                            );
                            job.wrap.max_rows = 1;
                            job.wrap.break_anywhere = true;
                            let g = p.layout_job(job);
                            p.galley(
                                egui::pos2(r.rect.left() + 10.0, r.rect.top() + 30.0),
                                g,
                                sub_c,
                            );
                            if r.clicked() {
                                open_row = Some(SessionRow {
                                    id: h.sid.clone(),
                                    title: h.title.clone(),
                                    preview: h.preview.clone(),
                                    count: 0,
                                    profile: h.profile.clone(),
                                    last_active: h.last_active,
                                });
                            }
                        }
                    }
                    if !self.search_failed.is_empty() {
                        ui.label(
                            RichText::new(&self.search_failed)
                                .color(Color32::LIGHT_RED)
                                .size(13.0),
                        );
                    }
                } else {
                    // Agent cards: selected agent expands to its chats with relative times.
                    for p in &agents {
                        let mine: Vec<SessionRow> = rows
                            .iter()
                            .filter(|s| !s.profile.is_empty() && s.profile == p.name)
                            .cloned()
                            .collect();
                        let count = self
                            .chat_counts
                            .get(&p.name)
                            .copied()
                            .unwrap_or(mine.len() as u64);
                        let expanded = self.sel_agent.as_deref() == Some(p.name.as_str());
                        let ch = if wide { 68.0 } else { 78.0 };
                        let (r, painter) = ui
                            .allocate_painter(egui::vec2(ui.available_width(), ch), Sense::click());
                        painter.rect_filled(r.rect, 10.0, card_bg);
                        painter.rect_stroke(
                            r.rect,
                            10.0,
                            Stroke::new(
                                1.0,
                                if expanded {
                                    D_PRIMARY.gamma_multiply(0.8)
                                } else {
                                    border
                                },
                            ),
                            egui::StrokeKind::Inside,
                        );
                        let ac = egui::pos2(r.rect.left() + 30.0, r.rect.top() + 32.0);
                        match self.avatar_cache.get(&p.name) {
                            Some((Some(tex), _)) => {
                                let rect = egui::Rect::from_center_size(ac, egui::vec2(36.0, 36.0));
                                painter.image(
                                    tex.id(),
                                    rect,
                                    egui::Rect::from_min_max(
                                        egui::pos2(0.0, 0.0),
                                        egui::pos2(1.0, 1.0),
                                    ),
                                    Color32::WHITE,
                                );
                            }
                            _ => paint_avatar(&painter, ac, 18.0, &p.name),
                        }
                        let plus_w = if wide { 30.0 } else { 44.0 };
                        // Leave 24px right of the "+" for the caret that shows the card folds out chats.
                        let plus_rect = egui::Rect::from_center_size(
                            egui::pos2(r.rect.right() - 22.0 - plus_w / 2.0, r.rect.top() + 24.0),
                            egui::vec2(plus_w, plus_w.min(32.0)),
                        );
                        let text_x = r.rect.left() + 58.0;
                        let text_w = (plus_rect.left() - text_x - 8.0).max(60.0);
                        let line =
                            |text: &str, size: f32, fam: FontFamily, color: Color32, y: f32| {
                                let mut job = egui::text::LayoutJob::simple(
                                    text.to_string(),
                                    FontId::new(size, fam),
                                    color,
                                    text_w,
                                );
                                job.wrap.max_rows = 1;
                                job.wrap.break_anywhere = true;
                                let g = painter.layout_job(job);
                                painter.galley(egui::pos2(text_x, r.rect.top() + y), g, color);
                            };
                        line(&p.display, 16.0, bold(), fg_c, 9.0);
                        let desc = if !p.description.is_empty() {
                            p.description.clone()
                        } else if !p.sub.is_empty() {
                            p.sub.clone()
                        } else {
                            "No description".into()
                        };
                        line(&desc, 12.5, FontFamily::Proportional, sub_c, 29.0);
                        let count_label = match count {
                            0 => "No chats yet".to_string(),
                            1 => "1 chat".to_string(),
                            n => format!("{n} chats"),
                        };
                        line(&count_label, 12.0, FontFamily::Proportional, sub_c, 47.0);
                        // "+" starts a chat as this agent (touch target >= 44px on phone).
                        let pr = ui.interact(
                            plus_rect,
                            ui.scope_id().with(("agent-new", &p.name)),
                            Sense::click(),
                        );
                        if pr.hovered() {
                            painter.rect_filled(
                                plus_rect,
                                8.0,
                                if wide {
                                    D_ACTIVE
                                } else {
                                    Color32::from_gray(48)
                                },
                            );
                        }
                        paint_icon_sized(
                            &painter,
                            plus_rect.center(),
                            Icon::Plus,
                            if pr.hovered() { fg_c } else { sub_c },
                            0.62,
                        );
                        // caret shows the card folds out chats
                        let caret = egui::pos2(plus_rect.right() + 11.0, r.rect.top() + 24.0);
                        let c = Stroke::new(1.8, sub_c);
                        if expanded {
                            painter.add(egui::Shape::line(
                                vec![
                                    egui::pos2(caret.x - 4.0, caret.y + 2.0),
                                    egui::pos2(caret.x, caret.y - 2.0),
                                    egui::pos2(caret.x + 4.0, caret.y + 2.0),
                                ],
                                c,
                            ));
                        } else {
                            painter.add(egui::Shape::line(
                                vec![
                                    egui::pos2(caret.x - 4.0, caret.y - 2.0),
                                    egui::pos2(caret.x, caret.y + 2.0),
                                    egui::pos2(caret.x + 4.0, caret.y - 2.0),
                                ],
                                c,
                            ));
                        }
                        if pr.clicked() {
                            new_for_agent = Some(p.name.clone());
                        } else if r.clicked() {
                            toggle_agent = Some(p.name.clone());
                        }
                        if expanded {
                            let cap = 6usize;
                            let all = self.show_all_agent.as_deref() == Some(p.name.as_str());
                            let shown: Vec<SessionRow> = if all {
                                mine.clone()
                            } else {
                                mine.iter().take(cap).cloned().collect()
                            };
                            for s in &shown {
                                if let Some(row) = self.chat_row(ui, s, 26.0) {
                                    open_row = Some(row);
                                }
                            }
                            if mine.len() > cap {
                                let label = if all {
                                    "Show less".to_string()
                                } else {
                                    format!("Show all ({})", mine.len())
                                };
                                let b =
                                    egui::Button::new(RichText::new(label).size(13.0)).frame(false);
                                if ui.add(b).clicked() {
                                    show_all = Some(p.name.clone());
                                }
                            }
                            ui.add_space(6.0);
                        }
                        ui.add_space(6.0);
                    }
                    // Chats without a listed agent (unknown profile, or the RPC fallback with no profile).
                    let known: Vec<&str> = agents.iter().map(|p| p.name.as_str()).collect();
                    let unfiled: Vec<SessionRow> = rows
                        .iter()
                        .filter(|s| s.profile.is_empty() || !known.contains(&s.profile.as_str()))
                        .cloned()
                        .collect();
                    let have_profiles = rows.iter().any(|s| !s.profile.is_empty());
                    if !unfiled.is_empty() {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(if have_profiles {
                                "Other chats"
                            } else {
                                "Recent"
                            })
                            .color(sub_c)
                            .size(13.0),
                        );
                        for s in &unfiled {
                            if let Some(row) = self.chat_row(ui, s, 0.0) {
                                open_row = Some(row);
                            }
                        }
                    }
                }
                ui.add_space(40.0);
            });

        if let Some(name) = toggle_agent {
            self.sel_agent = if self.sel_agent.as_deref() == Some(name.as_str()) {
                None
            } else {
                Some(name)
            };
        }
        if let Some(name) = show_all {
            self.show_all_agent = if self.show_all_agent.as_deref() == Some(name.as_str()) {
                None
            } else {
                Some(name)
            };
        }
        if let Some(p) = new_for_agent {
            self.open_new_chat(Some(p));
        }
        if let Some(row) = open_row {
            self.resume(&row);
        }
        if new_chat && self.conn == Conn::On {
            self.open_new_chat(None);
        }
        if refresh {
            self.refresh();
        }
        if open_settings {
            self.open_screen(Screen::Settings);
        }
    }
}

/// "5m ago" -> "5m": the official phone shows bare ages.
fn short_age(t: &str) -> String {
    t.trim_end_matches(" ago").to_string()
}

fn text_one_line(
    p: &egui::Painter,
    pos: egui::Pos2,
    text: &str,
    font: FontId,
    color: Color32,
    width: f32,
) {
    let mut job = egui::text::LayoutJob::simple(text.to_string(), font, color, width.max(20.0));
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let g = p.layout_job(job);
    p.galley(pos, g, color);
}

impl HermesApp {
    /// Avatar texture for an agent (cached, retried once a second while the avatar module has none).
    pub(crate) fn agent_texture(&mut self, name: &str) -> Option<egui::TextureHandle> {
        let now = now_secs();
        let hit = self
            .avatar_cache
            .get(name)
            .is_some_and(|(t, _)| t.is_some());
        let stale = self
            .avatar_cache
            .get(name)
            .is_none_or(|(_, t)| now - *t >= 1.0);
        if !hit && stale {
            let tex = avatars::texture(&self.ctx, name, 64);
            self.avatar_cache.insert(name.to_string(), (tex, now));
        }
        self.avatar_cache.get(name).and_then(|(t, _)| t.clone())
    }

    /// "..." menu of the phone chat header: new chat, rename, delete (second tap confirms).
    pub(crate) fn chat_menu_ui(&mut self, ui: &mut egui::Ui) {
        let Some(t) = self.tabs.iter().find(|t| t.key == self.tab_active) else {
            return;
        };
        let (id, profile) = (
            t.stored.clone().or_else(|| t.sid.clone()),
            t.profile.clone(),
        );
        let row_profile = id
            .as_ref()
            .and_then(|i| rows(self).iter().find(|s| &s.id == i))
            .map(|s| s.profile.clone())
            .unwrap_or_default();
        let (mut new_chat, mut rename, mut delete) = (false, false, false);
        egui::Frame::new()
            .fill(CARD)
            .corner_radius(18)
            .inner_margin(8)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let big = egui::vec2(ui.available_width(), 46.0);
                new_chat = ui
                    .add(egui::Button::new("New chat").min_size(big))
                    .clicked();
                if id.is_some() {
                    rename = ui.add(egui::Button::new("Rename").min_size(big)).clicked();
                    let label = if self.chat_menu_armed {
                        "Tap again to delete for good"
                    } else {
                        "Delete chat"
                    };
                    delete = ui
                        .add(
                            egui::Button::new(RichText::new(label).color(Color32::LIGHT_RED))
                                .min_size(big),
                        )
                        .clicked();
                }
            });
        if new_chat {
            self.chat_menu_open = false;
            self.open_new_chat(profile);
        } else if rename {
            if let Some(id) = id {
                self.renaming = Some((id, self.title.clone()));
                self.show_all_agent = Some(row_profile);
                self.chat_menu_open = false;
                self.screen = Screen::Home;
            }
        } else if delete {
            if !self.chat_menu_armed {
                self.chat_menu_armed = true;
            } else if let Some(id) = id {
                self.chat_menu_open = false;
                self.chat_menu_armed = false;
                self.delete_chat(&id, &row_profile);
                self.screen = Screen::Home;
            }
        }
    }

    /// One session in the phone's indented tree. Long-press opens Rename / Delete.
    fn tree_row(
        &mut self,
        ui: &mut egui::Ui,
        s: &SessionRow,
        last: bool,
        stub: bool,
    ) -> Option<SessionRow> {
        if self.renaming.as_ref().is_some_and(|(id, _)| id == &s.id) {
            return self.chat_row(ui, s, 0.0);
        }
        let (r, p) = ui.allocate_painter(egui::vec2(ui.available_width(), 62.0), Sense::click());
        if r.is_pointer_button_down_on() {
            p.rect_filled(r.rect, 12.0, Color32::from_gray(18));
        }
        let cy = r.rect.center().y;
        let x0 = r.rect.left() + 30.0;
        if stub {
            let st = Stroke::new(1.0, Color32::from_gray(60));
            p.line_segment(
                [
                    egui::pos2(x0, r.rect.top()),
                    egui::pos2(x0, if last { cy } else { r.rect.bottom() }),
                ],
                st,
            );
            p.line_segment([egui::pos2(x0, cy), egui::pos2(x0 + 20.0, cy)], st);
        }
        let tx = if stub { x0 + 34.0 } else { r.rect.left() + 8.0 };
        let time = short_age(&rel_time(s.last_active, now_secs()));
        let mut rx = r.rect.right() - 6.0;
        p.text(
            egui::pos2(rx, cy),
            Align2::RIGHT_CENTER,
            &time,
            FontId::new(17.0, FontFamily::Proportional),
            MUTED,
        );
        if self.unread_ids.contains(&s.id) {
            rx -=
                p.layout_no_wrap(
                    time.clone(),
                    FontId::new(17.0, FontFamily::Proportional),
                    MUTED,
                )
                .size()
                .x + 14.0;
            p.circle_filled(egui::pos2(rx, cy), 5.0, ACCENT);
        }
        let title = if !s.title.is_empty() {
            s.title.clone()
        } else if !s.preview.is_empty() {
            short_title(&s.preview)
        } else {
            "Untitled".into()
        };
        text_one_line(
            &p,
            egui::pos2(tx, cy - 13.0),
            &title,
            FontId::new(21.0, FontFamily::Proportional),
            Color32::WHITE,
            rx - tx - 16.0,
        );
        if r.long_touched() || r.secondary_clicked() {
            self.row_menu = Some(s.id.clone());
            self.confirm_del = None;
            return None;
        }
        let clicked = r.clicked();
        if self.row_menu.as_deref() == Some(s.id.as_str()) {
            ui.horizontal(|ui| {
                ui.add_space(30.0);
                let b = egui::vec2(96.0, 44.0);
                if ui.add(egui::Button::new("Rename").min_size(b)).clicked() {
                    self.renaming = Some((s.id.clone(), s.title.clone()));
                    self.row_menu = None;
                }
                if ui
                    .add(
                        egui::Button::new(RichText::new("Delete").color(Color32::LIGHT_RED))
                            .min_size(b),
                    )
                    .clicked()
                {
                    self.confirm_del = Some(s.id.clone());
                    self.row_menu = None;
                }
                if ui.add(egui::Button::new("Close").min_size(b)).clicked() {
                    self.row_menu = None;
                }
            });
        }
        if self.confirm_del.as_deref() == Some(s.id.as_str()) {
            let (mut go, mut cancel) = (false, false);
            ui.horizontal_wrapped(|ui| {
                ui.add_space(30.0);
                ui.label(RichText::new("Delete this chat for good?").color(Color32::LIGHT_RED));
                go = ui
                    .add(egui::Button::new("Delete").min_size(egui::vec2(90.0, 44.0)))
                    .clicked();
                cancel = ui
                    .add(egui::Button::new("Cancel").min_size(egui::vec2(90.0, 44.0)))
                    .clicked();
            });
            if go {
                self.delete_chat(&s.id, &s.profile);
                self.confirm_del = None;
            }
            if cancel {
                self.confirm_del = None;
            }
        }
        if clicked {
            self.row_menu = None;
            return Some(s.clone());
        }
        None
    }

    /// Phone Chats home, laid out like the official app: gear left, filter + search right, flat agent
    /// rows (avatar, name, age, unread dot) each with an indented session tree, round pencil button.
    pub(crate) fn phone_chats_ui(&mut self, ui: &mut egui::Ui) {
        let (mut settings, mut new_chat) = (false, false);
        ui.horizontal(|ui| {
            settings = round_btn(ui, Icon::Gear).clicked();
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if round_btn(ui, Icon::Search).clicked() {
                    self.phone_search = !self.phone_search;
                    if !self.phone_search {
                        self.search_q.clear();
                        self.search_hits.clear();
                        self.search_failed.clear();
                        self.search_sent.clear();
                    }
                }
                if round_btn(ui, Icon::Filter).clicked() {
                    self.phone_only_active = !self.phone_only_active;
                }
            });
        });
        if self.phone_search {
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.search_q)
                    .hint_text("Search chats")
                    .desired_width(f32::INFINITY)
                    .margin(egui::Margin::symmetric(12, 10)),
            );
            if r.changed() {
                self.search_at = Some(Instant::now());
                self.search_failed.clear();
            }
            maybe_search(self);
        }
        if self.phone_only_active {
            ui.label(
                RichText::new("Showing agents with chats")
                    .color(MUTED)
                    .size(14.0),
            );
        }
        self.status_line(ui);

        let agents = self.profiles.clone();
        let all_rows: Vec<SessionRow> = rows(self).to_vec();
        let q = if self.phone_search {
            self.search_q.trim().to_lowercase()
        } else {
            String::new()
        };
        let mut open_row: Option<SessionRow> = None;
        let mut new_for: Option<String> = None;
        let mut toggle_all: Option<String> = None;
        let textures: HashMap<String, Option<egui::TextureHandle>> = agents
            .iter()
            .map(|a| (a.name.clone(), self.agent_texture(&a.name)))
            .collect();
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .id_salt("phone_chats")
            .show(ui, |ui| {
                if self.conn != Conn::On {
                    egui::Frame::new()
                        .fill(CARD)
                        .corner_radius(20)
                        .inner_margin(16)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new(if self.conn == Conn::Connecting {
                                    "Connecting…"
                                } else {
                                    "Not connected"
                                })
                                .font(FontId::new(20.0, bold())),
                            );
                            ui.add(
                                egui::Label::new(
                                    RichText::new("Add your Hermes address and token in Settings.")
                                        .color(MUTED),
                                )
                                .wrap(),
                            );
                            if ui
                                .add(
                                    egui::Button::new("Open Settings")
                                        .min_size(egui::vec2(0.0, 44.0)),
                                )
                                .clicked()
                            {
                                settings = true;
                            }
                        });
                    return;
                }
                if !q.is_empty() {
                    let hits = filter_rows(&all_rows, &q);
                    if hits.is_empty()
                        && self.search_hits.is_empty()
                        && self.search_failed.is_empty()
                    {
                        ui.label(RichText::new("No matches.").color(MUTED));
                    }
                    for s in &hits {
                        let n = hits.len();
                        if let Some(r) = self.tree_row(ui, s, false, false) {
                            open_row = Some(r);
                        }
                        let _ = n;
                    }
                    for h in self.search_hits.clone() {
                        let (r, p) = ui.allocate_painter(
                            egui::vec2(ui.available_width(), 66.0),
                            Sense::click(),
                        );
                        if r.is_pointer_button_down_on() {
                            p.rect_filled(r.rect, 12.0, Color32::from_gray(18));
                        }
                        let title = if !h.title.is_empty() {
                            h.title.clone()
                        } else {
                            short_title(&h.preview)
                        };
                        text_one_line(
                            &p,
                            egui::pos2(r.rect.left() + 8.0, r.rect.top() + 8.0),
                            &title,
                            FontId::new(20.0, FontFamily::Proportional),
                            Color32::WHITE,
                            r.rect.width() - 16.0,
                        );
                        text_one_line(
                            &p,
                            egui::pos2(r.rect.left() + 8.0, r.rect.top() + 36.0),
                            &h.snippet,
                            FontId::new(15.0, FontFamily::Proportional),
                            MUTED,
                            r.rect.width() - 16.0,
                        );
                        if r.clicked() {
                            open_row = Some(SessionRow {
                                id: h.sid.clone(),
                                title: h.title.clone(),
                                preview: String::new(),
                                count: 0,
                                profile: h.profile.clone(),
                                last_active: 0.0,
                            });
                        }
                    }
                    if !self.search_failed.is_empty() {
                        ui.colored_label(Color32::LIGHT_RED, &self.search_failed);
                    }
                    return;
                }
                if agents.is_empty() && all_rows.is_empty() {
                    ui.label(RichText::new("No agents or chats yet.").color(MUTED));
                }
                let mut order: Vec<(f64, &Profile, Vec<&SessionRow>)> = agents
                    .iter()
                    .map(|a| {
                        let mine: Vec<&SessionRow> =
                            all_rows.iter().filter(|s| s.profile == a.name).collect();
                        (
                            mine.iter().map(|s| s.last_active).fold(0.0, f64::max),
                            a,
                            mine,
                        )
                    })
                    .collect();
                // Most recently active agent first; idle agents keep their order after.
                order.sort_by(|x, y| y.0.partial_cmp(&x.0).unwrap_or(std::cmp::Ordering::Equal));
                for (newest, a, mine) in &order {
                    if self.phone_only_active && mine.is_empty() {
                        continue;
                    }
                    let (r, p) =
                        ui.allocate_painter(egui::vec2(ui.available_width(), 84.0), Sense::click());
                    if r.is_pointer_button_down_on() {
                        p.rect_filled(r.rect, 14.0, Color32::from_gray(18));
                    }
                    let c = egui::pos2(r.rect.left() + 31.0, r.rect.center().y);
                    match textures.get(&a.name).and_then(|t| t.as_ref()) {
                        Some(t) => {
                            let rect = egui::Rect::from_center_size(c, egui::vec2(50.0, 50.0));
                            egui::Image::from_texture(egui::load::SizedTexture::new(
                                t.id(),
                                rect.size(),
                            ))
                            .corner_radius(25.0)
                            .paint_at(ui, rect);
                        }
                        None => paint_avatar(&p, c, 25.0, &a.name),
                    }
                    let time = if mine.is_empty() {
                        String::new()
                    } else {
                        short_age(&rel_time(*newest, now_secs()))
                    };
                    let mut rx = r.rect.right() - 6.0;
                    p.text(
                        egui::pos2(rx, c.y),
                        Align2::RIGHT_CENTER,
                        &time,
                        FontId::new(17.0, FontFamily::Proportional),
                        MUTED,
                    );
                    if mine.iter().any(|s| self.unread_ids.contains(&s.id)) {
                        rx -=
                            p.layout_no_wrap(
                                time.clone(),
                                FontId::new(17.0, FontFamily::Proportional),
                                MUTED,
                            )
                            .size()
                            .x + 14.0;
                        p.circle_filled(egui::pos2(rx, c.y), 5.0, ACCENT);
                    }
                    let name = if a.display.is_empty() {
                        &a.name
                    } else {
                        &a.display
                    };
                    text_one_line(
                        &p,
                        egui::pos2(c.x + 42.0, c.y - 15.0),
                        name,
                        FontId::new(24.0, FontFamily::Proportional),
                        Color32::WHITE,
                        rx - c.x - 58.0,
                    );
                    if r.clicked() {
                        new_for = Some(a.name.clone());
                    }
                    let show_all = self.show_all_agent.as_deref() == Some(a.name.as_str());
                    let shown = if show_all {
                        mine.len()
                    } else {
                        mine.len().min(5)
                    };
                    let more = mine.len() - shown;
                    for (i, s) in mine.iter().take(shown).enumerate() {
                        if let Some(r) = self.tree_row(ui, s, i + 1 == shown && more == 0, true) {
                            open_row = Some(r);
                        }
                    }
                    if more > 0 || (show_all && mine.len() > 5) {
                        let (r, p) = ui.allocate_painter(
                            egui::vec2(ui.available_width(), 56.0),
                            Sense::click(),
                        );
                        let cy = r.rect.center().y;
                        let x0 = r.rect.left() + 30.0;
                        let st = Stroke::new(1.0, Color32::from_gray(60));
                        p.line_segment([egui::pos2(x0, r.rect.top()), egui::pos2(x0, cy)], st);
                        p.line_segment([egui::pos2(x0, cy), egui::pos2(x0 + 20.0, cy)], st);
                        let label = if show_all {
                            "Show fewer".to_string()
                        } else {
                            format!("{more} more sessions")
                        };
                        p.text(
                            egui::pos2(x0 + 34.0, cy),
                            Align2::LEFT_CENTER,
                            label,
                            FontId::new(21.0, FontFamily::Proportional),
                            MUTED,
                        );
                        p.text(
                            egui::pos2(r.rect.right() - 12.0, cy),
                            Align2::CENTER_CENTER,
                            if show_all { "‹" } else { "›" },
                            FontId::new(26.0, FontFamily::Proportional),
                            MUTED,
                        );
                        if r.clicked() {
                            toggle_all = Some(a.name.clone());
                        }
                    }
                }
                let known: Vec<&str> = agents.iter().map(|a| a.name.as_str()).collect();
                let unfiled: Vec<&SessionRow> = all_rows
                    .iter()
                    .filter(|s| !known.contains(&s.profile.as_str()))
                    .collect();
                if !unfiled.is_empty() {
                    ui.add_space(10.0);
                    ui.label(RichText::new("Other chats").color(MUTED).size(16.0));
                    for s in unfiled.into_iter().take(30) {
                        if let Some(r) = self.tree_row(ui, s, false, false) {
                            open_row = Some(r);
                        }
                    }
                }
                ui.add_space(150.0);
            });
        // round pencil button, bottom right above the bottom bar
        let ctx = ui.ctx().clone();
        egui::Area::new(egui::Id::unique("fab_new_chat"))
            .anchor(Align2::RIGHT_BOTTOM, [-18.0, -84.0])
            .show(&ctx, |ui| {
                let (r, p) = ui.allocate_painter(egui::vec2(64.0, 64.0), Sense::click());
                let fill = if r.is_pointer_button_down_on() {
                    Color32::from_gray(44)
                } else {
                    Color32::from_gray(16)
                };
                p.circle(
                    r.rect.center(),
                    31.0,
                    fill,
                    Stroke::new(1.0, Color32::from_gray(60)),
                );
                paint_icon(&p, r.rect.center(), Icon::Pencil, Color32::WHITE);
                new_chat = r.clicked();
            });
        if let Some(name) = toggle_all {
            self.show_all_agent = if self.show_all_agent.as_deref() == Some(name.as_str()) {
                None
            } else {
                Some(name)
            };
        }
        if let Some(p) = new_for {
            self.open_new_chat(Some(p));
        }
        if let Some(row) = open_row {
            self.resume(&row);
        }
        if new_chat && self.conn == Conn::On {
            self.open_new_chat(None);
        }
        if settings {
            self.open_screen(Screen::Settings);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn relative_times_read_like_the_official_sidebar() {
        let now = 1_800_000_000.0;
        assert_eq!(rel_time(0.0, now), "");
        assert_eq!(rel_time(now - 5.0, now), "now");
        assert_eq!(rel_time(now - 59.0, now), "1m ago");
        assert_eq!(rel_time(now - 5.0 * 60.0, now), "5m ago");
        assert_eq!(rel_time(now - 59.0 * 60.0, now), "59m ago");
        assert_eq!(rel_time(now - 65.0 * 60.0, now), "1h ago");
        assert_eq!(rel_time(now - 5.0 * 3600.0, now), "5h ago");
        assert_eq!(rel_time(now - 23.0 * 3600.0, now), "23h ago");
        assert_eq!(rel_time(now - 26.0 * 3600.0, now), "1d ago");
        assert_eq!(rel_time(now - 3.0 * 86400.0, now), "3d ago");
        assert_eq!(rel_time(now - 10.0 * 86400.0, now), "10d ago");
        assert_eq!(rel_time(now - 16.0 * 86400.0, now), "2w ago");
        assert_eq!(rel_time(now - 45.0 * 86400.0, now), "6w ago");
        assert_eq!(rel_time(now - 70.0 * 86400.0, now), "2mo ago");
        assert_eq!(rel_time(now - 800.0 * 86400.0, now), "2y ago");
        // A clock skew in the future must not print "-3m ago".
        assert_eq!(rel_time(now + 300.0, now), "now");
    }

    #[test]
    fn short_title_collapses_whitespace_and_ellipsizes() {
        assert_eq!(short_title("  hello\n  world  "), "hello world");
        assert_eq!(short_title(""), "");
        let long = "a".repeat(80);
        let s = short_title(&long);
        assert_eq!(s.chars().count(), 48);
        assert!(s.ends_with('…'));
    }

    #[test]
    fn rest_rows_carry_profile_and_last_active() {
        // Shape measured from GET /api/profiles/sessions on the live gateway.
        let v = json!({"sessions": [
            {"id": "local-934a", "title": null, "preview": "Reply with only the word pong", "profile": "alpha", "last_active": 1797612622.9, "message_count": 2},
            {"id": "local-6483", "title": "Write two-line Rust hello world", "preview": "hi", "profile_name": "default", "last_activity_at": 1797612670.3, "message_count": 6}
        ]});
        let rows = parse_rows(&v["sessions"]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].profile, "alpha");
        assert_eq!(rows[0].title, "");
        assert_eq!(rows[0].last_active, 1797612622.9);
        assert_eq!(rows[0].count, 2);
        // profile_name / last_activity_at are the older field names; both are honoured.
        assert_eq!(rows[1].profile, "default");
        assert_eq!(rows[1].title, "Write two-line Rust hello world");
        assert_eq!(rows[1].last_active, 1797612670.3);
        // Junk rows without an id are dropped instead of becoming blank chatters.
        assert!(parse_rows(&json!([{"title": "no id"}])).is_empty());
    }

    #[test]
    fn rpc_rows_still_parse_without_a_profile() {
        let v = json!({"sessions": [{"id": "api-e5dd", "title": "", "preview": "", "started_at": 1797590918.4, "message_count": 0, "source": "api_server"}]});
        let rows = parse_rows(&v["sessions"]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].profile, "");
        assert_eq!(rows[0].last_active, 1797590918.4);
    }

    #[test]
    fn profile_rows_take_the_first_description_line() {
        let v = json!({"profiles": [
            {"name": "default", "display_name": "", "description": "", "model": "deepseek/deepseek-v4.1-flash-1214", "skill_count": 0},
            {"name": "3d-print-lab", "display_name": "3D Print Lab", "description": "3d Print Lab agent: Design, slice, print.\nMore text.", "model": "", "skill_count": 3}
        ]});
        let p = parse_profiles(&v);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].display, "default");
        assert_eq!(p[0].description, "");
        assert_eq!(p[0].sub, "deepseek/deepseek-v4.1-flash-1214");
        assert_eq!(p[1].display, "3D Print Lab");
        assert_eq!(
            p[1].description,
            "3d Print Lab agent: Design, slice, print."
        );
        assert_eq!(p[1].sub, "3 skills");
    }

    #[test]
    fn search_hits_dedupe_by_chat() {
        // Shape measured from GET /api/sessions/search: one row per matching message.
        let v = json!({"results": [
            {"session_id": "local-e18a", "title": "Write two-line Rust hello world", "preview": "Write a two line Rust hello world", "snippet": "...>>>hermes<<<-powerkit verify-models...", "profile": "default", "last_active": 1797609316.9},
            {"session_id": "local-e18a", "title": "Write two-line Rust hello world", "preview": "", "snippet": "second match", "profile": "default", "last_active": 1797609316.9},
            {"id": "local-b", "title": "", "preview": "no sid field uses id", "snippet": "s", "profile": "alpha", "last_active": 1797600000.0}
        ]});
        let hits = parse_hits(&v);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].sid, "local-e18a");
        assert!(hits[0].snippet.contains("hermes"));
        assert_eq!(hits[1].sid, "local-b");
        assert_eq!(hits[1].profile, "alpha");
    }

    #[test]
    fn counts_come_from_profile_totals() {
        let v = json!({"sessions": [], "profile_totals": {"default": 12, "alpha": 3}, "total": 15});
        let c = parse_counts(&v);
        assert_eq!(c.get("default"), Some(&12));
        assert_eq!(c.get("alpha"), Some(&3));
        assert!(parse_counts(&json!({})).is_empty());
    }

    #[test]
    fn local_filter_matches_title_preview_and_id() {
        let rows = vec![
            SessionRow {
                id: "local-1".into(),
                title: "Rust hello".into(),
                preview: "two lines".into(),
                count: 2,
                profile: "default".into(),
                last_active: 1.0,
            },
            SessionRow {
                id: "local-2".into(),
                title: "".into(),
                preview: "Pong reply".into(),
                count: 1,
                profile: "alpha".into(),
                last_active: 2.0,
            },
        ];
        assert_eq!(filter_rows(&rows, "RUST").len(), 1);
        assert_eq!(filter_rows(&rows, "pong").len(), 1);
        assert_eq!(filter_rows(&rows, "local-2").len(), 1);
        assert_eq!(filter_rows(&rows, "nothing").len(), 0);
        assert_eq!(filter_rows(&rows, "  ").len(), 2);
    }

    #[test]
    fn url_encode_keeps_query_values_safe() {
        assert_eq!(urlenc("hello world"), "hello%20world");
        assert_eq!(urlenc("a&b=c"), "a%26b%3Dc");
        assert_eq!(urlenc("safe-._~"), "safe-._~");
    }
}
