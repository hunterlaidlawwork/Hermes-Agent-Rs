//! Hermes Market screen: tabs Skills | Plugins | Connectors | Messaging | Toolsets.
//! WORKER-OWNED FILE: edit only this file (see WORKERS.md). Everything in the parent module is reachable via `super::*`.
//!
//! Gateway surface used (all session-less, all scoped with an optional `profile`):
//! - Skills: REST `GET /api/skills?profile=…` (list with `enabled` per profile),
//!   `PUT /api/skills/toggle {name, enabled}?profile=…` (enable/disable),
//!   RPC `skills.manage {action: "browse"|"inspect"|"install", …}` (hub; RPC `search` is broken upstream,
//!   so browse pages are loaded and filtered locally).
//! - Plugins: RPC `plugins.manage {action: "list"|"toggle", …}`.
//! - Connectors: RPC `connectors.catalog`, `connectors.list {owner: {type: "account"}}`,
//!   `connectors.accounts`, `connectors.tools {slug, refresh}`, `connectors.policy.get`,
//!   `connectors.policy.set {change, expected_revision}`, `connectors.connect {owner, connectors, reconnect}`,
//!   `connectors.operation.status`, `connectors.operation.wake`, `connectors.accounts.rename`,
//!   `connectors.accounts.remove`.
//! - Messaging: REST `GET /api/messaging/platforms?profile=…` (setup status only; no writes here).
//! - Toolsets: RPC `tools.list` and `tools.configure {action: "enable"|"disable", names: [name]}`.
//!   `tools.list` has no `profile` parameter, so the Toolsets tab always reads the gateway's launch profile.
use super::*;
use serde_json::{json, Value};
use std::sync::mpsc::channel;
use std::time::Duration;

const HUB_PAGE_SIZE: u64 = 40;

// ── look ─────────────────────────────────────────────────────────────────────────────────────
#[derive(Clone, Copy)]
struct Look {
    fg: Color32,
    sub: Color32,
    card: Color32,
    border: Color32,
    accent: Color32,
    active: Color32,
    bubble: Color32,
}

/// Phone = black + Lora + rounded cards; desktop = official violet palette (`self.wide`).
fn look(wide: bool) -> Look {
    if wide {
        Look {
            fg: D_FG,
            sub: D_SUB,
            card: D_CARD,
            border: D_BORDER,
            accent: D_PRIMARY,
            active: D_ACTIVE,
            bubble: D_PANEL,
        }
    } else {
        Look {
            fg: Color32::from_rgb(236, 236, 238),
            sub: MUTED,
            card: CARD,
            border: Color32::from_rgb(52, 52, 56),
            accent: ACCENT,
            active: BUBBLE,
            bubble: BUBBLE,
        }
    }
}

/// Tab / sub-tab pill. Touch height on phone (44) vs compact on desktop.
fn pill(ui: &mut egui::Ui, label: &str, on: bool, l: Look, wide: bool) -> egui::Response {
    let h = if wide { 34.0 } else { 44.0 };
    let text = RichText::new(label)
        .size(if wide { 15.0 } else { 16.0 })
        .color(if on { Color32::WHITE } else { l.fg });
    let b = egui::Button::new(text)
        .fill(if on { l.active } else { l.card })
        .stroke(Stroke::new(1.0, if on { l.accent } else { l.border }))
        .corner_radius(18)
        .min_size(egui::vec2(0.0, h));
    ui.add(b)
}

fn btn(
    ui: &mut egui::Ui,
    label: &str,
    on: bool,
    enabled: bool,
    l: Look,
    wide: bool,
) -> egui::Response {
    let h = if wide { 30.0 } else { 44.0 };
    let text = RichText::new(label).size(if wide { 14.0 } else { 16.0 });
    let b = egui::Button::new(text)
        .fill(if on {
            l.accent.gamma_multiply(0.45)
        } else {
            l.bubble
        })
        .stroke(Stroke::new(1.0, if on { l.accent } else { l.border }))
        .corner_radius(10)
        .min_size(egui::vec2(0.0, h));
    ui.add_enabled(enabled, b)
}

