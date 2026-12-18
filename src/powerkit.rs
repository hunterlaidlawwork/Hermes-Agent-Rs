//! Powerkit screen: one-click Powerkit actions through `powerkit-hub` (port 8788).
//! Protocol ported from ~/Projects/powerkit-android (hub/src/main.rs + android/src/lib.rs):
//!   GET  /health                 -> "ok"
//!   GET  /api/actions            -> lines "id \t label \t description \t 1|0"
//!   POST /api/run/<id>           -> text/plain output, header `X-Powerkit-Ok: 1|0`
//!   GET  /api/littlebit?status=1 -> JSON {compounds, seats, count, up_count, errors}
//! The hub only runs fixed argv lists of installed Rust tools, so the app never sends
//! command text. Same route on phone and desktop: the hub runs on the PC.
use super::*;

/// Actions that write to disk or refresh state. They get a confirm step; the rest only read.
/// Mirrors the argv in the hub (`-y` ones and `free-council daily`).
const CHANGES: &[(&str, &str)] = &[
    (
        "knowledge",
        "Ingests and gzips local docs and rewrites the knowledge index.",
    ),
    (
        "consolidate",
        "Merges skill libraries and folds LESSONS.md into skill bodies.",
    ),
    (
        "packs",
        "Builds LittleBit packs under ~/.local/share/littlebit/packs.",
    ),
    (
        "sync-souls",
        "Rewrites profile SOUL.md files from the default SOUL (custom SOULs untouched).",
    ),
    (
        "organize-skills",
        "Moves skills in the shared library into category folders.",
    ),
    (
        "free-council",
        "Refreshes the free-model list and its cache.",
    ),
];

const HUB_PORT: u16 = 8788;
// The hub kills a command after 900 s; wait a bit longer so its answer can arrive.
const RUN_WAIT: Duration = Duration::from_secs(930);

struct Act {
    id: String,
    label: String,
    desc: String,
    avail: bool,
}

struct RunOut {
    label: String,
    ok: bool,
    text: String,
    secs: u64,
}

type HubAnswer = Receiver<Result<(bool, String), String>>;

/// Shared-secret token for a hub: env var first, then a 0600 `tokens.env` file under
/// `~/.config/hermes-hubs/` (the file the systemd user units load).
pub(crate) fn hub_token_from_env(key: &str) -> String {
    if let Ok(t) = std::env::var(key) {
        let t = t.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| home_dir().map(|h| h.join(".config")));
    let Some(path) = base.map(|b| b.join("hermes-hubs").join("tokens.env")) else {
        return String::new();
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return String::new();
    };
    parse_token_env(&text, key).unwrap_or_default()
}

fn parse_token_env(text: &str, key: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let v = v.trim().trim_matches(|c| c == '"' || c == '\'');
            if k.trim() == key && !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    None
}

#[derive(Default)]
pub(crate) struct State {
    hub: String,
    /// Shared secret sent as `X-Powerkit-Token` (empty = hub has no token).
    token: String,
    health: Option<Result<(), String>>,
    health_rx: Option<HubAnswer>,
    acts: Vec<Act>,
    acts_loaded: bool,
    acts_rx: Option<HubAnswer>,
    tiny: Option<Result<Value, String>>,
    tiny_rx: Option<HubAnswer>,
    /// (action id, label, started) while a command runs on the hub.
    running: Option<(String, String, std::time::Instant)>,
    run_rx: Option<HubAnswer>,
    confirm: Option<usize>,
    out: Option<RunOut>,
}

/// Host part of the gateway address; the hub runs on the same machine.
fn host_of(base: &str) -> String {
    let s = base.trim();
    let s = s.split_once("://").map_or(s, |(_, r)| r);
    let s = s.split(['/', '?', '#']).next().unwrap_or("");
    let s = s.rsplit_once('@').map_or(s, |(_, h)| h);
    if let Some(rest) = s.strip_prefix('[') {
        return rest.split(']').next().unwrap_or("").to_string();
    }
    s.split(':').next().unwrap_or("").to_string()
}

