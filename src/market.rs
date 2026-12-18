//! Hermes Market: Skills | Plugins | Connectors | Messaging | Toolsets (official `app/capabilities`).
//! Reads/writes the gateway through the websocket RPCs and the same REST routes the official app
//! uses (`/api/skills`, `/api/tools/toolsets`, `/api/messaging/platforms`). Nothing here is cached
//! or invented: every list is the gateway's answer, every failure shows the gateway's error text.
use super::*;
use std::collections::HashMap;
use std::mem::discriminant;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Default)]
enum Tab {
    #[default]
    Skills,
    Plugins,
    Connectors,
    Messaging,
    Toolsets,
}

const TABS: [(Tab, &str); 5] = [
    (Tab::Skills, "Skills"),
    (Tab::Plugins, "Plugins"),
    (Tab::Connectors, "Connectors"),
    (Tab::Messaging, "Messaging"),
    (Tab::Toolsets, "Toolsets"),
];

/// What a pending answer is for. Decides how the reply is folded into state.
enum K {
    Skills,
    HubBrowse,
    HubSearch,
    HubUpdates,
    HubUpdateAll,
    SkillToggle(String),
    SkillContent(String),
    SkillInstall(String),
    SkillUninstall(String),
    Plugins,
    PluginToggle(String),
    PluginRemove(String),
    PluginCheck,
    PluginUpdateAll,
    PluginInspect,
    PluginInstall,
    PluginSettings(String),
    ConnCatalog,
    ConnAccounts,
    ConnConnect(String),
    ConnOp,
    ConnRename,
    ConnRemove,
    ConnTools(String),
    PolicyGet,
    PolicySet,
    Platforms,
    PlatformSave(String),
    Toolsets,
    ToolsetToggle(String),
    Mcp,
    McpStatus,
    McpRemove(String),
}

struct Pend {
    kind: K,
    rx: Answer,
}

#[derive(Clone)]
struct Skill {
    name: String,
    desc: String,
    cat: String,
    prov: String,
    enabled: bool,
    lc: String,
}

/// User intent collected while drawing, applied after the borrow of the state ends.
enum Act {
    Load(Tab),
    SkillToggle(String, bool),
    SkillContent(String),
    SkillInstall(String, String),
    SkillUninstall(String),
    HubPage(u64),
    HubSearch,
    HubUpdates,
    HubUpdateAll,
    PluginToggle(String, bool),
    PluginRemove(String),
    PluginCheck,
    PluginUpdateAll,
    PluginInspect,
    PluginInstall,
    PluginSave(String, Value),
    ConnTools(String),
    ConnConnect(String, Option<String>, Option<String>),
    ConnWake,
    ConnRename(String, String),
    ConnRemove(String),
    PolicySet(Value),
    PlatformToggle(String, bool),
    PlatformSave(String, Value),
    ToolsetToggle(String, bool),
    McpRemove(String),
    Open(String),
}

#[derive(Default)]
pub(crate) struct State {
    tab: Tab,
    pend: Vec<Pend>,
    profile: String,
    // skills
    hub_view: bool,
    skills: Option<Vec<Skill>>,
    skill_filter: String,
    skill_cat: String,
    skill_sel: Option<String>,
    skill_text: Option<(String, String)>,
    confirm_skill: Option<String>,
    hub_items: Option<Vec<Value>>,
    hub_page: u64,
    hub_pages: u64,
    hub_total: u64,
    hub_query: String,
    hub_results: Option<Vec<Value>>,
    hub_installed: Vec<String>,
    hub_updates: Option<Vec<String>>,
    installing: Option<String>,
    // plugins
    plugins: Option<Vec<Value>>,
    plugin_filter: String,
    plugin_open: Option<String>,
    plugin_buf: HashMap<String, String>,
    plugin_src: String,
    plugin_report: String,
    confirm_plugin: Option<String>,
    // connectors
    catalog: Option<Vec<Value>>,
    accounts: Option<Vec<Value>>,
    conn_filter: String,
    conn_cat: String,
    conn_sel: Option<String>,
    conn_tools: Option<(String, Vec<Value>)>,
    conn_alias: String,
    rename_buf: HashMap<String, String>,
    confirm_account: Option<String>,
    op: Option<Value>,
    op_poll: Option<Instant>,
    policy: Option<Value>,
    policy_err: String,
    // messaging
    platforms: Option<Vec<Value>>,
    plat_env: HashMap<String, String>,
    plat_open: Option<String>,
    // toolsets
    toolsets: Option<Vec<Value>>,
    toolset_open: Option<String>,
    mcp: Option<Vec<Value>>,
    mcp_status: Vec<Value>,
    confirm_mcp: Option<String>,
}

fn s(v: &Value, k: &str) -> String {
    text_of(&v[k])
}

fn urlenc(x: &str) -> String {
    x.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Connector aliases must match the gateway's `^[a-z0-9][a-z0-9-]{0,31}$`; check before the round trip.
fn alias_ok(a: &str) -> bool {
    let b = a.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// Is `slug` allowed for this agent under the effective policy (`connectors.policy.get`).
fn connector_allowed(effective: &Value, slug: &str) -> bool {
    let has = |k: &str| {
        effective[k]
            .as_array()
            .map(|a| a.iter().any(|x| x.as_str() == Some(slug)))
            .unwrap_or(false)
    };
    match effective["mode"].as_str() {
        Some("deny-all") => false,
        Some("allow") => has("connectors"),
        Some("deny") => !has("disabled_connectors"),
        _ => true,
    }
}

/// Tools of `slug` the policy disables. Only meaningful in `deny`/`unrestricted` mode; `None` = not editable.
fn disabled_tools(effective: &Value, slug: &str) -> Option<Vec<String>> {
    match effective["mode"].as_str() {
        Some("deny") => Some(
            effective["tools"][slug]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect(),
        ),
        Some("unrestricted") => Some(vec![]),
        _ => None,
    }
}

fn policy_connector_change(slug: &str, enabled: bool, rev: &str) -> Value {
    json!({"change": {"type": "connector", "connector": slug, "enabled": enabled}, "expected_revision": rev})
}

fn policy_tools_change(slug: &str, disabled: &[String], rev: &str) -> Value {
    json!({"change": {"type": "tools", "connector": slug, "disabled_tools": disabled}, "expected_revision": rev})
}

/// `plugins.manage install` takes a repo/identifier or a curated-catalog name; a bare word is a catalog name.
fn install_args(src: &str) -> Value {
    let src = src.trim();
    if src.contains('/') || src.contains(':') || src.contains('.') {
        json!({"action": "install", "identifier": src})
    } else {
        json!({"action": "install", "catalog_name": src})
    }
}

/// Settings edits arrive as text; send the type the manifest declares.
fn coerce_setting(ty: &str, text: &str) -> Option<Value> {
    match ty {
        "boolean" => Some(json!(text == "true")),
        "number" => {
            let t = text.trim();
            t.parse::<i64>()
                .map(|n| json!(n))
                .or_else(|_| t.parse::<f64>().map(|n| json!(n)))
                .ok()
        }
        "string" | "enum" => Some(json!(text)),
        _ => None,
    }
}

fn card(ui: &mut egui::Ui, wide: bool, f: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(if wide { D_CARD } else { CARD })
        .corner_radius(if wide { 10 } else { 20 })
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            f(ui);
        });
    ui.add_space(6.0);
}

fn btn(ui: &mut egui::Ui, wide: bool, text: &str) -> bool {
    ui.add(egui::Button::new(text).min_size(egui::vec2(0.0, if wide { 28.0 } else { 44.0 })))
        .clicked()
}

fn btn_on(ui: &mut egui::Ui, wide: bool, on: bool, text: &str) -> bool {
    ui.add_enabled(
        on,
        egui::Button::new(text).min_size(egui::vec2(0.0, if wide { 28.0 } else { 44.0 })),
    )
    .clicked()
}

fn primary(ui: &mut egui::Ui, wide: bool, on: bool, text: &str) -> bool {
    let fill = if wide { D_PRIMARY } else { ACCENT };
    ui.add_enabled(
        on,
        egui::Button::new(RichText::new(text).color(Color32::WHITE))
            .fill(fill)
            .min_size(egui::vec2(0.0, if wide { 28.0 } else { 44.0 })),
    )
    .clicked()
}

/// On/Off switch drawn as a button so it is a real touch target.
fn switch(ui: &mut egui::Ui, wide: bool, on: bool) -> bool {
    let (t, c) = if on {
        ("On", Color32::from_rgb(70, 160, 100))
    } else {
        ("Off", MUTED)
    };
    ui.add(
        egui::Button::new(RichText::new(t).color(Color32::WHITE))
            .fill(c.gamma_multiply(0.7))
            .min_size(egui::vec2(52.0, if wide { 28.0 } else { 44.0 })),
    )
    .clicked()
}

fn badge(ui: &mut egui::Ui, wide: bool, text: &str) {
    if text.is_empty() {
        return;
    }
    let bg = if wide { D_BADGE } else { BUBBLE };
    egui::Frame::new()
        .fill(bg)
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(6, 1))
        .show(ui, |ui| {
            ui.label(
                RichText::new(text)
                    .size(12.0)
                    .color(if wide { D_SUB } else { MUTED }),
            );
        });
}