fn card(l: Look, ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(l.card)
        .stroke(Stroke::new(1.0, l.border))
        .corner_radius(14)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

// ── data ─────────────────────────────────────────────────────────────────────────────────────
#[derive(PartialEq, Clone, Copy, Default)]
enum Tab {
    #[default]
    Skills,
    Plugins,
    Connectors,
    Messaging,
    Toolsets,
}

#[derive(PartialEq, Clone, Copy, Default)]
enum SkillSub {
    #[default]
    Installed,
    Hub,
}

#[derive(Clone, Default)]
struct SkillRow {
    name: String,
    category: String,
    desc: String,
    enabled: bool,
    usage: u64,
    provenance: String,
    locked: bool,
}

#[derive(Clone, Default)]
struct HubItem {
    name: String,
    identifier: String,
    description: String,
    source: String,
    trust: String,
}

#[derive(Clone, Default)]
struct PluginItem {
    key: String,
    name: String,
    version: String,
    source: String,
    enabled: bool,
    tools: usize,
    desc: String,
}

#[derive(Clone, Default)]
struct CatalogRow {
    slug: String,
    name: String,
    description: String,
    category: String,
}

#[derive(Clone, Default)]
struct ConnStateRow {
    connector: String,
    enabled: bool,
    connected: bool,
    status: String,
    status_reason: String,
}

/// Catalog row joined with this account's connection state.
#[derive(Clone, Default)]
struct ConnView {
    slug: String,
    name: String,
    description: String,
    category: String,
    enabled: bool,
    connected: bool,
    status: String,
    status_reason: String,
}

#[derive(Clone, Default)]
struct AcctRow {
    id: String,
    connector: String,
    status: String,
    label: String,
    alias: String,
    active: bool,
    disabled: bool,
}

#[derive(Clone, Default)]
struct ToolItem {
    slug: String,
    name: String,
    description: String,
    facet: String,
}

#[derive(Clone, Default)]
struct PolicyLayer {
    kind: String,
    revision: String,
    mode: String,
    allowed: Vec<String>,
    denied: Vec<String>,
    tools: Vec<(String, Vec<String>)>,
    tag_enable: Vec<String>,
    tag_disable: Vec<String>,
}

impl PolicyLayer {
    /// Same reading as the desktop's `layerAllows`: allow-list when mode is allow, deny-list when deny.
    fn allows(&self, slug: &str) -> bool {
        match self.mode.as_str() {
            "unrestricted" => true,
            "deny-all" => false,
            "allow" => self.allowed.iter().any(|s| s == slug),
            "deny" => !self.denied.iter().any(|s| s == slug),
            _ => true,
        }
    }

    fn disabled_tools(&self, slug: &str) -> Vec<String> {
        self.tools
            .iter()
            .find(|(c, _)| c == slug)
            .map(|(_, t)| t.clone())
            .unwrap_or_default()
    }
}

#[derive(Clone, Default)]
struct Policy {
    layers: Vec<PolicyLayer>,
    effective_mode: String,
    effective_revision: String,
}

impl Policy {
    fn member(&self) -> Option<&PolicyLayer> {
        self.layers.iter().find(|l| l.kind == "member")
    }

    fn member_revision(&self) -> Option<String> {
        self.member()
            .map(|l| l.revision.clone())
            .filter(|r| !r.is_empty())
    }

    fn member_enables(&self, slug: &str) -> bool {
        self.member().is_none_or(|l| l.allows(slug))
    }

    /// An org or role layer blocks it: the per-agent switch cannot lift that.
    fn org_locks(&self, slug: &str) -> bool {
        self.layers
            .iter()
            .any(|l| l.kind != "member" && !l.allows(slug))
    }

    fn member_disabled_tools(&self, slug: &str) -> Vec<String> {
        self.member()
            .map(|l| l.disabled_tools(slug))
            .unwrap_or_default()
    }
}

#[derive(Clone, Default)]
struct OpTarget {
    name: String,
    action: String,
    state: String,
    connect_url: String,
    instructions: String,
    detail: String,
}

#[derive(Clone, Default)]
struct ConnectOp {
    op_id: String,
    settled: bool,
    targets: Vec<OpTarget>,
}

#[derive(Clone, Default)]
struct MsgEnv {
    key: String,
    required: bool,
    is_set: bool,
    is_password: bool,
}

#[derive(Clone, Default)]
struct MsgPlatform {
    id: String,
    name: String,
    description: String,
    enabled: bool,
    configured: bool,
    running: bool,
    state: String,
    error: String,
    env: Vec<MsgEnv>,
    docs_url: String,
}

#[derive(Clone, Default)]
struct ToolsetItem {
    name: String,
    description: String,
    enabled: bool,
    tool_count: usize,
    tools: Vec<String>,
}

// ── parsing (pure; unit-tested on real gateway payloads) ─────────────────────────────────────
fn arr(v: &Value) -> &[Value] {
    v.as_array().map(|a| a.as_slice()).unwrap_or(&[])
}

fn s_of(v: &Value, k: &str) -> String {
    text_of(&v[k])
}

fn parse_skills(v: &Value) -> Vec<SkillRow> {
    arr(v)
        .iter()
        .map(|s| SkillRow {
            name: s_of(s, "name"),
            category: s_of(s, "category"),
            desc: s_of(s, "description"),
            enabled: s["enabled"].as_bool().unwrap_or(true),
            usage: s["usage"].as_u64().unwrap_or(0),
            provenance: s_of(s, "provenance"),
            locked: s["locked"].as_bool().unwrap_or(false),
        })
        .filter(|s| !s.name.is_empty())
        .collect()
}

fn parse_hub(v: &Value) -> (Vec<HubItem>, u64, u64, u64) {
    let items = arr(&v["items"])
        .iter()
        .map(|i| HubItem {
            name: s_of(i, "name"),
            identifier: s_of(i, "identifier"),
            description: s_of(i, "description"),
            source: s_of(i, "source"),
            trust: s_of(i, "trust"),
        })
        .filter(|i| !i.name.is_empty() || !i.identifier.is_empty())
        .collect();
    (
        items,
        v["page"].as_u64().unwrap_or(1),
        v["total_pages"].as_u64().unwrap_or(1),
        v["total"].as_u64().unwrap_or(0),
    )
}

/// `skills.manage {action: "inspect"}` → a readable preview of the SKILL.md (bounded).
fn parse_hub_info(v: &Value) -> String {
    let info = &v["info"];
    let desc = s_of(info, "description");
    let source = s_of(info, "source");
    let tags: Vec<String> = arr(&info["tags"])
        .iter()
        .map(text_of)
        .filter(|t| !t.is_empty())
        .collect();
    let preview = s_of(info, "skill_md_preview");
    let mut out = String::new();
    if !desc.is_empty() {
        out.push_str(&desc);
        out.push('\n');
    }
    if !source.is_empty() || !tags.is_empty() {
        out.push_str(&format!("{} · {}\n", source, tags.join(", ")));
    }
    if !preview.is_empty() {
        out.extend(preview.chars().take(1400));
    }
    out.trim().to_string()
}

fn parse_plugins(v: &Value) -> Vec<PluginItem> {
    arr(&v["plugins"])
        .iter()
        .map(|p| PluginItem {
            key: s_of(p, "key"),
            name: s_of(p, "name"),
            version: s_of(p, "version"),
            source: s_of(p, "source"),
            enabled: p["status"].as_str() == Some("enabled"),
            tools: p["tools"].as_array().map(|t| t.len()).unwrap_or(0),
            desc: s_of(p, "description"),
        })
        .filter(|p| !p.name.is_empty())
        .collect()
}

fn parse_catalog(v: &Value) -> Vec<CatalogRow> {
    arr(&v["connectors"])
        .iter()
        .map(|c| CatalogRow {
            slug: s_of(c, "slug"),
            name: s_of(c, "name"),
            description: s_of(c, "description"),
            category: s_of(c, "category"),
        })
        .filter(|c| !c.slug.is_empty())
        .collect()
}

fn parse_conn_list(v: &Value) -> Vec<ConnStateRow> {
    arr(&v["connectors"])
        .iter()
        .map(|c| ConnStateRow {
            connector: s_of(c, "connector"),
            enabled: c["enabled"].as_bool().unwrap_or(true),
            connected: c["connected"].as_bool().unwrap_or(false),
            status: s_of(c, "connection_status"),
            status_reason: s_of(c, "status_reason"),
        })
        .filter(|c| !c.connector.is_empty())
        .collect()
}

/// Catalog order first (it carries name/category/description), then any connection row the catalog lacks.
fn join_connectors(cat: &[CatalogRow], list: &[ConnStateRow]) -> Vec<ConnView> {
    let mut out: Vec<ConnView> = cat
        .iter()
        .map(|c| {
            let st = list.iter().find(|l| l.connector == c.slug);
            ConnView {
                slug: c.slug.clone(),
                name: if c.name.is_empty() {
                    c.slug.clone()
                } else {
                    c.name.clone()
                },
                description: c.description.clone(),
                category: c.category.clone(),
                enabled: st.map(|s| s.enabled).unwrap_or(true),
                connected: st.map(|s| s.connected).unwrap_or(false),
                status: st.map(|s| s.status.clone()).unwrap_or_default(),
                status_reason: st.map(|s| s.status_reason.clone()).unwrap_or_default(),
            }
        })
        .collect();
    for l in list {
        if !cat.iter().any(|c| c.slug == l.connector) {
            out.push(ConnView {
                slug: l.connector.clone(),
                name: l.connector.clone(),
                description: String::new(),
                category: String::new(),
                enabled: l.enabled,
                connected: l.connected,
                status: l.status.clone(),
                status_reason: l.status_reason.clone(),
            });
        }
    }
    out
}

fn parse_accounts(v: &Value) -> Vec<AcctRow> {
    arr(&v["accounts"])
        .iter()
        .map(|a| AcctRow {
            id: s_of(a, "connection_id"),
            connector: s_of(a, "connector"),
            status: s_of(a, "status"),
            label: s_of(a, "label"),
            alias: s_of(a, "alias"),
            active: a["active"].as_bool().unwrap_or(false),
            disabled: a["disabled"].as_bool().unwrap_or(false),
        })
        .filter(|a| !a.id.is_empty())
        .collect()
}

fn parse_tools(v: &Value) -> Vec<ToolItem> {
    arr(&v["tools"])
        .iter()
        .map(|t| ToolItem {
            slug: s_of(t, "slug"),
            name: s_of(t, "name"),
            description: s_of(t, "description"),
            facet: s_of(t, "facet"),
        })
        .filter(|t| !t.slug.is_empty() || !t.name.is_empty())
        .collect()
}

fn parse_policy(v: &Value) -> Policy {
    let strings = |x: &Value| -> Vec<String> {
        arr(x)
            .iter()
            .map(text_of)
            .filter(|s| !s.is_empty())
            .collect()
    };
    let layers = arr(&v["layers"])
        .iter()
        .map(|l| {
            let b = &l["body"];
            let mut tools: Vec<(String, Vec<String>)> = b["tools"]
                .as_object()
                .map(|m| m.iter().map(|(k, val)| (k.clone(), strings(val))).collect())
                .unwrap_or_default();
            tools.sort_by(|a, b| a.0.cmp(&b.0));
            PolicyLayer {
                kind: s_of(l, "kind"),
                revision: s_of(l, "revision"),
                mode: s_of(b, "mode"),
                allowed: strings(&b["connectors"]),
                denied: strings(&b["disabled_connectors"]),
                tools,
                tag_enable: strings(&b["tags"]["enable"]),
                tag_disable: strings(&b["tags"]["disable"]),
            }
        })
        .collect();
    let e = &v["effective"];
    Policy {
        layers,
        effective_mode: s_of(e, "mode"),
        effective_revision: s_of(e, "revision"),
    }
}

fn parse_op(v: &Value) -> ConnectOp {
    let targets = arr(&v["targets"])
        .iter()
        .map(|t| OpTarget {
            name: s_of(t, "name"),
            action: s_of(t, "action"),
            state: s_of(t, "state"),
            connect_url: s_of(t, "connect_url"),
            instructions: s_of(t, "instructions"),
            detail: s_of(t, "detail"),
        })
        .collect();
    ConnectOp {
        op_id: s_of(v, "op_id"),
        settled: v["settled"].as_bool().unwrap_or(false) || v["status"].as_str() == Some("settled"),
        targets,
    }
}

fn parse_msg(v: &Value) -> (Vec<MsgPlatform>, Vec<(String, String)>) {
    let plats = arr(&v["platforms"])
        .iter()
        .map(|p| {
            let msg = s_of(p, "error_message");
            let code = s_of(p, "error_code");
            MsgPlatform {
                id: s_of(p, "id"),
                name: s_of(p, "name"),
                description: s_of(p, "description"),
                enabled: p["enabled"].as_bool().unwrap_or(false),
                configured: p["configured"].as_bool().unwrap_or(false),
                running: p["gateway_running"].as_bool().unwrap_or(false),
                state: s_of(p, "state"),
                error: if msg.is_empty() { code } else { msg },
                env: arr(&p["env_vars"])
                    .iter()
                    .map(|e| MsgEnv {
                        key: s_of(e, "key"),
                        required: e["required"].as_bool().unwrap_or(false),
                        is_set: e["is_set"].as_bool().unwrap_or(false),
                        is_password: e["is_password"].as_bool().unwrap_or(false),
                    })
                    .collect(),
                docs_url: s_of(p, "docs_url"),
            }
        })
        .filter(|p| !p.id.is_empty())
        .collect();
    let avail = arr(&v["available"])
        .iter()
        .map(|a| (s_of(a, "title"), s_of(a, "summary")))
        .filter(|(t, _)| !t.is_empty())
        .collect();
    (plats, avail)
}

fn parse_toolsets(v: &Value) -> Vec<ToolsetItem> {
    arr(&v["toolsets"])
        .iter()
        .map(|t| ToolsetItem {
            name: s_of(t, "name"),
            description: s_of(t, "description"),
            enabled: t["enabled"].as_bool().unwrap_or(false),
            tool_count: t["tool_count"].as_u64().unwrap_or(0) as usize,
            tools: arr(&t["tools"]).iter().map(text_of).collect(),
        })
        .filter(|t| !t.name.is_empty())
        .collect()
}

/// Contract `ConnectorAlias`: `^[a-z0-9][a-z0-9-]{0,31}$`.
fn valid_alias(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

fn short(s: &str) -> String {
    s.chars().take(10).collect()
}

/// Percent-encode a query value (profile names can contain anything).
fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

// ── HTTP: the parent `rest_call` has no PUT, and skills toggle / toolset toggle need it ──────
fn mkt_api(
    base: &str,
    token: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Result<Value, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .http_status_as_error(false)
        .build()
        .into();
    let url = format!("{}{path}", base.trim().trim_end_matches('/'));
    let resp = match (method, body) {
        ("GET", _) => agent
            .get(&url)
            .header("X-Hermes-Session-Token", token)
            .call(),
        ("POST", Some(b)) => agent
            .post(&url)
            .header("X-Hermes-Session-Token", token)
            .send_json(&b),
        ("PUT", Some(b)) => agent
            .put(&url)
            .header("X-Hermes-Session-Token", token)
            .send_json(&b),
        ("PATCH", Some(b)) => agent
            .patch(&url)
            .header("X-Hermes-Session-Token", token)
            .send_json(&b),
        ("DELETE", _) => agent
            .delete(&url)
            .header("X-Hermes-Session-Token", token)
            .call(),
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

// ── state ────────────────────────────────────────────────────────────────────────────────────
#[derive(Default)]
pub(crate) struct State {
    tab: Tab,
    /// `None` = the gateway's default profile; `Some(name)` = another profile on the same gateway.
    subject: Option<String>,

    // skills — installed
    skills_sub: SkillSub,
    skill_q: String,
    skills: Vec<SkillRow>,
    skills_loaded: bool,
    skills_rx: Option<Answer>,
    skill_toggle_rx: Option<Answer>,

    // skills — hub
    hub_loaded: bool,
    hub_q: String,
    hub_items: Vec<HubItem>,
    hub_page: u64,
    hub_pages: u64,
    hub_total: u64,
    hub_append: bool,
    hub_rx: Option<Answer>,
    hub_sel: Option<usize>,
    hub_preview: String,
    hub_inspect_rx: Option<Answer>,
    hub_install_rx: Option<Answer>,
    installing: String,

    // plugins
    plugin_q: String,
    plugins: Vec<PluginItem>,
    plugins_loaded: bool,
    plugins_rx: Option<Answer>,
    plugin_toggle_rx: Option<Answer>,

    // connectors
    conn_filter: String,
    conn_catalog: Vec<CatalogRow>,
    conn_map: Vec<ConnStateRow>,
    conn_view: Vec<ConnView>,
    accounts: Vec<AcctRow>,
    policy: Policy,
    conn_loaded: bool,
    conn_catalog_rx: Option<Answer>,
    conn_list_rx: Option<Answer>,
    conn_accounts_rx: Option<Answer>,
    conn_policy_rx: Option<Answer>,
    conn_sel: Option<String>,
    conn_tools: Vec<ToolItem>,
    conn_tools_for: String,
    conn_tools_version: String,
    conn_tools_rx: Option<Answer>,
    op: Option<ConnectOp>,
    conn_connect_rx: Option<Answer>,
    conn_op_rx: Option<Answer>,
    conn_wake_rx: Option<Answer>,
    conn_policy_set_rx: Option<Answer>,
    rename_for: String,
    rename_text: String,
    rename_rx: Option<Answer>,
    remove_for: String,
    remove_rx: Option<Answer>,

    // messaging
    msg: Vec<MsgPlatform>,
    msg_available: Vec<(String, String)>,
    msg_loaded: bool,
    msg_rx: Option<Answer>,

    // toolsets
    toolset_q: String,
    toolsets: Vec<ToolsetItem>,
    toolsets_loaded: bool,
    toolsets_rx: Option<Answer>,
    toolset_toggle_rx: Option<Answer>,
    toolset_open: String,
}

impl HermesApp {
    /// Called each time the user navigates to this screen: kick off loads here.
    pub(crate) fn market_open(&mut self) {
        self.mkt.skills_loaded = false;
        self.mkt.plugins_loaded = false;
        self.mkt.conn_loaded = false;
        self.mkt.msg_loaded = false;
        self.mkt.toolsets_loaded = false;
        self.market_ensure();
    }

    pub(crate) fn market_ui(&mut self, ui: &mut egui::Ui) {
        self.market_poll();
        if self.header(ui, "Hermes Market") {
            return;
        }
        self.status_line(ui);
        let wide = self.wide;
        let l = look(wide);
        if self.conn != Conn::On || self.client.is_none() {
            ui.add(
                egui::Label::new(
                    RichText::new("Not connected to the gateway. Connect in Settings first.")
                        .color(l.sub)
                        .size(16.0),
                )
                .wrap(),
            );
            return;
        }
        ui.horizontal_wrapped(|ui| {
            for (t, label) in [
                (Tab::Skills, "Skills"),
                (Tab::Plugins, "Plugins"),
                (Tab::Connectors, "Connectors"),
                (Tab::Messaging, "Messaging"),
                (Tab::Toolsets, "Toolsets"),
            ] {
                if pill(ui, label, self.mkt.tab == t, l, wide).clicked() && self.mkt.tab != t {
                    self.mkt.tab = t;
                }
            }
        });
        self.market_ensure();
        if self.mkt.tab != Tab::Toolsets {
            self.mkt_scope_ui(ui);
        }
        match self.mkt.tab {
            Tab::Skills => self.mkt_skills_ui(ui),
            Tab::Plugins => self.mkt_plugins_ui(ui),
            Tab::Connectors => self.mkt_connectors_ui(ui),
            Tab::Messaging => self.mkt_messaging_ui(ui),
            Tab::Toolsets => self.mkt_toolsets_ui(ui),
        }
    }

    fn market_ensure(&mut self) {
        if self.conn != Conn::On || self.client.is_none() {
            return;
        }
        match self.mkt.tab {
            Tab::Skills => {
                if !self.mkt.skills_loaded && self.mkt.skills_rx.is_none() {
                    self.mkt_load_skills();
                }
            }
            Tab::Plugins => {
                if !self.mkt.plugins_loaded && self.mkt.plugins_rx.is_none() {
                    self.mkt_load_plugins();
                }
            }
            Tab::Connectors => {
                if !self.mkt.conn_loaded {
                    self.mkt_load_connectors();
                }
            }
            Tab::Messaging => {
                if !self.mkt.msg_loaded && self.mkt.msg_rx.is_none() {
                    self.mkt_load_msg();
                }
            }
            Tab::Toolsets => {
                if !self.mkt.toolsets_loaded && self.mkt.toolsets_rx.is_none() {
                    self.mkt_load_toolsets();
                }
            }
        }
    }

    fn mkt_params(&self, mut v: Value) -> Value {
        if let Some(p) = &self.mkt.subject {
            v["profile"] = json!(p);
        }
        v
    }

    fn mkt_scope_q(&self) -> String {
        match &self.mkt.subject {
            Some(p) => format!("?profile={}", enc(p)),
            None => String::new(),
        }
    }

    fn mkt_rest(&self, method: &'static str, path: String, body: Option<Value>) -> Answer {
        let (tx, rx) = channel();
        let (base, token, ctx) = (
            self.settings.base_url.clone(),
            self.settings.token.trim().to_string(),
            self.ctx.clone(),
        );
        std::thread::spawn(move || {
            let _ = tx.send(mkt_api(&base, &token, method, &path, body));
            ctx.request_repaint();
        });
        rx
    }

    // ── scope selector ───────────────────────────────────────────────────────────────────────
    fn mkt_scope_ui(&mut self, ui: &mut egui::Ui) {
        if self.profiles.is_empty() {
            return;
        }
        let wide = self.wide;
        let l = look(wide);
        let mut pick: Option<Option<String>> = None;
        {
            let cur = self.mkt.subject.clone();
            ui.horizontal_wrapped(|ui| {
                if pill(ui, "Gateway default", cur.is_none(), l, wide).clicked() && cur.is_some() {
                    pick = Some(None);
                }
                for pr in &self.profiles {
                    let on = cur.as_deref() == Some(pr.name.as_str());
                    let label = if pr.display.is_empty() {
                        pr.name.clone()
                    } else {
                        pr.display.clone()
                    };
                    if pill(ui, &label, on, l, wide).clicked() && !on {
                        pick = Some(Some(pr.name.clone()));
                    }
                }
            });
        }
        if let Some(p) = pick {
            self.mkt.subject = p;
            self.mkt_scope_changed();
        }
    }

    /// Drop everything loaded for the previous profile and reload the current tab.
    fn mkt_scope_changed(&mut self) {
        let m = &mut self.mkt;
        m.skills_loaded = false;
        m.skills.clear();
        m.skills_rx = None;
        m.skill_toggle_rx = None;
        m.hub_loaded = false;
        m.hub_items.clear();
        m.hub_page = 0;
        m.hub_pages = 0;
        m.hub_total = 0;
        m.hub_rx = None;
        m.hub_sel = None;
        m.hub_preview.clear();
        m.hub_inspect_rx = None;
        m.hub_install_rx = None;
        m.plugins_loaded = false;
        m.plugins.clear();
        m.plugins_rx = None;
        m.plugin_toggle_rx = None;
        m.conn_loaded = false;
        m.conn_catalog.clear();
        m.conn_map.clear();
        m.conn_view.clear();
        m.accounts.clear();
        m.policy = Policy::default();
        m.conn_catalog_rx = None;
        m.conn_list_rx = None;
        m.conn_accounts_rx = None;
        m.conn_policy_rx = None;
        m.conn_sel = None;
        m.conn_tools.clear();
        m.conn_tools_for.clear();
        m.conn_tools_version.clear();
        m.conn_tools_rx = None;
        m.op = None;
        m.conn_connect_rx = None;
        m.conn_op_rx = None;
        m.conn_wake_rx = None;
        m.conn_policy_set_rx = None;
        m.rename_for.clear();
        m.rename_text.clear();
        m.rename_rx = None;
        m.remove_for.clear();
        m.remove_rx = None;
        m.msg_loaded = false;
        m.msg.clear();
        m.msg_available.clear();
        m.msg_rx = None;
        self.status.clear();
        self.market_ensure();
    }

    // ── loaders ──────────────────────────────────────────────────────────────────────────────
    fn mkt_load_skills(&mut self) {
        let path = format!("/api/skills{}", self.mkt_scope_q());
        self.mkt.skills_rx = Some(self.mkt_rest("GET", path, None));
        self.mkt.skills_loaded = true;
    }

    fn mkt_load_hub(&mut self, page: u64, append: bool) {
        let Some(c) = self.client.clone() else { return };
        let params =
            self.mkt_params(json!({"action": "browse", "page": page, "page_size": HUB_PAGE_SIZE}));
        self.mkt.hub_append = append;
        self.mkt.hub_rx = Some(c.call("skills.manage", params));
    }

    fn mkt_load_plugins(&mut self) {
        let Some(c) = self.client.clone() else { return };
        let params = self.mkt_params(json!({"action": "list"}));
        self.mkt.plugins_rx = Some(c.call("plugins.manage", params));
        self.mkt.plugins_loaded = true;
    }

    fn mkt_load_connectors(&mut self) {
        let Some(c) = self.client.clone() else { return };
        self.mkt.conn_loaded = true;
        let p = self.mkt_params(json!({}));
        self.mkt.conn_catalog_rx = Some(c.call("connectors.catalog", p));
        let p = self.mkt_params(json!({"owner": {"type": "account"}}));
        self.mkt.conn_list_rx = Some(c.call("connectors.list", p));
        let p = self.mkt_params(json!({}));
        self.mkt.conn_accounts_rx = Some(c.call("connectors.accounts", p));
        let p = self.mkt_params(json!({}));
        self.mkt.conn_policy_rx = Some(c.call("connectors.policy.get", p));
    }

    fn mkt_load_list(&mut self) {
        let Some(c) = self.client.clone() else { return };
        let params = self.mkt_params(json!({"owner": {"type": "account"}}));
        self.mkt.conn_list_rx = Some(c.call("connectors.list", params));
    }

    fn mkt_load_accounts(&mut self) {
        let Some(c) = self.client.clone() else { return };
        let params = self.mkt_params(json!({}));
        self.mkt.conn_accounts_rx = Some(c.call("connectors.accounts", params));
    }

    fn mkt_load_policy(&mut self) {
        let Some(c) = self.client.clone() else { return };
        let params = self.mkt_params(json!({}));
        self.mkt.conn_policy_rx = Some(c.call("connectors.policy.get", params));
    }

    fn mkt_load_tools(&mut self, slug: &str, refresh: bool) {
        let Some(c) = self.client.clone() else { return };
        let params = self.mkt_params(json!({"slug": slug, "refresh": refresh}));
        self.mkt.conn_tools_for = slug.to_string();
        self.mkt.conn_tools_rx = Some(c.call("connectors.tools", params));
    }

    fn mkt_load_msg(&mut self) {
        let path = format!("/api/messaging/platforms{}", self.mkt_scope_q());
        self.mkt.msg_rx = Some(self.mkt_rest("GET", path, None));
        self.mkt.msg_loaded = true;
    }

    fn mkt_load_toolsets(&mut self) {
        let Some(c) = self.client.clone() else { return };
        self.mkt.toolsets_rx = Some(c.call("tools.list", json!({})));
        self.mkt.toolsets_loaded = true;
    }

    // ── actions ──────────────────────────────────────────────────────────────────────────────
    fn mkt_toggle_skill(&mut self, name: &str, enabled: bool) {
        let path = format!("/api/skills/toggle{}", self.mkt_scope_q());
        self.mkt.skill_toggle_rx =
            Some(self.mkt_rest("PUT", path, Some(json!({"name": name, "enabled": enabled}))));
    }

    fn mkt_pick_hub(&mut self, i: usize) {
        if self.mkt.hub_sel == Some(i) {
            self.mkt.hub_sel = None;
            self.mkt.hub_preview.clear();
            return;
        }
        self.mkt.hub_sel = Some(i);
        self.mkt.hub_preview.clear();
        let Some(it) = self.mkt.hub_items.get(i).cloned() else {
            return;
        };
        let Some(c) = self.client.clone() else { return };
        let params = self.mkt_params(json!({"action": "inspect", "query": it.identifier}));
        self.mkt.hub_inspect_rx = Some(c.call("skills.manage", params));
    }

    fn mkt_install(&mut self, identifier: &str, name: &str) {
        let Some(c) = self.client.clone() else { return };
        self.mkt.installing = name.to_string();
        self.status = format!("Installing {name}…");
        let params = self.mkt_params(json!({"action": "install", "query": identifier}));
        self.mkt.hub_install_rx = Some(c.call("skills.manage", params));
    }

    fn mkt_toggle_plugin(&mut self, key: &str, enable: bool) {
        let Some(c) = self.client.clone() else { return };
        let params = self.mkt_params(json!({"action": "toggle", "key": key, "enable": enable}));
        self.mkt.plugin_toggle_rx = Some(c.call("plugins.manage", params));
    }

    fn mkt_toggle_toolset(&mut self, name: &str, enable: bool) {
        let Some(c) = self.client.clone() else { return };
        // tools.configure takes `profile`, but tools.list does not: keep both on the launch profile.
        let params = json!({"action": if enable { "enable" } else { "disable" }, "names": [name]});
        self.mkt.toolset_toggle_rx = Some(c.call("tools.configure", params));
    }

    fn mkt_connect(&mut self, slug: &str, reconnect: bool) {
        let Some(c) = self.client.clone() else { return };
        let params = self.mkt_params(
            json!({"owner": {"type": "account"}, "connectors": [slug], "reconnect": reconnect}),
        );
        self.mkt.conn_connect_rx = Some(c.call("connectors.connect", params));
        self.status = format!("Starting authorization for {slug}…");
    }

    fn mkt_op_status(&mut self, op_id: &str) {
        let Some(c) = self.client.clone() else { return };
        let params = self.mkt_params(json!({"owner": {"type": "account"}, "op_id": op_id}));
        self.mkt.conn_op_rx = Some(c.call("connectors.operation.status", params));
    }

    fn mkt_op_wake(&mut self, op_id: &str) {
        let Some(c) = self.client.clone() else { return };
        let params = self.mkt_params(json!({"owner": {"type": "account"}, "op_id": op_id}));
        self.mkt.conn_wake_rx = Some(c.call("connectors.operation.wake", params));
    }

    fn mkt_policy_set(&mut self, change: Value) {
        let Some(c) = self.client.clone() else { return };
        let Some(rev) = self.mkt.policy.member_revision() else {
            self.status = "Failed: connector rules are read-only (no member policy layer)".into();
            return;
        };
        let params = self.mkt_params(json!({"change": change, "expected_revision": rev}));
        self.mkt.conn_policy_set_rx = Some(c.call("connectors.policy.set", params));
    }

    fn mkt_rename(&mut self, id: &str, alias: &str) {
        if !valid_alias(alias) {
            self.status = "Failed: name must be lowercase letters, digits or dashes, starting with a letter or digit, 32 characters max".into();
            return;
        }
        let Some(c) = self.client.clone() else { return };
        let params = self.mkt_params(json!({"connection_id": id, "alias": alias}));
        self.mkt.rename_rx = Some(c.call("connectors.accounts.rename", params));
        self.status = format!("Renaming account to {alias}…");
    }

    fn mkt_remove(&mut self, id: &str) {
        let Some(c) = self.client.clone() else { return };
        let params = self.mkt_params(json!({"connection_id": id}));
        self.mkt.remove_rx = Some(c.call("connectors.accounts.remove", params));
        self.status = "Removing account…".into();
    }

    // ── replies ──────────────────────────────────────────────────────────────────────────────
    fn market_poll(&mut self) {
        if let Some(rx) = &self.mkt.skills_rx {
            if let Ok(r) = rx.try_recv() {
                self.mkt.skills_rx = None;
                match r {
                    Ok(v) => self.mkt.skills = parse_skills(&v),
                    Err(e) => self.status = format!("Failed: skills: {e}"),
                }
            }
        }
        if let Some(rx) = &self.mkt.skill_toggle_rx {
            if let Ok(r) = rx.try_recv() {
                self.mkt.skill_toggle_rx = None;
                match r {
                    Ok(v) => {
                        let name = text_of(&v["name"]);
                        let on = v["enabled"].as_bool().unwrap_or(false);
                        if let Some(s) = self.mkt.skills.iter_mut().find(|s| s.name == name) {
                            s.enabled = on;
                        }
                        self.status = format!(
                            "{name} {} for this profile.",
                            if on { "enabled" } else { "disabled" }
                        );
                    }
                    Err(e) => self.status = format!("Failed: skill toggle: {e}"),
                }
            }
        }
        if let Some(rx) = &self.mkt.hub_rx {
            if let Ok(r) = rx.try_recv() {
                self.mkt.hub_rx = None;
                let append = self.mkt.hub_append;
                match r {
                    Ok(v) => {
                        let (mut items, page, pages, total) = parse_hub(&v);
                        self.mkt.hub_page = page.max(1);
                        self.mkt.hub_pages = pages.max(1);
                        self.mkt.hub_total = total;
                        if append {
                            for it in items.drain(..) {
                                if !self
                                    .mkt
                                    .hub_items
                                    .iter()
                                    .any(|x| x.identifier == it.identifier && x.name == it.name)
                                {
                                    self.mkt.hub_items.push(it);
                                }
                            }
                        } else {
                            self.mkt.hub_items = items;
                            self.mkt.hub_sel = None;
                            self.mkt.hub_preview.clear();
                        }
                        self.mkt.hub_loaded = true;
                    }
                    Err(e) => self.status = format!("Failed: skill hub: {e}"),
                }
            }
        }
        if let Some(rx) = &self.mkt.hub_inspect_rx {
            if let Ok(r) = rx.try_recv() {
                self.mkt.hub_inspect_rx = None;
                self.mkt.hub_preview = match r {
                    Ok(v) => {
                        let t = parse_hub_info(&v);
                        if t.is_empty() {
                            "No preview returned for this skill.".into()
                        } else {
                            t
                        }
                    }
                    Err(e) => format!("Failed: inspect: {e}"),
                };
            }
        }
        if let Some(rx) = &self.mkt.hub_install_rx {
            if let Ok(r) = rx.try_recv() {
                self.mkt.hub_install_rx = None;
                match r {
                    Ok(v) if v["installed"].as_bool() == Some(false) => {
                        let why: String = text_of(&v).chars().take(240).collect();
                        self.status =
                            format!("Failed: {} was not installed: {why}", self.mkt.installing);
                    }
                    Ok(_) => {
                        self.status =
                            format!("Installed {} into this profile.", self.mkt.installing);
                        // The installed list is now stale; reload it.
                        self.mkt.skills_loaded = false;
                        self.mkt_load_skills();
                    }
                    Err(e) => self.status = format!("Failed: install {}: {e}", self.mkt.installing),
                }
            }
        }
        if let Some(rx) = &self.mkt.plugins_rx {
            if let Ok(r) = rx.try_recv() {
                self.mkt.plugins_rx = None;
                match r {
                    Ok(v) => self.mkt.plugins = parse_plugins(&v),
                    Err(e) => self.status = format!("Failed: plugins: {e}"),
                }
            }
        }
        if let Some(rx) = &self.mkt.plugin_toggle_rx {
            if let Ok(r) = rx.try_recv() {
                self.mkt.plugin_toggle_rx = None;
                match r {
                    Ok(_) => {
                        self.status.clear();
                        self.mkt_load_plugins();
                    }
                    Err(e) => self.status = format!("Failed: plugin toggle: {e}"),
                }
            }
        }
        if let Some(rx) = &self.mkt.conn_catalog_rx {
            if let Ok(r) = rx.try_recv() {
                self.mkt.conn_catalog_rx = None;
                match r {
                    Ok(v) => {
                        self.mkt.conn_catalog = parse_catalog(&v);
                        self.mkt.conn_view =
                            join_connectors(&self.mkt.conn_catalog, &self.mkt.conn_map);
                    }
                    Err(e) => self.status = format!("Failed: connector catalog: {e}"),
                }
            }
        }
        if let Some(rx) = &self.mkt.conn_list_rx {
            if let Ok(r) = rx.try_recv() {
                self.mkt.conn_list_rx = None;
                match r {
                    Ok(v) => {
                        self.mkt.conn_map = parse_conn_list(&v);
                        self.mkt.conn_view =
                            join_connectors(&self.mkt.conn_catalog, &self.mkt.conn_map);
                    }
                    Err(e) => self.status = format!("Failed: connectors: {e}"),
                }
            }
        }
        if let Some(rx) = &self.mkt.conn_accounts_rx {
            if let Ok(r) = rx.try_recv() {
                self.mkt.conn_accounts_rx = None;
                match r {
                    Ok(v) => self.mkt.accounts = parse_accounts(&v),
                    Err(e) => self.status = format!("Failed: connector accounts: {e}"),
                }
            }
        }
        if let Some(rx) = &self.mkt.conn_policy_rx {
            if let Ok(r) = rx.try_recv() {
                self.mkt.conn_policy_rx = None;
                match r {
                    Ok(v) => self.mkt.policy = parse_policy(&v),
                    Err(e) => self.status = format!("Failed: connector policy: {e}"),
                }
            }
        }
        if let Some(rx) = &self.mkt.conn_tools_rx {
            if let Ok(r) = rx.try_recv() {
                self.mkt.conn_tools_rx = None;
                match r {
                    Ok(v) => {
                        // Ignore a late answer for a connector the user already left.
                        let conn = text_of(&v["connector"]);
                        if self.mkt.conn_tools_for.is_empty() || conn == self.mkt.conn_tools_for {
                            self.mkt.conn_tools = parse_tools(&v);
                            self.mkt.conn_tools_version = text_of(&v["toolkit_version"]);
                        }
                    }
                    Err(e) => self.status = format!("Failed: connector tools: {e}"),
                }
            }
        }
        if let Some(rx) = &self.mkt.conn_connect_rx {
            if let Ok(r) = rx.try_recv() {
                self.mkt.conn_connect_rx = None;
                match r {
                    Ok(v) => {
                        let op = parse_op(&v);
                        self.status = format!(
                            "Authorization {} · {} target(s).",
                            if op.settled { "settled" } else { "in progress" },
                            op.targets.len()
                        );
                        if op.settled {
                            self.mkt_load_list();
                            self.mkt_load_accounts();
                        }
                        self.mkt.op = Some(op);
                    }
                    Err(e) => self.status = format!("Failed: connect: {e}"),
                }
            }
        }
        if let Some(rx) = &self.mkt.conn_op_rx {
            if let Ok(r) = rx.try_recv() {
                self.mkt.conn_op_rx = None;
                match r {
                    Ok(v) => {
                        let op = parse_op(&v);
                        if op.settled {
                            self.mkt_load_list();
                            self.mkt_load_accounts();
                        }
                        self.mkt.op = Some(op);
                    }
                    Err(e) => self.status = format!("Failed: operation status: {e}"),
                }
            }
        }
        if let Some(rx) = &self.mkt.conn_wake_rx {
            if let Ok(r) = rx.try_recv() {
                self.mkt.conn_wake_rx = None;
                match r {
                    Ok(_) => {
                        // The browser leg came back: read the operation now instead of at the next tick.
                        self.mkt_load_accounts();
                        if let Some(op) = self.mkt.op.clone() {
                            self.mkt_op_status(&op.op_id);
                        }
                    }
                    Err(e) => self.status = format!("Failed: operation wake: {e}"),
                }
            }
        }
        if let Some(rx) = &self.mkt.conn_policy_set_rx {
            if let Ok(r) = rx.try_recv() {
                self.mkt.conn_policy_set_rx = None;
                match r {
                    Ok(v) => {
                        self.mkt.policy.effective_mode = text_of(&v["effective"]["mode"]);
                        self.mkt.policy.effective_revision = text_of(&v["effective"]["revision"]);
                        self.status = "Connector rules saved.".into();
                        self.mkt_load_policy();
                        self.mkt_load_list();
                    }
                    Err(e) => {
                        self.status = format!("Failed: connector rules: {e}");
                        // Conflict or refusal: re-read what the server holds now.
                        self.mkt_load_policy();
                    }
                }
            }
        }
        if let Some(rx) = &self.mkt.rename_rx {
            if let Ok(r) = rx.try_recv() {
                self.mkt.rename_rx = None;
                match r {
                    Ok(v) => {
                        self.status = format!("Renamed account to {}.", text_of(&v["alias"]));
                        self.mkt_load_accounts();
                    }
                    Err(e) => self.status = format!("Failed: rename account: {e}"),
                }
            }
        }
        if let Some(rx) = &self.mkt.remove_rx {
            if let Ok(r) = rx.try_recv() {
                self.mkt.remove_rx = None;
                match r {
                    Ok(v) => {
                        self.status = format!("Removed {} account.", text_of(&v["connector"]));
                        self.mkt_load_accounts();
                        self.mkt_load_list();
                    }
                    Err(e) => self.status = format!("Failed: remove account: {e}"),
                }
            }
        }
        if let Some(rx) = &self.mkt.msg_rx {
            if let Ok(r) = rx.try_recv() {
                self.mkt.msg_rx = None;
                match r {
                    Ok(v) => {
                        let (p, a) = parse_msg(&v);
                        self.mkt.msg = p;
                        self.mkt.msg_available = a;
                    }
                    Err(e) => self.status = format!("Failed: messaging platforms: {e}"),
                }
            }
        }
        if let Some(rx) = &self.mkt.toolsets_rx {
            if let Ok(r) = rx.try_recv() {
                self.mkt.toolsets_rx = None;
                match r {
                    Ok(v) => self.mkt.toolsets = parse_toolsets(&v),
                    Err(e) => self.status = format!("Failed: toolsets: {e}"),
                }
            }
        }
        if let Some(rx) = &self.mkt.toolset_toggle_rx {
            if let Ok(r) = rx.try_recv() {
                self.mkt.toolset_toggle_rx = None;
                match r {
                    Ok(v) => {
                        let changed = arr(&v["changed"]).len();
                        let unknown: Vec<String> = arr(&v["unknown"]).iter().map(text_of).collect();
                        if changed == 0 && !unknown.is_empty() {
                            self.status = format!(
                                "Failed: toolset not recognised by the gateway: {}",
                                unknown.join(", ")
                            );
                        } else {
                            self.status.clear();
                        }
                        self.mkt_load_toolsets();
                    }
                    Err(e) => self.status = format!("Failed: toolset toggle: {e}"),
                }
            }
        }
    }

    // ── skills ───────────────────────────────────────────────────────────────────────────────
    fn mkt_skills_ui(&mut self, ui: &mut egui::Ui) {
        let wide = self.wide;
        let l = look(wide);
        ui.horizontal_wrapped(|ui| {
            for (s, label) in [(SkillSub::Installed, "Installed"), (SkillSub::Hub, "Hub")] {
                if pill(ui, label, self.mkt.skills_sub == s, l, wide).clicked()
                    && self.mkt.skills_sub != s
                {
                    self.mkt.skills_sub = s;
                }
            }
        });
        if self.mkt.skills_sub == SkillSub::Hub && !self.mkt.hub_loaded && self.mkt.hub_rx.is_none()
        {
            self.mkt_load_hub(1, false);
        }
        match self.mkt.skills_sub {
            SkillSub::Installed => self.mkt_skills_installed(ui),
            SkillSub::Hub => self.mkt_skills_hub(ui),
        }
    }

    fn mkt_skills_installed(&mut self, ui: &mut egui::Ui) {
        let wide = self.wide;
        let l = look(wide);
        let mut toggle: Option<(String, bool)> = None;
        let busy = self.mkt.skill_toggle_rx.is_some();
        {
            ui.add(
                egui::TextEdit::singleline(&mut self.mkt.skill_q)
                    .hint_text("Filter skills by name, category or description")
                    .desired_width(f32::INFINITY),
            );
            let q = self.mkt.skill_q.trim().to_lowercase();
            let n = self.mkt.skills.len();
            let off = self.mkt.skills.iter().filter(|s| !s.enabled).count();
            let idx: Vec<usize> = self
                .mkt
                .skills
                .iter()
                .enumerate()
                .filter(|(_, s)| {
                    q.is_empty()
                        || s.name.to_lowercase().contains(&q)
                        || s.category.to_lowercase().contains(&q)
                        || s.desc.to_lowercase().contains(&q)
                })
                .map(|(i, _)| i)
                .collect();
            let capped = if idx.len() > 300 { " (first 300)" } else { "" };
            ui.add(
                egui::Label::new(
                    RichText::new(format!(
                        "{n} installed · {off} disabled · {} shown{capped}",
                        idx.len()
                    ))
                    .color(l.sub)
                    .size(13.0),
                )
                .wrap(),
            );
            if n == 0 {
                ui.add(
                    egui::Label::new(
                        RichText::new("No skills reported for this profile.")
                            .color(l.sub)
                            .size(15.0),
                    )
                    .wrap(),
                );
            }
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| {
                    for &i in idx.iter().take(300) {
                        let s = &self.mkt.skills[i];
                        card(l, ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&s.name)
                                                .font(FontId::new(
                                                    if wide { 16.0 } else { 18.0 },
                                                    bold(),
                                                ))
                                                .color(l.fg),
                                        )
                                        .wrap(),
                                    );
                                    let mut meta = format!(
                                        "{} · {}",
                                        if s.category.is_empty() {
                                            "general"
                                        } else {
                                            &s.category
                                        },
                                        if s.provenance.is_empty() {
                                            "unknown"
                                        } else {
                                            &s.provenance
                                        }
                                    );
                                    if s.usage > 0 {
                                        meta.push_str(&format!(" · used {}", s.usage));
                                    }
                                    if s.locked {
                                        meta.push_str(" · locked");
                                    }
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(meta).color(l.sub).size(13.0),
                                        )
                                        .wrap(),
                                    );
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if btn(
                                        ui,
                                        if s.enabled { "Enabled" } else { "Disabled" },
                                        s.enabled,
                                        !busy,
                                        l,
                                        wide,
                                    )
                                    .clicked()
                                    {
                                        toggle = Some((s.name.clone(), !s.enabled));
                                    }
                                });
                            });
                            if !s.desc.is_empty() {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&s.desc).color(l.sub).size(if wide {
                                            13.0
                                        } else {
                                            14.0
                                        }),
                                    )
                                    .wrap(),
                                );
                            }
                        });
                        ui.add_space(6.0);
                    }
                });
        }
        if let Some((name, on)) = toggle {
            self.mkt_toggle_skill(&name, on);
        }
    }

    fn mkt_skills_hub(&mut self, ui: &mut egui::Ui) {
        let wide = self.wide;
        let l = look(wide);
        let mut refresh = false;
        let mut more = false;
        let mut pick: Option<usize> = None;
        let mut install: Option<HubItem> = None;
        {
            let busy = self.mkt.hub_rx.is_some() || self.mkt.hub_install_rx.is_some();
            ui.horizontal_wrapped(|ui| {
                if btn(ui, "Refresh", false, !busy, l, wide).clicked() {
                    refresh = true;
                }
                let more_on = self.mkt.hub_page < self.mkt.hub_pages && self.mkt.hub_rx.is_none();
                let pages_label =
                    format!("Load more ({}/{})", self.mkt.hub_page, self.mkt.hub_pages);
                if btn(ui, &pages_label, false, more_on, l, wide).clicked() {
                    more = true;
                }
                if self.mkt.hub_rx.is_some() {
                    ui.spinner();
                }
            });
            ui.add(
                egui::Label::new(
                    RichText::new(format!(
                        "{} loaded of {} hub skills",
                        self.mkt.hub_items.len(),
                        self.mkt.hub_total
                    ))
                    .color(l.sub)
                    .size(13.0),
                )
                .wrap(),
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.mkt.hub_q)
                    .hint_text("Filter loaded hub skills (hub search is broken upstream)")
                    .desired_width(f32::INFINITY),
            );
            let q = self.mkt.hub_q.trim().to_lowercase();
            let idx: Vec<usize> = self
                .mkt
                .hub_items
                .iter()
                .enumerate()
                .filter(|(_, i)| {
                    q.is_empty()
                        || i.name.to_lowercase().contains(&q)
                        || i.description.to_lowercase().contains(&q)
                        || i.identifier.to_lowercase().contains(&q)
                })
                .map(|(i, _)| i)
                .collect();
            if self.mkt.hub_items.is_empty() && self.mkt.hub_rx.is_none() {
                ui.add(
                    egui::Label::new(
                        RichText::new("No hub items loaded yet.")
                            .color(l.sub)
                            .size(15.0),
                    )
                    .wrap(),
                );
            } else if idx.is_empty() {
                ui.add(egui::Label::new(RichText::new("No loaded hub skill matches this filter. Load more pages or clear the filter.").color(l.sub).size(15.0)).wrap());
            }
            let sel = self.mkt.hub_sel;
            let preview = self.mkt.hub_preview.clone();
            let installing = self.mkt.installing.clone();
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| {
                    for &i in &idx {
                        let it = &self.mkt.hub_items[i];
                        card(l, ui, |ui| {
                            ui.horizontal(|ui| {
                                let title = ui
                                    .add(
                                        egui::Label::new(
                                            RichText::new(if it.name.is_empty() {
                                                &it.identifier
                                            } else {
                                                &it.name
                                            })
                                            .font(FontId::new(
                                                if wide { 16.0 } else { 18.0 },
                                                bold(),
                                            ))
                                            .color(l.fg),
                                        )
                                        .wrap()
                                        .sense(Sense::click()),
                                    )
                                    .on_hover_text("Show the SKILL.md preview");
                                if title.clicked() {
                                    pick = Some(i);
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let label = if !installing.is_empty() && installing == it.name {
                                        "Installing…".to_string()
                                    } else {
                                        "Install".to_string()
                                    };
                                    if btn(ui, &label, true, !busy, l, wide).clicked() {
                                        install = Some(it.clone());
                                    }
                                });
                            });
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!(
                                        "{} · {} · {}",
                                        if it.source.is_empty() {
                                            "hub"
                                        } else {
                                            &it.source
                                        },
                                        if it.trust.is_empty() {
                                            "unrated"
                                        } else {
                                            &it.trust
                                        },
                                        it.identifier
                                    ))
                                    .color(l.sub)
                                    .size(12.0),
                                )
                                .wrap(),
                            );
                            if !it.description.is_empty() {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&it.description).color(l.sub).size(if wide {
                                            13.0
                                        } else {
                                            14.0
                                        }),
                                    )
                                    .wrap(),
                                );
                            }
                            if sel == Some(i) {
                                let body = if preview.is_empty() {
                                    "Loading preview…"
                                } else {
                                    &preview
                                };
                                ui.add(
                                    egui::Label::new(RichText::new(body).monospace().size(12.0))
                                        .wrap()
                                        .selectable(true),
                                );
                            }
                        });
                        ui.add_space(6.0);
                    }
                });
        }
        if refresh {
            self.mkt.hub_items.clear();
            self.mkt.hub_sel = None;
            self.mkt.hub_preview.clear();
            self.mkt.hub_loaded = false;
            self.mkt_load_hub(1, false);
        }
        if more {
            self.mkt_load_hub(self.mkt.hub_page.max(1) + 1, true);
        }
        if let Some(i) = pick {
            self.mkt_pick_hub(i);
        }
        if let Some(it) = install {
            self.mkt_install(&it.identifier, &it.name);
        }
    }

    // ── plugins ──────────────────────────────────────────────────────────────────────────────
    fn mkt_plugins_ui(&mut self, ui: &mut egui::Ui) {
        let wide = self.wide;
        let l = look(wide);
        let mut toggle: Option<(String, bool)> = None;
        let busy = self.mkt.plugin_toggle_rx.is_some();
        {
            let on = self.mkt.plugins.iter().filter(|p| p.enabled).count();
            ui.add(
                egui::TextEdit::singleline(&mut self.mkt.plugin_q)
                    .hint_text("Filter plugins")
                    .desired_width(f32::INFINITY),
            );
            let q = self.mkt.plugin_q.trim().to_lowercase();
            let n = self.mkt.plugins.len();
            ui.add(
                egui::Label::new(
                    RichText::new(format!("{n} plugins · {on} enabled"))
                        .color(l.sub)
                        .size(13.0),
                )
                .wrap(),
            );
            if n == 0 {
                ui.add(
                    egui::Label::new(
                        RichText::new("No plugins reported for this profile.")
                            .color(l.sub)
                            .size(15.0),
                    )
                    .wrap(),
                );
            }
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| {
                    for p in self.mkt.plugins.iter().filter(|p| {
                        q.is_empty()
                            || p.name.to_lowercase().contains(&q)
                            || p.key.to_lowercase().contains(&q)
                            || p.desc.to_lowercase().contains(&q)
                    }) {
                        card(l, ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&p.name)
                                                .font(FontId::new(
                                                    if wide { 16.0 } else { 18.0 },
                                                    bold(),
                                                ))
                                                .color(l.fg),
                                        )
                                        .wrap(),
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!(
                                                "v{} · {} · {} tools · {}",
                                                p.version, p.source, p.tools, p.key
                                            ))
                                            .color(l.sub)
                                            .size(13.0),
                                        )
                                        .wrap(),
                                    );
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if btn(
                                        ui,
                                        if p.enabled { "Enabled" } else { "Off" },
                                        p.enabled,
                                        !busy,
                                        l,
                                        wide,
                                    )
                                    .clicked()
                                    {
                                        toggle = Some((p.key.clone(), !p.enabled));
                                    }
                                });
                            });
                            let first: String = p
                                .desc
                                .lines()
                                .next()
                                .unwrap_or("")
                                .chars()
                                .take(200)
                                .collect();
                            if !first.is_empty() {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(first).color(l.sub).size(if wide {
                                            13.0
                                        } else {
                                            14.0
                                        }),
                                    )
                                    .wrap(),
                                );
                            }
                        });
                        ui.add_space(6.0);
                    }
                });
        }
        if let Some((key, on)) = toggle {
            self.mkt_toggle_plugin(&key, on);
        }
    }

    // ── connectors ───────────────────────────────────────────────────────────────────────────
    fn mkt_connectors_ui(&mut self, ui: &mut egui::Ui) {
        if let Some(slug) = self.mkt.conn_sel.clone() {
            self.mkt_connector_detail(ui, &slug);
        } else {
            self.mkt_connectors_dir(ui);
        }
    }

    fn mkt_connectors_dir(&mut self, ui: &mut egui::Ui) {
        let wide = self.wide;
        let l = look(wide);
        let mut connect: Option<(String, bool)> = None;
        let mut open: Option<String> = None;
        let mut refresh = false;
        let mut rename_start: Option<(String, String)> = None;
        let mut rename_save: Option<(String, String)> = None;
        let mut rename_cancel = false;
        let mut remove_start: Option<String> = None;
        let mut remove_confirm: Option<String> = None;
        let mut remove_cancel = false;
        {
            let connected = self.mkt.conn_view.iter().filter(|c| c.connected).count();
            ui.horizontal_wrapped(|ui| {
                if btn(
                    ui,
                    "Refresh",
                    false,
                    self.mkt.conn_catalog_rx.is_none(),
                    l,
                    wide,
                )
                .clicked()
                {
                    refresh = true;
                }
                ui.add(
                    egui::Label::new(
                        RichText::new(format!(
                            "{connected} connected · {} accounts · {} in catalog",
                            self.mkt.accounts.len(),
                            self.mkt.conn_view.len()
                        ))
                        .color(l.sub)
                        .size(13.0),
                    )
                    .wrap(),
                );
            });
            // Rename editor lives above the list so the list itself never mutates state while drawing.
            if !self.mkt.rename_for.is_empty() {
                let id = self.mkt.rename_for.clone();
                let who = self
                    .mkt
                    .accounts
                    .iter()
                    .find(|a| a.id == id)
                    .map(|a| {
                        if !a.alias.is_empty() {
                            a.alias.clone()
                        } else if !a.label.is_empty() {
                            a.label.clone()
                        } else {
                            a.connector.clone()
                        }
                    })
                    .unwrap_or_else(|| id.clone());
                card(l, ui, |ui| {
                    ui.label(
                        RichText::new(format!("Rename {who}"))
                            .font(FontId::new(16.0, bold()))
                            .color(l.fg),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(
                                "Lowercase letters, digits and dashes; 32 characters max.",
                            )
                            .color(l.sub)
                            .size(13.0),
                        )
                        .wrap(),
                    );
                    ui.horizontal_wrapped(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.mkt.rename_text)
                                .hint_text("account name")
                                .desired_width(if wide { 260.0 } else { 150.0 }),
                        );
                        if btn(ui, "Save", true, self.mkt.rename_rx.is_none(), l, wide).clicked() {
                            rename_save =
                                Some((id.clone(), self.mkt.rename_text.trim().to_lowercase()));
                        }
                        if btn(ui, "Cancel", false, true, l, wide).clicked() {
                            rename_cancel = true;
                        }
                    });
                });
                ui.add_space(6.0);
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.mkt.conn_filter)
                    .hint_text("Filter connectors")
                    .desired_width(f32::INFINITY),
            );
            let accounts = self.mkt.accounts.clone();
            let q = self.mkt.conn_filter.trim().to_lowercase();
            let rows: Vec<ConnView> = self
                .mkt
                .conn_view
                .iter()
                .filter(|c| {
                    q.is_empty()
                        || c.name.to_lowercase().contains(&q)
                        || c.slug.to_lowercase().contains(&q)
                        || c.category.to_lowercase().contains(&q)
                        || c.description.to_lowercase().contains(&q)
                })
                .cloned()
                .collect();
            let empty_catalog = self.mkt.conn_view.is_empty();
            let remove_for = self.mkt.remove_for.clone();
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| {
                    if !accounts.is_empty() {
                        ui.label(
                            RichText::new("Connected accounts")
                                .font(FontId::new(16.0, bold()))
                                .color(l.fg),
                        );
                        for a in &accounts {
                            card(l, ui, |ui| {
                                let title = if !a.alias.is_empty() {
                                    a.alias.clone()
                                } else if !a.label.is_empty() {
                                    a.label.clone()
                                } else {
                                    a.connector.clone()
                                };
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(title)
                                            .font(FontId::new(
                                                if wide { 16.0 } else { 18.0 },
                                                bold(),
                                            ))
                                            .color(l.fg),
                                    )
                                    .wrap(),
                                );
                                let mut meta = format!("{} · {}", a.connector, a.status);
                                if !a.active {
                                    meta.push_str(" · inactive");
                                }
                                if a.disabled {
                                    meta.push_str(" · retired");
                                }
                                if !a.label.is_empty() && a.label != a.alias {
                                    meta.push_str(&format!(" · {}", a.label));
                                }
                                ui.add(
                                    egui::Label::new(RichText::new(meta).color(l.sub).size(13.0))
                                        .wrap(),
                                );
                                if remove_for == a.id {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(
                                            RichText::new("Remove this account?")
                                                .color(l.fg)
                                                .size(14.0),
                                        );
                                        if btn(ui, "Confirm", true, true, l, wide).clicked() {
                                            remove_confirm = Some(a.id.clone());
                                        }
                                        if btn(ui, "Cancel", false, true, l, wide).clicked() {
                                            remove_cancel = true;
                                        }
                                    });
                                } else {
                                    ui.horizontal_wrapped(|ui| {
                                        if btn(ui, "Rename", false, true, l, wide).clicked() {
                                            rename_start = Some((a.id.clone(), a.alias.clone()));
                                        }
                                        if btn(ui, "Remove", false, true, l, wide).clicked() {
                                            remove_start = Some(a.id.clone());
                                        }
                                    });
                                }
                            });
                            ui.add_space(6.0);
                        }
                        ui.add_space(8.0);
                    }
                    ui.label(
                        RichText::new("Connector catalog")
                            .font(FontId::new(16.0, bold()))
                            .color(l.fg),
                    );
                    if rows.is_empty() {
                        let msg = if empty_catalog {
                            "No connectors loaded."
                        } else {
                            "No connector matches this filter."
                        };
                        ui.add(egui::Label::new(RichText::new(msg).color(l.sub).size(15.0)).wrap());
                    }
                    for c in &rows {
                        card(l, ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&c.name)
                                                .font(FontId::new(
                                                    if wide { 16.0 } else { 18.0 },
                                                    bold(),
                                                ))
                                                .color(l.fg),
                                        )
                                        .wrap(),
                                    );
                                    let mut meta = String::new();
                                    if !c.category.is_empty() {
                                        meta.push_str(&c.category);
                                        meta.push_str(" · ");
                                    }
                                    meta.push_str(if c.connected {
                                        "connected"
                                    } else {
                                        "not connected"
                                    });
                                    if !c.enabled {
                                        meta.push_str(" · disabled by gateway");
                                    }
                                    if !c.status.is_empty() && c.status != "active" {
                                        meta.push_str(&format!(" · {}", c.status));
                                    }
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(meta).color(l.sub).size(13.0),
                                        )
                                        .wrap(),
                                    );
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let connecting = self.mkt.conn_connect_rx.is_some();
                                    if btn(
                                        ui,
                                        if c.connected { "Reconnect" } else { "Connect" },
                                        false,
                                        !connecting,
                                        l,
                                        wide,
                                    )
                                    .clicked()
                                    {
                                        connect = Some((c.slug.clone(), c.connected));
                                    }
                                    if btn(ui, "Tools & rules", false, true, l, wide).clicked() {
                                        open = Some(c.slug.clone());
                                    }
                                });
                            });
                            if !c.description.is_empty() {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&c.description).color(l.sub).size(if wide {
                                            13.0
                                        } else {
                                            14.0
                                        }),
                                    )
                                    .wrap(),
                                );
                            }
                            if !c.status_reason.is_empty() {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("Reason: {}", c.status_reason))
                                            .color(l.sub)
                                            .size(12.0),
                                    )
                                    .wrap(),
                                );
                            }
                        });
                        ui.add_space(6.0);
                    }
                });
        }
        if refresh {
            self.mkt_load_connectors();
        }
        if rename_cancel {
            self.mkt.rename_for.clear();
            self.mkt.rename_text.clear();
        }
        if let Some((id, cur)) = rename_start {
            self.mkt.rename_for = id;
            self.mkt.rename_text = cur;
            self.mkt.remove_for.clear();
        }
        if let Some((id, alias)) = rename_save {
            self.mkt.rename_for.clear();
            self.mkt.rename_text.clear();
            self.mkt_rename(&id, &alias);
        }
        if remove_cancel {
            self.mkt.remove_for.clear();
        }
        if let Some(id) = remove_start {
            self.mkt.remove_for = id;
            self.mkt.rename_for.clear();
        }
        if let Some(id) = remove_confirm {
            self.mkt.remove_for.clear();
            self.mkt_remove(&id);
        }
        if let Some(slug) = open {
            self.mkt.conn_sel = Some(slug.clone());
            self.mkt.conn_tools.clear();
            self.mkt.conn_tools_version.clear();
            self.mkt.conn_tools_for.clear();
            self.mkt.op = None;
            self.mkt_load_tools(&slug, false);
        }
        if let Some((slug, reconnect)) = connect {
            self.mkt_connect(&slug, reconnect);
        }
    }

    fn mkt_connector_detail(&mut self, ui: &mut egui::Ui, slug: &str) {
        let wide = self.wide;
        let l = look(wide);
        let mut back = false;
        let mut connect: Option<bool> = None;
        let mut op_refresh = false;
        let mut wake = false;
        let mut policy_change: Option<Value> = None;
        let mut reload_tools = false;

        let view = self
            .mkt
            .conn_view
            .iter()
            .find(|v| v.slug == slug)
            .cloned()
            .unwrap_or_default();
        let policy = self.mkt.policy.clone();
        let op = self.mkt.op.clone();
        let tools = self.mkt.conn_tools.clone();
        let accounts: Vec<AcctRow> = self
            .mkt
            .accounts
            .iter()
            .filter(|a| a.connector == slug)
            .cloned()
            .collect();
        let tools_version = self.mkt.conn_tools_version.clone();
        let tools_loading = self.mkt.conn_tools_rx.is_some();
        let read_only = policy.member().is_none();
        let rev = policy.member_revision().unwrap_or_default();
        let locked = policy.org_locks(slug);
        let enabled_now = policy.member_enables(slug);
        let disabled = policy.member_disabled_tools(slug);
        let busy = self.mkt.conn_policy_set_rx.is_some();
        let connecting = self.mkt.conn_connect_rx.is_some();

        ui.horizontal_wrapped(|ui| {
            if btn(ui, "← Connectors", false, true, l, wide).clicked() {
                back = true;
            }
            ui.add(
                egui::Label::new(
                    RichText::new(if view.name.is_empty() {
                        slug
                    } else {
                        &view.name
                    })
                    .font(FontId::new(if wide { 22.0 } else { 24.0 }, bold()))
                    .color(l.fg),
                )
                .wrap(),
            );
        });
        if back {
            self.mkt.conn_sel = None;
            self.mkt.op = None;
            return;
        }
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            // status + connect
            card(l, ui, |ui| {
                let mut meta = String::from(if view.connected { "Connected" } else { "Not connected" });
                if !view.status.is_empty() {
                    meta.push_str(&format!(" · {}", view.status));
                }
                if !view.enabled {
                    meta.push_str(" · disabled by the gateway");
                }
                if !view.status_reason.is_empty() {
                    meta.push_str(&format!(" · {}", view.status_reason));
                }
                ui.add(egui::Label::new(RichText::new(meta).font(FontId::new(if wide { 16.0 } else { 17.0 }, bold())).color(l.fg)).wrap());
                if !view.description.is_empty() {
                    ui.add(egui::Label::new(RichText::new(&view.description).color(l.sub).size(14.0)).wrap());
                }
                ui.horizontal_wrapped(|ui| {
                    if btn(ui, if view.connected { "Reconnect" } else { "Connect" }, true, !connecting, l, wide).clicked() {
                        connect = Some(view.connected);
                    }
                    if btn(ui, "Reload tools", false, true, l, wide).clicked() {
                        reload_tools = true;
                    }
                });
            });
            ui.add_space(6.0);
            // open authorization operation
            if let Some(o) = &op {
                card(l, ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Authorization").font(FontId::new(16.0, bold())).color(l.fg));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(if o.settled { "settled" } else { "in progress" }).color(l.sub).size(13.0));
                        });
                    });
                    for t in &o.targets {
                        let mut head = format!("{} · {}", if t.name.is_empty() { &o.op_id } else { &t.name }, t.state);
                        if !t.action.is_empty() {
                            head.push_str(&format!(" ({})", t.action));
                        }
                        ui.add(egui::Label::new(RichText::new(head).color(l.fg).size(15.0)).wrap());
                        if !t.instructions.is_empty() {
                            ui.add(egui::Label::new(RichText::new(&t.instructions).color(l.sub).size(14.0)).wrap());
                        }
                        if !t.detail.is_empty() {
                            ui.add(egui::Label::new(RichText::new(&t.detail).color(l.sub).size(13.0)).wrap());
                        }
                        if !t.connect_url.is_empty() {
                            if wide {
                                ui.hyperlink_to("Open authorization link", &t.connect_url);
                            } else if btn(ui, "Open authorization link", true, true, l, wide).clicked() {
                                let _ = crate::android::open_url(&t.connect_url);
                            }
                            ui.add(egui::Label::new(RichText::new(&t.connect_url).monospace().size(12.0)).wrap().selectable(true));
                        }
                    }
                    ui.horizontal_wrapped(|ui| {
                        if btn(ui, "Check status", false, true, l, wide).clicked() {
                            op_refresh = true;
                        }
                        if btn(ui, "I finished authorizing", true, true, l, wide).clicked() {
                            wake = true;
                        }
                    });
                });
                ui.add_space(6.0);
            }
            // accounts of this connector
            if !accounts.is_empty() {
                card(l, ui, |ui| {
                    ui.label(RichText::new(format!("Accounts ({})", accounts.len())).font(FontId::new(16.0, bold())).color(l.fg));
                    for a in &accounts {
                        let name = if !a.alias.is_empty() { a.alias.clone() } else if !a.label.is_empty() { a.label.clone() } else { a.id.clone() };
                        ui.add(egui::Label::new(RichText::new(format!("{name} · {} · {}", a.status, if a.active { "active" } else { "inactive" })).color(l.sub).size(14.0)).wrap());
                    }
                });
                ui.add_space(6.0);
            }
            // connector rules
            card(l, ui, |ui| {
                ui.label(RichText::new("Connector rules").font(FontId::new(16.0, bold())).color(l.fg));
                let mut meta = format!("effective: {}", if policy.effective_mode.is_empty() { "unknown" } else { &policy.effective_mode });
                if rev.is_empty() {
                    meta.push_str(" · no member layer");
                } else {
                    meta.push_str(&format!(" · member revision {}", short(&rev)));
                }
                if !policy.effective_revision.is_empty() {
                    meta.push_str(&format!(" · effective revision {}", short(&policy.effective_revision)));
                }
                ui.add(egui::Label::new(RichText::new(meta).color(l.sub).size(13.0)).wrap());
                let mut layers = String::new();
                for layer in &policy.layers {
                    let mut bits = format!("{}: {}", layer.kind, layer.mode);
                    if layer.mode == "allow" || layer.mode == "deny" {
                        if !layer.allowed.is_empty() {
                            bits.push_str(&format!(" [{}]", layer.allowed.join(",")));
                        }
                        if !layer.denied.is_empty() {
                            bits.push_str(&format!(" −[{}]", layer.denied.join(",")));
                        }
                        if !layer.tag_enable.is_empty() {
                            bits.push_str(&format!(" +tags[{}]", layer.tag_enable.join(",")));
                        }
                        if !layer.tag_disable.is_empty() {
                            bits.push_str(&format!(" −tags[{}]", layer.tag_disable.join(",")));
                        }
                    }
                    bits.push_str(&format!(" ({})", short(&layer.revision)));
                    layers.push_str(&bits);
                    layers.push('\n');
                }
                if !layers.is_empty() {
                    ui.add(egui::Label::new(RichText::new(layers.trim_end()).color(l.sub).monospace().size(12.0)).wrap());
                }
                if read_only {
                    ui.add(egui::Label::new(RichText::new("Read-only: no member policy layer to edit.").color(l.sub).size(13.0)).wrap());
                } else {
                    ui.horizontal_wrapped(|ui| {
                        let label = if enabled_now { "Allowed on this agent" } else { "Blocked on this agent" };
                        if btn(ui, label, enabled_now, !busy && !locked, l, wide).clicked() {
                            policy_change = Some(json!({"type": "connector", "connector": slug, "enabled": !enabled_now}));
                        }
                        if locked {
                            ui.add(egui::Label::new(RichText::new("An organization rule blocks this connector.").color(l.sub).size(13.0)).wrap());
                        }
                    });
                }
            });
            ui.add_space(6.0);
            // tools
            card(l, ui, |ui| {
                let mut title = if tools.is_empty() { "Tools".to_string() } else { format!("Tools ({})", tools.len()) };
                if !tools_version.is_empty() {
                    title.push_str(&format!(" · toolkit {tools_version}"));
                }
                ui.label(RichText::new(title).font(FontId::new(16.0, bold())).color(l.fg));
                if tools_loading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("Loading tools…").color(l.sub));
                    });
                }
                if tools.is_empty() && !tools_loading {
                    ui.add(egui::Label::new(RichText::new("No tools listed for this connector.").color(l.sub).size(14.0)).wrap());
                }
                for t in &tools {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.add(egui::Label::new(RichText::new(if t.name.is_empty() { &t.slug } else { &t.name }).color(l.fg).size(if wide { 15.0 } else { 16.0 })).wrap());
                            ui.add(egui::Label::new(RichText::new(format!("{} · {}", t.facet, t.slug)).color(l.sub).size(12.0)).wrap());
                            if !t.description.is_empty() {
                                ui.add(egui::Label::new(RichText::new(&t.description).color(l.sub).size(13.0)).wrap());
                            }
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let off = disabled.iter().any(|d| d == &t.slug);
                            if btn(ui, if off { "Off" } else { "On" }, !off, !busy && !read_only && !locked, l, wide).clicked() {
                                let mut next: Vec<String> = disabled.iter().filter(|d| **d != t.slug && !d.is_empty()).cloned().collect();
                                if !off {
                                    next.push(t.slug.clone());
                                }
                                next.sort();
                                policy_change = Some(json!({"type": "tools", "connector": slug, "disabled_tools": next}));
                            }
                        });
                    });
                }
            });
        });
        if let Some(reconnect) = connect {
            self.mkt_connect(slug, reconnect);
        }
        if let Some(change) = policy_change {
            self.mkt_policy_set(change);
        }
        if reload_tools {
            self.mkt_load_tools(slug, true);
        }
        if op_refresh || wake {
            if let Some(o) = op.clone() {
                if op_refresh {
                    self.mkt_op_status(&o.op_id);
                }
                if wake {
                    self.mkt_op_wake(&o.op_id);
                }
            }
        }
    }

    // ── messaging ────────────────────────────────────────────────────────────────────────────
    fn mkt_messaging_ui(&mut self, ui: &mut egui::Ui) {
        let wide = self.wide;
        let l = look(wide);
        let mut refresh = false;
        ui.horizontal_wrapped(|ui| {
            if btn(ui, "Refresh", false, self.mkt.msg_rx.is_none(), l, wide).clicked() {
                refresh = true;
            }
            ui.add(
                egui::Label::new(
                    RichText::new(format!(
                        "{} platforms · {} available to add · read-only setup status",
                        self.mkt.msg.len(),
                        self.mkt.msg_available.len()
                    ))
                    .color(l.sub)
                    .size(13.0),
                )
                .wrap(),
            );
        });
        if refresh {
            self.mkt.msg_loaded = false;
            self.mkt_load_msg();
        }
        if self.mkt.msg.is_empty() && self.mkt.msg_rx.is_none() {
            ui.add(
                egui::Label::new(
                    RichText::new("No messaging platforms reported by the gateway.")
                        .color(l.sub)
                        .size(15.0),
                )
                .wrap(),
            );
        }
        let msg = self.mkt.msg.clone();
        let avail = self.mkt.msg_available.clone();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for p in &msg {
                card(l, ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.add(egui::Label::new(RichText::new(&p.name).font(FontId::new(if wide { 16.0 } else { 18.0 }, bold())).color(l.fg)).wrap());
                            let state = if !p.state.is_empty() { p.state.clone() } else { msg_state(p).to_string() };
                            ui.add(egui::Label::new(RichText::new(format!("{} · {} · {}", p.id, state, if p.running { "gateway running" } else { "gateway not running" })).color(l.sub).size(13.0)).wrap());
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let on = p.enabled && p.configured;
                            let text = if on { "Enabled" } else if p.enabled { "Needs setup" } else { "Off" };
                            ui.label(RichText::new(text).color(if on { l.accent } else { l.sub }).size(13.0));
                        });
                    });
                    if !p.description.is_empty() {
                        ui.add(egui::Label::new(RichText::new(&p.description).color(l.sub).size(14.0)).wrap());
                    }
                    if !p.error.is_empty() {
                        ui.add(egui::Label::new(RichText::new(format!("Error: {}", p.error)).color(Color32::from_rgb(0xf8, 0x51, 0x49)).size(13.0)).wrap());
                    }
                    for e in &p.env {
                        let mark = if e.is_set { "set" } else { "missing" };
                        let mut line = format!("{mark} · {}", e.key);
                        if e.required {
                            line.push_str(" · required");
                        }
                        if e.is_password {
                            line.push_str(" · secret");
                        }
                        let c = if e.is_set { l.sub } else { Color32::from_rgb(0xd2, 0x99, 0x22) };
                        ui.add(egui::Label::new(RichText::new(line).color(c).size(13.0)).wrap());
                    }
                    if !p.docs_url.is_empty() {
                        if wide {
                            ui.hyperlink_to("Setup docs", &p.docs_url);
                        } else if btn(ui, "Setup docs", false, true, l, wide).clicked() {
                            let _ = crate::android::open_url(&p.docs_url);
                        }
                    }
                });
                ui.add_space(6.0);
            }
            if !avail.is_empty() {
                ui.add_space(4.0);
                ui.label(RichText::new("Available to add (install from the CLI or desktop; not installed here)").font(FontId::new(15.0, bold())).color(l.fg));
                for (title, summary) in &avail {
                    ui.add(egui::Label::new(RichText::new(format!("{title} · {summary}")).color(l.sub).size(13.0)).wrap());
                }
            }
        });
    }

    // ── toolsets ─────────────────────────────────────────────────────────────────────────────
    fn mkt_toolsets_ui(&mut self, ui: &mut egui::Ui) {
        let wide = self.wide;
        let l = look(wide);
        let mut toggle: Option<(String, bool)> = None;
        let mut open: Option<String> = None;
        let busy = self.mkt.toolset_toggle_rx.is_some();
        {
            let on = self.mkt.toolsets.iter().filter(|t| t.enabled).count();
            ui.add(egui::Label::new(RichText::new(format!("{} toolsets · {on} enabled · tools.list reads the gateway's launch profile (no profile parameter)", self.mkt.toolsets.len())).color(l.sub).size(13.0)).wrap());
            ui.add(
                egui::TextEdit::singleline(&mut self.mkt.toolset_q)
                    .hint_text("Filter toolsets")
                    .desired_width(f32::INFINITY),
            );
            let q = self.mkt.toolset_q.trim().to_lowercase();
            if self.mkt.toolsets.is_empty() {
                ui.add(
                    egui::Label::new(
                        RichText::new("No toolsets reported by the gateway.")
                            .color(l.sub)
                            .size(15.0),
                    )
                    .wrap(),
                );
            }
            let opened = self.mkt.toolset_open.clone();
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| {
                    for t in self.mkt.toolsets.iter().filter(|t| {
                        q.is_empty()
                            || t.name.to_lowercase().contains(&q)
                            || t.description.to_lowercase().contains(&q)
                    }) {
                        card(l, ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&t.name)
                                                .font(FontId::new(
                                                    if wide { 16.0 } else { 18.0 },
                                                    bold(),
                                                ))
                                                .color(l.fg),
                                        )
                                        .wrap(),
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!("{} tools", t.tool_count))
                                                .color(l.sub)
                                                .size(13.0),
                                        )
                                        .wrap(),
                                    );
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if btn(
                                        ui,
                                        if t.enabled { "Enabled" } else { "Off" },
                                        t.enabled,
                                        !busy,
                                        l,
                                        wide,
                                    )
                                    .clicked()
                                    {
                                        toggle = Some((t.name.clone(), !t.enabled));
                                    }
                                    let label = if opened == t.name {
                                        "Hide tools".to_string()
                                    } else {
                                        format!("Tools ({})", t.tools.len())
                                    };
                                    if btn(ui, &label, false, true, l, wide).clicked() {
                                        open = Some(if opened == t.name {
                                            String::new()
                                        } else {
                                            t.name.clone()
                                        });
                                    }
                                });
                            });
                            if !t.description.is_empty() {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&t.description).color(l.sub).size(if wide {
                                            13.0
                                        } else {
                                            14.0
                                        }),
                                    )
                                    .wrap(),
                                );
                            }
                            if opened == t.name && !t.tools.is_empty() {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(t.tools.join(", ")).monospace().size(12.0),
                                    )
                                    .wrap()
                                    .selectable(true),
                                );
                            }
                        });
                        ui.add_space(6.0);
                    }
                });
        }
        if let Some((name, en)) = toggle {
            self.mkt_toggle_toolset(&name, en);
        }
        if let Some(name) = open {
            self.mkt.toolset_open = name;
        }
    }
}