fn default_hub(base: &str) -> String {
    let h = host_of(base);
    let h = if h.is_empty() {
        "127.0.0.1".to_string()
    } else {
        h
    };
    let h = if h.contains(':') { format!("[{h}]") } else { h };
    format!("http://{h}:{HUB_PORT}")
}

fn parse_actions(body: &str) -> Vec<Act> {
    body.lines()
        .filter_map(|l| {
            let mut p = l.split('\t');
            let (id, label, desc, av) = (p.next()?, p.next()?, p.next()?, p.next()?);
            if id.is_empty() {
                return None;
            }
            Some(Act {
                id: id.into(),
                label: label.into(),
                desc: desc.into(),
                avail: av.trim() == "1",
            })
        })
        .collect()
}

fn change_note(id: &str) -> Option<&'static str> {
    CHANGES.iter().find(|(i, _)| *i == id).map(|(_, n)| *n)
}

/// One call to the hub on a worker thread. Ok((header_ok, body)); `header_ok` is
/// `X-Powerkit-Ok` for runs, and plain HTTP success for everything else.
fn hub_spawn(
    ctx: &egui::Context,
    hub: &str,
    token: &str,
    method: &'static str,
    path: String,
    wait: Duration,
) -> HubAnswer {
    let (tx, rx) = std::sync::mpsc::channel();
    let (ctx, url) = (
        ctx.clone(),
        format!("{}{path}", hub.trim().trim_end_matches('/')),
    );
    let token = token.trim().to_string();
    std::thread::spawn(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(wait))
            .http_status_as_error(false)
            .build()
            .into();
        let tok = token.as_str();
        let r = match method {
            "POST" => {
                let mut r = agent.post(&url);
                if !tok.is_empty() {
                    r = r.header("X-Powerkit-Token", tok);
                }
                r.send_empty()
            }
            _ => {
                let mut r = agent.get(&url);
                if !tok.is_empty() {
                    r = r.header("X-Powerkit-Token", tok);
                }
                r.call()
            }
        };
        let res = match r {
            Err(e) => Err(format!("hub unreachable at {url}: {e}")),
            Ok(mut resp) => {
                let status = resp.status();
                let hdr = resp
                    .headers()
                    .get("X-Powerkit-Ok")
                    .and_then(|v| v.to_str().ok())
                    .map(|v| v.trim() == "1");
                match resp.body_mut().read_to_string() {
                    Ok(body) if status.is_success() => Ok((hdr.unwrap_or(true), body)),
                    Ok(body) => Err(format!("HTTP {status}: {}", body.trim())),
                    Err(e) => Err(format!("HTTP {status}: unreadable body ({e})")),
                }
            }
        };
        let _ = tx.send(res);
        ctx.request_repaint();
    });
    rx
}

impl HermesApp {
    /// Called each time the user navigates to this screen: kick off loads here.
    pub(crate) fn powerkit_open(&mut self) {
        if self.powerkit.hub.trim().is_empty() {
            self.powerkit.hub = default_hub(&self.settings.base_url);
        }
        if self.powerkit.token.trim().is_empty() {
            self.powerkit.token = hub_token_from_env("POWERKIT_HUB_TOKEN");
        }
        self.powerkit_refresh();
    }

    fn powerkit_refresh(&mut self) {
        let (ctx, hub, token) = (
            self.ctx.clone(),
            self.powerkit.hub.clone(),
            self.powerkit.token.clone(),
        );
        let s = &mut self.powerkit;
        s.health = None;
        s.health_rx = Some(hub_spawn(
            &ctx,
            &hub,
            &token,
            "GET",
            "/health".into(),
            Duration::from_secs(5),
        ));
        s.acts_rx = Some(hub_spawn(
            &ctx,
            &hub,
            &token,
            "GET",
            "/api/actions".into(),
            Duration::from_secs(15),
        ));
        s.tiny_rx = Some(hub_spawn(
            &ctx,
            &hub,
            &token,
            "GET",
            "/api/littlebit?status=1".into(),
            Duration::from_secs(20),
        ));
    }