fn sub_color(wide: bool) -> Color32 {
    if wide {
        D_SUB
    } else {
        MUTED
    }
}

fn title_font(wide: bool, size: f32) -> FontId {
    FontId::new(
        size,
        if wide {
            FontFamily::Proportional
        } else {
            bold()
        },
    )
}

impl HermesApp {
    /// Called each time the user navigates to this screen: kick off loads here.
    pub(crate) fn market_open(&mut self) {
        let m = &mut self.mkt;
        m.skills = None;
        m.hub_items = None;
        m.plugins = None;
        m.catalog = None;
        m.accounts = None;
        m.platforms = None;
        m.toolsets = None;
        m.mcp = None;
        m.policy = None;
        m.skill_text = None;
        let t = m.tab;
        self.mkt_act(Act::Load(t));
    }

    fn mkt_rpc(&mut self, kind: K, method: &str, mut params: Value) {
        let Some(c) = self.client.clone() else {
            self.status = "Failed: not connected to the gateway yet.".into();
            return;
        };
        if !self.mkt.profile.is_empty() {
            params["profile"] = json!(self.mkt.profile);
        }
        self.mkt.pend.push(Pend {
            kind,
            rx: c.call(method, params),
        });
    }

    /// REST call (GET/PUT/POST/DELETE with JSON) on a worker thread, same auth header as `rest_call`.
    fn mkt_http(&mut self, kind: K, method: &'static str, path: String, body: Option<Value>) {
        let mut path = path;
        if !self.mkt.profile.is_empty() {
            path.push(if path.contains('?') { '&' } else { '?' });
            path.push_str(&format!("profile={}", urlenc(&self.mkt.profile)));
        }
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
        self.mkt.pend.push(Pend { kind, rx });
    }

    fn mkt_busy(&self, k: &K) -> bool {
        self.mkt
            .pend
            .iter()
            .any(|p| discriminant(&p.kind) == discriminant(k))
    }

    fn mkt_act(&mut self, a: Act) {
        let owner = json!({"type": "account"});
        match a {
            Act::Load(t) => match t {
                Tab::Skills => {
                    if self.mkt.skills.is_none() && !self.mkt_busy(&K::Skills) {
                        self.mkt_http(K::Skills, "GET", "/api/skills".into(), None);
                    }
                    if self.mkt.hub_view
                        && self.mkt.hub_items.is_none()
                        && !self.mkt_busy(&K::HubBrowse)
                    {
                        self.mkt_act(Act::HubPage(1));
                    }
                }
                Tab::Plugins => {
                    if self.mkt.plugins.is_none() && !self.mkt_busy(&K::Plugins) {
                        self.mkt_rpc(K::Plugins, "plugins.manage", json!({"action": "list"}));
                    }
                }
                Tab::Connectors => {
                    if self.mkt.catalog.is_none() && !self.mkt_busy(&K::ConnCatalog) {
                        self.mkt_rpc(K::ConnCatalog, "connectors.catalog", json!({}));
                    }
                    if self.mkt.accounts.is_none() && !self.mkt_busy(&K::ConnAccounts) {
                        self.mkt_rpc(K::ConnAccounts, "connectors.accounts", json!({}));
                    }
                    if self.mkt.policy.is_none() && !self.mkt_busy(&K::PolicyGet) {
                        self.mkt_rpc(K::PolicyGet, "connectors.policy.get", json!({}));
                    }
                }
                Tab::Messaging => {
                    if self.mkt.platforms.is_none() && !self.mkt_busy(&K::Platforms) {
                        self.mkt_http(K::Platforms, "GET", "/api/messaging/platforms".into(), None);
                    }
                }
                Tab::Toolsets => {
                    if self.mkt.toolsets.is_none() && !self.mkt_busy(&K::Toolsets) {
                        self.mkt_http(K::Toolsets, "GET", "/api/tools/toolsets".into(), None);
                    }
                    if self.mkt.mcp.is_none() && !self.mkt_busy(&K::Mcp) {
                        self.mkt_rpc(K::Mcp, "mcp.servers.list", json!({}));
                        self.mkt_rpc(K::McpStatus, "mcp.servers.status", json!({}));
                    }
                }
            },
            Act::SkillToggle(n, on) => self.mkt_http(
                K::SkillToggle(n.clone()),
                "PUT",
                "/api/skills/toggle".into(),
                Some(json!({"name": n, "enabled": on})),
            ),
            Act::SkillContent(n) => self.mkt_http(
                K::SkillContent(n.clone()),
                "GET",
                format!("/api/skills/content?name={}", urlenc(&n)),
                None,
            ),
            Act::SkillInstall(id, name) => {
                self.mkt.installing = Some(name.clone());
                self.status = format!("Installing {name}...");
                self.mkt_rpc(
                    K::SkillInstall(name),
                    "skills.manage",
                    json!({"action": "install", "query": id}),
                );
            }
            Act::SkillUninstall(n) => {
                self.status = format!("Uninstalling {n}...");
                self.mkt_http(
                    K::SkillUninstall(n.clone()),
                    "POST",
                    "/api/skills/hub/uninstall".into(),
                    Some(json!({"name": n})),
                );
            }
            Act::HubPage(p) => self.mkt_rpc(
                K::HubBrowse,
                "skills.manage",
                json!({"action": "browse", "page": p, "page_size": 20}),
            ),
            Act::HubSearch => {
                let q = self.mkt.hub_query.trim().to_string();
                if q.is_empty() {
                    self.mkt.hub_results = None;
                } else {
                    self.status = format!("Searching the hub for {q}...");
                    self.mkt_http(
                        K::HubSearch,
                        "GET",
                        format!("/api/skills/hub/search?q={}&limit=30", urlenc(&q)),
                        None,
                    );
                }
            }
            Act::HubUpdates => {
                self.mkt_http(K::HubUpdates, "GET", "/api/skills/hub/updates".into(), None)
            }
            Act::HubUpdateAll => self.mkt_http(
                K::HubUpdateAll,
                "POST",
                "/api/skills/hub/update".into(),
                Some(json!({})),
            ),
            Act::PluginToggle(key, on) => self.mkt_rpc(
                K::PluginToggle(key.clone()),
                "plugins.manage",
                json!({"action": "toggle", "key": key, "enable": on}),
            ),
            Act::PluginRemove(n) => self.mkt_rpc(
                K::PluginRemove(n.clone()),
                "plugins.manage",
                json!({"action": "remove", "name": n}),
            ),
            Act::PluginCheck => {
                self.status = "Checking plugin updates...".into();
                self.mkt_rpc(K::PluginCheck, "plugins.manage", json!({"action": "check"}));
            }
            Act::PluginUpdateAll => {
                self.status = "Updating plugins...".into();
                self.mkt_rpc(
                    K::PluginUpdateAll,
                    "plugins.manage",
                    json!({"action": "update_all"}),
                );
            }
            Act::PluginInspect => {
                let a = install_args(&self.mkt.plugin_src);
                let mut p = json!({"action": "inspect"});
                for k in ["identifier", "catalog_name"] {
                    if !a[k].is_null() {
                        p[k] = a[k].clone();
                    }
                }
                self.mkt_rpc(K::PluginInspect, "plugins.manage", p);
            }
            Act::PluginInstall => {
                self.status = format!("Installing plugin {}...", self.mkt.plugin_src.trim());
                let a = install_args(&self.mkt.plugin_src);
                self.mkt_rpc(K::PluginInstall, "plugins.manage", a);
            }
            Act::PluginSave(key, values) => self.mkt_rpc(
                K::PluginSettings(key.clone()),
                "plugins.manage",
                json!({"action": "settings", "key": key, "values": values}),
            ),
            Act::ConnTools(slug) => {
                self.mkt.conn_tools = None;
                self.mkt_rpc(
                    K::ConnTools(slug.clone()),
                    "connectors.tools",
                    json!({"slug": slug}),
                );
            }
            Act::ConnConnect(slug, alias, reconnect_id) => {
                let mut p = json!({"owner": owner, "connectors": [slug]});
                if let Some(a) = alias {
                    p["alias"] = json!(a);
                }
                if let Some(id) = reconnect_id {
                    p["reconnect"] = json!(true);
                    p["connection_id"] = json!(id);
                }
                self.status = format!("Starting authorization for {slug}...");
                self.mkt_rpc(K::ConnConnect(slug), "connectors.connect", p);
            }
            Act::ConnWake => {
                if let Some(id) = self.mkt.op.as_ref().map(|o| s(o, "op_id")) {
                    self.mkt_rpc(
                        K::ConnOp,
                        "connectors.operation.wake",
                        json!({"owner": owner, "op_id": id}),
                    );
                    self.mkt.op_poll = None;
                }
            }
            Act::ConnRename(id, alias) => self.mkt_rpc(
                K::ConnRename,
                "connectors.accounts.rename",
                json!({"connection_id": id, "alias": alias}),
            ),
            Act::ConnRemove(id) => self.mkt_rpc(
                K::ConnRemove,
                "connectors.accounts.remove",
                json!({"connection_id": id}),
            ),
            Act::PolicySet(p) => self.mkt_rpc(K::PolicySet, "connectors.policy.set", p),
            Act::PlatformToggle(id, on) => self.mkt_http(
                K::PlatformSave(id.clone()),
                "PUT",
                format!("/api/messaging/platforms/{}", urlenc(&id)),
                Some(json!({"enabled": on})),
            ),
            Act::PlatformSave(id, env) => self.mkt_http(
                K::PlatformSave(id.clone()),
                "PUT",
                format!("/api/messaging/platforms/{}", urlenc(&id)),
                Some(json!({"env": env})),
            ),
            Act::ToolsetToggle(n, on) => self.mkt_http(
                K::ToolsetToggle(n.clone()),
                "PUT",
                format!("/api/tools/toolsets/{}", urlenc(&n)),
                Some(json!({"enabled": on})),
            ),
            Act::McpRemove(n) => self.mkt_rpc(
                K::McpRemove(n.clone()),
                "mcp.servers.remove",
                json!({"name": n}),
            ),
            Act::Open(url) => {
                if !android::open_url(&url) {
                    self.ctx.open_url(egui::OpenUrl::new_tab(url));
                }
            }
        }
    }

