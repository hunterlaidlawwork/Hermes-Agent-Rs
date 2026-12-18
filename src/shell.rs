//! App shell: desktop nav rail, chat tab strip, bottom status bar, phone bottom nav and the
//! "More" sheet. WORKER-OWNED FILE (shell worker): edit only this file (see WORKERS.md).
//! Everything in the parent module is reachable via `super::*`.
use super::*;

/// Rail sections, in official order. "Workspace" is the daily surface; "Tools" is everything
/// else the app carries. Inbox sits at the foot as Notifications, Settings is the last pin.
/// Every `Screen` variant is reachable from here: Workspace + Tools + the two bottom pins
/// (+ `Screen::Chat`, which is the open chat under Chats). `rail_screens` lists them and a
/// test asserts coverage against `Screen::ALL`.
type RailGroup = (&'static str, Vec<(&'static str, Screen, Icon)>);

fn rail_groups() -> [RailGroup; 2] {
    [
        (
            "Workspace",
            vec![
                ("Chats", Screen::Home, Icon::Chat),
                ("Agents", Screen::Agents, Icon::Agent),
                ("Multiplayer", Screen::Lobby, Icon::Users),
                ("Connections", Screen::Connections, Icon::Link),
                ("Hermes Market", Screen::Market, Icon::Market),
                ("Library", Screen::Library, Icon::Library),
                ("Routines", Screen::Routines, Icon::Clock),
            ],
        ),
        (
            "Tools",
            vec![
                ("Command center", Screen::Center, Icon::Gauge),
                ("Commands", Screen::Commands, Icon::Prompt),
                ("Messaging", Screen::Messaging, Icon::Chat),
                ("Skills", Screen::Skills, Icon::Chip),
                ("Plugins", Screen::Plugins, Icon::Layers),
                ("Kanban", Screen::Kanban, Icon::Columns),
                ("Files", Screen::Files, Icon::Folder),
                ("Terminal", Screen::Terminal, Icon::Prompt),
                ("Stack", Screen::StackHub, Icon::Layers),
                ("One Stack", Screen::OneStack, Icon::Layers),
                ("Claude Ref", Screen::ClaudeRef, Icon::Layers),
                ("Host Exec", Screen::HostExec, Icon::Prompt),
                ("Privacy", Screen::Privacy, Icon::Shield),
                ("Council", Screen::Council, Icon::Users),
                ("Research", Screen::Research, Icon::Search),
                ("Audit", Screen::Audit, Icon::Shield),
                ("Platform Dev", Screen::PlatformDev, Icon::Bolt),
                ("LittleBit", Screen::LittleBit, Icon::Chip),
                ("Powerkit", Screen::Powerkit, Icon::Bolt),
            ],
        ),
    ]
}

/// Every screen for the phone "More" sheet (the bottom nav already covers Chats, Agents, Market,
/// Library). Real screens only — nothing here is a placeholder.
pub(crate) fn more_screens() -> Vec<(&'static str, Screen, Icon)> {
    vec![
        ("Inbox", Screen::Inbox, Icon::Tray),
        ("Connections", Screen::Connections, Icon::Link),
        ("Routines", Screen::Routines, Icon::Clock),
        ("Messaging", Screen::Messaging, Icon::Chat),
        ("Command center", Screen::Center, Icon::Gauge),
        ("Commands", Screen::Commands, Icon::Prompt),
        ("Skills", Screen::Skills, Icon::Chip),
        ("Plugins", Screen::Plugins, Icon::Layers),
        ("Kanban", Screen::Kanban, Icon::Columns),
        ("Files", Screen::Files, Icon::Folder),
        ("Terminal", Screen::Terminal, Icon::Prompt),
        ("Stack", Screen::StackHub, Icon::Layers),
        ("One Stack", Screen::OneStack, Icon::Layers),
        ("Claude Ref", Screen::ClaudeRef, Icon::Layers),
        ("Host Exec", Screen::HostExec, Icon::Prompt),
        ("Privacy", Screen::Privacy, Icon::Shield),
        ("Council", Screen::Council, Icon::Users),
        ("Research", Screen::Research, Icon::Search),
        ("Audit", Screen::Audit, Icon::Shield),
        ("Platform Dev", Screen::PlatformDev, Icon::Bolt),
        ("LittleBit", Screen::LittleBit, Icon::Chip),
        ("Multiplayer", Screen::Lobby, Icon::Users),
        ("Powerkit", Screen::Powerkit, Icon::Bolt),
        ("Settings", Screen::Settings, Icon::Gear),
    ]
}

