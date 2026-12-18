//! Messaging screen: platform connections + pairing, and webhook subscriptions.
//! WORKER-OWNED FILE: edit only this file (see WORKERS.md). Everything in the parent module is reachable via `super::*`.
//!
//! Source of truth is the gateway's REST API (hermes_cli/web_routers/messaging.py and ops.py), the same
//! endpoints the official desktop app drives (apps/desktop/src/api/messaging.ts):
//!   GET  /api/messaging/platforms            list + env fields + live state (+ `available` catalog plugins)
//!   PUT  /api/messaging/platforms/<id>       {env, clear_env, enabled}
//!   POST /api/messaging/platforms/<id>/test
//!   POST /api/messaging/catalog/<name>/install
//!   GET  /api/pairing                        {pending, approved}
//!   POST /api/pairing/approve                {platform, request_id | code}
//!   POST /api/pairing/revoke                 {platform, user_id}
//!   GET|POST /api/webhooks, POST /api/webhooks/enable, DELETE /api/webhooks/<name>, PUT /api/webhooks/<name>/enabled
//! Webhook test goes through `cli.exec {argv: ["webhook","test",name]}` (the CLI signs and POSTs the payload).
//! `rest()` in lib.rs only does GET/POST/PATCH, so this file carries its own call with PUT/DELETE.
use super::*;
use std::collections::{HashMap, HashSet};

const AUTO_REFRESH: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, PartialEq, Default)]
enum Tab {
    #[default]
    Platforms,
    Webhooks,
}

#[derive(Clone, Default, Debug, PartialEq)]
struct Field {
    key: String,
    prompt: String,
    description: String,
    required: bool,
    is_set: bool,
    is_password: bool,
    is_list: bool,
    advanced: bool,
    redacted: String,
    value: String,
}

#[derive(Clone, Default, Debug, PartialEq)]
struct Platform {
    id: String,
    name: String,
    description: String,
    docs_url: String,
    enabled: bool,
    configured: bool,
    gateway_running: bool,
    state: String,
    error: String,
    home: String,
    ingress: String,
    relay_fronted: bool,
    fields: Vec<Field>,
}

#[derive(Clone, Default, Debug, PartialEq)]
struct CatalogItem {
    name: String,
    summary: String,
    badge: String,
    blocked: String,
}

#[derive(Clone, Default, Debug, PartialEq)]
struct PairUser {
    platform: String,
    user_id: String,
    user_name: String,
    request_id: String,
    age_min: Option<u64>,
}

#[derive(Clone, Default, Debug, PartialEq)]
struct Hook {
    name: String,
    description: String,
    events: Vec<String>,
    deliver: String,
    deliver_only: bool,
    skills: Vec<String>,
    url: String,
    signature: String,
    secret_set: bool,
    enabled: bool,
}

#[derive(Default)]
struct Form {
    name: String,
    description: String,
    events: String,
    deliver: String,
    chat_id: String,
    prompt: String,
    skills: String,
    signature: usize,
    deliver_only: bool,
}

const SIGNATURES: [&str; 4] = ["generic", "github", "gitlab", "linear"];

enum Confirm {
    Revoke(PairUser),
    DeleteHook(String),
    EnableWebhooks,
    Install(String),
}

/// All state for this screen.
#[derive(Default)]
pub(crate) struct State {
    tab: Tab,
    platforms: Vec<Platform>,
    available: Vec<CatalogItem>,
    gw_cmd: String,
    pending: Vec<PairUser>,
    approved: Vec<PairUser>,
    hooks: Vec<Hook>,
    hooks_on: bool,
    hooks_base: String,
    sel: Option<String>,
    buf: HashMap<String, String>,
    orig: HashMap<String, String>,
    clear: HashSet<String>,
    reinit: bool,
    filter: String,
    code: String,
    plat_rx: Option<Answer>,
    pair_rx: Option<Answer>,
    /// Older gateways have no /api/pairing: stop asking and show no rows instead of a red banner.
    pair_off: bool,
    hooks_rx: Option<Answer>,
    act_rx: Option<(String, Answer)>,
    create_rx: Option<Answer>,
    cli_rx: Option<Answer>,
    confirm: Option<Confirm>,
    form: Form,
    /// (url, secret) of a webhook just created: the secret is shown once.
    created: Option<(String, String, String)>,
    note: String,
    last: Option<std::time::Instant>,
}

// ---------- pure helpers (unit tested) ----------

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