    /// Fold finished answers into state. A failure keeps the gateway's error text in the status line.
    fn mkt_poll(&mut self) {
        let mut done = vec![];
        let mut i = 0;
        while i < self.mkt.pend.len() {
            match self.mkt.pend[i].rx.try_recv() {
                Ok(r) => done.push((self.mkt.pend.remove(i).kind, r)),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    let p = self.mkt.pend.remove(i);
                    done.push((p.kind, Err("request dropped".into())));
                }
                Err(_) => i += 1,
            }
        }
        for (k, r) in done {
            self.mkt_done(k, r);
        }
        // Authorization runs in the browser; poll the operation until the gateway says it settled.
        let settled = self
            .mkt
            .op
            .as_ref()
            .map(|o| o["settled"].as_bool().unwrap_or(false))
            .unwrap_or(true);
        if !settled && !self.mkt_busy(&K::ConnOp) {
            let due = self
                .mkt
                .op_poll
                .map(|t| t.elapsed() >= Duration::from_secs(2))
                .unwrap_or(true);
            if due {
                if let Some(id) = self.mkt.op.as_ref().map(|o| s(o, "op_id")) {
                    self.mkt.op_poll = Some(Instant::now());
                    self.mkt_rpc(
                        K::ConnOp,
                        "connectors.operation.status",
                        json!({"owner": {"type": "account"}, "op_id": id}),
                    );
                }
            }
            self.ctx.request_repaint_after(Duration::from_millis(1500));
        }
    }

    fn mkt_done(&mut self, k: K, r: Result<Value, String>) {
        let v = match r {
            Ok(v) => v,
            Err(e) => {
                match &k {
                    K::PolicyGet | K::PolicySet => self.mkt.policy_err = e.clone(),
                    K::Skills => self.mkt.skills = Some(vec![]),
                    K::Plugins => self.mkt.plugins = Some(vec![]),
                    K::ConnCatalog => self.mkt.catalog = Some(vec![]),
                    K::ConnAccounts => self.mkt.accounts = Some(vec![]),
                    K::Platforms => self.mkt.platforms = Some(vec![]),
                    K::Toolsets => self.mkt.toolsets = Some(vec![]),
                    K::Mcp => self.mkt.mcp = Some(vec![]),
                    K::HubBrowse => self.mkt.hub_items = Some(vec![]),
                    K::SkillInstall(_) => self.mkt.installing = None,
                    _ => {}
                }
                let what = match &k {
                    K::SkillInstall(n) => format!("install {n}"),
                    K::SkillToggle(n) => format!("skill {n}"),
                    K::SkillUninstall(n) => format!("uninstall {n}"),
                    K::PluginToggle(n) | K::PluginRemove(n) => format!("plugin {n}"),
                    K::ConnConnect(n) => format!("connect {n}"),
                    K::ToolsetToggle(n) => format!("toolset {n}"),
                    _ => "market".to_string(),
                };
                self.status = format!("Failed: {what}: {e}");
                return;
            }
        };
        let arr = |x: &Value| x.as_array().cloned().unwrap_or_default();
        match k {
            K::Skills => {
                let mut v: Vec<Skill> = arr(&v)
                    .iter()
                    .map(|x| Skill {
                        name: s(x, "name"),
                        desc: s(x, "description"),
                        cat: s(x, "category"),
                        prov: s(x, "provenance"),
                        enabled: x["enabled"].as_bool().unwrap_or(true),
                        lc: format!("{} {}", s(x, "name"), s(x, "description")).to_lowercase(),
                    })
                    .collect();
                v.sort_by(|a, b| a.cat.cmp(&b.cat).then(a.name.cmp(&b.name)));
                self.mkt.skills = Some(v);
            }
            K::HubBrowse => {
                self.mkt.hub_items = Some(arr(&v["items"]));
                self.mkt.hub_page = v["page"].as_u64().unwrap_or(1);
                self.mkt.hub_pages = v["total_pages"].as_u64().unwrap_or(1);
                self.mkt.hub_total = v["total"].as_u64().unwrap_or(0);
            }
            K::HubSearch => {
                self.mkt.hub_installed = v["installed"]
                    .as_object()
                    .map(|o| {
                        o.iter()
                            .filter(|(_, x)| x.as_bool() != Some(false))
                            .map(|(k, _)| k.clone())
                            .collect()
                    })
                    .or_else(|| {
                        v["installed"].as_array().map(|a| {
                            a.iter()
                                .filter_map(|x| x.as_str().map(str::to_string))
                                .collect()
                        })
                    })
                    .unwrap_or_default();
                let n = v["results"].as_array().map(|a| a.len()).unwrap_or(0);
                let late = arr(&v["timed_out"]).len();
                self.mkt.hub_results = Some(arr(&v["results"]));
                self.status = if late > 0 {
                    format!("{n} results; {late} source(s) timed out.")
                } else {
                    format!("{n} results.")
                };
            }
            K::HubUpdates => {
                let names: Vec<String> = arr(&v["updates"]).iter().map(|x| s(x, "name")).collect();
                self.status = if names.is_empty() {
                    "All hub skills are up to date.".into()
                } else {
                    format!("{} skill update(s) available.", names.len())
                };
                self.mkt.hub_updates = Some(names);
            }
            K::HubUpdateAll => {
                self.status = format!(
                    "Skill update started: {}",
                    text_of(&v["name"]).chars().take(120).collect::<String>()
                )
            }
            K::SkillToggle(n) => {
                let on = v["enabled"].as_bool().unwrap_or(true);
                if let Some(sk) = self
                    .mkt
                    .skills
                    .as_mut()
                    .and_then(|l| l.iter_mut().find(|x| x.name == n))
                {
                    sk.enabled = on;
                }
                self.status = format!("{n} {}.", if on { "enabled" } else { "disabled" });
            }
            K::SkillContent(n) => self.mkt.skill_text = Some((n, s(&v, "content"))),
            K::SkillInstall(n) => {
                self.mkt.installing = None;
                if v["installed"].as_bool() == Some(false) {
                    self.status = format!(
                        "Failed: {n} was not installed: {}",
                        text_of(&v).chars().take(240).collect::<String>()
                    );
                } else {
                    self.status = format!("Installed {n}.");
                    self.mkt.skills = None;
                    self.mkt_act(Act::Load(Tab::Skills));
                }
            }
            K::SkillUninstall(n) => {
                // The gateway spawns `hermes skills uninstall`; it finishes in the background.
                self.status = format!(
                    "Uninstall of {n} started on the gateway ({}).",
                    text_of(&v).chars().take(100).collect::<String>()
                );
                self.mkt.skill_sel = None;
                self.mkt.skills = None;
            }
            K::Plugins => self.mkt.plugins = Some(arr(&v["plugins"])),
            K::PluginToggle(n) => {
                let note = if v["restart_required"].as_bool() == Some(true) {
                    " Restart needed."
                } else {
                    ""
                };
                self.status = format!("Plugin {n} updated.{note}");
                self.mkt.plugins = None;
                self.mkt_act(Act::Load(Tab::Plugins));
            }
            K::PluginRemove(n) => {
                self.status = format!("Removed plugin {n}.");
                self.mkt.plugin_open = None;
                self.mkt.plugins = None;
                self.mkt_act(Act::Load(Tab::Plugins));
            }
            K::PluginCheck => {
                self.mkt.plugins = Some(arr(&v["plugins"]));
                let n = arr(&v["check_results"]).len();
                self.status = format!("Checked {n} plugin source(s).");
            }
            K::PluginUpdateAll => {
                self.mkt.plugin_report = text_of(&v).chars().take(600).collect();
                self.status = "Plugin update finished.".into();
                self.mkt.plugins = None;
                self.mkt_act(Act::Load(Tab::Plugins));
            }
            K::PluginInspect => {
                self.mkt.plugin_report = serde_json::to_string_pretty(&v)
                    .unwrap_or_default()
                    .chars()
                    .take(1500)
                    .collect();
            }
            K::PluginInstall => {
                self.status = format!("Installed plugin: {}", s(&v, "plugin_name"));
                self.mkt.plugin_report.clear();
                self.mkt.plugins = None;
                self.mkt_act(Act::Load(Tab::Plugins));
            }
            K::PluginSettings(key) => {
                self.status = format!("Saved settings for {key}.");
                if let (Some(row), Some(list)) = (
                    v.get("plugin").filter(|x| x.is_object()),
                    self.mkt.plugins.as_mut(),
                ) {
                    if let Some(slot) = list.iter_mut().find(|p| s(p, "key") == key) {
                        *slot = row.clone();
                    }
                }
            }
            K::ConnCatalog => self.mkt.catalog = Some(arr(&v["connectors"])),
            K::ConnAccounts => self.mkt.accounts = Some(arr(&v["accounts"])),
            K::ConnConnect(slug) => {
                let url = arr(&v["targets"])
                    .iter()
                    .map(|t| s(t, "connect_url"))
                    .find(|u| !u.is_empty());
                self.status = format!("Authorize {slug} in the browser, then come back.");
                self.mkt.op_poll = Some(Instant::now());
                self.mkt.op = Some(v);
                if let Some(u) = url {
                    self.mkt_act(Act::Open(u));
                }
            }
            K::ConnOp => {
                if v.get("op_id").is_some() {
                    let was = self
                        .mkt
                        .op
                        .as_ref()
                        .map(|o| o["settled"].as_bool().unwrap_or(false));
                    let now = v["settled"].as_bool().unwrap_or(false);
                    self.mkt.op = Some(v);
                    if now && was != Some(true) {
                        self.status = "Authorization finished.".into();
                        self.mkt.accounts = None;
                        self.mkt_act(Act::Load(Tab::Connectors));
                    }
                }
            }
            K::ConnRename | K::ConnRemove => {
                self.status = "Account updated.".into();
                self.mkt.accounts = None;
                self.mkt_act(Act::Load(Tab::Connectors));
            }
            K::ConnTools(slug) => self.mkt.conn_tools = Some((slug, arr(&v["tools"]))),
            K::PolicyGet => {
                self.mkt.policy_err.clear();
                self.mkt.policy = Some(v);
            }
            K::PolicySet => {
                self.mkt.policy_err.clear();
                if let Some(p) = self.mkt.policy.as_mut() {
                    p["effective"] = v["effective"].clone();
                }
                self.status = "Policy saved.".into();
            }
            K::Platforms => self.mkt.platforms = Some(arr(&v["platforms"])),
            K::PlatformSave(id) => {
                self.status = format!("Saved {id}.");
                self.mkt
                    .plat_env
                    .retain(|k, _| !k.starts_with(&format!("{id}/")));
                self.mkt.platforms = None;
                self.mkt_act(Act::Load(Tab::Messaging));
            }
            K::Toolsets => self.mkt.toolsets = Some(arr(&v)),
            K::ToolsetToggle(n) => {
                let on = v["enabled"].as_bool().unwrap_or(false);
                if let Some(t) = self
                    .mkt
                    .toolsets
                    .as_mut()
                    .and_then(|l| l.iter_mut().find(|t| s(t, "name") == n))
                {
                    t["enabled"] = json!(on);
                }
                let note = if s(&v, "post_setup_started").is_empty() {
                    String::new()
                } else {
                    " Setup started on the gateway.".into()
                };
                self.status = format!(
                    "Toolset {n} {}.{note}",
                    if on { "enabled" } else { "disabled" }
                );
            }
            K::Mcp => self.mkt.mcp = Some(arr(&v["servers"])),
            K::McpStatus => self.mkt.mcp_status = arr(&v["servers"]),
            K::McpRemove(n) => {
                self.status = format!("Removed MCP server {n}.");
                self.mkt.mcp = None;
                self.mkt_act(Act::Load(Tab::Toolsets));
            }
        }
    }

    pub(crate) fn market_ui(&mut self, ui: &mut egui::Ui) {
        if self.header(ui, "Hermes Market") {
            return;
        }
        self.mkt_poll();
        self.status_line(ui);
        if self.client.is_none() {
            ui.label(
                RichText::new("Not connected. Connect to your gateway first, then reopen Market.")
                    .color(MUTED),
            );
            return;
        }
        let wide = self.wide;
        let mut act: Option<Act> = None;
        // Tab bar + profile scope (the official scope selector).
        ui.horizontal_wrapped(|ui| {
            for (t, name) in TABS {
                let sel = self.mkt.tab == t;
                let fill = if sel {
                    if wide {
                        D_PRIMARY
                    } else {
                        ACCENT
                    }
                } else if wide {
                    D_CARD
                } else {
                    CARD
                };
                let b = egui::Button::new(RichText::new(name).color(Color32::WHITE))
                    .fill(fill)
                    .min_size(egui::vec2(0.0, if wide { 30.0 } else { 44.0 }));
                if ui.add(b).clicked() && !sel {
                    self.mkt.tab = t;
                    act = Some(Act::Load(t));
                }
            }
        });
        if !self.profiles.is_empty() {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Agent").color(sub_color(wide)));
                let cur = if self.mkt.profile.is_empty() {
                    "default scope".to_string()
                } else {
                    self.mkt.profile.clone()
                };
                let mut chosen: Option<String> = None;
                egui::ComboBox::from_id_salt("mkt_profile")
                    .selected_text(cur)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(self.mkt.profile.is_empty(), "default scope")
                            .clicked()
                        {
                            chosen = Some(String::new());
                        }
                        for p in &self.profiles {
                            if ui
                                .selectable_label(self.mkt.profile == p.name, &p.name)
                                .clicked()
                            {
                                chosen = Some(p.name.clone());
                            }
                        }
                    });
                if let Some(c) = chosen {
                    if c != self.mkt.profile {
                        self.mkt.profile = c;
                        self.market_open();
                    }
                }
            });
        }
        ui.add_space(4.0);
        let a = match self.mkt.tab {
            Tab::Skills => self.mkt_skills(ui),
            Tab::Plugins => self.mkt_plugins(ui),
            Tab::Connectors => self.mkt_connectors(ui),
            Tab::Messaging => self.mkt_messaging(ui),
            Tab::Toolsets => self.mkt_toolsets(ui),
        };
        if let Some(a) = a.or(act) {
            self.mkt_act(a);
        }
        if !self.mkt.pend.is_empty() {
            ui.ctx().request_repaint_after(Duration::from_millis(300));
        }
    }

    // ── Skills ────────────────────────────────────────────────────────────────────────────
    fn mkt_skills(&mut self, ui: &mut egui::Ui) -> Option<Act> {
        let wide = self.wide;
        let m = &mut self.mkt;
        let mut act = None;
        ui.horizontal(|ui| {
            let n = m
                .skills
                .as_ref()
                .map(|l| l.len().to_string())
                .unwrap_or("...".into());
            if ui
                .selectable_label(!m.hub_view, format!("Installed ({n})"))
                .clicked()
            {
                m.hub_view = false;
            }
            if ui.selectable_label(m.hub_view, "Browse hub").clicked() {
                m.hub_view = true;
                act = Some(Act::Load(Tab::Skills));
            }
        });
        if !m.hub_view {
            let Some(list) = m.skills.as_ref() else {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Loading skills...");
                });
                return act;
            };
            if list.is_empty() {
                ui.label(RichText::new("No skills installed for this scope.").color(MUTED));
                return act;
            }
            let mut cats: Vec<&str> = list.iter().map(|x| x.cat.as_str()).collect();
            cats.dedup();
            let on = list.iter().filter(|x| x.enabled).count();
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut m.skill_filter)
                        .hint_text("Filter skills")
                        .desired_width(if wide { 280.0 } else { 200.0 }),
                );
                let cur = if m.skill_cat.is_empty() {
                    "All categories".to_string()
                } else {
                    m.skill_cat.clone()
                };
                egui::ComboBox::from_id_salt("mkt_skill_cat")
                    .selected_text(cur)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(m.skill_cat.is_empty(), "All categories")
                            .clicked()
                        {
                            m.skill_cat.clear();
                        }
                        for c in &cats {
                            if ui.selectable_label(m.skill_cat == *c, *c).clicked() {
                                m.skill_cat = c.to_string();
                            }
                        }
                    });
                ui.label(
                    RichText::new(format!("{on} of {} enabled", list.len())).color(sub_color(wide)),
                );
            });
            let f = m.skill_filter.trim().to_lowercase();
            let idx: Vec<usize> = list
                .iter()
                .enumerate()
                .filter(|(_, x)| {
                    (m.skill_cat.is_empty() || x.cat == m.skill_cat)
                        && (f.is_empty() || x.lc.contains(&f))
                })
                .map(|(i, _)| i)
                .collect();
            // Detail of the selected skill.
            if let Some(sel) = m.skill_sel.clone() {
                if let Some(sk) = list.iter().find(|x| x.name == sel) {
                    card(ui, wide, |ui| {
                        ui.label(RichText::new(&sk.name).font(title_font(wide, 20.0)));
                        ui.horizontal_wrapped(|ui| {
                            badge(ui, wide, &sk.cat);
                            badge(ui, wide, &sk.prov);
                        });
                        ui.add(
                            egui::Label::new(RichText::new(&sk.desc).color(sub_color(wide))).wrap(),
                        );
                        ui.horizontal_wrapped(|ui| {
                            if btn(ui, wide, "View SKILL.md") {
                                act = Some(Act::SkillContent(sk.name.clone()));
                            }
                            if sk.prov == "hub" {
                                if m.confirm_skill.as_deref() == Some(&sk.name) {
                                    if primary(ui, wide, true, "Confirm uninstall") {
                                        act = Some(Act::SkillUninstall(sk.name.clone()));
                                        m.confirm_skill = None;
                                    }
                                    if btn(ui, wide, "Cancel") {
                                        m.confirm_skill = None;
                                    }
                                } else if btn(ui, wide, "Uninstall") {
                                    m.confirm_skill = Some(sk.name.clone());
                                }
                            }
                            if btn(ui, wide, "Close") {
                                m.skill_sel = None;
                                m.skill_text = None;
                            }
                        });
                        if let Some((n, t)) = &m.skill_text {
                            if *n == sk.name {
                                egui::ScrollArea::vertical()
                                    .id_salt("mkt_skill_md")
                                    .max_height(220.0)
                                    .show(ui, |ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(t).monospace().size(12.5),
                                            )
                                            .wrap(),
                                        );
                                    });
                            }
                        }
                    });
                }
            }
            if idx.is_empty() {
                ui.label(RichText::new("No skills match.").color(MUTED));
                return act;
            }
            let row_h = if wide { 52.0 } else { 62.0 };
            egui::ScrollArea::vertical()
                .id_salt("mkt_skill_list")
                .auto_shrink(false)
                .show_rows(ui, row_h, idx.len(), |ui, range| {
                    for r in range {
                        let sk = &list[idx[r]];
                        ui.scope(|ui| {
                            ui.set_min_height(row_h);
                            ui.set_max_height(row_h);
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.set_width((ui.available_width() - 70.0).max(60.0));
                                    let name = egui::Label::new(
                                        RichText::new(&sk.name)
                                            .font(title_font(wide, 17.0))
                                            .color(if sk.enabled { Color32::WHITE } else { MUTED }),
                                    )
                                    .truncate()
                                    .sense(Sense::click());
                                    if ui.add(name).clicked() {
                                        m.skill_sel = Some(sk.name.clone());
                                        m.skill_text = None;
                                    }
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!("{}  {}", sk.cat, sk.desc))
                                                .size(13.0)
                                                .color(sub_color(wide)),
                                        )
                                        .truncate(),
                                    );
                                });
                                if switch(ui, wide, sk.enabled) {
                                    act = Some(Act::SkillToggle(sk.name.clone(), !sk.enabled));
                                }
                            });
                        });
                    }
                });
            return act;
        }
        // Hub
        ui.horizontal(|ui| {
            let te = ui.add(
                egui::TextEdit::singleline(&mut m.hub_query)
                    .hint_text("Search the skill hub")
                    .desired_width(ui.available_width() - 190.0),
            );
            let go = te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if btn(ui, wide, "Search") || go {
                act = Some(Act::HubSearch);
            }
            if btn(ui, wide, "Updates") {
                act = Some(Act::HubUpdates);
            }
        });
        if let Some(u) = &m.hub_updates {
            if !u.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("Updates: {}", u.join(", "))).color(sub_color(wide)),
                    );
                    if primary(ui, wide, true, "Update all") {
                        act = Some(Act::HubUpdateAll);
                    }
                });
            }
        }
        let mut clear_search = false;
        let searching = !m.hub_query.trim().is_empty() && m.hub_results.is_some();
        let installed_names: Vec<String> = m
            .skills
            .as_ref()
            .map(|l| l.iter().map(|x| x.name.clone()).collect())
            .unwrap_or_default();
        let items: Option<&Vec<Value>> = if searching {
            m.hub_results.as_ref()
        } else {
            m.hub_items.as_ref()
        };
        if !searching {
            ui.horizontal(|ui| {
                if btn_on(ui, wide, m.hub_page > 1, "Prev") {
                    act = Some(Act::HubPage(m.hub_page - 1));
                }
                ui.label(format!(
                    "page {} of {}  ({} skills)",
                    m.hub_page.max(1),
                    m.hub_pages.max(1),
                    m.hub_total
                ));
                if btn_on(ui, wide, m.hub_page < m.hub_pages, "Next") {
                    act = Some(Act::HubPage(m.hub_page + 1));
                }
            });
        } else if btn(ui, wide, "Back to browse") {
            clear_search = true;
        }
        let Some(items) = items else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Loading hub...");
            });
            return act;
        };
        if items.is_empty() {
            ui.label(
                RichText::new(if searching {
                    "No hub results."
                } else {
                    "The hub returned no skills."
                })
                .color(MUTED),
            );
        }
        egui::ScrollArea::vertical()
            .id_salt("mkt_hub")
            .auto_shrink(false)
            .show(ui, |ui| {
                for it in items {
                    let id = s(it, "identifier");
                    let name = s(it, "name");
                    let have = installed_names.contains(&name) || m.hub_installed.contains(&id);
                    card(ui, wide, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(&name).font(title_font(wide, 18.0)));
                            badge(ui, wide, &s(it, "source"));
                            let trust = if it["trust"].is_null() {
                                s(it, "trust_level")
                            } else {
                                s(it, "trust")
                            };
                            badge(ui, wide, &trust);
                        });
                        ui.add(
                            egui::Label::new(
                                RichText::new(s(it, "description"))
                                    .size(14.0)
                                    .color(sub_color(wide)),
                            )
                            .wrap(),
                        );
                        let busy = m.installing.is_some();
                        let label = if have {
                            "Installed"
                        } else if m.installing.as_deref() == Some(&name) {
                            "Installing..."
                        } else {
                            "Install"
                        };
                        if primary(ui, wide, !have && !busy, label) {
                            act = Some(Act::SkillInstall(id.clone(), name.clone()));
                        }
                    });
                }
            });
        if clear_search {
            m.hub_query.clear();
            m.hub_results = None;
        }
        act
    }

    // ── Plugins ───────────────────────────────────────────────────────────────────────────
    fn mkt_plugins(&mut self, ui: &mut egui::Ui) -> Option<Act> {
        let wide = self.wide;
        let m = &mut self.mkt;
        let mut act = None;
        let Some(list) = m.plugins.as_ref() else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Loading plugins...");
            });
            return act;
        };
        let on = list.iter().filter(|p| s(p, "status") == "enabled").count();
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!("{} plugins, {on} enabled", list.len()))
                    .color(sub_color(wide)),
            );
            if btn(ui, wide, "Check updates") {
                act = Some(Act::PluginCheck);
            }
            if btn(ui, wide, "Update all") {
                act = Some(Act::PluginUpdateAll);
            }
        });
        if !m.plugin_report.is_empty() {
            card(ui, wide, |ui| {
                ui.add(
                    egui::Label::new(RichText::new(&m.plugin_report).monospace().size(12.0)).wrap(),
                );
                if btn(ui, wide, "Dismiss") {
                    m.plugin_report.clear();
                }
            });
        }
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut m.plugin_src)
                    .hint_text("Install: git repo URL, owner/repo or catalog name")
                    .desired_width(ui.available_width() - 190.0),
            );
            let ok = !m.plugin_src.trim().is_empty();
            if btn_on(ui, wide, ok, "Inspect") {
                act = Some(Act::PluginInspect);
            }
            if primary(ui, wide, ok, "Install") {
                act = Some(Act::PluginInstall);
            }
        });
        ui.add(
            egui::TextEdit::singleline(&mut m.plugin_filter)
                .hint_text("Filter plugins")
                .desired_width(f32::INFINITY),
        );
        let f = m.plugin_filter.trim().to_lowercase();
        egui::ScrollArea::vertical()
            .id_salt("mkt_plugins")
            .auto_shrink(false)
            .show(ui, |ui| {
                let mut shown = 0;
                for p in list {
                    let (key, name) = (s(p, "key"), s(p, "name"));
                    if !f.is_empty()
                        && !format!("{name} {key} {}", s(p, "description"))
                            .to_lowercase()
                            .contains(&f)
                    {
                        continue;
                    }
                    shown += 1;
                    let enabled = s(p, "status") == "enabled";
                    let open = m.plugin_open.as_deref() == Some(&key);
                    let src = s(p, "source");
                    card(ui, wide, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.set_width((ui.available_width() - 70.0).max(60.0));
                                let l = ui.add(
                                    egui::Label::new(
                                        RichText::new(&name).font(title_font(wide, 18.0)),
                                    )
                                    .truncate()
                                    .sense(Sense::click()),
                                );
                                if l.clicked() {
                                    if open {
                                        m.plugin_open = None;
                                    } else {
                                        m.plugin_open = Some(key.clone());
                                        m.plugin_buf.clear();
                                        for sch in
                                            p["settings_schema"].as_array().into_iter().flatten()
                                        {
                                            let v = &sch["value"];
                                            m.plugin_buf.insert(
                                                s(sch, "key"),
                                                if v.is_null() {
                                                    String::new()
                                                } else {
                                                    text_of(v)
                                                },
                                            );
                                        }
                                    }
                                }
                                ui.horizontal_wrapped(|ui| {
                                    badge(ui, wide, &src);
                                    badge(ui, wide, &format!("v{}", s(p, "version")));
                                    let tools = p["tools"].as_array().map(|t| t.len()).unwrap_or(0);
                                    if tools > 0 {
                                        badge(ui, wide, &format!("{tools} tools"));
                                    }
                                    if !enabled {
                                        badge(ui, wide, &s(p, "status"));
                                    }
                                });
                            });
                            if switch(ui, wide, enabled) {
                                act = Some(Act::PluginToggle(key.clone(), !enabled));
                            }
                        });
                        if open {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(s(p, "description"))
                                        .size(13.5)
                                        .color(sub_color(wide)),
                                )
                                .wrap(),
                            );
                            let tools: Vec<String> = p["tools"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|t| t.as_str().map(str::to_string))
                                .collect();
                            if !tools.is_empty() {
                                ui.label(
                                    RichText::new(format!("Tools: {}", tools.join(", ")))
                                        .size(12.5)
                                        .color(sub_color(wide)),
                                );
                            }
                            let schema =
                                p["settings_schema"].as_array().cloned().unwrap_or_default();
                            let mut changed = serde_json::Map::new();
                            for sch in &schema {
                                let (k, ty) = (s(sch, "key"), s(sch, "type"));
                                ui.label(RichText::new(s(sch, "label")).size(13.0));
                                let cur = m.plugin_buf.entry(k.clone()).or_default();
                                match ty.as_str() {
                                    "boolean" => {
                                        let mut b = cur == "true";
                                        if ui.checkbox(&mut b, s(sch, "description")).changed() {
                                            *cur = b.to_string();
                                        }
                                    }
                                    "enum" => {
                                        egui::ComboBox::from_id_salt(format!("mkt_set_{key}_{k}"))
                                            .selected_text(cur.clone())
                                            .show_ui(ui, |ui| {
                                                for c in
                                                    sch["choices"].as_array().into_iter().flatten()
                                                {
                                                    let c = text_of(c);
                                                    ui.selectable_value(cur, c.clone(), c);
                                                }
                                            });
                                    }
                                    "string" | "number" => {
                                        ui.add(
                                            egui::TextEdit::singleline(cur)
                                                .desired_width(f32::INFINITY),
                                        );
                                    }
                                    _ => {
                                        ui.label(
                                            RichText::new(format!(
                                                "{ty}: edit in the gateway config"
                                            ))
                                            .size(12.0)
                                            .color(MUTED),
                                        );
                                    }
                                }
                                if let Some(v) = coerce_setting(&ty, cur) {
                                    if v != sch["value"]
                                        && !(sch["value"].is_null() && cur.is_empty())
                                    {
                                        changed.insert(k, v);
                                    }
                                }
                            }
                            ui.horizontal_wrapped(|ui| {
                                if !changed.is_empty() && primary(ui, wide, true, "Save settings") {
                                    act = Some(Act::PluginSave(
                                        key.clone(),
                                        Value::Object(changed.clone()),
                                    ));
                                }
                                if src != "bundled" {
                                    if m.confirm_plugin.as_deref() == Some(&key) {
                                        if primary(ui, wide, true, "Confirm remove") {
                                            act = Some(Act::PluginRemove(name.clone()));
                                            m.confirm_plugin = None;
                                        }
                                        if btn(ui, wide, "Cancel") {
                                            m.confirm_plugin = None;
                                        }
                                    } else if btn(ui, wide, "Remove") {
                                        m.confirm_plugin = Some(key.clone());
                                    }
                                }
                            });
                        }
                    });
                }
                if shown == 0 {
                    ui.label(
                        RichText::new(if list.is_empty() {
                            "No plugins installed."
                        } else {
                            "No plugins match."
                        })
                        .color(MUTED),
                    );
                }
            });
        act
    }

    // ── Connectors ────────────────────────────────────────────────────────────────────────
    fn mkt_connectors(&mut self, ui: &mut egui::Ui) -> Option<Act> {
        let wide = self.wide;
        let m = &mut self.mkt;
        let mut act = None;
        let (Some(catalog), Some(accounts)) = (m.catalog.as_ref(), m.accounts.as_ref()) else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Loading connectors...");
            });
            return act;
        };
        // Authorization in progress.
        let mut dismiss_op = false;
        if let Some(op) = &m.op {
            let settled = op["settled"].as_bool().unwrap_or(false);
            card(ui, wide, |ui| {
                ui.label(
                    RichText::new(if settled {
                        "Authorization finished"
                    } else {
                        "Waiting for authorization in your browser"
                    })
                    .font(title_font(wide, 17.0)),
                );
                for t in op["targets"].as_array().into_iter().flatten() {
                    ui.label(format!("{}: {}", s(t, "name"), s(t, "state")));
                    if !s(t, "detail").is_empty() {
                        ui.label(
                            RichText::new(s(t, "detail"))
                                .size(13.0)
                                .color(sub_color(wide)),
                        );
                    }
                    let u = s(t, "connect_url");
                    if !u.is_empty() && !settled {
                        if btn(ui, wide, "Open authorization page") {
                            act = Some(Act::Open(u.clone()));
                        }
                        ui.label(RichText::new(u).size(11.0).color(MUTED));
                    }
                }
                ui.horizontal(|ui| {
                    if !settled && btn(ui, wide, "I have authorized") {
                        act = Some(Act::ConnWake);
                    }
                    if btn(ui, wide, "Dismiss") {
                        dismiss_op = true;
                    }
                });
            });
        }
        if dismiss_op {
            m.op = None;
        }
        let effective = m.policy.as_ref().map(|p| p["effective"].clone());
        if !m.policy_err.is_empty() {
            ui.label(
                RichText::new(format!("Policy unavailable: {}", m.policy_err))
                    .size(12.5)
                    .color(MUTED),
            );
        }
        // Detail view of one connector.
        if let Some(slug) = m.conn_sel.clone() {
            let row = catalog.iter().find(|c| s(c, "slug") == slug);
            if btn(ui, wide, "< All connectors") {
                m.conn_sel = None;
                m.conn_tools = None;
                return act;
            }
            let mine: Vec<&Value> = accounts
                .iter()
                .filter(|a| s(a, "connector") == slug)
                .collect();
            egui::ScrollArea::vertical()
                .id_salt("mkt_conn_detail")
                .auto_shrink(false)
                .show(ui, |ui| {
                    card(ui, wide, |ui| {
                        ui.label(
                            RichText::new(row.map(|r| s(r, "name")).unwrap_or(slug.clone()))
                                .font(title_font(wide, 22.0)),
                        );
                        if let Some(r) = row {
                            badge(ui, wide, &s(r, "category"));
                            ui.add(
                                egui::Label::new(
                                    RichText::new(s(r, "description")).color(sub_color(wide)),
                                )
                                .wrap(),
                            );
                        }
                        if let Some(e) = &effective {
                            let allowed = connector_allowed(e, &slug);
                            ui.horizontal(|ui| {
                                ui.label("Allowed for this agent");
                                if switch(ui, wide, allowed) {
                                    act = Some(Act::PolicySet(policy_connector_change(
                                        &slug,
                                        !allowed,
                                        &s(e, "revision"),
                                    )));
                                }
                            });
                        }
                    });
                    ui.label(
                        RichText::new(format!("Accounts ({})", mine.len()))
                            .font(title_font(wide, 17.0)),
                    );
                    if mine.is_empty() {
                        ui.label(RichText::new("No account connected yet.").color(MUTED));
                    }
                    for a in &mine {
                        let id = s(a, "connection_id");
                        card(ui, wide, |ui| {
                            let label = if s(a, "alias").is_empty() {
                                s(a, "label")
                            } else {
                                s(a, "alias")
                            };
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(label).font(title_font(wide, 16.0)));
                                badge(ui, wide, &s(a, "status"));
                                if a["disabled"].as_bool() == Some(true) {
                                    badge(ui, wide, "replaced");
                                }
                            });
                            if !s(a, "status_reason").is_empty() {
                                ui.label(
                                    RichText::new(s(a, "status_reason"))
                                        .size(13.0)
                                        .color(sub_color(wide)),
                                );
                            }
                            let buf = m.rename_buf.entry(id.clone()).or_default();
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(buf)
                                        .hint_text("new alias (a-z, 0-9, -)")
                                        .desired_width(170.0),
                                );
                                if btn_on(ui, wide, alias_ok(buf), "Rename") {
                                    act = Some(Act::ConnRename(id.clone(), buf.clone()));
                                }
                            });
                            ui.horizontal_wrapped(|ui| {
                                if matches!(
                                    s(a, "status").as_str(),
                                    "failed" | "expired" | "revoked"
                                ) && btn(ui, wide, "Reconnect")
                                {
                                    act = Some(Act::ConnConnect(
                                        slug.clone(),
                                        None,
                                        Some(id.clone()),
                                    ));
                                }
                                if m.confirm_account.as_deref() == Some(&id) {
                                    if primary(ui, wide, true, "Confirm remove") {
                                        act = Some(Act::ConnRemove(id.clone()));
                                        m.confirm_account = None;
                                    }
                                    if btn(ui, wide, "Cancel") {
                                        m.confirm_account = None;
                                    }
                                } else if btn(ui, wide, "Remove") {
                                    m.confirm_account = Some(id.clone());
                                }
                            });
                        });
                    }
                    card(ui, wide, |ui| {
                        ui.label(RichText::new("Connect an account").font(title_font(wide, 16.0)));
                        ui.add(
                            egui::TextEdit::singleline(&mut m.conn_alias)
                                .hint_text("account name (optional)")
                                .desired_width(220.0),
                        );
                        let alias = m.conn_alias.trim().to_string();
                        let ok = alias.is_empty() || alias_ok(&alias);
                        if !ok {
                            ui.label(
                                RichText::new(
                                    "Name: lowercase letters, digits and dashes, up to 32.",
                                )
                                .size(12.0)
                                .color(Color32::LIGHT_RED),
                            );
                        }
                        if primary(ui, wide, ok, "Connect") {
                            act = Some(Act::ConnConnect(
                                slug.clone(),
                                if alias.is_empty() { None } else { Some(alias) },
                                None,
                            ));
                        }
                    });
                    ui.label(RichText::new("Tools").font(title_font(wide, 17.0)));
                    match &m.conn_tools {
                        Some((sl, tools)) if *sl == slug => {
                            let dis = effective.as_ref().and_then(|e| disabled_tools(e, &slug));
                            ui.label(
                                RichText::new(format!("{} tools", tools.len()))
                                    .size(13.0)
                                    .color(sub_color(wide)),
                            );
                            for t in tools {
                                let ts = s(t, "slug");
                                card(ui, wide, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.vertical(|ui| {
                                            ui.set_width((ui.available_width() - 70.0).max(60.0));
                                            ui.horizontal_wrapped(|ui| {
                                                ui.label(
                                                    RichText::new(s(t, "name"))
                                                        .font(title_font(wide, 15.5)),
                                                );
                                                badge(ui, wide, &s(t, "facet"));
                                            });
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(s(t, "description"))
                                                        .size(12.5)
                                                        .color(sub_color(wide)),
                                                )
                                                .wrap(),
                                            );
                                        });
                                        if let (Some(d), Some(e)) = (&dis, &effective) {
                                            let off = d.contains(&ts);
                                            if switch(ui, wide, !off) {
                                                let mut nd = d.clone();
                                                if off {
                                                    nd.retain(|x| *x != ts);
                                                } else {
                                                    nd.push(ts.clone());
                                                }
                                                act = Some(Act::PolicySet(policy_tools_change(
                                                    &slug,
                                                    &nd,
                                                    &s(e, "revision"),
                                                )));
                                            }
                                        }
                                    });
                                });
                            }
                        }
                        _ => {
                            if btn(ui, wide, "Load tools") {
                                act = Some(Act::ConnTools(slug.clone()));
                            }
                        }
                    }
                });
            return act;
        }
        // Directory.
        let mut cats: Vec<String> = catalog.iter().map(|c| s(c, "category")).collect();
        cats.sort();
        cats.dedup();
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut m.conn_filter)
                    .hint_text("Search connectors")
                    .desired_width(if wide { 280.0 } else { 200.0 }),
            );
            let cur = if m.conn_cat.is_empty() {
                "All categories".to_string()
            } else {
                m.conn_cat.clone()
            };
            egui::ComboBox::from_id_salt("mkt_conn_cat")
                .selected_text(cur)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(m.conn_cat.is_empty(), "All categories")
                        .clicked()
                    {
                        m.conn_cat.clear();
                    }
                    for c in &cats {
                        if ui.selectable_label(m.conn_cat == *c, c).clicked() {
                            m.conn_cat = c.clone();
                        }
                    }
                });
            let active = accounts
                .iter()
                .filter(|a| s(a, "status") == "active")
                .count();
            ui.label(
                RichText::new(format!("{} available, {active} connected", catalog.len()))
                    .color(sub_color(wide)),
            );
        });
        let f = m.conn_filter.trim().to_lowercase();
        let rows: Vec<&Value> = catalog
            .iter()
            .filter(|c| {
                (m.conn_cat.is_empty() || s(c, "category") == m.conn_cat)
                    && (f.is_empty()
                        || format!("{} {}", s(c, "name"), s(c, "description"))
                            .to_lowercase()
                            .contains(&f))
            })
            .collect();
        if rows.is_empty() {
            ui.label(
                RichText::new(if catalog.is_empty() {
                    "The gateway returned no connectors."
                } else {
                    "No connectors match."
                })
                .color(MUTED),
            );
        }
        let row_h = if wide { 58.0 } else { 66.0 };
        egui::ScrollArea::vertical()
            .id_salt("mkt_conn_list")
            .auto_shrink(false)
            .show_rows(ui, row_h, rows.len(), |ui, range| {
                for i in range {
                    let c = rows[i];
                    let slug = s(c, "slug");
                    let n = accounts
                        .iter()
                        .filter(|a| s(a, "connector") == slug && s(a, "status") == "active")
                        .count();
                    let allowed = effective
                        .as_ref()
                        .map(|e| connector_allowed(e, &slug))
                        .unwrap_or(true);
                    let r = ui
                        .scope(|ui| {
                            ui.set_min_height(row_h);
                            ui.set_max_height(row_h);
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.set_width((ui.available_width() - 90.0).max(60.0));
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(s(c, "name"))
                                                .font(title_font(wide, 17.0)),
                                        )
                                        .truncate(),
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(s(c, "description"))
                                                .size(13.0)
                                                .color(sub_color(wide)),
                                        )
                                        .truncate(),
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(s(c, "category")).size(11.5).color(MUTED),
                                        )
                                        .truncate(),
                                    );
                                });
                                if n > 0 {
                                    badge(ui, wide, &format!("{n} connected"));
                                }
                                if !allowed {
                                    badge(ui, wide, "blocked");
                                }
                            });
                        })
                        .response
                        .interact(Sense::click());
                    if r.clicked() {
                        m.conn_sel = Some(slug.clone());
                        act = Some(Act::ConnTools(slug));
                    }
                }
            });
        act
    }

    // ── Messaging ─────────────────────────────────────────────────────────────────────────
    fn mkt_messaging(&mut self, ui: &mut egui::Ui) -> Option<Act> {
        let wide = self.wide;
        let m = &mut self.mkt;
        let mut act = None;
        let Some(list) = m.platforms.as_ref() else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Loading messaging platforms...");
            });
            return act;
        };
        let up = list.iter().filter(|p| s(p, "state") == "connected").count();
        ui.label(
            RichText::new(format!("{} platforms, {up} connected", list.len()))
                .color(sub_color(wide)),
        );
        if list.is_empty() {
            ui.label(RichText::new("The gateway lists no messaging platforms.").color(MUTED));
        }
        egui::ScrollArea::vertical()
            .id_salt("mkt_msg")
            .auto_shrink(false)
            .show(ui, |ui| {
                for p in list {
                    let id = s(p, "id");
                    let enabled = p["enabled"].as_bool().unwrap_or(false);
                    let open = m.plat_open.as_deref() == Some(&id);
                    card(ui, wide, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.set_width((ui.available_width() - 70.0).max(60.0));
                                if ui
                                    .add(
                                        egui::Label::new(
                                            RichText::new(s(p, "name"))
                                                .font(title_font(wide, 18.0)),
                                        )
                                        .truncate()
                                        .sense(Sense::click()),
                                    )
                                    .clicked()
                                {
                                    m.plat_open = if open { None } else { Some(id.clone()) };
                                }
                                ui.horizontal_wrapped(|ui| {
                                    badge(ui, wide, &s(p, "state").replace('_', " "));
                                    if p["configured"].as_bool() == Some(true) {
                                        badge(ui, wide, "configured");
                                    }
                                });
                                if !s(p, "error_message").is_empty() {
                                    ui.label(
                                        RichText::new(s(p, "error_message"))
                                            .size(12.5)
                                            .color(Color32::LIGHT_RED),
                                    );
                                }
                            });
                            if switch(ui, wide, enabled) {
                                act = Some(Act::PlatformToggle(id.clone(), !enabled));
                            }
                        });
                        if open {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(s(p, "description"))
                                        .size(13.5)
                                        .color(sub_color(wide)),
                                )
                                .wrap(),
                            );
                            let mut env = serde_json::Map::new();
                            for e in p["env_vars"].as_array().into_iter().flatten() {
                                let k = s(e, "key");
                                let pw = e["is_password"].as_bool() == Some(true);
                                let set = e["is_set"].as_bool() == Some(true);
                                ui.label(
                                    RichText::new(format!(
                                        "{}{}",
                                        s(e, "prompt"),
                                        if e["required"].as_bool() == Some(true) {
                                            " (required)"
                                        } else {
                                            ""
                                        }
                                    ))
                                    .size(13.0),
                                );
                                let hint = if set {
                                    if pw {
                                        "set; type to replace".to_string()
                                    } else {
                                        s(e, "redacted_value")
                                    }
                                } else {
                                    "not set".into()
                                };
                                let buf = m.plat_env.entry(format!("{id}/{k}")).or_default();
                                ui.add(
                                    egui::TextEdit::singleline(buf)
                                        .password(pw)
                                        .hint_text(hint)
                                        .desired_width(f32::INFINITY),
                                );
                                if !buf.trim().is_empty() {
                                    env.insert(k, json!(buf.trim()));
                                }
                            }
                            ui.horizontal_wrapped(|ui| {
                                if !env.is_empty() && primary(ui, wide, true, "Save") {
                                    act = Some(Act::PlatformSave(
                                        id.clone(),
                                        Value::Object(env.clone()),
                                    ));
                                }
                                let d = s(p, "docs_url");
                                if !d.is_empty() && btn(ui, wide, "Setup guide") {
                                    act = Some(Act::Open(d));
                                }
                            });
                        }
                    });
                }
            });
        act
    }

    // ── Toolsets (+ MCP servers) ──────────────────────────────────────────────────────────
    fn mkt_toolsets(&mut self, ui: &mut egui::Ui) -> Option<Act> {
        let wide = self.wide;
        let m = &mut self.mkt;
        let mut act = None;
        let Some(list) = m.toolsets.as_ref() else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Loading toolsets...");
            });
            return act;
        };
        let on = list
            .iter()
            .filter(|t| t["enabled"].as_bool() == Some(true))
            .count();
        ui.label(
            RichText::new(format!("{} toolsets, {on} enabled", list.len())).color(sub_color(wide)),
        );
        egui::ScrollArea::vertical()
            .id_salt("mkt_tools")
            .auto_shrink(false)
            .show(ui, |ui| {
                for t in list {
                    let name = s(t, "name");
                    let enabled = t["enabled"].as_bool() == Some(true);
                    let open = m.toolset_open.as_deref() == Some(&name);
                    let tools: Vec<String> = t["tools"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect();
                    card(ui, wide, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.set_width((ui.available_width() - 70.0).max(60.0));
                                if ui
                                    .add(
                                        egui::Label::new(
                                            RichText::new(s(t, "label"))
                                                .font(title_font(wide, 18.0)),
                                        )
                                        .truncate()
                                        .sense(Sense::click()),
                                    )
                                    .clicked()
                                {
                                    m.toolset_open = if open { None } else { Some(name.clone()) };
                                }
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(s(t, "description"))
                                            .size(13.0)
                                            .color(sub_color(wide)),
                                    )
                                    .truncate(),
                                );
                                ui.horizontal_wrapped(|ui| {
                                    badge(ui, wide, &s(t, "platform_label"));
                                    badge(ui, wide, &format!("{} tools", tools.len()));
                                    if t["configured"].as_bool() == Some(false) {
                                        badge(ui, wide, "needs setup");
                                    }
                                });
                            });
                            if switch(ui, wide, enabled) {
                                act = Some(Act::ToolsetToggle(name.clone(), !enabled));
                            }
                        });
                        if open {
                            ui.label(
                                RichText::new(tools.join(", "))
                                    .size(12.5)
                                    .color(sub_color(wide)),
                            );
                        }
                    });
                }
                ui.add_space(8.0);
                ui.label(RichText::new("MCP servers").font(title_font(wide, 18.0)));
                match m.mcp.as_ref() {
                    None => {
                        ui.spinner();
                    }
                    Some(l) if l.is_empty() => {
                        ui.label(RichText::new("No MCP servers configured.").color(MUTED));
                    }
                    Some(l) => {
                        for sv in l {
                            let name = s(sv, "name");
                            let live = m.mcp_status.iter().find(|x| s(x, "name") == name);
                            card(ui, wide, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(RichText::new(&name).font(title_font(wide, 16.5)));
                                    badge(ui, wide, &s(sv, "transport"));
                                    badge(
                                        ui,
                                        wide,
                                        if sv["enabled"].as_bool() == Some(false) {
                                            "disabled"
                                        } else {
                                            "enabled"
                                        },
                                    );
                                    if let Some(x) = live {
                                        badge(ui, wide, &s(x, "status"));
                                    }
                                    if !s(sv, "plugin").is_empty() {
                                        badge(ui, wide, "from plugin");
                                    }
                                });
                                let target = if s(sv, "url").is_empty() {
                                    s(sv, "command")
                                } else {
                                    s(sv, "url")
                                };
                                ui.label(RichText::new(target).size(12.5).color(sub_color(wide)));
                                if s(sv, "plugin").is_empty() {
                                    if m.confirm_mcp.as_deref() == Some(&name) {
                                        ui.horizontal(|ui| {
                                            if primary(ui, wide, true, "Confirm remove") {
                                                act = Some(Act::McpRemove(name.clone()));
                                                m.confirm_mcp = None;
                                            }
                                            if btn(ui, wide, "Cancel") {
                                                m.confirm_mcp = None;
                                            }
                                        });
                                    } else if btn(ui, wide, "Remove") {
                                        m.confirm_mcp = Some(name.clone());
                                    }
                                }
                            });
                        }
                    }
                }
            });
        act
    }
}