fn msg_state(p: &MsgPlatform) -> &'static str {
    if !p.enabled {
        "disabled"
    } else if !p.configured {
        "enabled, not configured"
    } else if p.running {
        "running"
    } else {
        "configured"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_live_skills_list() {
        let v = json!([
            {"name":"3d-printable-mechanism-design","description":"Use when designing printed parts. Real limits, flexures.","category":"3d-printing","locked":false,"enabled":true,"usage":0,"provenance":"external"},
            {"name":"off-skill","description":"x","category":"tests","locked":true,"enabled":false,"usage":7,"provenance":"hub"}
        ]);
        let rows = parse_skills(&v);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].category, "3d-printing");
        assert!(rows[0].enabled);
        assert_eq!(rows[0].provenance, "external");
        assert!(!rows[1].enabled);
        assert_eq!(rows[1].usage, 7);
        assert!(rows[1].locked);
    }

    #[test]
    fn parses_live_hub_browse_page() {
        let v = json!({"items":[
            {"description":"Set up op CLI, sign in, and read or inject secrets.","identifier":"official/security/1password","name":"1password","source":"official","trust":"builtin"},
            {"description":"Build integrated IS/BS/CF financial workbooks in Excel.","identifier":"official/finance/3-statement-model","name":"3-statement-model","source":"official","trust":"builtin"},
            {"description":"Run PyTorch training across GPUs with minimal changes.","identifier":"official/mlops/accelerate","name":"accelerate","source":"official","trust":"builtin"}
        ],"page":1,"total":5479,"total_pages":1827});
        let (items, page, pages, total) = parse_hub(&v);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].identifier, "official/security/1password");
        assert_eq!(items[1].name, "3-statement-model");
        assert_eq!((page, pages, total), (1, 1827, 5479));
    }

    #[test]
    fn parses_hub_inspect_preview() {
        let v = json!({"info":{"description":"Set up op CLI, sign in, and read or inject secrets.","identifier":"official/security/1password","name":"1password","skill_md_preview":"---\nname: 1password\n---\n\n# 1Password CLI\n"}});
        let t = parse_hub_info(&v);
        assert!(t.starts_with("Set up op CLI"));
        assert!(t.contains("# 1Password CLI"));
    }

    #[test]
    fn parses_live_plugins_list() {
        let v = json!({"bundled_count":56,"user_count":0,"plugins":[
            {"description":"A2A (Agent-to-Agent) protocol v1.0 support.\nOUTBOUND (client tools): a2a_discover","key":"platforms/a2a","name":"a2a-platform","source":"bundled","status":"enabled","tools":["a2a_call","a2a_discover"],"version":"1.0.0"},
            {"description":"Off.","key":"user/x","name":"x-plugin","source":"user","status":"disabled","tools":[],"version":"0.2.0"}
        ]});
        let rows = parse_plugins(&v);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].key, "platforms/a2a");
        assert!(rows[0].enabled);
        assert_eq!(rows[0].tools, 2);
        assert!(!rows[1].enabled);
        assert_eq!(rows[1].source, "user");
    }

    #[test]
    fn joins_catalog_with_connection_state() {
        let cat = parse_catalog(&json!({"connectors":[
            {"category":"Developer","description":"Use Airtable","name":"Airtable","slug":"airtable"},
            {"category":"Developer","description":"Use Ahrefs","name":"Ahrefs","slug":"ahrefs_mcp"}
        ]}));
        let list = parse_conn_list(&json!({"available":true,"connectors":[
            {"connected":true,"connection_status":"active","connector":"airtable","enabled":true,"gateway_disabled_tools":[],"status_reason":null},
            {"connected":false,"connection_status":null,"connector":"orphan_slug","enabled":false,"gateway_disabled_tools":[],"status_reason":"off"}
        ]}));
        let joined = join_connectors(&cat, &list);
        assert_eq!(joined.len(), 3);
        assert!(joined[0].connected);
        assert_eq!(joined[0].name, "Airtable");
        assert_eq!(joined[0].status, "active");
        assert!(!joined[1].connected);
        assert_eq!(joined[2].slug, "orphan_slug");
        assert!(!joined[2].enabled);
        assert_eq!(joined[2].status_reason, "off");
    }

    #[test]
    fn parses_accounts_rows() {
        let v = json!({"accounts":[{"connection_id":"c1","connector":"gmail","status":"active","status_reason":null,"label":"me@example.com","alias":"work","active":true,"disabled":false,"created_at":"2026-12-18T00:00:00Z","updated_at":"2026-12-18T00:00:00Z"}]});
        let rows = parse_accounts(&v);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "c1");
        assert_eq!(rows[0].alias, "work");
        assert!(rows[0].active);
        assert!(!rows[0].disabled);
    }

    #[test]
    fn parses_connector_tools() {
        let v = json!({"connector":"airtable","toolkit_version":"20261116_00","etag":"W/\"x\"","fetched_at":1797611351.4,"source":"cache","stale":false,"tools":[
            {"categories":[],"deprecated":false,"description":"Creates a new Airtable base.","facet":"write","hints":["openWorldHint"],"name":"Create base","no_auth":false,"slug":"AIRTABLE_CREATE_BASE"}
        ]});
        let rows = parse_tools(&v);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].slug, "AIRTABLE_CREATE_BASE");
        assert_eq!(rows[0].facet, "write");
    }

    #[test]
    fn parses_live_unrestricted_policy() {
        let v = json!({"effective":{"issued_at_ms":1,"mode":"unrestricted","revision":"00000000000000000000000000","version":1},"layers":[
            {"body":{"mode":"unrestricted"},"kind":"org","revision":"00000000000000000000000000"},
            {"body":{"mode":"unrestricted"},"kind":"role","revision":"00000000000000000000000000"},
            {"body":{"mode":"unrestricted"},"kind":"member","revision":"00000000000000000000000000"}
        ]});
        let p = parse_policy(&v);
        assert_eq!(p.layers.len(), 3);
        assert_eq!(p.effective_mode, "unrestricted");
        assert!(p.member().is_some());
        assert_eq!(
            p.member_revision().as_deref(),
            Some("00000000000000000000000000")
        );
        assert!(p.member_enables("airtable"));
        assert!(!p.org_locks("airtable"));
        assert!(p.member_disabled_tools("airtable").is_empty());
    }

    #[test]
    fn reads_policy_layers_with_allow_deny_and_tools() {
        let v = json!({"effective":{"mode":"deny","revision":"r1","version":1,"issued_at_ms":1,"disabled_connectors":["gmail"],"tools":{"gmail":["GMAIL_SEND"]}},
            "layers":[{"kind":"org","revision":"r0","body":{"mode":"deny","disabled_connectors":["gmail"],"tools":{"gmail":["GMAIL_SEND"]},"tags":{"disable":["destructive"]}}},
                      {"kind":"member","revision":"r1","body":{"mode":"allow","connectors":["airtable"],"tools":{"airtable":["AIRTABLE_CREATE_BASE"]}}}]});
        let p = parse_policy(&v);
        assert!(p.org_locks("gmail"));
        assert!(!p.member_enables("gmail"));
        assert!(p.member_enables("airtable"));
        assert_eq!(
            p.member_disabled_tools("airtable"),
            vec!["AIRTABLE_CREATE_BASE".to_string()]
        );
        assert_eq!(p.layers[0].tag_disable, vec!["destructive".to_string()]);
        assert!(p.member_revision().is_some());
        let no_member = parse_policy(
            &json!({"effective":{"mode":"unrestricted","revision":"r0"},"layers":[{"kind":"org","revision":"r0","body":{"mode":"unrestricted"}}]}),
        );
        assert!(no_member.member().is_none());
        assert!(no_member.member_revision().is_none());
    }

    #[test]
    fn parses_connect_operation_snapshot() {
        // Shape from contracts/connector_operation.py (ConnectionOperationStatus).
        let v = json!({"op_id":"op_abc","seq":1,"deadline_at":1797614000.0,"settled":false,"targets":[
            {"name":"airtable","kind":"connector","action":"connect","state":"pending","connect_url":"https://portal.example/authorize?x=1","instructions":"Approve in the browser.","detail":null}
        ]});
        let op = parse_op(&v);
        assert_eq!(op.op_id, "op_abc");
        assert!(!op.settled);
        assert_eq!(op.targets.len(), 1);
        assert_eq!(
            op.targets[0].connect_url,
            "https://portal.example/authorize?x=1"
        );
        assert_eq!(op.targets[0].state, "pending");
        assert_eq!(op.targets[0].action, "connect");
        assert_eq!(op.targets[0].detail, "");
        // A settled connect result carries status:"settled" when the snapshot lacks `settled`.
        let s = parse_op(&json!({"op_id":"op_done","targets":[],"settled":true}));
        assert!(s.settled);
    }

    #[test]
    fn parses_live_messaging_platforms() {
        let v = json!({"signature":"e20a1625e58491bc","env_path":"/x/.env","gateway_start_command":"hermes gateway start","platforms":[
            {"id":"telegram","name":"Telegram","description":"Run Hermes from Telegram DMs.","docs_url":"https://core.telegram.org/bots","enabled":false,"configured":false,"gateway_running":true,"state":"disabled","error_code":null,"error_message":null,"env_vars":[
                {"key":"TELEGRAM_BOT_TOKEN","required":true,"is_set":false,"is_password":true},
                {"key":"TELEGRAM_ALLOWED_USERS","required":false,"is_set":true,"is_password":false}
            ]}
        ],"available":[{"title":"Slack","summary":"Team channels","name":"slack"}]});
        let (plats, avail) = parse_msg(&v);
        assert_eq!(plats.len(), 1);
        assert_eq!(plats[0].id, "telegram");
        assert!(!plats[0].enabled);
        assert!(plats[0].running);
        assert_eq!(plats[0].state, "disabled");
        assert_eq!(plats[0].env.len(), 2);
        assert!(plats[0].env[0].required && plats[0].env[0].is_password && !plats[0].env[0].is_set);
        assert!(plats[0].env[1].is_set);
        assert_eq!(
            avail,
            vec![("Slack".to_string(), "Team channels".to_string())]
        );
    }

    #[test]
    fn parses_live_toolsets_list() {
        let v = json!({"toolsets":[
            {"description":"Browser automation","enabled":true,"name":"browser","tool_count":4,"tools":["browser_cdp","browser_dialog","browser_exec","browser_vault"]},
            {"description":"Plugin toolset: a2a","enabled":false,"name":"a2a","tool_count":2,"tools":["a2a_call","a2a_discover"]}
        ]});
        let rows = parse_toolsets(&v);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "browser");
        assert_eq!(rows[0].tool_count, 4);
        assert_eq!(rows[0].tools.len(), 4);
        assert!(!rows[1].enabled);
        assert_eq!(rows[1].tools[1], "a2a_discover");
    }

    #[test]
    fn validates_connector_aliases() {
        assert!(valid_alias("work"));
        assert!(valid_alias("work-2"));
        assert!(valid_alias("a"));
        assert!(!valid_alias(""));
        assert!(!valid_alias("Work"));
        assert!(!valid_alias("-work"));
        assert!(!valid_alias("work_2"));
        assert!(!valid_alias(&"a".repeat(33)));
        assert!(valid_alias(&"a".repeat(32)));
    }

    #[test]
    fn encodes_profile_query_values() {
        assert_eq!(enc("default"), "default");
        assert_eq!(enc("my agent/1"), "my%20agent%2F1");
    }
}