fn str_list(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

fn parse_platforms(v: &Value) -> (Vec<Platform>, Vec<CatalogItem>, String) {
    let list = v["platforms"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|p| Platform {
                    id: s(&p["id"]),
                    name: s(&p["name"]),
                    description: s(&p["description"]),
                    docs_url: s(&p["docs_url"]),
                    enabled: p["enabled"].as_bool().unwrap_or(false),
                    configured: p["configured"].as_bool().unwrap_or(false),
                    gateway_running: p["gateway_running"].as_bool().unwrap_or(false),
                    state: s(&p["state"]),
                    error: s(&p["error_message"]),
                    home: {
                        let h = &p["home_channel"];
                        if h.is_object() {
                            format!("{} ({})", s(&h["name"]), s(&h["chat_id"]))
                        } else {
                            String::new()
                        }
                    },
                    ingress: s(&p["ingress_url"]),
                    relay_fronted: p["relay_fronted"].as_bool().unwrap_or(false),
                    fields: p["env_vars"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .map(|f| Field {
                                    key: s(&f["key"]),
                                    prompt: s(&f["prompt"]),
                                    description: s(&f["description"]),
                                    required: f["required"].as_bool().unwrap_or(false),
                                    is_set: f["is_set"].as_bool().unwrap_or(false),
                                    is_password: f["is_password"].as_bool().unwrap_or(false),
                                    is_list: f["is_list"].as_bool().unwrap_or(false),
                                    advanced: f["advanced"].as_bool().unwrap_or(false),
                                    redacted: s(&f["redacted_value"]),
                                    value: s(&f["value"]),
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                })
                .filter(|p| !p.id.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let avail = v["available"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|c| CatalogItem {
                    name: s(&c["name"]),
                    summary: s(&c["summary"]),
                    badge: s(&c["badge"]),
                    blocked: if c["blocked"].as_bool().unwrap_or(false) {
                        s(&c["blocked_reason"])
                    } else {
                        String::new()
                    },
                })
                .filter(|c| !c.name.is_empty())
                .collect()
        })
        .unwrap_or_default();
    (list, avail, s(&v["gateway_start_command"]))
}

fn parse_pairing(v: &Value) -> (Vec<PairUser>, Vec<PairUser>) {
    let rows = |k: &str| -> Vec<PairUser> {
        v[k].as_array()
            .map(|a| {
                a.iter()
                    .map(|u| PairUser {
                        platform: s(&u["platform"]),
                        user_id: s(&u["user_id"]),
                        user_name: s(&u["user_name"]),
                        request_id: s(&u["request_id"]),
                        age_min: u["age_minutes"].as_u64(),
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    (rows("pending"), rows("approved"))
}

fn parse_hooks(v: &Value) -> (bool, String, Vec<Hook>) {
    let hooks = v["subscriptions"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|h| Hook {
                    name: s(&h["name"]),
                    description: s(&h["description"]),
                    events: str_list(&h["events"]),
                    deliver: s(&h["deliver"]),
                    deliver_only: h["deliver_only"].as_bool().unwrap_or(false),
                    skills: str_list(&h["skills"]),
                    url: s(&h["url"]),
                    signature: s(&h["signature"]),
                    secret_set: h["secret_set"].as_bool().unwrap_or(false),
                    enabled: h["enabled"].as_bool().unwrap_or(true),
                })
                .collect()
        })
        .unwrap_or_default();
    (
        v["enabled"].as_bool().unwrap_or(false),
        s(&v["base_url"]),
        hooks,
    )
}

fn user_label(u: &PairUser) -> String {
    if u.user_name.is_empty() {
        u.user_id.clone()
    } else {
        format!("{} ({})", u.user_name, u.user_id)
    }
}

/// Short status word + colour for a platform row.
fn status_of(p: &Platform) -> (&'static str, Color32) {
    if !p.enabled {
        ("Off", MUTED)
    } else if !p.configured {
        ("Needs setup", Color32::from_rgb(230, 170, 60))
    } else if !p.gateway_running {
        ("Gateway stopped", Color32::from_rgb(230, 170, 60))
    } else if p.state == "connected" {
        ("Connected", Color32::from_rgb(90, 200, 120))
    } else if !p.error.is_empty() || p.state == "fatal" || p.state == "unavailable" {
        ("Error", Color32::LIGHT_RED)
    } else {
        ("Not connected", Color32::from_rgb(230, 170, 60))
    }
}

/// Connected first, then enabled, then configured, then the rest by name.
fn sort_platforms(v: &mut [Platform]) {
    v.sort_by_key(|p| {
        (
            std::cmp::Reverse(p.state == "connected"),
            std::cmp::Reverse(p.enabled),
            std::cmp::Reverse(p.configured),
            p.name.to_lowercase(),
        )
    });
}

fn csv(text: &str) -> Vec<String> {
    text.split(',')
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
        .collect()
}

/// Body for PUT /api/messaging/platforms/<id>. The server skips empty values and rejects a redacted
/// preview, so: secrets are sent only when typed; a plain field changed to empty goes to clear_env.
fn platform_update(
    fields: &[Field],
    buf: &HashMap<String, String>,
    orig: &HashMap<String, String>,
    clear: &HashSet<String>,
    enabled: Option<bool>,
) -> Result<Value, String> {
    // List fields are stored as one comma-separated value; an added-but-empty allowlist row must not
    // look like an edit, so both sides are normalized before comparing.
    let norm = |f: &Field, text: &str| {
        if f.is_list {
            csv(text).join(",")
        } else {
            text.trim().to_string()
        }
    };
    let mut env = serde_json::Map::new();
    let mut clear_env: Vec<String> = Vec::new();
    for f in fields {
        let now = norm(f, buf.get(&f.key).map(String::as_str).unwrap_or(""));
        if now.contains("«redacted:") {
            return Err(format!(
                "{}: that is a masked preview, type the real value",
                f.key
            ));
        }
        if clear.contains(&f.key) && f.is_set {
            clear_env.push(f.key.clone());
        } else if f.is_password {
            if !now.is_empty() {
                env.insert(f.key.clone(), json!(now));
            }
        } else if now != norm(f, orig.get(&f.key).map(String::as_str).unwrap_or("")) {
            if now.is_empty() {
                if f.is_set {
                    clear_env.push(f.key.clone());
                }
            } else {
                env.insert(f.key.clone(), json!(now));
            }
        }
    }
    let mut body = json!({"env": env, "clear_env": clear_env});
    if let Some(e) = enabled {
        body["enabled"] = json!(e);
    }
    Ok(body)
}

/// Body for POST /api/webhooks; mirrors the server's own validation so the error shows before the round trip.
fn hook_payload(f: &Form) -> Result<Value, String> {
    let name = f.name.trim().to_lowercase().replace(' ', "-");
    let ok = name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !ok {
        return Err(
            "Name: use lowercase letters, digits, - and _ (start with a letter or digit)".into(),
        );
    }
    let deliver = if f.deliver.trim().is_empty() {
        "log".to_string()
    } else {
        f.deliver.trim().to_string()
    };
    if f.deliver_only && deliver == "log" {
        return Err("Direct delivery needs a real target (telegram, discord, ...), not log".into());
    }
    let mut b = json!({
        "name": name,
        "events": csv(&f.events),
        "skills": csv(&f.skills),
        "deliver": deliver,
        "deliver_only": f.deliver_only,
        "signature": SIGNATURES[f.signature.min(3)],
    });
    for (k, v) in [
        ("description", &f.description),
        ("prompt", &f.prompt),
        ("deliver_chat_id", &f.chat_id),
    ] {
        if !v.trim().is_empty() {
            b[k] = json!(v.trim());
        }
    }
    Ok(b)
}

/// One REST call with any verb. Auth header is the same one lib.rs's `rest_call` sends.
fn mrest(
    base: &str,
    token: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
    secs: u64,
) -> Result<Value, String> {
    const H: &str = "X-Hermes-Session-Token";
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(secs)))
        .http_status_as_error(false)
        .build()
        .into();
    let url = format!("{}{path}", base.trim().trim_end_matches('/'));
    let resp = match (method, body) {
        ("GET", _) => agent.get(&url).header(H, token).call(),
        ("DELETE", _) => agent.delete(&url).header(H, token).call(),
        ("POST", Some(b)) => agent.post(&url).header(H, token).send_json(&b),
        ("POST", None) => agent.post(&url).header(H, token).send_empty(),
        ("PUT", Some(b)) => agent.put(&url).header(H, token).send_json(&b),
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

fn intro(id: &str) -> &'static str {
    match id {
        "telegram" => "Create a bot with @BotFather (/newbot) and paste its token. Get your numeric user ID from @userinfobot.",
        "discord" => "Create an application in the Discord Developer Portal, add a Bot, copy its token and invite it to your server.",
        "slack" => "Create a Slack app with Socket Mode, install it to the workspace, then paste the bot token and the app-level token.",
        "signal" => "Run a signal-cli REST bridge that Hermes can reach, then enter its URL and the registered number.",
        "whatsapp" => "Needs the WhatsApp bridge and a QR scan in a terminal on the PC (hermes gateway setup).",
        "email" => "Use a dedicated mailbox; for Gmail create an app password.",
        "sms" => "Needs a Twilio Account SID, Auth Token and a number that can send SMS.",
        "webhook" => "Receives HTTP posts from other tools. Subscriptions live on the Webhooks tab.",
        _ => "",
    }
}

// ---------- screen ----------

enum Act {
    Refresh,
    Select(Option<String>),
    Save,
    Toggle(bool),
    Test,
    Approve(PairUser),
    ApproveCode,
    Ask(Confirm),
    Cancel,
    Go,
    HookToggle(String, bool),
    HookTest(String),
    HookCreate,
    HookDismiss,
}

impl HermesApp {
    /// Called each time the user navigates to this screen: kick off loads here.
    pub(crate) fn messaging_open(&mut self) {
        self.mg_refresh();
    }

    fn mg_ready(&self) -> bool {
        !self.settings.base_url.trim().is_empty() && !self.settings.token.trim().is_empty()
    }

    fn mg_call(
        &self,
        method: &'static str,
        path: String,
        body: Option<Value>,
        secs: u64,
    ) -> Answer {
        let (tx, rx) = channel();
        let (base, token, ctx) = (
            self.settings.base_url.clone(),
            self.settings.token.trim().to_string(),
            self.ctx.clone(),
        );
        std::thread::spawn(move || {
            let _ = tx.send(mrest(&base, &token, method, &path, body, secs));
            ctx.request_repaint();
        });
        rx
    }

    fn mg_refresh(&mut self) {
        if !self.mg_ready() {
            return;
        }
        self.messaging.last = Some(std::time::Instant::now());
        self.messaging.plat_rx =
            Some(self.mg_call("GET", "/api/messaging/platforms".into(), None, 30));
        if !self.messaging.pair_off {
            self.messaging.pair_rx = Some(self.mg_call("GET", "/api/pairing".into(), None, 30));
        }
        self.messaging.hooks_rx = Some(self.mg_call("GET", "/api/webhooks".into(), None, 30));
    }

    fn mg_act(
        &mut self,
        label: &str,
        method: &'static str,
        path: String,
        body: Option<Value>,
        secs: u64,
    ) {
        self.messaging.note = String::new();
        self.messaging.act_rx = Some((label.to_string(), self.mg_call(method, path, body, secs)));
    }

    fn mg_select(&mut self, id: Option<String>) {
        let m = &mut self.messaging;
        m.buf.clear();
        m.orig.clear();
        m.clear.clear();
        m.code.clear();
        if let Some(p) = id
            .as_ref()
            .and_then(|i| m.platforms.iter().find(|p| &p.id == i))
        {
            for f in &p.fields {
                let v = if f.is_password {
                    String::new()
                } else {
                    f.value.clone()
                };
                m.buf.insert(f.key.clone(), v.clone());
                m.orig.insert(f.key.clone(), v);
            }
        }
        m.sel = id;
    }

    fn mg_poll(&mut self) {
        if let Some(rx) = &self.messaging.plat_rx {
            if let Ok(r) = rx.try_recv() {
                self.messaging.plat_rx = None;
                match r {
                    Ok(v) => {
                        let (mut list, avail, cmd) = parse_platforms(&v);
                        sort_platforms(&mut list);
                        self.messaging.platforms = list;
                        self.messaging.available = avail;
                        self.messaging.gw_cmd = cmd;
                        if self.messaging.reinit {
                            self.messaging.reinit = false;
                            let sel = self.messaging.sel.clone();
                            self.mg_select(sel);
                        }
                    }
                    Err(e) => self.messaging.note = format!("Failed: platforms: {e}"),
                }
            }
        }
        if let Some(rx) = &self.messaging.pair_rx {
            if let Ok(r) = rx.try_recv() {
                self.messaging.pair_rx = None;
                match r {
                    Ok(v) => (self.messaging.pending, self.messaging.approved) = parse_pairing(&v),
                    Err(e) if e.contains("HTTP 404") => {
                        self.messaging.pair_off = true;
                        self.messaging.pending.clear();
                        self.messaging.approved.clear();
                    }
                    Err(e) => self.messaging.note = format!("Failed: pairing: {e}"),
                }
            }
        }
        if let Some(rx) = &self.messaging.hooks_rx {
            if let Ok(r) = rx.try_recv() {
                self.messaging.hooks_rx = None;
                match r {
                    Ok(v) => {
                        (
                            self.messaging.hooks_on,
                            self.messaging.hooks_base,
                            self.messaging.hooks,
                        ) = parse_hooks(&v)
                    }
                    Err(e) => self.messaging.note = format!("Failed: webhooks: {e}"),
                }
            }
        }
        if let Some(rx) = &self.messaging.create_rx {
            if let Ok(r) = rx.try_recv() {
                self.messaging.create_rx = None;
                match r {
                    Ok(v) => {
                        self.messaging.created =
                            Some((s(&v["name"]), s(&v["url"]), s(&v["secret"])));
                        self.messaging.form = Form::default();
                        self.messaging.note = format!("Created webhook {}", s(&v["name"]));
                        self.mg_refresh();
                    }
                    Err(e) => self.messaging.note = format!("Failed: create webhook: {e}"),
                }
            }
        }
        if let Some(rx) = &self.messaging.cli_rx {
            if let Ok(r) = rx.try_recv() {
                self.messaging.cli_rx = None;
                self.messaging.note = match r {
                    Ok(v) if v["blocked"].as_bool() == Some(true) => {
                        format!("Failed: blocked: {}", s(&v["hint"]))
                    }
                    Ok(v) => {
                        let out = s(&v["output"]);
                        let out = out.trim();
                        if v["code"].as_i64() == Some(0) {
                            format!("Webhook test: {out}")
                        } else {
                            format!("Failed: webhook test (exit {}): {out}", v["code"])
                        }
                    }
                    Err(e) => format!("Failed: webhook test: {e}"),
                };
            }
        }
        let done = self
            .messaging
            .act_rx
            .as_ref()
            .and_then(|(l, rx)| rx.try_recv().ok().map(|r| (l.clone(), r)));
        if let Some((label, r)) = done {
            self.messaging.act_rx = None;
            match r {
                Ok(v) => self.mg_done(&label, &v),
                Err(e) => self.messaging.note = format!("Failed: {label}: {e}"),
            }
        }
    }

    fn mg_done(&mut self, label: &str, v: &Value) {
        let restart = if self.messaging.gw_cmd.is_empty() {
            "Restart the gateway to apply it.".to_string()
        } else {
            format!(
                "Restart the gateway to apply it ({}).",
                self.messaging.gw_cmd
            )
        };
        let mut refresh = true;
        self.messaging.note = match label {
            "save" => {
                self.messaging.reinit = true;
                let live = &v["live"];
                if v["hot_served"].as_bool() == Some(true)
                    || live["applied"].as_bool() == Some(true)
                {
                    format!(
                        "Saved. Live now (state: {}).",
                        if s(&live["state"]).is_empty() {
                            "ok".into()
                        } else {
                            s(&live["state"])
                        }
                    )
                } else {
                    format!("Saved. {restart}. {}", s(&live["detail"]))
                }
            }
            "toggle" => {
                let live = &v["live"];
                if live["applied"].as_bool() == Some(true) {
                    "Updated. Live now.".into()
                } else {
                    format!("Updated. {restart}. {}", s(&live["detail"]))
                }
            }
            "test" => {
                let msg = s(&v["message"]);
                if v["ok"].as_bool() == Some(true) {
                    msg
                } else {
                    format!("Failed: {msg}")
                }
            }
            "approve" | "approve code" => {
                self.messaging.code.clear();
                format!(
                    "Approved {}",
                    user_label(&PairUser {
                        user_id: s(&v["user"]["user_id"]),
                        user_name: s(&v["user"]["user_name"]),
                        ..Default::default()
                    })
                )
            }
            "revoke" => "Access revoked.".into(),
            "install" => {
                if v["ok"].as_bool() == Some(true) {
                    "Installed. Open it from the list.".into()
                } else {
                    format!(
                        "Failed: install: {} {}",
                        s(&v["error"]),
                        s(&v["install_command"])
                    )
                }
            }
            "hook toggle" => format!(
                "Webhook {} is now {}",
                s(&v["name"]),
                if v["enabled"].as_bool() == Some(true) {
                    "on"
                } else {
                    "off"
                }
            ),
            "hook delete" => "Webhook deleted.".into(),
            "hook enable" => {
                if v["needs_restart"].as_bool() == Some(true) {
                    format!("Webhook platform enabled. {restart}.")
                } else {
                    "Webhook platform enabled; the gateway restart was started.".into()
                }
            }
            _ => {
                refresh = false;
                String::new()
            }
        };
        if refresh {
            self.mg_refresh();
        }
    }

    fn mg_btn(&self, ui: &mut egui::Ui, text: &str) -> egui::Response {
        ui.add(
            egui::Button::new(text).min_size(egui::vec2(0.0, if self.wide { 28.0 } else { 44.0 })),
        )
    }

    fn mg_apply(&mut self, a: Act) {
        match a {
            Act::Refresh => {
                self.messaging.pair_off = false;
                self.mg_refresh();
            }
            Act::Select(id) => self.mg_select(id),
            Act::Cancel => self.messaging.confirm = None,
            Act::Ask(c) => self.messaging.confirm = Some(c),
            Act::Save | Act::Toggle(_) | Act::Test => {
                let Some(p) = self
                    .messaging
                    .sel
                    .as_ref()
                    .and_then(|i| self.messaging.platforms.iter().find(|p| &p.id == i))
                    .cloned()
                else {
                    return;
                };
                let base = format!("/api/messaging/platforms/{}", p.id);
                match a {
                    Act::Save => match platform_update(
                        &p.fields,
                        &self.messaging.buf,
                        &self.messaging.orig,
                        &self.messaging.clear,
                        None,
                    ) {
                        Ok(b) => self.mg_act("save", "PUT", base, Some(b), 60),
                        Err(e) => self.messaging.note = format!("Failed: {e}"),
                    },
                    Act::Toggle(on) => {
                        self.mg_act("toggle", "PUT", base, Some(json!({"enabled": on})), 60)
                    }
                    _ => self.mg_act("test", "POST", format!("{base}/test"), None, 60),
                }
            }
            Act::Approve(u) => {
                if u.request_id.is_empty() {
                    self.messaging.note =
                        "Failed: this older request has no id; approve with its code".into();
                } else {
                    self.mg_act(
                        "approve",
                        "POST",
                        "/api/pairing/approve".into(),
                        Some(json!({"platform": u.platform, "request_id": u.request_id})),
                        30,
                    );
                }
            }
            Act::ApproveCode => {
                let (Some(id), code) = (
                    self.messaging.sel.clone(),
                    self.messaging.code.trim().to_string(),
                ) else {
                    return;
                };
                if code.is_empty() {
                    self.messaging.note = "Failed: type the pairing code first".into();
                } else {
                    self.mg_act(
                        "approve code",
                        "POST",
                        "/api/pairing/approve".into(),
                        Some(json!({"platform": id, "code": code})),
                        30,
                    );
                }
            }
            Act::Go => match self.messaging.confirm.take() {
                Some(Confirm::Revoke(u)) => self.mg_act(
                    "revoke",
                    "POST",
                    "/api/pairing/revoke".into(),
                    Some(json!({"platform": u.platform, "user_id": u.user_id})),
                    30,
                ),
                Some(Confirm::DeleteHook(n)) => self.mg_act(
                    "hook delete",
                    "DELETE",
                    format!("/api/webhooks/{n}"),
                    None,
                    30,
                ),
                Some(Confirm::EnableWebhooks) => self.mg_act(
                    "hook enable",
                    "POST",
                    "/api/webhooks/enable".into(),
                    None,
                    60,
                ),
                Some(Confirm::Install(n)) => self.mg_act(
                    "install",
                    "POST",
                    format!("/api/messaging/catalog/{n}/install"),
                    Some(json!({})),
                    300,
                ),
                None => {}
            },
            Act::HookToggle(n, on) => self.mg_act(
                "hook toggle",
                "PUT",
                format!("/api/webhooks/{n}/enabled"),
                Some(json!({"enabled": on})),
                30,
            ),
            Act::HookTest(n) => {
                if let Some(c) = &self.client {
                    self.messaging.note = format!("Testing {n}...");
                    self.messaging.cli_rx = Some(c.call(
                        "cli.exec",
                        json!({"argv": ["webhook", "test", n], "timeout": 60}),
                    ));
                } else {
                    self.messaging.note = "Failed: not connected to the gateway (needed to run `hermes webhook test`)".into();
                }
            }
            Act::HookCreate => match hook_payload(&self.messaging.form) {
                Ok(b) => {
                    self.messaging.note = String::new();
                    self.messaging.create_rx =
                        Some(self.mg_call("POST", "/api/webhooks".into(), Some(b), 30));
                }
                Err(e) => self.messaging.note = format!("Failed: {e}"),
            },
            Act::HookDismiss => self.messaging.created = None,
        }
    }

    pub(crate) fn messaging_ui(&mut self, ui: &mut egui::Ui) {
        if self.header(ui, "Messaging") {
            return;
        }
        self.mg_poll();
        if !self.mg_ready() {
            ui.label(
                RichText::new("Not connected. Set the address and token in Settings first.")
                    .color(MUTED),
            );
            return;
        }
        // Pairing requests arrive from outside: keep the lists fresh while the screen is open.
        let idle = self.messaging.plat_rx.is_none()
            && self.messaging.pair_rx.is_none()
            && self.messaging.hooks_rx.is_none()
            && self.messaging.act_rx.is_none();
        match self.messaging.last {
            Some(t) if t.elapsed() >= AUTO_REFRESH && idle => self.mg_refresh(),
            None => self.mg_refresh(),
            _ => {}
        }
        ui.ctx().request_repaint_after(AUTO_REFRESH);

        let mut acts: Vec<Act> = Vec::new();
        let busy = self.messaging.act_rx.is_some()
            || self.messaging.create_rx.is_some()
            || self.messaging.cli_rx.is_some()
            || self.messaging.plat_rx.is_some();
        ui.horizontal(|ui| {
            let mut tab = self.messaging.tab;
            ui.selectable_value(&mut tab, Tab::Platforms, "Messaging");
            ui.selectable_value(&mut tab, Tab::Webhooks, "Webhooks");
            self.messaging.tab = tab;
            if self.mg_btn(ui, "Refresh").clicked() {
                acts.push(Act::Refresh);
            }
            if busy {
                ui.spinner();
            }
        });
        if !self.messaging.note.is_empty() {
            let c = if self.messaging.note.starts_with("Failed") {
                Color32::LIGHT_RED
            } else {
                MUTED
            };
            ui.label(RichText::new(self.messaging.note.clone()).color(c));
        }
        self.mg_confirm_ui(ui, &mut acts);
        ui.separator();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| match self.messaging.tab {
                Tab::Platforms => self.mg_platforms_ui(ui, &mut acts),
                Tab::Webhooks => self.mg_hooks_ui(ui, &mut acts),
            });
        for a in acts {
            self.mg_apply(a);
        }
    }

    fn mg_confirm_ui(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        let text = match &self.messaging.confirm {
            Some(Confirm::Revoke(u)) => format!("Revoke access for {} on {}? They will have to pair again.", user_label(u), u.platform),
            Some(Confirm::DeleteHook(n)) => format!("Delete webhook '{n}'? Senders using its URL will start failing."),
            Some(Confirm::EnableWebhooks) => "Enable the webhook platform? This changes config and tries to restart the gateway.".to_string(),
            Some(Confirm::Install(n)) => format!("Install the '{n}' platform plugin? It clones the plugin and installs its dependencies (can take minutes)."),
            None => return,
        };
        egui::Frame::new()
            .fill(CARD)
            .corner_radius(14)
            .inner_margin(12)
            .show(ui, |ui| {
                ui.label(text);
                ui.horizontal(|ui| {
                    if self.mg_btn(ui, "Confirm").clicked() {
                        acts.push(Act::Go);
                    }
                    if self.mg_btn(ui, "Cancel").clicked() {
                        acts.push(Act::Cancel);
                    }
                });
            });
    }

    fn mg_platforms_ui(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        if self.messaging.platforms.is_empty() {
            let t = if self.messaging.plat_rx.is_some() {
                "Loading platforms..."
            } else {
                "No platform data from the gateway yet."
            };
            ui.label(RichText::new(t).color(MUTED));
            return;
        }
        let connected = self
            .messaging
            .platforms
            .iter()
            .filter(|p| p.state == "connected")
            .count();
        let running = self.messaging.platforms.iter().any(|p| p.gateway_running);
        ui.label(
            RichText::new(format!(
                "{} platforms, {connected} connected, {} pairing request(s) waiting. Gateway: {}.",
                self.messaging.platforms.len(),
                self.messaging.pending.len(),
                if running { "running" } else { "not running" }
            ))
            .color(MUTED),
        );
        let has_sel = self.messaging.sel.is_some();
        if self.wide {
            ui.columns(2, |c| {
                self.mg_list_ui(&mut c[0], acts);
                if has_sel {
                    self.mg_detail_ui(&mut c[1], acts);
                } else {
                    c[1].label(RichText::new("Pick a platform to set it up.").color(MUTED));
                }
            });
        } else if has_sel {
            self.mg_detail_ui(ui, acts);
        } else {
            self.mg_list_ui(ui, acts);
        }
    }

    fn mg_list_ui(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        ui.add(
            egui::TextEdit::singleline(&mut self.messaging.filter)
                .hint_text("Filter platforms")
                .desired_width(f32::INFINITY),
        );
        let q = self.messaging.filter.trim().to_lowercase();
        let rows: Vec<(String, String, String, String)> = self
            .messaging
            .platforms
            .iter()
            .filter(|p| q.is_empty() || p.name.to_lowercase().contains(&q) || p.id.contains(&q))
            .map(|p| {
                let n = self
                    .messaging
                    .pending
                    .iter()
                    .filter(|u| u.platform == p.id)
                    .count();
                let sub = if n > 0 {
                    format!("{} - {n} waiting", status_of(p).0)
                } else {
                    status_of(p).0.to_string()
                };
                (
                    p.id.clone(),
                    p.name.clone(),
                    sub,
                    if n > 0 { n.to_string() } else { String::new() },
                )
            })
            .collect();
        if rows.is_empty() {
            ui.label(RichText::new("No platform matches.").color(MUTED));
        }
        for (id, name, sub, right) in rows {
            let selected = self.messaging.sel.as_deref() == Some(id.as_str());
            if list_row(ui, &name, &sub, &right, Some(&name), 0.0).clicked() {
                acts.push(Act::Select(if selected { None } else { Some(id) }));
            }
        }
        if !self.messaging.available.is_empty() {
            ui.add_space(10.0);
            ui.label(
                RichText::new("More platforms (plugins)")
                    .family(bold())
                    .size(18.0),
            );
            for c in self.messaging.available.clone() {
                egui::Frame::new()
                    .fill(CARD)
                    .corner_radius(14)
                    .inner_margin(12)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&c.name).strong());
                            if !c.badge.is_empty() {
                                ui.label(RichText::new(&c.badge).color(MUTED));
                            }
                        });
                        let sum: String = c.summary.chars().take(160).collect();
                        ui.label(RichText::new(sum).color(MUTED).size(13.0));
                        if !c.blocked.is_empty() {
                            ui.label(
                                RichText::new(format!("Blocked: {}", c.blocked))
                                    .color(Color32::LIGHT_RED),
                            );
                        } else if self.mg_btn(ui, "Install").clicked() {
                            acts.push(Act::Ask(Confirm::Install(c.name.clone())));
                        }
                    });
            }
        }
    }

    fn mg_detail_ui(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        let Some(p) = self
            .messaging
            .sel
            .as_ref()
            .and_then(|i| self.messaging.platforms.iter().find(|p| &p.id == i))
            .cloned()
        else {
            acts.push(Act::Select(None));
            return;
        };
        if !self.wide && self.mg_btn(ui, "< Platforms").clicked() {
            acts.push(Act::Select(None));
        }
        let (word, color) = status_of(&p);
        ui.horizontal(|ui| {
            ui.label(RichText::new(&p.name).family(bold()).size(26.0));
            ui.label(RichText::new(word).color(color));
        });
        let about = if intro(&p.id).is_empty() {
            p.description.as_str()
        } else {
            intro(&p.id)
        };
        if !about.is_empty() {
            ui.label(RichText::new(about).color(MUTED));
        }
        if !p.error.is_empty() {
            ui.label(RichText::new(&p.error).color(Color32::LIGHT_RED));
        }
        if p.relay_fronted {
            ui.label(
                RichText::new(
                    "A team relay carries this platform: link your chat account from the portal.",
                )
                .color(MUTED),
            );
        }
        if !p.home.is_empty() {
            ui.label(RichText::new(format!("Home channel: {}", p.home)).color(MUTED));
        }
        if !p.ingress.is_empty() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("Ingress: {}", p.ingress)).color(MUTED));
                if ui.small_button("Copy").clicked() {
                    ui.ctx().copy_text(p.ingress.clone());
                }
            });
        }
        if !p.docs_url.is_empty()
            && self.mg_btn(ui, "Open setup docs").clicked()
            && !android::open_url(&p.docs_url)
        {
            ui.ctx()
                .open_url(egui::OpenUrl::new_tab(p.docs_url.clone()));
        }
        ui.add_space(6.0);
        let on = p.enabled;
        ui.horizontal_wrapped(|ui| {
            if self
                .mg_btn(ui, if on { "Turn off" } else { "Turn on" })
                .clicked()
            {
                acts.push(Act::Toggle(!on));
            }
            if self.mg_btn(ui, "Test").clicked() {
                acts.push(Act::Test);
            }
        });
        ui.add_space(6.0);
        ui.label(RichText::new("Settings").family(bold()).size(18.0));
        let btn = if self.wide { 28.0 } else { 44.0 };
        let field_ui = |ui: &mut egui::Ui, f: &Field, this: &mut State| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(if f.prompt.is_empty() {
                        &f.key
                    } else {
                        &f.prompt
                    })
                    .strong(),
                );
                if f.required {
                    ui.label(
                        RichText::new("required")
                            .color(Color32::from_rgb(230, 170, 60))
                            .size(12.0),
                    );
                }
                if f.is_list {
                    ui.label(RichText::new("allowlist").color(MUTED).size(12.0));
                }
            });
            if !f.description.is_empty() {
                ui.label(RichText::new(&f.description).color(MUTED).size(12.5));
            }
            if f.is_list {
                // One box per entry (official allowlist-field): stored back as comma-separated.
                let b = this.buf.entry(f.key.clone()).or_default();
                let mut rows: Vec<String> = if b.trim().is_empty() {
                    vec![String::new()]
                } else {
                    b.split(',').map(|x| x.trim().to_string()).collect()
                };
                let mut changed = false;
                let mut remove: Option<usize> = None;
                for (i, row) in rows.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        let w = (ui.available_width() - btn - 8.0).max(80.0);
                        if ui
                            .add(
                                egui::TextEdit::singleline(row)
                                    .hint_text("user id / number")
                                    .desired_width(w),
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        if ui
                            .add(egui::Button::new("Remove").min_size(egui::vec2(btn + 24.0, btn)))
                            .clicked()
                        {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    rows.remove(i);
                    changed = true;
                }
                if ui
                    .add(egui::Button::new("+ Add").min_size(egui::vec2(0.0, btn)))
                    .clicked()
                {
                    rows.push(String::new());
                    changed = true;
                }
                if changed {
                    *b = rows.iter().map(|x| x.trim()).collect::<Vec<_>>().join(",");
                }
            } else {
                let hint = if f.is_password && f.is_set {
                    format!("saved: {} (type to replace)", f.redacted)
                } else {
                    String::new()
                };
                let b = this.buf.entry(f.key.clone()).or_default();
                ui.add(
                    egui::TextEdit::singleline(b)
                        .password(f.is_password)
                        .hint_text(hint)
                        .desired_width(f32::INFINITY),
                );
            }
            if f.is_set {
                let mut c = this.clear.contains(&f.key);
                if ui.checkbox(&mut c, "Remove saved value").changed() {
                    if c {
                        this.clear.insert(f.key.clone());
                    } else {
                        this.clear.remove(&f.key);
                    }
                }
            }
        };
        let (basic, adv): (Vec<&Field>, Vec<&Field>) = p.fields.iter().partition(|f| !f.advanced);
        if basic.is_empty() && adv.is_empty() {
            ui.label(RichText::new("This platform has no settings.").color(MUTED));
        }
        for f in basic {
            field_ui(ui, f, &mut self.messaging);
        }
        if !adv.is_empty() {
            ui.collapsing("Advanced", |ui| {
                for f in adv {
                    field_ui(ui, f, &mut self.messaging);
                }
            });
        }
        ui.add_space(6.0);
        if self.mg_btn(ui, "Save settings").clicked() {
            acts.push(Act::Save);
        }
        if self.messaging.gw_cmd.is_empty() {
            ui.label(
                RichText::new("Saving applies live when the gateway can; otherwise restart it.")
                    .color(MUTED)
                    .size(12.0),
            );
        } else {
            ui.label(
                RichText::new(format!(
                    "Saving applies live when the gateway can. Otherwise run: {}",
                    self.messaging.gw_cmd
                ))
                .color(MUTED)
                .size(12.0),
            );
        }

        // Pairing: unknown people who DM the bot get a code and wait here for approval.
        ui.add_space(12.0);
        ui.label(
            RichText::new("Who can message the bot")
                .family(bold())
                .size(18.0),
        );
        if self.messaging.pair_off {
            ui.label(
                RichText::new(
                    "This gateway has no pairing endpoint; manage access with the allowlist above.",
                )
                .color(MUTED),
            );
            return;
        }
        let pend: Vec<PairUser> = self
            .messaging
            .pending
            .iter()
            .filter(|u| u.platform == p.id)
            .cloned()
            .collect();
        let appr: Vec<PairUser> = self
            .messaging
            .approved
            .iter()
            .filter(|u| u.platform == p.id)
            .cloned()
            .collect();
        if pend.is_empty() && appr.is_empty() {
            ui.label(RichText::new("No pairing requests and no approved users.").color(MUTED));
        }
        for u in pend {
            egui::Frame::new()
                .fill(CARD)
                .corner_radius(14)
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.label(RichText::new(user_label(&u)).strong());
                    let age = u
                        .age_min
                        .map(|m| format!("waiting {m} min"))
                        .unwrap_or_else(|| "waiting".into());
                    ui.label(RichText::new(age).color(MUTED));
                    if u.request_id.is_empty() {
                        ui.label(
                            RichText::new(
                                "No request id on this older entry; approve it with its code.",
                            )
                            .color(MUTED)
                            .size(12.0),
                        );
                    } else if self.mg_btn(ui, "Approve").clicked() {
                        acts.push(Act::Approve(u.clone()));
                    }
                });
        }
        for u in appr {
            ui.horizontal(|ui| {
                ui.label(format!("{} (approved)", user_label(&u)));
                if self.mg_btn(ui, "Revoke").clicked() {
                    acts.push(Act::Ask(Confirm::Revoke(u.clone())));
                }
            });
        }
        ui.add_space(4.0);
        ui.label(
            RichText::new("Approve by code (the code the person got from the bot)")
                .color(MUTED)
                .size(12.5),
        );
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.messaging.code)
                    .hint_text("CODE")
                    .desired_width(160.0),
            );
            if self.mg_btn(ui, "Approve").clicked() {
                acts.push(Act::ApproveCode);
            }
        });
    }

    fn mg_hooks_ui(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        if self.messaging.hooks_rx.is_some()
            && self.messaging.hooks.is_empty()
            && self.messaging.hooks_base.is_empty()
        {
            ui.label(RichText::new("Loading webhooks...").color(MUTED));
            return;
        }
        ui.label(
            RichText::new(format!(
                "Receiver: {} at {}",
                if self.messaging.hooks_on { "on" } else { "off" },
                self.messaging.hooks_base
            ))
            .color(MUTED),
        );
        if !self.messaging.hooks_on {
            ui.label("The webhook platform is off, so no subscription can receive events.");
            if self.mg_btn(ui, "Enable webhook platform").clicked() {
                acts.push(Act::Ask(Confirm::EnableWebhooks));
            }
        }
        if let Some((name, url, secret)) = self.messaging.created.clone() {
            egui::Frame::new()
                .fill(CARD)
                .corner_radius(14)
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.label(RichText::new(format!("Webhook {name} created")).strong());
                    ui.label("The secret is shown once. Copy it now.");
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!("URL: {url}"));
                        if ui.small_button("Copy URL").clicked() {
                            ui.ctx().copy_text(url.clone());
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!("Secret: {secret}"));
                        if ui.small_button("Copy secret").clicked() {
                            ui.ctx().copy_text(secret.clone());
                        }
                    });
                    if self.mg_btn(ui, "Done").clicked() {
                        acts.push(Act::HookDismiss);
                    }
                });
        }
        ui.add_space(6.0);
        if self.messaging.hooks.is_empty() {
            ui.label(RichText::new("No webhook subscriptions yet.").color(MUTED));
        }
        for h in self.messaging.hooks.clone() {
            egui::Frame::new()
                .fill(CARD)
                .corner_radius(14)
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&h.name).strong().size(17.0));
                        ui.label(RichText::new(if h.enabled { "on" } else { "off" }).color(
                            if h.enabled {
                                Color32::from_rgb(90, 200, 120)
                            } else {
                                MUTED
                            },
                        ));
                    });
                    if !h.description.is_empty() {
                        ui.label(RichText::new(&h.description).color(MUTED));
                    }
                    let events = if h.events.is_empty() {
                        "all events".to_string()
                    } else {
                        h.events.join(", ")
                    };
                    let sig = if h.signature.is_empty() {
                        "unsigned".to_string()
                    } else {
                        h.signature.clone()
                    };
                    ui.label(
                        RichText::new(format!(
                            "Events: {events}. Delivers to: {}{}. Signature: {sig}. Secret: {}.",
                            h.deliver,
                            if h.deliver_only { " (direct)" } else { "" },
                            if h.secret_set { "set" } else { "none" }
                        ))
                        .size(13.0),
                    );
                    if !h.skills.is_empty() {
                        ui.label(
                            RichText::new(format!("Skills: {}", h.skills.join(", "))).size(13.0),
                        );
                    }
                    ui.label(RichText::new(&h.url).color(MUTED).size(12.5));
                    ui.horizontal_wrapped(|ui| {
                        if self.mg_btn(ui, "Copy URL").clicked() {
                            ui.ctx().copy_text(h.url.clone());
                        }
                        if self
                            .mg_btn(ui, if h.enabled { "Turn off" } else { "Turn on" })
                            .clicked()
                        {
                            acts.push(Act::HookToggle(h.name.clone(), !h.enabled));
                        }
                        if self.mg_btn(ui, "Test").clicked() {
                            acts.push(Act::HookTest(h.name.clone()));
                        }
                        if self.mg_btn(ui, "Delete").clicked() {
                            acts.push(Act::Ask(Confirm::DeleteHook(h.name.clone())));
                        }
                    });
                });
        }
        ui.add_space(10.0);
        ui.collapsing("New subscription", |ui| {
            let f = &mut self.messaging.form;
            let line = |ui: &mut egui::Ui, label: &str, hint: &str, v: &mut String| {
                ui.label(RichText::new(label).color(MUTED));
                ui.add(
                    egui::TextEdit::singleline(v)
                        .hint_text(hint)
                        .desired_width(f32::INFINITY),
                );
            };
            line(ui, "Name", "github-issues", &mut f.name);
            line(ui, "Description", "optional", &mut f.description);
            line(
                ui,
                "Events (comma-separated, empty = all)",
                "issues, pull_request",
                &mut f.events,
            );
            line(
                ui,
                "Deliver to",
                "log, telegram, discord ...",
                &mut f.deliver,
            );
            line(ui, "Chat ID for delivery", "optional", &mut f.chat_id);
            line(ui, "Skills (comma-separated)", "optional", &mut f.skills);
            ui.label(RichText::new("Prompt template").color(MUTED));
            ui.add(
                egui::TextEdit::multiline(&mut f.prompt)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY),
            );
            egui::ComboBox::from_label("Signature")
                .selected_text(SIGNATURES[f.signature.min(3)])
                .show_ui(ui, |ui| {
                    for (i, n) in SIGNATURES.iter().enumerate() {
                        ui.selectable_value(&mut f.signature, i, *n);
                    }
                });
            ui.checkbox(
                &mut f.deliver_only,
                "Direct delivery (skip the agent, forward the payload)",
            );
            if !self.messaging.hooks_on {
                ui.label(RichText::new("Enable the webhook platform first.").color(MUTED));
            } else if self.mg_btn(ui, "Create").clicked() {
                acts.push(Act::HookCreate);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_platforms() -> Value {
        json!({
            "gateway_start_command": "hermes -p default gateway start",
            "platforms": [
                {"id": "telegram", "name": "Telegram", "description": "d", "docs_url": "u", "enabled": false, "configured": false,
                 "gateway_running": true, "state": "disabled", "error_message": null, "home_channel": null, "ingress_url": null,
                 "env_vars": [
                    {"key": "TELEGRAM_BOT_TOKEN", "required": true, "is_set": false, "redacted_value": null, "value": null, "prompt": "Token", "description": "x", "is_password": true, "is_list": false, "advanced": false},
                    {"key": "TELEGRAM_ALLOWED_USERS", "required": false, "is_set": true, "redacted_value": null, "value": "1,2", "prompt": "Users", "description": "", "is_password": false, "is_list": true, "advanced": false}
                 ]},
                {"id": "signal", "name": "Signal", "enabled": true, "configured": true, "gateway_running": true, "state": "connected", "env_vars": []}
            ],
            "available": [{"name": "feishu", "summary": "s", "badge": "official", "blocked": false}, {"name": "x", "summary": "", "badge": "", "blocked": true, "blocked_reason": "no"}]
        })
    }

    #[test]
    fn parses_and_sorts_platforms() {
        let (mut l, a, cmd) = parse_platforms(&sample_platforms());
        sort_platforms(&mut l);
        assert_eq!(l[0].id, "signal");
        assert_eq!(status_of(&l[0]).0, "Connected");
        assert_eq!(status_of(&l[1]).0, "Off");
        assert_eq!(l[1].fields.len(), 2);
        assert!(l[1].fields[0].is_password && l[1].fields[1].is_list);
        assert_eq!(a.len(), 2);
        assert_eq!(a[1].blocked, "no");
        assert_eq!(cmd, "hermes -p default gateway start");
    }

    #[test]
    fn update_sends_only_real_changes() {
        let (l, _, _) = parse_platforms(&sample_platforms());
        let f = &l[0].fields;
        let orig: HashMap<String, String> = [
            ("TELEGRAM_BOT_TOKEN".to_string(), String::new()),
            ("TELEGRAM_ALLOWED_USERS".to_string(), "1,2".to_string()),
        ]
        .into();
        // nothing typed: empty body
        let b = platform_update(f, &orig, &orig, &HashSet::new(), None).unwrap();
        assert_eq!(b, json!({"env": {}, "clear_env": []}));
        // token typed, list changed, enable flag
        let mut buf = orig.clone();
        buf.insert("TELEGRAM_BOT_TOKEN".into(), " 123:abc ".into());
        buf.insert("TELEGRAM_ALLOWED_USERS".into(), "1,2,3".into());
        let b = platform_update(f, &buf, &orig, &HashSet::new(), Some(true)).unwrap();
        assert_eq!(b["env"]["TELEGRAM_BOT_TOKEN"], "123:abc");
        assert_eq!(b["env"]["TELEGRAM_ALLOWED_USERS"], "1,2,3");
        assert_eq!(b["enabled"], true);
    }

    #[test]
    fn emptied_set_field_is_cleared_and_redacted_is_refused() {
        let (l, _, _) = parse_platforms(&sample_platforms());
        let f = &l[0].fields;
        let orig: HashMap<String, String> =
            [("TELEGRAM_ALLOWED_USERS".to_string(), "1,2".to_string())].into();
        let mut buf = orig.clone();
        buf.insert("TELEGRAM_ALLOWED_USERS".into(), "".into());
        let b = platform_update(f, &buf, &orig, &HashSet::new(), None).unwrap();
        assert_eq!(b["clear_env"], json!(["TELEGRAM_ALLOWED_USERS"]));
        buf.insert("TELEGRAM_BOT_TOKEN".into(), "«redacted:abc...def»".into());
        assert!(platform_update(f, &buf, &orig, &HashSet::new(), None).is_err());
    }

    #[test]
    fn allowlist_rows_normalize_before_compare() {
        let (l, _, _) = parse_platforms(&sample_platforms());
        let f = &l[0].fields;
        let orig: HashMap<String, String> =
            [("TELEGRAM_ALLOWED_USERS".to_string(), "1,2".to_string())].into();
        // An added empty row (trailing comma) or spacing is not an edit.
        let mut buf = orig.clone();
        buf.insert("TELEGRAM_ALLOWED_USERS".into(), "1, 2,".into());
        let b = platform_update(f, &buf, &orig, &HashSet::new(), None).unwrap();
        assert_eq!(b, json!({"env": {}, "clear_env": []}));
        // A typed entry is sent in the comma form the server stores.
        buf.insert("TELEGRAM_ALLOWED_USERS".into(), "1, 2, 3 ".into());
        let b = platform_update(f, &buf, &orig, &HashSet::new(), None).unwrap();
        assert_eq!(b["env"]["TELEGRAM_ALLOWED_USERS"], "1,2,3");
    }

    #[test]
    fn parses_pairing() {
        let v = json!({"pending": [{"platform": "telegram", "user_id": "9", "user_name": "ann", "request_id": "r1", "age_minutes": 4}], "approved": [{"platform": "telegram", "user_id": "7"}]});
        let (p, a) = parse_pairing(&v);
        assert_eq!(p[0].request_id, "r1");
        assert_eq!(p[0].age_min, Some(4));
        assert_eq!(user_label(&p[0]), "ann (9)");
        assert_eq!(user_label(&a[0]), "7");
        assert_eq!(
            parse_pairing(&json!({"pending": [], "approved": []})),
            (vec![], vec![])
        );
    }

    #[test]
    fn parses_webhooks_and_empty() {
        let (on, base, h) = parse_hooks(
            &json!({"enabled": false, "base_url": "http://localhost:8644", "subscriptions": []}),
        );
        assert!(!on && h.is_empty());
        assert_eq!(base, "http://localhost:8644");
        let (_, _, h) = parse_hooks(&json!({"enabled": true, "base_url": "b", "subscriptions": [
            {"name": "gh", "events": ["issues"], "deliver": "log", "url": "b/webhooks/gh", "signature": "github", "secret_set": true, "enabled": false, "skills": []}]}));
        assert_eq!(h[0].events, vec!["issues"]);
        assert!(!h[0].enabled && h[0].secret_set);
    }

    #[test]
    fn hook_payload_validates_like_the_server() {
        let mut f = Form {
            name: "My Hook".into(),
            events: "a, b ,,".into(),
            ..Default::default()
        };
        let b = hook_payload(&f).unwrap();
        assert_eq!(b["name"], "my-hook");
        assert_eq!(b["events"], json!(["a", "b"]));
        assert_eq!(b["deliver"], "log");
        assert_eq!(b["signature"], "generic");
        assert!(b.get("prompt").is_none());
        f.deliver_only = true;
        assert!(hook_payload(&f).is_err());
        f.deliver = "telegram".into();
        f.chat_id = "42".into();
        assert_eq!(hook_payload(&f).unwrap()["deliver_chat_id"], "42");
        f.name = "-bad".into();
        assert!(hook_payload(&f).is_err());
        f.name = "".into();
        assert!(hook_payload(&f).is_err());
    }
}