/// Every screen the desktop rail reaches, in rail order (groups, then Notifications + Settings
/// pinned at the foot, then the chat-under-Chats alias). Used by the coverage test.
#[cfg(test)]
fn rail_screens() -> Vec<Screen> {
    let mut out: Vec<Screen> = rail_groups()
        .into_iter()
        .flat_map(|(_, items)| items.into_iter().map(|(_, sc, _)| sc))
        .collect();
    out.push(Screen::Inbox); // Notifications pin
    out.push(Screen::Settings); // Settings pin
    out.push(Screen::Chat); // open chat under Chats (wide)
    out
}

fn section_name(s: Screen) -> &'static str {
    match s {
        Screen::Home | Screen::Chat => "Home",
        Screen::Settings => "Settings",
        Screen::Skills => "Skills",
        Screen::Plugins => "Plugins",
        Screen::Files => "Files",
        Screen::Kanban => "Kanban",
        Screen::Connections => "Connections",
        Screen::Commands => "Commands",
        Screen::Agents => "Agents",
        Screen::Market => "Hermes Market",
        Screen::Routines => "Routines",
        Screen::Inbox => "Inbox",
        Screen::Library => "Library",
        Screen::Messaging => "Messaging",
        Screen::Center => "Command center",
        Screen::Council => "Council",
        Screen::Research => "Research",
        Screen::Audit => "Audit",
        Screen::PlatformDev => "Platform Dev",
        Screen::LittleBit => "LittleBit",
        Screen::Lobby => "Multiplayer",
        Screen::Powerkit => "Powerkit",
        Screen::Terminal => "Terminal",
        Screen::StackHub => "Stack",
        Screen::OneStack => "One Stack",
        Screen::ClaudeRef => "Claude Ref",
        Screen::HostExec => "Host Exec",
        Screen::Privacy => "Privacy",
    }
}

fn conn_style(c: Conn) -> (Color32, &'static str) {
    match c {
        Conn::On => (Color32::from_rgb(0x2e, 0xa0, 0x43), "Connected"),
        Conn::Connecting => (Color32::from_rgb(0xd2, 0x99, 0x22), "Connecting"),
        Conn::Off => (Color32::from_rgb(0xf8, 0x51, 0x49), "Off"),
    }
}

/// One rail entry: vector icon + label, active pill as the official rail paints it.
fn rail_row(ui: &mut egui::Ui, label: &str, icon: Icon, active: bool) -> egui::Response {
    let (r, p) = ui.allocate_painter(egui::vec2(ui.available_width(), 34.0), Sense::click());
    if active {
        p.rect_filled(r.rect, 8.0, D_ACTIVE);
    } else if r.hovered() {
        p.rect_filled(r.rect, 8.0, D_CARD);
    }
    let c = if active { D_HEAD } else { D_FG };
    paint_icon_sized(
        &p,
        egui::pos2(r.rect.left() + 18.0, r.rect.center().y),
        icon,
        if active { D_HEAD } else { D_SUB },
        0.62,
    );
    let mut job = egui::text::LayoutJob::simple(
        label.to_string(),
        FontId::new(14.5, FontFamily::Proportional),
        c,
        (r.rect.width() - 40.0).max(40.0),
    );
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let g = p.layout_job(job);
    p.galley(
        egui::pos2(r.rect.left() + 34.0, r.rect.center().y - g.size().y / 2.0),
        g,
        c,
    );
    r
}

/// Small square icon button (32px; rail search, tab "+").
fn icon_btn(ui: &mut egui::Ui, icon: Icon) -> egui::Response {
    let (r, p) = ui.allocate_painter(egui::vec2(32.0, 32.0), Sense::click());
    if r.hovered() {
        p.rect_filled(r.rect, 8.0, D_ACTIVE);
    }
    paint_icon_sized(
        &p,
        r.rect.center(),
        icon,
        if r.hovered() { D_HEAD } else { D_SUB },
        0.66,
    );
    r
}

/// One phone bottom-nav cell: icon over label, >= 44px tall, accent when current.
fn phone_nav_item(
    ui: &mut egui::Ui,
    w: f32,
    label: &str,
    icon: Icon,
    active: bool,
) -> egui::Response {
    let (r, p) = ui.allocate_painter(egui::vec2(w.max(44.0), 56.0), Sense::click());
    let color = if active { ACCENT } else { MUTED };
    if active {
        p.rect_filled(
            egui::Rect::from_center_size(
                egui::pos2(r.rect.center().x, r.rect.top() + 4.0),
                egui::vec2(28.0, 3.0),
            ),
            2.0,
            ACCENT,
        );
    }
    paint_icon_sized(
        &p,
        egui::pos2(r.rect.center().x, r.rect.top() + 22.0),
        icon,
        color,
        0.72,
    );
    p.text(
        egui::pos2(r.rect.center().x, r.rect.top() + 44.0),
        Align2::CENTER_CENTER,
        label,
        FontId::new(11.0, FontFamily::Proportional),
        color,
    );
    r
}