/// One REST call with any verb the official app uses; mirrors `rest_call` in lib.rs plus PUT/DELETE.
fn http_json(
    base: &str,
    token: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Result<Value, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .http_status_as_error(false)
        .build()
        .into();
    let url = format!("{}{path}", base.trim().trim_end_matches('/'));
    let b = body.unwrap_or_else(|| json!({}));
    let resp = match method {
        "GET" => agent
            .get(&url)
            .header("X-Hermes-Session-Token", token)
            .call(),
        "DELETE" => agent
            .delete(&url)
            .header("X-Hermes-Session-Token", token)
            .call(),
        "PUT" => agent
            .put(&url)
            .header("X-Hermes-Session-Token", token)
            .send_json(&b),
        "POST" => agent
            .post(&url)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alias_rules() {
        assert!(alias_ok("work-2"));
        assert!(!alias_ok(""));
        assert!(!alias_ok("-x"));
        assert!(!alias_ok("Upper"));
        assert!(!alias_ok(&"a".repeat(33)));
    }

    #[test]
    fn policy_modes() {
        let deny = json!({"mode": "deny", "disabled_connectors": ["slack"], "tools": {"airtable": ["AIRTABLE_CREATE_BASE"]}, "revision": "R"});
        assert!(!connector_allowed(&deny, "slack"));
        assert!(connector_allowed(&deny, "airtable"));
        assert_eq!(
            disabled_tools(&deny, "airtable"),
            Some(vec!["AIRTABLE_CREATE_BASE".to_string()])
        );
        let allow = json!({"mode": "allow", "connectors": ["airtable"], "tools": {}});
        assert!(connector_allowed(&allow, "airtable"));
        assert!(!connector_allowed(&allow, "slack"));
        assert_eq!(disabled_tools(&allow, "airtable"), None);
        assert!(!connector_allowed(&json!({"mode": "deny-all"}), "x"));
        assert!(connector_allowed(&json!({"mode": "unrestricted"}), "x"));
    }

    #[test]
    fn policy_bodies() {
        let c = policy_connector_change("slack", false, "01ABC");
        assert_eq!(c["change"]["type"], "connector");
        assert_eq!(c["change"]["enabled"], false);
        assert_eq!(c["expected_revision"], "01ABC");
        let t = policy_tools_change("airtable", &["A".into()], "R");
        assert_eq!(t["change"]["disabled_tools"], json!(["A"]));
    }

    #[test]
    fn install_arg_choice() {
        assert_eq!(install_args("owner/repo")["identifier"], "owner/repo");
        assert_eq!(
            install_args("https://github.com/a/b")["identifier"],
            "https://github.com/a/b"
        );
        assert_eq!(install_args("kanban-pro")["catalog_name"], "kanban-pro");
    }

    #[test]
    fn setting_types() {
        assert_eq!(coerce_setting("boolean", "true"), Some(json!(true)));
        assert_eq!(coerce_setting("number", "3"), Some(json!(3)));
        assert_eq!(coerce_setting("number", "0.5"), Some(json!(0.5)));
        assert_eq!(coerce_setting("number", "x"), None);
        assert_eq!(coerce_setting("json", "{}"), None);
    }

    #[test]
    fn url_encoding() {
        assert_eq!(urlenc("a b&c"), "a%20b%26c");
    }
}