    fn powerkit_run(&mut self, i: usize) {
        let Some(a) = self.powerkit.acts.get(i) else {
            return;
        };
        let (id, label) = (a.id.clone(), a.label.clone());
        let rx = hub_spawn(
            &self.ctx,
            &self.powerkit.hub,
            &self.powerkit.token,
            "POST",
            format!("/api/run/{id}"),
            RUN_WAIT,
        );
        self.powerkit.run_rx = Some(rx);
        self.powerkit.running = Some((id, label, std::time::Instant::now()));
        self.powerkit.out = None;
    }

    fn powerkit_poll(&mut self) {
        let s = &mut self.powerkit;
        if let Some(rx) = &s.health_rx {
            if let Ok(r) = rx.try_recv() {
                s.health_rx = None;
                s.health = Some(r.map(|_| ()));
            }
        }
        if let Some(rx) = &s.acts_rx {
            if let Ok(r) = rx.try_recv() {
                s.acts_rx = None;
                match r {
                    Ok((_, body)) => {
                        s.acts = parse_actions(&body);
                        s.acts_loaded = true;
                    }
                    Err(e) => {
                        s.acts.clear();
                        s.acts_loaded = false;
                        self.status = format!("Failed: {e}");
                    }
                }
            }
        }
        let s = &mut self.powerkit;
        if let Some(rx) = &s.tiny_rx {
            if let Ok(r) = rx.try_recv() {
                s.tiny_rx = None;
                s.tiny = Some(r.and_then(|(_, b)| {
                    serde_json::from_str::<Value>(&b).map_err(|e| format!("bad JSON from hub: {e}"))
                }));
            }
        }
        if let Some(rx) = &s.run_rx {
            if let Ok(r) = rx.try_recv() {
                s.run_rx = None;
                let (label, secs) = s
                    .running
                    .take()
                    .map_or(("action".to_string(), 0), |(_, l, t)| {
                        (l, t.elapsed().as_secs())
                    });
                s.out = Some(match r {
                    Ok((ok, text)) => RunOut {
                        label,
                        ok,
                        text,
                        secs,
                    },
                    Err(e) => RunOut {
                        label,
                        ok: false,
                        text: e,
                        secs,
                    },
                });
            }
        }
    }