impl HermesApp {
    /// Desktop nav rail: logo + search, grouped sections, Notifications + Settings pinned at the
    /// bottom. Only Chats keeps the side panel, so this stays 200px wide as in the official app.
    pub(crate) fn rail_ui(&mut self, ui: &mut egui::Ui) {
        let mut goto: Option<Screen> = None;
        let mut search = false;
        egui::Panel::left("rail")
            .exact_size(200.0)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(D_RAIL)
                    .inner_margin(egui::Margin::symmetric(10, 12)),
            )
            .show(ui, |ui| {
                // Pinned foot first so the scrolling nav gets only the height that is left.
                egui::Panel::bottom("rail_foot")
                    .show_separator_line(false)
                    .frame(egui::Frame::new().fill(D_RAIL))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.add_space(2.0);
                        });
                        if rail_row(
                            ui,
                            "Notifications",
                            Icon::Bell,
                            self.screen == Screen::Inbox,
                        )
                        .clicked()
                        {
                            goto = Some(Screen::Inbox);
                        }
                        if rail_row(ui, "Settings", Icon::Gear, self.screen == Screen::Settings)
                            .clicked()
                        {
                            goto = Some(Screen::Settings);
                        }
                    });
                ui.horizontal(|ui| {
                    let (r, p) = ui.allocate_painter(egui::vec2(26.0, 26.0), Sense::hover());
                    p.rect_filled(r.rect, 7.0, D_BADGE);
                    paint_icon_sized(&p, r.rect.center(), Icon::Chat, D_HEAD, 0.62);
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new("Hermes Agent")
                            .font(FontId::new(17.0, bold()))
                            .color(D_HEAD),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon_btn(ui, Icon::Search).clicked() {
                            search = true;
                        }
                    });
                });
                ui.add_space(6.0);
                let line = ui.available_width();
                let (r, p) = ui.allocate_painter(egui::vec2(line, 1.0), Sense::hover());
                p.line_segment(
                    [r.rect.left_top(), r.rect.right_top()],
                    Stroke::new(1.0, D_BORDER),
                );
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .id_salt("rail_nav")
                    .show(ui, |ui| {
                        for (gi, (title, items)) in rail_groups().into_iter().enumerate() {
                            if gi > 0 {
                                ui.add_space(10.0);
                            }
                            ui.label(RichText::new(title).color(D_SUB).size(11.5));
                            for (label, sc, icon) in items {
                                let active = self.screen == sc
                                    || (sc == Screen::Home && self.screen == Screen::Chat);
                                if rail_row(ui, label, icon, active).clicked() {
                                    goto = Some(sc);
                                }
                            }
                        }
                    });
            });
        if search {
            self.open_screen(Screen::Commands);
        }
        if let Some(sc) = goto {
            self.open_screen(sc);
        }
    }

    /// Top strip of open chats: one tab per open conversation, "+" opens a new chat, × closes.
    pub(crate) fn tab_strip_ui(&mut self, ui: &mut egui::Ui) {
        let mut pick: Option<u64> = None;
        let mut close: Option<u64> = None;
        let mut plus = false;
        let ids: Vec<(u64, String)> = self
            .tabs
            .iter()
            .map(|t| {
                let title = if !t.title.is_empty() {
                    chatlist::short_title(&t.title)
                } else {
                    "Untitled chat".into()
                };
                (t.key, title)
            })
            .collect();
        egui::Frame::new()
            .fill(D_BG)
            .inner_margin(egui::Margin::symmetric(0, 6))
            .show(ui, |ui| {
                egui::ScrollArea::horizontal()
                    .id_salt("tab_strip")
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            for (key, title) in ids {
                                let active = key == self.tab_active;
                                let tab_w = 164.0;
                                let (r, p) =
                                    ui.allocate_painter(egui::vec2(tab_w, 32.0), Sense::click());
                                p.rect_filled(r.rect, 8.0, if active { D_CARD } else { D_RAIL });
                                if active {
                                    p.rect_stroke(
                                        r.rect,
                                        8.0,
                                        Stroke::new(1.0, D_BORDER),
                                        egui::StrokeKind::Inside,
                                    );
                                }
                                let fg = if active { D_HEAD } else { D_SUB };
                                let mut job = egui::text::LayoutJob::simple(
                                    title,
                                    FontId::new(13.5, FontFamily::Proportional),
                                    fg,
                                    tab_w - 40.0,
                                );
                                job.wrap.max_rows = 1;
                                job.wrap.break_anywhere = true;
                                let g = p.layout_job(job);
                                p.galley(
                                    egui::pos2(
                                        r.rect.left() + 10.0,
                                        r.rect.center().y - g.size().y / 2.0,
                                    ),
                                    g,
                                    fg,
                                );
                                let xr = egui::Rect::from_center_size(
                                    egui::pos2(r.rect.right() - 16.0, r.rect.center().y),
                                    egui::vec2(26.0, 26.0),
                                );
                                let xresp = ui.interact(
                                    xr,
                                    ui.scope_id().with(("tab-close", key)),
                                    Sense::click(),
                                );
                                if xresp.hovered() {
                                    p.rect_filled(xr, 6.0, D_ACTIVE);
                                }
                                paint_icon_sized(
                                    &p,
                                    xr.center(),
                                    Icon::Close,
                                    if xresp.hovered() { D_HEAD } else { D_SUB },
                                    0.5,
                                );
                                if xresp.clicked() {
                                    close = Some(key);
                                } else if r.clicked() {
                                    pick = Some(key);
                                }
                                ui.add_space(4.0);
                            }
                            if icon_btn(ui, Icon::Plus).clicked() {
                                plus = true;
                            }
                        });
                    });
            });
        if let Some(k) = pick {
            self.activate_tab(k);
        }
        if let Some(k) = close {
            self.close_tab(k);
        }
        if plus {
            if self.conn == Conn::On {
                self.open_new_chat(None);
            } else {
                self.status = "Not connected yet.".into();
            }
        }
    }

    /// Desktop bottom status bar: current section | gateway state | version — real values only.
    pub(crate) fn status_bar_ui(&mut self, ui: &mut egui::Ui) {
        let (col, word) = conn_style(self.conn);
        egui::Panel::bottom("status_bar")
            .exact_size(28.0)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(D_RAIL)
                    .inner_margin(egui::Margin::symmetric(12, 5)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let sub = FontId::new(12.0, FontFamily::Proportional);
                    ui.label(
                        RichText::new(section_name(self.screen))
                            .font(sub.clone())
                            .color(D_SUB),
                    );
                    ui.label(RichText::new("|").font(sub.clone()).color(D_BORDER));
                    let (r, p) = ui.allocate_painter(egui::vec2(10.0, 14.0), Sense::hover());
                    p.circle_filled(r.rect.center(), 3.0, col);
                    ui.label(RichText::new(word).font(sub.clone()).color(col));
                    ui.label(RichText::new("|").font(sub.clone()).color(D_BORDER));
                    ui.label(
                        RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                            .font(sub)
                            .color(D_SUB),
                    );
                    if !self.status.is_empty() {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let c = if self.status.starts_with("Failed") {
                                Color32::LIGHT_RED
                            } else {
                                D_SUB
                            };
                            let short: String = self.status.chars().take(120).collect();
                            ui.add(
                                egui::Label::new(RichText::new(short).color(c).size(12.0))
                                    .truncate(),
                            );
                        });
                    }
                });
            });
    }

    /// Phone bottom navigation: Chats, Agents, Market, Library, More. Shown on every screen but
    /// Chat (the composer owns the bottom there and Back returns to Chats).
    pub(crate) fn phone_nav_ui(&mut self, ui: &mut egui::Ui) {
        let items: [(&str, Screen, Icon); 4] = [
            ("Chats", Screen::Home, Icon::Chat),
            ("Agents", Screen::Agents, Icon::Agent),
            ("Market", Screen::Market, Icon::Market),
            ("Library", Screen::Library, Icon::Library),
        ];
        let mut goto: Option<Screen> = None;
        let mut more = false;
        egui::Panel::bottom("phone_nav")
            .exact_size(64.0)
            .show_separator_line(true)
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(8, 8, 10))
                    .inner_margin(egui::Margin::symmetric(3, 2)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let w = ((ui.available_width() - 8.0) / 5.0).max(44.0);
                    for (label, sc, icon) in items {
                        let active = self.screen == sc
                            || (sc == Screen::Home && self.screen == Screen::Chat);
                        if phone_nav_item(ui, w, label, icon, active).clicked() {
                            goto = Some(sc);
                        }
                    }
                    let more_active = !items.iter().any(|(_, s, _)| {
                        self.screen == *s || (*s == Screen::Home && self.screen == Screen::Chat)
                    });
                    if phone_nav_item(ui, w, "More", Icon::Menu, more_active).clicked() {
                        more = true;
                    }
                });
            });
        if more {
            self.more_open = true;
        }
        if let Some(sc) = goto {
            self.open_screen(sc);
        }
    }

    /// Phone "More" sheet: every screen of the app, so nothing is unreachable on a small window.
    pub(crate) fn more_sheet_ui(&mut self, ctx: &egui::Context) {
        if !self.more_open {
            return;
        }
        let mut open = true;
        let mut goto: Option<Screen> = None;
        let w = (ctx.content_rect().width() - 32.0).clamp(240.0, 420.0);
        let max_h = (ctx.content_rect().height() * 0.55).max(180.0);
        egui::Window::new("More")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_BOTTOM, [0.0, -72.0])
            .default_width(w)
            .max_width(w + 16.0)
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(14, 14, 16))
                    .stroke(Stroke::new(1.0, Color32::from_gray(52)))
                    .corner_radius(18)
                    .inner_margin(12),
            )
            .show(ctx, |ui| {
                ui.label(RichText::new("All screens").color(MUTED).size(13.0));
                egui::ScrollArea::vertical()
                    .max_height(max_h)
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        for (label, sc, icon) in more_screens() {
                            let active = self.screen == sc;
                            let (r, p) = ui.allocate_painter(
                                egui::vec2(ui.available_width(), 46.0),
                                Sense::click(),
                            );
                            if active {
                                p.rect_filled(r.rect, 10.0, CARD);
                            } else if r.hovered() {
                                p.rect_filled(r.rect, 10.0, Color32::from_gray(22));
                            }
                            paint_icon_sized(
                                &p,
                                egui::pos2(r.rect.left() + 22.0, r.rect.center().y),
                                icon,
                                if active { ACCENT } else { MUTED },
                                0.7,
                            );
                            let c = if active { ACCENT } else { Color32::WHITE };
                            p.text(
                                egui::pos2(r.rect.left() + 46.0, r.rect.center().y),
                                Align2::LEFT_CENTER,
                                label,
                                FontId::new(17.0, FontFamily::Proportional),
                                c,
                            );
                            if r.clicked() {
                                goto = Some(sc);
                            }
                        }
                    });
            });
        if let Some(sc) = goto {
            self.more_open = false;
            self.open_screen(sc);
        }
        if !open {
            self.more_open = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rail_covers_every_screen() {
        let reached = rail_screens();
        for sc in Screen::ALL {
            assert!(
                reached.contains(&sc),
                "{sc:?} is not reachable from the desktop rail"
            );
            assert_eq!(
                reached.iter().filter(|x| **x == sc).count(),
                1,
                "{sc:?} appears more than once"
            );
        }
        assert_eq!(reached.len(), Screen::ALL.len());
    }

    #[test]
    fn multiplayer_is_a_workspace_tab() {
        let groups = rail_groups();
        let workspace: Vec<(&str, Screen)> =
            groups[0].1.iter().map(|(l, sc, _)| (*l, *sc)).collect();
        assert!(workspace.contains(&("Multiplayer", Screen::Lobby)));
        assert_eq!(
            workspace[2],
            ("Multiplayer", Screen::Lobby),
            "Multiplayer sits right after Chats and Agents"
        );
        let tools: Vec<Screen> = groups[1].1.iter().map(|(_, sc, _)| *sc).collect();
        assert!(
            !tools.contains(&Screen::Lobby),
            "Lobby is not duplicated under Tools"
        );
        assert_eq!(section_name(Screen::Lobby), "Multiplayer");
    }

    #[test]
    fn phone_more_sheet_covers_every_screen() {
        // Phone bottom nav carries Home, Agents, Market, Library (see phone_nav_ui).
        let mut reached: Vec<Screen> = vec![
            Screen::Home,
            Screen::Chat,
            Screen::Agents,
            Screen::Market,
            Screen::Library,
        ];
        reached.extend(more_screens().into_iter().map(|(_, sc, _)| sc));
        for sc in Screen::ALL {
            assert!(
                reached.contains(&sc),
                "{sc:?} is missing from the phone More sheet"
            );
        }
        assert!(more_screens()
            .iter()
            .any(|(l, sc, _)| *l == "Multiplayer" && *sc == Screen::Lobby));
    }
}