    pub(crate) fn powerkit_ui(&mut self, ui: &mut egui::Ui) {
        if self.header(ui, "Powerkit") {
            return;
        }
        self.powerkit_poll();
        self.status_line(ui);
        let wide = self.wide;
        let card = if wide { D_CARD } else { CARD };
        let stroke = if wide {
            Stroke::new(1.0, D_BORDER)
        } else {
            Stroke::NONE
        };
        let sub = if wide { D_SUB } else { MUTED };
        let loading = self.powerkit.acts_rx.is_some() || self.powerkit.health_rx.is_some();
        let running = self.powerkit.running.is_some();

        // Hub address + status.
        let mut refresh = false;
        egui::Frame::new().fill(card).stroke(stroke).corner_radius(14.0).inner_margin(12.0).show(ui, |ui| {
            ui.label(RichText::new("Powerkit hub").color(sub).size(14.0));
            ui.add(egui::TextEdit::singleline(&mut self.powerkit.hub).desired_width(f32::INFINITY).hint_text("http://host:8788"));
            ui.add(
                egui::TextEdit::singleline(&mut self.powerkit.token)
                    .password(true)
                    .desired_width(f32::INFINITY)
                    .hint_text("hub token (X-Powerkit-Token; empty if the hub has none)"),
            );
            ui.horizontal(|ui| {
                if ui.add_sized([110.0, 44.0], egui::Button::new("Reconnect")).clicked() {
                    refresh = true;
                }
                if loading {
                    ui.spinner();
                }
                match &self.powerkit.health {
                    Some(Ok(())) => ui.label(RichText::new("hub ok").color(Color32::LIGHT_GREEN)),
                    Some(Err(_)) => ui.label(RichText::new("hub not reachable").color(Color32::LIGHT_RED)),
                    None => ui.label(RichText::new("checking...").color(sub)),
                };
            });
            if let Some(Err(e)) = &self.powerkit.health {
                ui.add(egui::Label::new(RichText::new(e).color(Color32::LIGHT_RED).size(13.0)).wrap());
                ui.add(
                    egui::Label::new(
                        RichText::new("Start it on the PC: systemctl --user start powerkit-hub  (or: powerkit-hub --bind 0.0.0.0 --port 8788). Phone: use the PC's LAN or tailnet address.")
                            .color(sub)
                            .size(13.0),
                    )
                    .wrap(),
                );
            }
        });
        if refresh {
            self.powerkit_refresh();
        }
        ui.add_space(8.0);

        let mut run_idx = None;
        let mut ask_idx = None;
        let mut cancel = false;
        let mut copy = false;

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            // Confirm card for actions that change the machine.
            if let Some(i) = self.powerkit.confirm {
                if let Some(a) = self.powerkit.acts.get(i) {
                    egui::Frame::new().fill(card).stroke(Stroke::new(1.0, Color32::from_rgb(200, 150, 60))).corner_radius(14.0).inner_margin(12.0).show(ui, |ui| {
                        ui.label(RichText::new(format!("Run \"{}\"?", a.label)).strong().size(17.0));
                        ui.add(egui::Label::new(RichText::new(change_note(&a.id).unwrap_or("")).color(sub)).wrap());
                        ui.add(egui::Label::new(RichText::new("It runs on the PC that hosts the hub and can take minutes. Output shows when it finishes.").color(sub).size(13.0)).wrap());
                        ui.horizontal(|ui| {
                            if ui.add_sized([120.0, 46.0], egui::Button::new("Run it")).clicked() {
                                run_idx = Some(i);
                            }
                            if ui.add_sized([120.0, 46.0], egui::Button::new("Cancel")).clicked() {
                                cancel = true;
                            }
                        });
                    });
                    ui.add_space(8.0);
                }
            }

            ui.label(RichText::new("Actions").size(18.0).family(bold()));
            if self.powerkit.acts.is_empty() {
                let t = if loading { "Loading actions..." } else if self.powerkit.acts_loaded { "The hub lists no actions." } else { "No actions: hub not reachable." };
                ui.label(RichText::new(t).color(sub));
            }
            for (i, a) in self.powerkit.acts.iter().enumerate() {
                let changes = change_note(&a.id).is_some();
                let busy_this = self.powerkit.running.as_ref().is_some_and(|r| r.0 == a.id);
                egui::Frame::new().fill(card).stroke(stroke).corner_radius(12.0).inner_margin(10.0).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width((ui.available_width() - 100.0).max(80.0));
                            ui.add(egui::Label::new(RichText::new(&a.label).size(16.0)).wrap());
                            ui.add(egui::Label::new(RichText::new(&a.desc).color(sub).size(13.0)).wrap());
                            if !a.avail {
                                ui.label(RichText::new("not installed on the hub machine").color(Color32::LIGHT_RED).size(12.0));
                            } else if changes {
                                ui.label(RichText::new("changes files: asks first").color(Color32::from_rgb(200, 150, 60)).size(12.0));
                            }
                        });
                        let go = ui.add_enabled_ui(a.avail && !running, |ui| ui.add_sized([88.0, 46.0], egui::Button::new(if busy_this { "Running" } else { "Run" })));
                        if go.inner.clicked() {
                            if changes {
                                ask_idx = Some(i);
                            } else {
                                run_idx = Some(i);
                            }
                        }
                    });
                });
                ui.add_space(4.0);
            }

            // Live state of the running command (the hub returns output when it ends).
            if let Some((_, label, t0)) = &self.powerkit.running {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(format!("Running \"{label}\" ... {}s (output appears when it finishes)", t0.elapsed().as_secs()));
                });
                ui.ctx().request_repaint_after(Duration::from_secs(1));
            }

            if let Some(o) = &self.powerkit.out {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let (t, c) = if o.ok { ("OK", Color32::LIGHT_GREEN) } else { ("FAILED", Color32::LIGHT_RED) };
                    ui.label(RichText::new(format!("{} - {t} after {}s", o.label, o.secs)).color(c).strong());
                    if ui.add_sized([80.0, 40.0], egui::Button::new("Copy")).clicked() {
                        copy = true;
                    }
                });
                egui::Frame::new().fill(if wide { D_BG } else { Color32::BLACK }).corner_radius(10.0).inner_margin(8.0).show(ui, |ui| {
                    egui::ScrollArea::both().max_height(360.0).id_salt("pk_out").show(ui, |ui| {
                        let t = if o.text.trim().is_empty() { "(no output)" } else { o.text.as_str() };
                        ui.add(egui::Label::new(RichText::new(t).monospace().size(12.0)).extend());
                    });
                });
            }

            // Tiny models, from the hub's littlebit probe.
            ui.add_space(10.0);
            ui.label(RichText::new("Tiny models").size(18.0).family(bold()));
            match &self.powerkit.tiny {
                None => {
                    ui.label(RichText::new(if self.powerkit.tiny_rx.is_some() { "Loading..." } else { "Not loaded." }).color(sub));
                }
                Some(Err(e)) => {
                    ui.add(egui::Label::new(RichText::new(format!("Failed: {e}")).color(Color32::LIGHT_RED)).wrap());
                }
                Some(Ok(v)) => {
                    for line in tiny_lines(v) {
                        ui.add(egui::Label::new(RichText::new(line).color(sub).size(14.0)).wrap());
                    }
                }
            }
        });

        if cancel {
            self.powerkit.confirm = None;
        }
        if let Some(i) = ask_idx {
            self.powerkit.confirm = Some(i);
        }
        if let Some(i) = run_idx {
            self.powerkit.confirm = None;
            self.powerkit_run(i);
        }
        if copy {
            if let Some(o) = &self.powerkit.out {
                ui.ctx().copy_text(o.text.clone());
                self.status = "Copied output".into();
            }
        }
    }
}

/// Plain lines for the tiny-model block, real fields only.
fn tiny_lines(v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if v["littlebit"].as_bool() == Some(false) {
        out.push("littlebit is not installed on the hub machine.".to_string());
    }
    let comps = v["compounds"].as_array().cloned().unwrap_or_default();
    if comps.is_empty() {
        out.push("No compound packs.".into());
    }
    for c in &comps {
        out.push(format!(
            "Pack {}: {} skills, {} examples, review: {}",
            c["pack_id"].as_str().unwrap_or("?"),
            c["skill_count"].as_u64().unwrap_or(0),
            c["example_count"].as_u64().unwrap_or(0),
            c["review_status"].as_str().unwrap_or("unknown")
        ));
    }
    out.push(format!(
        "Seats up: {} of {}",
        v["up_count"].as_u64().unwrap_or(0),
        v["count"].as_u64().unwrap_or(0)
    ));
    for e in v["errors"].as_array().cloned().unwrap_or_default() {
        out.push(format!("Error: {}", e.as_str().unwrap_or("?")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hub_action_lines() {
        let body = "knowledge\tBuild knowledge base\tIngest docs\t1\ndoctor\tDoctor\tCheck tools\t0\n\nbad line\n";
        let a = parse_actions(body);
        assert_eq!(a.len(), 2);
        assert_eq!(a[0].id, "knowledge");
        assert!(a[0].avail);
        assert!(!a[1].avail);
    }

    #[test]
    fn hub_default_from_gateway_address() {
        assert_eq!(
            default_hub("https://your-pc.your-tailnet.ts.net"),
            "http://your-pc.your-tailnet.ts.net:8788"
        );
        assert_eq!(
            default_hub("http://127.0.0.1:9120/"),
            "http://127.0.0.1:8788"
        );
        assert_eq!(
            default_hub("http://user@10.0.0.5:9120/x"),
            "http://10.0.0.5:8788"
        );
        assert_eq!(default_hub("http://[::1]:9120"), "http://[::1]:8788");
        assert_eq!(default_hub(""), "http://127.0.0.1:8788");
    }

    #[test]
    fn mutating_actions_need_confirm_and_reads_do_not() {
        for id in [
            "knowledge",
            "consolidate",
            "packs",
            "sync-souls",
            "organize-skills",
            "free-council",
        ] {
            assert!(change_note(id).is_some(), "{id}");
        }
        for id in [
            "usage",
            "doctor",
            "verify-models",
            "tiny-status",
            "council-seats",
            "small-models-report",
        ] {
            assert!(change_note(id).is_none(), "{id}");
        }
    }

    #[test]
    fn tiny_summary_uses_real_fields() {
        let v: Value = serde_json::json!({"littlebit":true,"compounds":[{"pack_id":"p1","skill_count":87,"example_count":20,"review_status":"needs_review"}],"count":0,"up_count":0,"errors":[]});
        let l = tiny_lines(&v);
        assert_eq!(
            l[0],
            "Pack p1: 87 skills, 20 examples, review: needs_review"
        );
        assert_eq!(l[1], "Seats up: 0 of 0");
    }

    #[test]
    fn token_env_file_parses_key() {
        let text = "# hubs\nPOWERKIT_HUB_TOKEN=abc123\nLOBBY_HUB_TOKEN='def456'\n";
        assert_eq!(
            parse_token_env(text, "POWERKIT_HUB_TOKEN").as_deref(),
            Some("abc123")
        );
        assert_eq!(
            parse_token_env(text, "LOBBY_HUB_TOKEN").as_deref(),
            Some("def456")
        );
        assert_eq!(parse_token_env(text, "OTHER"), None);
        assert_eq!(
            parse_token_env("POWERKIT_HUB_TOKEN=\n", "POWERKIT_HUB_TOKEN"),
            None
        );
    }

    #[test]
    fn hub_spawn_sends_powerkit_token_header() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let srv = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap();
            let _ = tx.send(String::from_utf8_lossy(&buf[..n]).to_string());
            let _ =
                s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
        });
        let ctx = egui::Context::default();
        let answer = hub_spawn(
            &ctx,
            &format!("http://{addr}"),
            "s3cret",
            "GET",
            "/api/actions".into(),
            Duration::from_secs(5),
        );
        let _ = answer
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        let req = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        srv.join().unwrap();
        assert!(
            req.to_ascii_lowercase()
                .contains("x-powerkit-token: s3cret"),
            "{req}"
        );
    }
}

// ── Lesson guard ─────────────────────────────────────────────────────────────────────────────
// The gateway runs `hermes-powerkit guard` at startup and session start; the Rust client does
// the same once per process on startup/connect when the binary is installed, so rules, skills
// and plugins an agent made are guaranteed built, deployed and in sync from every Hermes app.
static LESSON_GUARD_STARTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn lesson_guard_binary() -> Option<std::path::PathBuf> {
    if let Ok(p) = std::env::var("HERMES_POWERKIT_BIN") {
        let p = std::path::PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let cand = dir.join("hermes-powerkit");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    let home = home_dir()?;
    for cand in [
        home.join(".local/bin/hermes-powerkit"),
        home.join("projects/hermes-stack/hermes-powerkit/target/release/hermes-powerkit"),
    ] {
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

/// Run `hermes-powerkit guard` once in a background thread if the binary exists. Never blocks.
pub fn run_lesson_guard() {
    if LESSON_GUARD_STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let Some(bin) = lesson_guard_binary() else {
        return;
    };
    std::thread::spawn(move || {
        match std::process::Command::new(&bin)
            .args(["guard", "--json"])
            .output()
        {
            Ok(out) => {
                let text = String::from_utf8_lossy(&out.stdout);
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                    let ok = v.get("ok").and_then(|b| b.as_bool()).unwrap_or(false);
                    let fixed = v
                        .get("fixed")
                        .and_then(|f| f.as_array())
                        .map(|a| a.len())
                        .unwrap_or(0);
                    let remaining = v
                        .get("remaining")
                        .and_then(|f| f.as_array())
                        .map(|a| a.len())
                        .unwrap_or(0);
                    if ok {
                        log::info!("lesson guard: IN SYNC (fixed {fixed})");
                    } else {
                        log::warn!("lesson guard: DRIFT — {remaining} item(s) remain");
                    }
                }
            }
            Err(e) => log::debug!("lesson guard: {e}"),
        }
    });
}
