//! Settings screen: Connection, Model & provider, Appearance, Gateway, Voice, Notifications,
//! Advanced (config.get/config.set) and About. WORKER-OWNED FILE: edit only this file (see WORKERS.md).
//!
//! Everything shown is live from the gateway: `model.options` (WS RPC), `machine.facts`,
//! `config.get`/`config.set`, and REST `/api/*` (`/api/status`, `/api/config`,
//! `/api/config/schema`, `/api/config/issues`, `/api/cloud/machines`, `/api/audio/*`, `/api/model/set`).
//! Appearance is local: stored in `prefs.json` under the app config dir and applied via egui visuals.
use super::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

// ── local appearance model ───────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Density {
    Compact,
    Cozy,
    Spacious,
}

fn d_preset() -> String {
    "app".into()
}
fn d_mode() -> Mode {
    Mode::Dark
}
fn d_scale() -> f32 {
    1.0
}
fn d_density() -> Density {
    Density::Cozy
}

/// Persisted look. `preset = "app"` keeps the shell's own look (desktop violet / phone dark).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Look {
    #[serde(default = "d_preset")]
    preset: String,
    #[serde(default = "d_mode")]
    mode: Mode,
    /// Empty = the preset's own primary colour; else `#rrggbb`.
    #[serde(default)]
    accent: String,
    #[serde(default = "d_scale")]
    font_scale: f32,
    #[serde(default = "d_density")]
    density: Density,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            preset: d_preset(),
            mode: d_mode(),
            accent: String::new(),
            font_scale: d_scale(),
            density: d_density(),
        }
    }
}

fn look_path() -> Option<PathBuf> {
    secrets::config_dir().map(|d| d.join("prefs.json"))
}

fn load_look() -> Option<Look> {
    let p = look_path()?;
    let s = std::fs::read_to_string(p).ok()?;
    serde_json::from_str(&s).ok()
}

fn save_look(look: &Look) -> Result<(), String> {
    let p = look_path().ok_or_else(|| "no writable config folder on this device".to_string())?;
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let s = serde_json::to_string_pretty(look).map_err(|e| e.to_string())?;
    std::fs::write(&p, s).map_err(|e| e.to_string())
}

// ── theme presets (colors from apps/shared/src/theme-presets.ts + noir from themes/presets.ts) ──

#[derive(Clone, Copy)]
struct Palette {
    bg: Color32,
    fg: Color32,
    card: Color32,
    muted: Color32,
    muted_fg: Color32,
    primary: Color32,
    border: Color32,
    user_bubble: Color32,
}

#[allow(clippy::too_many_arguments)]
const fn p(
    bg: u32,
    fg: u32,
    card: u32,
    muted: u32,
    muted_fg: u32,
    primary: u32,
    border: u32,
    user_bubble: u32,
) -> Palette {
    Palette {
        bg: Color32::from_rgb((bg >> 16) as u8, (bg >> 8) as u8, bg as u8),
        fg: Color32::from_rgb((fg >> 16) as u8, (fg >> 8) as u8, fg as u8),
        card: Color32::from_rgb((card >> 16) as u8, (card >> 8) as u8, card as u8),
        muted: Color32::from_rgb((muted >> 16) as u8, (muted >> 8) as u8, muted as u8),
        muted_fg: Color32::from_rgb(
            (muted_fg >> 16) as u8,
            (muted_fg >> 8) as u8,
            muted_fg as u8,
        ),
        primary: Color32::from_rgb((primary >> 16) as u8, (primary >> 8) as u8, primary as u8),
        border: Color32::from_rgb((border >> 16) as u8, (border >> 8) as u8, border as u8),
        user_bubble: Color32::from_rgb(
            (user_bubble >> 16) as u8,
            (user_bubble >> 8) as u8,
            user_bubble as u8,
        ),
    }
}

struct Preset {
    id: &'static str,
    label: &'static str,
    /// false = the preset ships a single palette (dark); the Light/Dark toggle does not change it.
    dual: bool,
    light: Palette,
    dark: Palette,
}

const PRESETS: &[Preset] = &[
    Preset {
        id: "nous",
        label: "Nous",
        dual: true,
        light: p(
            0xffffff, 0x1f2328, 0xf6f8fa, 0xf6f6f6, 0x656d76, 0x0053fd, 0xd0d7de, 0xdae7fd,
        ),
        dark: p(
            0x0d1117, 0xe6edf3, 0x010409, 0x1a1e24, 0x7d8590, 0x4a84fe, 0x30363d, 0x07162c,
        ),
    },
    Preset {
        id: "github",
        label: "GitHub",
        dual: true,
        light: p(
            0xffffff, 0x1f2328, 0xf6f8fa, 0xf6f6f6, 0x656d76, 0x196d31, 0xd0d7de, 0xdbe7e2,
        ),
        dark: p(
            0x0d1117, 0xe6edf3, 0x010409, 0x1a1e24, 0x7d8590, 0x4f9e5e, 0x30363d, 0x0f2018,
        ),
    },
    Preset {
        id: "catppuccin",
        label: "Catppuccin",
        dual: true,
        light: p(
            0xeff1f5, 0x4c4f69, 0xe6e9ef, 0xe8ebef, 0x4c4f69, 0x6d2ebf, 0xacb0be, 0xd7d3e9,
        ),
        dark: p(
            0x1e1e2e, 0xcdd6f4, 0x181825, 0x29293a, 0xcdd6f4, 0xcba6f7, 0x585b70, 0x38324b,
        ),
    },
    Preset {
        id: "everforest",
        label: "Everforest",
        dual: true,
        light: p(
            0xfdf6e3, 0x5c6a72, 0xfdf6e3, 0xf7f0de, 0x939f91, 0x586b35, 0xfdf6e3, 0xe9e5ce,
        ),
        dark: p(
            0x2d353b, 0xd3c6aa, 0x2d353b, 0x373e42, 0x859289, 0xa7c080, 0x2d353b, 0x434e47,
        ),
    },
    Preset {
        id: "solarized",
        label: "Solarized",
        dual: true,
        light: p(
            0xfdf6e3, 0x1f1f1f, 0xd3cbb7, 0xf4eddb, 0x9ca8a6, 0x675e34, 0xddd6c1, 0xc6bea7,
        ),
        dark: p(
            0x002b36, 0x839496, 0x002b36, 0x08313c, 0x586e75, 0x6ea1c4, 0x234751, 0x144050,
        ),
    },
    Preset {
        id: "noir",
        label: "Noir",
        dual: true,
        light: p(
            0xfafafa, 0x181818, 0xffffff, 0xf4f4f4, 0x525252, 0x181818, 0xd4d4d4, 0xf4f4f4,
        ),
        dark: p(
            0x09090b, 0xf5f5f5, 0x101010, 0x181818, 0xa1a1a1, 0xfafafa, 0x272727, 0x141416,
        ),
    },
    Preset {
        id: "midnight",
        label: "Midnight",
        dual: false,
        light: p(
            0x08081c, 0xddd6ff, 0x0d0d28, 0x13133a, 0x7c7ab0, 0xddd6ff, 0x1e1e52, 0x14143a,
        ),
        dark: p(
            0x08081c, 0xddd6ff, 0x0d0d28, 0x13133a, 0x7c7ab0, 0xddd6ff, 0x1e1e52, 0x14143a,
        ),
    },
    Preset {
        id: "ember",
        label: "Ember",
        dual: false,
        light: p(
            0x160800, 0xffd8b0, 0x1e0e04, 0x2a1408, 0xaa7a56, 0xffd8b0, 0x3a1c08, 0x2a1000,
        ),
        dark: p(
            0x160800, 0xffd8b0, 0x1e0e04, 0x2a1408, 0xaa7a56, 0xffd8b0, 0x3a1c08, 0x2a1000,
        ),
    },
    Preset {
        id: "mono",
        label: "Mono",
        dual: false,
        light: p(
            0x0e0e0e, 0xeaeaea, 0x141414, 0x1e1e1e, 0x808080, 0xeaeaea, 0x2a2a2a, 0x1a1a1a,
        ),
        dark: p(
            0x0e0e0e, 0xeaeaea, 0x141414, 0x1e1e1e, 0x808080, 0xeaeaea, 0x2a2a2a, 0x1a1a1a,
        ),
    },
    Preset {
        id: "slate",
        label: "Slate",
        dual: false,
        light: p(
            0x0d1117, 0xc9d1d9, 0x161b22, 0x21262d, 0x8b949e, 0xc9d1d9, 0x30363d, 0x1e2a38,
        ),
        dark: p(
            0x0d1117, 0xc9d1d9, 0x161b22, 0x21262d, 0x8b949e, 0xc9d1d9, 0x30363d, 0x1e2a38,
        ),
    },
    Preset {
        id: "cyberpunk",
        label: "Cyberpunk",
        dual: false,
        light: p(
            0x000a00, 0x00ff41, 0x001200, 0x001a00, 0x1a8a30, 0x00ff41, 0x003000, 0x001400,
        ),
        dark: p(
            0x000a00, 0x00ff41, 0x001200, 0x001a00, 0x1a8a30, 0x00ff41, 0x003000, 0x001400,
        ),
    },
];

fn preset_by_id(id: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.id == id)
}

fn parse_hex(s: &str) -> Option<Color32> {
    let h = s.trim().trim_start_matches('#');
    if h.len() != 6 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(h, 16).ok()?;
    Some(Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8))
}

const ACCENTS: &[(&str, &str, Option<u32>)] = &[
    ("", "Preset", None),
    ("#4a84fe", "Blue", Some(0x4a84fe)),
    ("#8b5cf6", "Violet", Some(0x8b5cf6)),
    ("#2ea043", "Green", Some(0x2ea043)),
    ("#d29922", "Amber", Some(0xd29922)),
    ("#f85149", "Red", Some(0xf85149)),
    ("#db61a2", "Pink", Some(0xdb61a2)),
    ("#39c5cf", "Cyan", Some(0x39c5cf)),
];

fn build_visuals(look: &Look, wide: bool) -> egui::Visuals {
    let accent = parse_hex(&look.accent);
    let Some(preset) = preset_by_id(&look.preset) else {
        let mut v = if wide {
            desktop_visuals()
        } else {
            phone_visuals()
        };
        v.hyperlink_color = accent.unwrap_or(if wide { D_PRIMARY } else { ACCENT });
        v.selection.bg_fill = accent
            .unwrap_or(if wide { D_PRIMARY } else { ACCENT })
            .gamma_multiply(0.5);
        return v;
    };
    let pal = if look.mode == Mode::Dark {
        preset.dark
    } else {
        preset.light
    };
    let acc = accent.unwrap_or(pal.primary);
    let mut v = if look.mode == Mode::Dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    v.override_text_color = Some(pal.fg);
    v.panel_fill = pal.bg;
    v.window_fill = pal.card;
    v.extreme_bg_color = pal.card;
    v.faint_bg_color = pal.user_bubble;
    v.window_stroke = Stroke::new(1.0, pal.border);
    v.hyperlink_color = acc;
    v.selection.bg_fill = acc.gamma_multiply(0.5);
    v.selection.stroke = Stroke::new(1.0, acc);
    v.widgets.noninteractive.bg_fill = pal.bg;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, pal.border);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, pal.muted_fg);
    v.widgets.inactive.bg_fill = pal.card;
    v.widgets.inactive.weak_bg_fill = pal.card;
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, pal.fg);
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, pal.border);
    v.widgets.hovered.bg_fill = pal.muted;
    v.widgets.hovered.weak_bg_fill = pal.muted;
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, pal.fg);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, pal.border);
    v.widgets.active.bg_fill = pal.muted;
    v.widgets.active.weak_bg_fill = pal.muted;
    v.widgets.active.fg_stroke = Stroke::new(1.0, pal.fg);
    v
}

// ── gateway data shapes (parsers are unit-tested on sampled JSON) ─────────────────────────────

#[derive(Clone)]
struct ProviderRow {
    slug: String,
    name: String,
    models: Vec<String>,
    total: u64,
    authenticated: bool,
    is_current: bool,
    cli: bool,
    warning: String,
}

#[derive(Clone, Default)]
struct GatewayStatus {
    version: String,
    release_date: String,
    gateway_running: bool,
    gateway_state: String,
    active_agents: u64,
    active_sessions: u64,
    overall: String,
    can_update: bool,
    platforms: Vec<(String, String)>,
    gateway_rss_mb: u64,
    disk_used_percent: f64,
}

#[derive(Clone)]
struct MachineRow {
    name: String,
    status: String,
    health: String,
    is_self: bool,
    missing: bool,
    disconnected: bool,
    url: String,
}

#[derive(Clone)]
struct AccountRow {
    org: String,
    state: String,
    error: String,
    machines: Vec<MachineRow>,
}

#[derive(Clone, Default)]
struct Machines {
    accounts: Vec<AccountRow>,
    self_id: String,
}

#[derive(Clone, Default)]
struct VoiceCfg {
    stt_mode: String,
    stt_reason: String,
    tts_mode: String,
    tts_reason: String,
    tts_available: bool,
}

#[derive(Clone, Default)]
struct VoiceLive {
    selected: String,
    mode: String,
    available: bool,
    reason: String,
    engines: Vec<(String, bool, String)>,
}

#[derive(Clone)]
struct FieldDef {
    key: String,
    kind: String,
    options: Vec<String>,
    desc: String,
}

fn parse_model_options(v: &Value) -> (Vec<ProviderRow>, String, String) {
    let providers = v["providers"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| {
            let models: Vec<String> = p["models"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|m| m.as_str().map(str::to_string))
                .collect();
            let total = p["total_models"].as_u64().unwrap_or(models.len() as u64);
            let slug = text_of(&p["slug"]);
            let name = {
                let n = text_of(&p["name"]);
                if n.is_empty() {
                    slug.clone()
                } else {
                    n
                }
            };
            ProviderRow {
                slug,
                name,
                total,
                models,
                authenticated: p["authenticated"].as_bool().unwrap_or(false),
                is_current: p["is_current"].as_bool().unwrap_or(false),
                cli: text_of(&p["auth_type"]) == "external_process",
                warning: text_of(&p["warning"]),
            }
        })
        .collect();
    (providers, text_of(&v["model"]), text_of(&v["provider"]))
}

fn provider_matches(p: &ProviderRow, q: &str) -> bool {
    if q.is_empty() {
        return true;
    }
    p.slug.to_lowercase().contains(q)
        || p.name.to_lowercase().contains(q)
        || p.models.iter().any(|m| m.to_lowercase().contains(q))
}

fn provider_tags(p: &ProviderRow) -> String {
    let mut t: Vec<String> = Vec::new();
    if p.is_current {
        t.push("current".into());
    }
    t.push(if p.authenticated {
        "connected".into()
    } else {
        "not configured".into()
    });
    if p.cli {
        t.push("CLI".into());
    }
    t.push(format!("{} models", p.total));
    t.join(" · ")
}

#[derive(Debug, PartialEq)]
enum SetOutcome {
    Done(String),
    Confirm(String),
    Failed(String),
}

fn parse_model_set(v: &Value) -> SetOutcome {
    if v["ok"].as_bool() == Some(true) {
        SetOutcome::Done(format!(
            "Default model set to {} via {}.",
            text_of(&v["model"]),
            text_of(&v["provider"])
        ))
    } else if v["confirm_required"].as_bool() == Some(true) {
        let m = text_of(&v["confirm_message"]);
        SetOutcome::Confirm(if m.is_empty() {
            "This model needs confirmation before it can be set as the default.".into()
        } else {
            m
        })
    } else {
        let d = {
            let detail = text_of(&v["detail"]);
            if !detail.is_empty() {
                detail
            } else {
                let msg = text_of(&v["error"]);
                if !msg.is_empty() {
                    msg
                } else {
                    v.to_string()
                }
            }
        };
        SetOutcome::Failed(d)
    }
}

fn parse_status(v: &Value) -> GatewayStatus {
    let running = v["gateway_running"].as_bool().unwrap_or(false);
    let mut st = GatewayStatus {
        version: text_of(&v["version"]),
        release_date: text_of(&v["release_date"]),
        gateway_running: running,
        gateway_state: {
            let s = text_of(&v["gateway_state"]);
            if s.is_empty() {
                if running {
                    "running".into()
                } else {
                    "stopped".into()
                }
            } else {
                s
            }
        },
        active_agents: v["active_agents"].as_u64().unwrap_or(0),
        active_sessions: v["active_sessions"].as_u64().unwrap_or(0),
        overall: text_of(&v["overall"]),
        can_update: v["can_update_hermes"].as_bool().unwrap_or(false),
        platforms: vec![],
        gateway_rss_mb: v["memory"]["gateway_rss_mb"].as_u64().unwrap_or(0),
        disk_used_percent: v["disk"]["used_percent"].as_f64().unwrap_or(-1.0),
    };
    if let Some(plats) = v["gateway_platforms"].as_object() {
        for (name, info) in plats {
            let state = {
                let s = text_of(&info["state"]);
                if s.is_empty() {
                    "unknown".into()
                } else {
                    s
                }
            };
            st.platforms.push((name.clone(), state));
        }
        st.platforms.sort();
    }
    st
}

fn status_rows(s: &GatewayStatus) -> Vec<(String, String)> {
    let mut rows: Vec<(String, String)> = vec![];
    let ver = if s.release_date.is_empty() {
        s.version.clone()
    } else {
        format!("{} (released {})", s.version, s.release_date)
    };
    rows.push((
        "Version".into(),
        if ver.is_empty() {
            "unknown".into()
        } else {
            ver
        },
    ));
    rows.push((
        "State".into(),
        format!(
            "{} · {}",
            s.gateway_state,
            if s.gateway_running {
                "running"
            } else {
                "not running"
            }
        ),
    ));
    rows.push(("Active agents".into(), s.active_agents.to_string()));
    rows.push(("Active sessions".into(), s.active_sessions.to_string()));
    if !s.overall.is_empty() {
        rows.push(("Overall".into(), s.overall.clone()));
    }
    if !s.platforms.is_empty() {
        let p = s
            .platforms
            .iter()
            .map(|(n, st)| format!("{n}: {st}"))
            .collect::<Vec<_>>()
            .join(" · ");
        rows.push(("Platforms".into(), p));
    }
    if s.gateway_rss_mb > 0 {
        rows.push(("Gateway memory".into(), format!("{} MB", s.gateway_rss_mb)));
    }
    if s.disk_used_percent >= 0.0 {
        rows.push(("Disk used".into(), format!("{:.0}%", s.disk_used_percent)));
    }
    rows.push((
        "Can update".into(),
        if s.can_update {
            "yes".into()
        } else {
            "no".into()
        },
    ));
    rows
}

fn parse_machines(v: &Value) -> Machines {
    let accounts = v["accounts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| {
            let acc = &a["account"];
            let org = {
                let n = text_of(&acc["org"]["name"]);
                if !n.is_empty() {
                    n
                } else {
                    let label = text_of(&acc["label"]);
                    if !label.is_empty() {
                        label
                    } else {
                        text_of(&acc["org"]["slug"])
                    }
                }
            };
            let machines = a["machines"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|m| MachineRow {
                    name: text_of(&m["name"]),
                    status: {
                        let s = text_of(&m["status"]);
                        if s.is_empty() {
                            "UNKNOWN".into()
                        } else {
                            s
                        }
                    },
                    health: text_of(&m["health"]),
                    is_self: m["self"].as_bool().unwrap_or(false),
                    missing: m["missing"].as_bool().unwrap_or(false),
                    disconnected: m["disconnected"].as_bool().unwrap_or(false),
                    url: text_of(&m["dashboardUrl"]),
                })
                .collect();
            AccountRow {
                org: if org.is_empty() {
                    "Hermes Cloud account".into()
                } else {
                    org
                },
                state: {
                    let s = text_of(&a["state"]);
                    if s.is_empty() {
                        "unknown".into()
                    } else {
                        s
                    }
                },
                error: text_of(&a["error"]),
                machines,
            }
        })
        .collect();
    Machines {
        accounts,
        self_id: text_of(&v["self"]["machineId"]),
    }
}

fn parse_voice_cfg(v: &Value) -> VoiceCfg {
    VoiceCfg {
        stt_mode: text_of(&v["stt"]["mode"]),
        stt_reason: text_of(&v["stt"]["reason"]),
        tts_mode: text_of(&v["tts"]["mode"]),
        tts_reason: text_of(&v["tts"]["reason"]),
        tts_available: v["tts"]["available"].as_bool().unwrap_or(false),
    }
}

fn parse_voice_live(v: &Value) -> VoiceLive {
    let mut engines: Vec<(String, bool, String)> = vec![];
    if let Some(e) = v["engines"].as_object() {
        for (name, info) in e {
            engines.push((
                name.clone(),
                info["available"].as_bool().unwrap_or(false),
                text_of(&info["reason"]),
            ));
        }
        engines.sort_by(|a, b| a.0.cmp(&b.0));
    }
    VoiceLive {
        selected: text_of(&v["selected"]),
        mode: text_of(&v["mode"]),
        available: v["available"].as_bool().unwrap_or(false),
        reason: text_of(&v["reason"]),
        engines,
    }
}

fn parse_schema(v: &Value) -> Vec<FieldDef> {
    let mut out: Vec<FieldDef> = v["fields"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, f)| FieldDef {
            key: k.clone(),
            kind: text_of(&f["type"]),
            options: f["options"]
                .as_array()
                .into_iter()
                .flatten()
                .map(text_of)
                .filter(|s| !s.is_empty())
                .collect(),
            desc: text_of(&f["description"]),
        })
        .collect();
    out.sort_by(|a, b| a.key.cmp(&b.key));
    out
}

fn cfg_at(cfg: &Value, key: &str) -> Option<Value> {
    let mut cur = cfg;
    for part in key.split('.') {
        cur = cur.get(part)?;
    }
    if cur.is_null() {
        None
    } else {
        Some(cur.clone())
    }
}

fn nest(key: &str, value: Value) -> Value {
    let mut out = value;
    for part in key.split('.').rev() {
        let mut m = serde_json::Map::new();
        m.insert(part.to_string(), out);
        out = Value::Object(m);
    }
    out
}

fn value_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

// ── QR / token parsing (connection) ──────────────────────────────────────────────────────────

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(n) =
                u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or(""), 16)
            {
                out.push(n);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn split_token(url: &str) -> (String, Option<String>) {
    let (before_frag, frag) = url
        .split_once('#')
        .map(|(a, b)| (a, Some(b)))
        .unwrap_or((url, None));
    let (base, query) = before_frag
        .split_once('?')
        .map(|(a, b)| (a, Some(b)))
        .unwrap_or((before_frag, None));
    let mut token: Option<String> = None;
    let mut kept: Vec<&str> = Vec::new();
    if let Some(q) = query {
        for part in q.split('&').filter(|p| !p.is_empty()) {
            if let Some(v) = part.strip_prefix("token=") {
                token = Some(percent_decode(v));
            } else {
                kept.push(part);
            }
        }
    }
    if token.is_none() {
        if let Some(f) = frag {
            for part in f.split('&') {
                if let Some(v) = part.strip_prefix("token=") {
                    token = Some(percent_decode(v));
                }
            }
        }
    }
    let mut base = base.trim_end_matches('/').to_string();
    if !kept.is_empty() {
        base = format!("{base}?{}", kept.join("&"));
    }
    (base, token)
}

/// Reads a Hermes address/token pair out of QR text: JSON, a URL with `?token=`, two
/// whitespace-separated fields, or a lone address/token.
fn parse_qr(text: &str) -> (Option<String>, Option<String>) {
    let t = text.trim();
    if t.is_empty() {
        return (None, None);
    }
    if t.starts_with('{') {
        if let Ok(v) = serde_json::from_str::<Value>(t) {
            let url = ["base_url", "url", "address", "server", "host"]
                .iter()
                .map(|k| text_of(&v[*k]))
                .find(|s| !s.is_empty());
            let tok = ["token", "session_token", "sessionToken", "deployment_token"]
                .iter()
                .map(|k| text_of(&v[*k]))
                .find(|s| !s.is_empty());
            if url.is_some() || tok.is_some() {
                return (url, tok);
            }
        }
    }
    if t.starts_with("http://") || t.starts_with("https://") {
        if let Some((first, second)) = t.split_once(char::is_whitespace) {
            let second = second.trim();
            if !second.is_empty() && !second.contains(' ') {
                return (Some(first.trim().to_string()), Some(second.to_string()));
            }
        }
        let (base, tok) = split_token(t);
        return (Some(base), tok);
    }
    if let Some(rest) = t.strip_prefix("hermes://") {
        let url = format!("http://{rest}");
        let (base, tok) = split_token(&url);
        return (Some(base), tok);
    }
    let mut parts = t.split_whitespace();
    let first = parts.next().unwrap_or("");
    if let Some(second) = parts.next() {
        if first.contains(':') || first.contains('.') {
            return (Some(first.to_string()), Some(second.to_string()));
        }
    }
    if first.contains("://") {
        return (Some(first.to_string()), None);
    }
    (None, Some(t.to_string()))
}

// ── state ─────────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Connection,
    Models,
    Appearance,
    Gateway,
    Voice,
    Notifications,
    Advanced,
    About,
}

pub(crate) struct State {
    tab: Tab,
    look: Look,
    applied: Option<(Look, bool)>,
    persist_err: String,
    // connection test
    test_rx: Option<Receiver<Result<String, String>>>,
    test_result: String,
    // model & provider
    models_rx: Option<Answer>,
    set_model_rx: Option<Answer>,
    providers: Vec<ProviderRow>,
    cur_model: String,
    cur_provider: String,
    models_note: String,
    model_q: String,
    open_provider: Option<String>,
    pick: Option<(String, String)>,
    confirm: Option<(String, String, String)>,
    // gateway
    status_rx: Option<Answer>,
    status: Option<GatewayStatus>,
    status_note: String,
    machines_rx: Option<Answer>,
    machines: Option<Machines>,
    machines_note: String,
    // shared config (voice / notifications / advanced)
    cfg_rx: Option<Answer>,
    schema_rx: Option<Answer>,
    cfg: Option<Value>,
    schema: Vec<FieldDef>,
    drafts: HashMap<String, String>,
    cfg_put_rx: Option<Answer>,
    cfg_note: String,
    voice_live_rx: Option<Answer>,
    voice_live: Option<VoiceLive>,
    voice_cfg_rx: Option<Answer>,
    voice_cfg: Option<VoiceCfg>,
    // advanced RPC
    adv_key: String,
    adv_get_rx: Option<Answer>,
    adv_out: String,
    adv_set_key: String,
    adv_set_val: String,
    adv_set_rx: Option<Answer>,
    // notifications
    notify_note: String,
}

impl Default for State {
    fn default() -> Self {
        Self {
            tab: Tab::Connection,
            look: load_look().unwrap_or_default(),
            applied: None,
            persist_err: String::new(),
            test_rx: None,
            test_result: String::new(),
            models_rx: None,
            set_model_rx: None,
            providers: Vec::new(),
            cur_model: String::new(),
            cur_provider: String::new(),
            models_note: String::new(),
            model_q: String::new(),
            open_provider: None,
            pick: None,
            confirm: None,
            status_rx: None,
            status: None,
            status_note: String::new(),
            machines_rx: None,
            machines: None,
            machines_note: String::new(),
            cfg_rx: None,
            schema_rx: None,
            cfg: None,
            schema: Vec::new(),
            drafts: HashMap::new(),
            cfg_put_rx: None,
            cfg_note: String::new(),
            voice_live_rx: None,
            voice_live: None,
            voice_cfg_rx: None,
            voice_cfg: None,
            adv_key: "theme".into(),
            adv_get_rx: None,
            adv_out: String::new(),
            adv_set_key: "theme".into(),
            adv_set_val: String::new(),
            adv_set_rx: None,
            notify_note: String::new(),
        }
    }
}

// ── REST helpers (same auth header as lib.rs's rest_call; adds PUT) ──────────────────────────

fn prefs_rest_call(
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

/// `/api/config/issues` needs a valid session token (401 without), so it proves the token; then
/// `/api/status` (public) supplies the version and gateway state.
fn prefs_auth_test(base: &str, token: &str) -> Result<String, String> {
    prefs_rest_call(base, token, "GET", "/api/config/issues", None)?;
    let st = prefs_rest_call(base, token, "GET", "/api/status", None)?;
    let s = parse_status(&st);
    let ver = if s.version.is_empty() {
        "gateway".to_string()
    } else {
        format!("gateway {}", s.version)
    };
    Ok(format!(
        "Token accepted · {} · {} · {} active agents",
        ver, s.gateway_state, s.active_agents
    ))
}

// ── UI helpers ────────────────────────────────────────────────────────────────────────────────

fn dim(ui: &egui::Ui) -> Color32 {
    ui.visuals()
        .widgets
        .noninteractive
        .fg_stroke
        .color
        .gamma_multiply(0.9)
}

fn card(ui: &egui::Ui, wide: bool) -> egui::Frame {
    let r: u8 = if wide { 12 } else { 20 };
    let mx: i8 = if wide { 16 } else { 14 };
    egui::Frame::new()
        .fill(ui.visuals().widgets.inactive.bg_fill)
        .corner_radius(r)
        .inner_margin(egui::Margin::symmetric(mx, 14))
}

fn card_title(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).font(FontId::new(17.0, bold())));
}

fn hint(ui: &mut egui::Ui, text: &str) {
    let c = dim(ui);
    ui.add(egui::Label::new(RichText::new(text).size(13.0).color(c)).wrap());
}

fn btn(ui: &mut egui::Ui, wide: bool, label: &str, enabled: bool) -> bool {
    let h = if wide { 32.0 } else { 44.0 };
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(label).size(15.0)).min_size(egui::vec2(0.0, h)),
    )
    .clicked()
}

fn kv_row(ui: &mut egui::Ui, key: &str, val: &str) {
    ui.horizontal(|ui| {
        ui.add(egui::Label::new(
            RichText::new(key).size(14.0).color(dim(ui)),
        ));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add(egui::Label::new(RichText::new(val).size(14.0)).wrap());
        });
    });
}

const GET_KEYS: &[&str] = &[
    "provider",
    "profile",
    "project",
    "full",
    "prompt",
    "skin",
    "indicator",
    "personality",
    "reasoning",
    "fast",
    "daybreak",
    "busy",
    "approval_mode",
    "details_mode",
    "thinking_mode",
    "density",
    "theme",
    "statusbar",
    "focus",
    "mouse",
    "mtime",
];

const SET_KEYS: &[&str] = &[
    "fast",
    "busy",
    "verbose",
    "focus",
    "approval_mode",
    "approvals.mode",
    "yolo",
    "reasoning",
    "details_mode",
    "thinking_mode",
    "density",
    "battery",
    "timestamps",
    "theme",
    "statusbar",
    "mouse",
    "indicator",
    "voice.voice_chat_mode",
    "cwd",
    "prompt",
    "personality",
    "skin",
    "daybreak",
];

const VOICE_KEYS: &[&str] = &[
    "voice.voice_chat_mode",
    "voice.greeting",
    "voice.auto_tts",
    "voice.client_direct",
    "voice.barge_in",
    "stt.enabled",
    "stt.language",
    "tts.provider",
    "tts.edge.voice",
    "wake_word.enabled",
    "wake_word.phrase",
];

const NOTIFY_KEYS: &[&str] = &[
    "display.bell_on_complete",
    "display.bell_on_prompt",
    "display.background_process_notifications",
    "display.memory_notifications",
    "display.suppress_warning_notifications",
    "display.credits_notices",
    "agent.gateway_notify_interval",
    "terminal.process_wait_auto_notify",
    "delegation.surface_child_process_notifications",
    "kanban.notify_in_gateway",
    "cron.delivery.notify",
];

// ── HermesApp implementation ──────────────────────────────────────────────────────────────────

impl HermesApp {
    fn prefs_call(&self, method: &'static str, path: String, body: Option<Value>) -> Answer {
        let (tx, rx) = channel();
        let (base, token, ctx) = (
            self.settings.base_url.clone(),
            self.settings.token.trim().to_string(),
            self.ctx.clone(),
        );
        std::thread::spawn(move || {
            let _ = tx.send(prefs_rest_call(&base, &token, method, &path, body));
            ctx.request_repaint();
        });
        rx
    }

    fn apply_look(&self, ctx: &egui::Context) {
        let look = &self.prefs.look;
        ctx.set_visuals(build_visuals(look, self.wide));
        let s = if look.font_scale.is_finite() {
            look.font_scale.clamp(0.8, 1.4)
        } else {
            1.0
        };
        let (gap, padx, pady) = match look.density {
            Density::Compact => (6.0, 6.0, 4.0),
            Density::Cozy => (10.0, 8.0, 5.0),
            Density::Spacious => (14.0, 10.0, 7.0),
        };
        ctx.global_style_mut(|st| {
            st.text_styles.insert(
                TextStyle::Body,
                FontId::new(18.0 * s, FontFamily::Proportional),
            );
            st.text_styles.insert(
                TextStyle::Button,
                FontId::new(18.0 * s, FontFamily::Proportional),
            );
            st.text_styles
                .insert(TextStyle::Heading, FontId::new(26.0 * s, bold()));
            st.text_styles.insert(
                TextStyle::Small,
                FontId::new(14.0 * s, FontFamily::Proportional),
            );
            st.text_styles.insert(
                TextStyle::Monospace,
                FontId::new(15.0 * s, FontFamily::Monospace),
            );
            st.spacing.item_spacing = egui::vec2(gap, gap);
            st.spacing.button_padding = egui::vec2(padx, pady);
        });
    }

    /// Applies the stored appearance when it differs from the last applied (look, wide) pair.
    /// Call once per frame from `lib.rs`'s `ui()` so the saved theme survives a restart before
    /// Settings is opened. Cheap: a comparison when nothing changed.
    pub(crate) fn prefs_apply_look(&mut self, ctx: &egui::Context) {
        let key = (self.prefs.look.clone(), self.wide);
        if self.prefs.applied.as_ref() != Some(&key) {
            self.apply_look(ctx);
            self.prefs.applied = Some(key);
        }
    }

    fn store_look(&mut self, look: Look) {
        self.prefs.look = look;
        self.prefs.applied = None;
        match save_look(&self.prefs.look) {
            Ok(()) => self.prefs.persist_err.clear(),
            Err(e) => self.prefs.persist_err = e,
        }
    }

    pub(crate) fn prefs_open(&mut self) {
        // Force a re-apply the next time the screen paints (the shell may have reset visuals).
        self.prefs.applied = None;
        self.prefs.test_result.clear();
    }

    // ── loaders ──

    fn load_prefs_models(&mut self) {
        if let Some(c) = &self.client {
            self.prefs.models_rx =
                Some(c.call("model.options", json!({"include_unconfigured": true})));
        }
    }

    fn load_prefs_status(&mut self) {
        self.prefs.status_rx = Some(self.prefs_call("GET", "/api/status".into(), None));
    }

    fn load_prefs_machines(&mut self) {
        self.prefs.machines_rx = Some(self.prefs_call("GET", "/api/cloud/machines".into(), None));
    }

    fn load_prefs_config(&mut self) {
        if self.prefs.cfg_rx.is_none() && self.prefs.cfg.is_none() {
            self.prefs.cfg_rx = Some(self.prefs_call("GET", "/api/config".into(), None));
        }
        if self.prefs.schema_rx.is_none() && self.prefs.schema.is_empty() {
            self.prefs.schema_rx = Some(self.prefs_call("GET", "/api/config/schema".into(), None));
        }
    }

    fn load_prefs_voice(&mut self) {
        if self.prefs.voice_live_rx.is_none() && self.prefs.voice_live.is_none() {
            self.prefs.voice_live_rx =
                Some(self.prefs_call("GET", "/api/audio/voice-live/status".into(), None));
        }
        if self.prefs.voice_cfg_rx.is_none() && self.prefs.voice_cfg.is_none() {
            self.prefs.voice_cfg_rx =
                Some(self.prefs_call("GET", "/api/audio/voice-config".into(), None));
        }
    }

    fn sync_drafts(&mut self) {
        let Some(cfg) = self.prefs.cfg.clone() else {
            return;
        };
        let schema = self.prefs.schema.clone();
        for f in &schema {
            if f.kind == "boolean"
                || f.kind == "select"
                || f.kind == "list"
                || !f.options.is_empty()
            {
                continue;
            }
            if !self.prefs.drafts.contains_key(&f.key) {
                if let Some(v) = cfg_at(&cfg, &f.key) {
                    self.prefs.drafts.insert(f.key.clone(), value_text(&v));
                }
            }
        }
    }

    fn prefs_rest_ready(&self) -> bool {
        !self.settings.base_url.trim().is_empty() && !self.settings.token.trim().is_empty()
    }

    fn prefs_ensure(&mut self) {
        if !self.prefs_rest_ready() {
            return;
        }
        match self.prefs.tab {
            Tab::Models => {
                if self.conn == Conn::On
                    && self.prefs.providers.is_empty()
                    && self.prefs.models_rx.is_none()
                {
                    self.load_prefs_models();
                }
            }
            Tab::Gateway => {
                if self.prefs.status.is_none() && self.prefs.status_rx.is_none() {
                    self.load_prefs_status();
                }
                if self.prefs.machines.is_none() && self.prefs.machines_rx.is_none() {
                    self.load_prefs_machines();
                }
            }
            Tab::Voice => {
                self.load_prefs_config();
                self.load_prefs_voice();
            }
            Tab::Notifications | Tab::Advanced => self.load_prefs_config(),
            Tab::About => {
                if self.prefs.status.is_none() && self.prefs.status_rx.is_none() {
                    self.load_prefs_status();
                }
                // machine.facts + model.options (the same values the old About card showed).
                if self.conn == Conn::On && self.machine.is_empty() && self.machine_rx.is_none() {
                    self.load_about();
                }
            }
            Tab::Connection | Tab::Appearance => {}
        }
    }

    // ── poll ──

    fn prefs_poll(&mut self) {
        if let Some(rx) = &self.prefs.test_rx {
            if let Ok(r) = rx.try_recv() {
                self.prefs.test_rx = None;
                self.prefs.test_result = match r {
                    Ok(s) => s,
                    Err(e) => format!("Failed: {e}"),
                };
            }
        }
        if let Some(rx) = &self.prefs.models_rx {
            if let Ok(r) = rx.try_recv() {
                self.prefs.models_rx = None;
                match r {
                    Ok(v) => {
                        let (providers, model, provider) = parse_model_options(&v);
                        self.prefs.providers = providers;
                        self.prefs.cur_model = model;
                        self.prefs.cur_provider = provider;
                    }
                    Err(e) => self.prefs.models_note = format!("Failed: model options: {e}"),
                }
            }
        }
        if let Some(rx) = &self.prefs.set_model_rx {
            if let Ok(r) = rx.try_recv() {
                self.prefs.set_model_rx = None;
                match r {
                    Ok(v) => match parse_model_set(&v) {
                        SetOutcome::Done(msg) => {
                            self.prefs.models_note = msg;
                            self.prefs.pick = None;
                            self.prefs.confirm = None;
                            self.load_prefs_models();
                        }
                        SetOutcome::Confirm(msg) => {
                            if let Some((p, m)) = self.prefs.pick.take() {
                                self.prefs.confirm = Some((p, m, msg.clone()));
                            }
                            self.prefs.models_note = msg;
                        }
                        SetOutcome::Failed(e) => self.prefs.models_note = format!("Failed: {e}"),
                    },
                    Err(e) => self.prefs.models_note = format!("Failed: set model: {e}"),
                }
            }
        }
        if let Some(rx) = &self.prefs.status_rx {
            if let Ok(r) = rx.try_recv() {
                self.prefs.status_rx = None;
                match r {
                    Ok(v) => {
                        self.prefs.status = Some(parse_status(&v));
                        self.prefs.status_note.clear();
                    }
                    Err(e) => self.prefs.status_note = format!("Failed: gateway status: {e}"),
                }
            }
        }
        if let Some(rx) = &self.prefs.machines_rx {
            if let Ok(r) = rx.try_recv() {
                self.prefs.machines_rx = None;
                match r {
                    Ok(v) => {
                        self.prefs.machines = Some(parse_machines(&v));
                        self.prefs.machines_note.clear();
                    }
                    Err(e) => self.prefs.machines_note = format!("Failed: machines: {e}"),
                }
            }
        }
        if let Some(rx) = &self.prefs.cfg_rx {
            if let Ok(r) = rx.try_recv() {
                self.prefs.cfg_rx = None;
                match r {
                    Ok(v) => {
                        self.prefs.cfg = Some(v);
                        self.sync_drafts();
                    }
                    Err(e) => self.prefs.cfg_note = format!("Failed: config: {e}"),
                }
            }
        }
        if let Some(rx) = &self.prefs.schema_rx {
            if let Ok(r) = rx.try_recv() {
                self.prefs.schema_rx = None;
                match r {
                    Ok(v) => {
                        self.prefs.schema = parse_schema(&v);
                        self.sync_drafts();
                    }
                    Err(e) => self.prefs.cfg_note = format!("Failed: config schema: {e}"),
                }
            }
        }
        if let Some(rx) = &self.prefs.cfg_put_rx {
            if let Ok(r) = rx.try_recv() {
                self.prefs.cfg_put_rx = None;
                match r {
                    Ok(v) if v["ok"].as_bool() == Some(false) => {
                        self.prefs.cfg_note = format!("Failed: {}", v)
                    }
                    Ok(_) => {
                        self.prefs.cfg_note = "Saved.".into();
                        self.prefs.cfg = None;
                        self.prefs.cfg_rx = None;
                        self.load_prefs_config();
                    }
                    Err(e) => self.prefs.cfg_note = format!("Failed: save config: {e}"),
                }
            }
        }
        if let Some(rx) = &self.prefs.voice_live_rx {
            if let Ok(r) = rx.try_recv() {
                self.prefs.voice_live_rx = None;
                match r {
                    Ok(v) => self.prefs.voice_live = Some(parse_voice_live(&v)),
                    Err(e) => self.prefs.cfg_note = format!("Failed: voice status: {e}"),
                }
            }
        }
        if let Some(rx) = &self.prefs.voice_cfg_rx {
            if let Ok(r) = rx.try_recv() {
                self.prefs.voice_cfg_rx = None;
                match r {
                    Ok(v) => self.prefs.voice_cfg = Some(parse_voice_cfg(&v)),
                    Err(e) => self.prefs.cfg_note = format!("Failed: voice config: {e}"),
                }
            }
        }
        if let Some(rx) = &self.prefs.adv_get_rx {
            if let Ok(r) = rx.try_recv() {
                self.prefs.adv_get_rx = None;
                self.prefs.adv_out = match r {
                    Ok(v) => serde_json::to_string_pretty(&v).unwrap_or_else(|_| v.to_string()),
                    Err(e) => format!("Failed: {e}"),
                };
            }
        }
        if let Some(rx) = &self.prefs.adv_set_rx {
            if let Ok(r) = rx.try_recv() {
                self.prefs.adv_set_rx = None;
                self.prefs.adv_out = match r {
                    Ok(v) => serde_json::to_string_pretty(&v).unwrap_or_else(|_| v.to_string()),
                    Err(e) => format!("Failed: {e}"),
                };
            }
        }
    }

    // ── entry point ──

    pub(crate) fn prefs_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.header(ui, "Settings") {
            return;
        }
        self.prefs_poll();
        self.prefs_ensure();
        let wide = self.wide;
        let cur = self.prefs.tab;
        let mut pick: Option<Tab> = None;
        ui.horizontal_wrapped(|ui| {
            let h = if wide { 30.0 } else { 42.0 };
            for (t, label) in [
                (Tab::Connection, "Connection"),
                (Tab::Models, "Model & provider"),
                (Tab::Appearance, "Appearance"),
                (Tab::Gateway, "Gateway"),
                (Tab::Voice, "Voice"),
                (Tab::Notifications, "Notifications"),
                (Tab::Advanced, "Advanced"),
                (Tab::About, "About"),
            ] {
                let sel = t == cur;
                let fill = if sel {
                    ui.visuals().selection.bg_fill
                } else {
                    ui.visuals().widgets.inactive.weak_bg_fill
                };
                let stroke = if sel {
                    Stroke::new(1.0, ui.visuals().hyperlink_color)
                } else {
                    Stroke::NONE
                };
                let b =
                    egui::Button::new(RichText::new(label).size(if wide { 14.0 } else { 15.0 }))
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(14)
                        .min_size(egui::vec2(0.0, h));
                if ui.add(b).clicked() {
                    pick = Some(t);
                }
            }
        });
        if let Some(t) = pick {
            self.prefs.tab = t;
        }
        self.status_line(ui);
        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| match self.prefs.tab {
                Tab::Connection => self.connection_tab(ui, ctx),
                Tab::Models => self.models_tab(ui),
                Tab::Appearance => self.appearance_tab(ui),
                Tab::Gateway => self.gateway_tab(ui),
                Tab::Voice => self.voice_tab(ui),
                Tab::Notifications => self.notifications_tab(ui),
                Tab::Advanced => self.advanced_tab(ui),
                Tab::About => self.about_tab(ui),
            });
        ui.add_space(90.0);
        self.prefs_apply_look(ctx);
    }

    // ── Connection ──

    fn connection_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let wide = self.wide;
        let (mut connect, mut disconnect, mut test) = (false, false, false);
        let qr_clicked = std::cell::Cell::new(false);
        let got_qr: std::cell::RefCell<Option<String>> = std::cell::RefCell::new(None);
        card(ui, wide).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Hermes address").size(15.0).color(dim(ui)));
            ui.add(
                egui::TextEdit::singleline(&mut self.settings.base_url)
                    .hint_text("http://192.168.1.20:9120")
                    .desired_width(f32::INFINITY),
            );
            ui.add_space(6.0);
            ui.label(RichText::new("Session token").size(15.0).color(dim(ui)));
            ui.add(
                egui::TextEdit::singleline(&mut self.settings.token)
                    .password(true)
                    .desired_width(f32::INFINITY),
            );
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                #[cfg(target_os = "android")]
                {
                    let h = if wide { 30.0 } else { 44.0 };
                    if ui
                        .add(egui::Button::new("Paste token").min_size(egui::vec2(0.0, h)))
                        .clicked()
                    {
                        match android_clipboard() {
                            Some(t) => self.settings.token = t.trim().to_string(),
                            None => self.status = "Failed: the clipboard is empty".into(),
                        }
                    }
                    if ui
                        .add(egui::Button::new("Scan QR").min_size(egui::vec2(0.0, h)))
                        .clicked()
                    {
                        qr_clicked.set(true);
                        *got_qr.borrow_mut() = android::scan_qr();
                    }
                }
                let n = self.settings.token.trim().len();
                ui.add(egui::Label::new(
                    RichText::new(format!("{n} characters"))
                        .size(13.0)
                        .color(dim(ui)),
                ));
            });
            ui.add_space(8.0);
            let connected = self.conn == Conn::On;
            let connecting = self.conn == Conn::Connecting;
            ui.horizontal_wrapped(|ui| {
                let label = if connected { "Reconnect" } else { "Connect" };
                let bh = if wide { 34.0 } else { 44.0 };
                if ui
                    .add_enabled(
                        !connecting,
                        egui::Button::new(RichText::new(label).size(16.0))
                            .min_size(egui::vec2(110.0, bh)),
                    )
                    .clicked()
                {
                    connect = true;
                }
                if ui
                    .add_enabled(
                        connected,
                        egui::Button::new("Disconnect").min_size(egui::vec2(100.0, bh)),
                    )
                    .clicked()
                {
                    disconnect = true;
                }
                let ready = !connecting
                    && !self.settings.base_url.trim().is_empty()
                    && !self.settings.token.trim().is_empty()
                    && self.prefs.test_rx.is_none();
                if ui
                    .add_enabled(
                        ready,
                        egui::Button::new("Test connection").min_size(egui::vec2(130.0, bh)),
                    )
                    .clicked()
                {
                    test = true;
                }
            });
            ui.add_space(4.0);
            let state = match self.conn {
                Conn::Off => "Not connected",
                Conn::Connecting => "Connecting…",
                Conn::On => "Connected",
            };
            ui.add(egui::Label::new(
                RichText::new(format!("State: {state}"))
                    .size(14.0)
                    .color(dim(ui)),
            ));
        });
        ui.add_space(8.0);
        card(ui, wide).show(ui, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "Connection test");
            let (text, color) = if self.prefs.test_result.is_empty() {
                ("Not tested yet.".to_string(), dim(ui))
            } else if self.prefs.test_result.starts_with("Failed") {
                (self.prefs.test_result.clone(), Color32::LIGHT_RED)
            } else {
                (self.prefs.test_result.clone(), ui.visuals().hyperlink_color)
            };
            ui.add(egui::Label::new(RichText::new(text).size(15.0).color(color)).wrap());
            hint(ui, "The test reads /api/config/issues (needs a valid token) and /api/status (version, gateway state).");
        });
        if connect {
            self.connect(ctx);
        }
        if disconnect {
            self.client = None;
            self.incoming = None;
            self.conn = Conn::Off;
            self.util_sid = None;
            self.busy = false;
            self.status = "Disconnected.".into();
        }
        if test {
            let (base, token) = (
                self.settings.base_url.clone(),
                self.settings.token.trim().to_string(),
            );
            let (tx, rx) = channel();
            let c2 = self.ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(prefs_auth_test(&base, &token));
                c2.request_repaint();
            });
            self.prefs.test_rx = Some(rx);
            self.prefs.test_result = "Testing…".into();
        }
        if qr_clicked.get() {
            match got_qr.borrow_mut().take() {
                Some(text) => {
                    let (url, tok) = parse_qr(&text);
                    if url.is_none() && tok.is_none() {
                        self.status = "Failed: that QR code has no Hermes address or token".into();
                    } else {
                        if let Some(u) = url {
                            self.settings.base_url = u;
                        }
                        if let Some(t) = tok {
                            self.settings.token = t;
                        }
                        self.status.clear();
                    }
                }
                None => self.status = "Failed: no QR code scanned".into(),
            }
        }
    }

    // ── Model & provider ──

    fn models_tab(&mut self, ui: &mut egui::Ui) {
        let wide = self.wide;
        if self.conn != Conn::On {
            hint(ui, "Not connected. Connect on the Connection tab to load providers and change the default model.");
        }
        let mut refresh = false;
        card(ui, wide).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Default model").size(15.0).color(dim(ui)));
            let cur = if self.prefs.cur_model.is_empty() {
                "…".to_string()
            } else {
                format!(
                    "{}  ·  via {}",
                    self.prefs.cur_model, self.prefs.cur_provider
                )
            };
            ui.add(egui::Label::new(RichText::new(cur).font(FontId::new(18.0, bold()))).wrap());
            let h = if wide { 30.0 } else { 44.0 };
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        self.conn == Conn::On && self.prefs.models_rx.is_none(),
                        egui::Button::new("Refresh").min_size(egui::vec2(0.0, h)),
                    )
                    .clicked()
                {
                    refresh = true;
                }
                ui.add(egui::Label::new(
                    RichText::new(format!(
                        "{} providers from model.options",
                        self.prefs.providers.len()
                    ))
                    .size(13.0)
                    .color(dim(ui)),
                ));
            });
            if !self.prefs.models_note.is_empty() {
                let c = if self.prefs.models_note.starts_with("Failed") {
                    Color32::LIGHT_RED
                } else {
                    dim(ui)
                };
                ui.add(
                    egui::Label::new(RichText::new(&self.prefs.models_note).size(14.0).color(c))
                        .wrap(),
                );
            }
        });
        if refresh {
            self.load_prefs_models();
        }
        if let Some((p, m)) = self.prefs.pick.clone() {
            ui.add_space(8.0);
            let mut set = false;
            card(ui, wide).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Selected model").size(15.0).color(dim(ui)));
                ui.label(RichText::new(format!("{m}  ·  via {p}")).font(FontId::new(17.0, bold())));
                ui.add_space(4.0);
                let h = if wide { 32.0 } else { 44.0 };
                if ui
                    .add_enabled(
                        self.prefs.set_model_rx.is_none(),
                        egui::Button::new("Set as default").min_size(egui::vec2(0.0, h)),
                    )
                    .clicked()
                {
                    set = true;
                }
            });
            if set {
                self.prefs.models_note = format!("Setting default to {m} via {p}…");
                self.prefs.confirm = None;
                let body = json!({"scope": "main", "provider": p, "model": m});
                let rx = self.prefs_call("POST", "/api/model/set".into(), Some(body));
                self.prefs.set_model_rx = Some(rx);
            }
        }
        if let Some((p, m, msg)) = self.prefs.confirm.clone() {
            ui.add_space(8.0);
            let (mut go, mut cancel) = (false, false);
            card(ui, wide).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new("Confirmation needed")
                        .size(15.0)
                        .color(dim(ui)),
                );
                ui.add(egui::Label::new(RichText::new(&msg).size(15.0)).wrap());
                let h = if wide { 32.0 } else { 44.0 };
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            self.prefs.set_model_rx.is_none(),
                            egui::Button::new("Confirm").min_size(egui::vec2(90.0, h)),
                        )
                        .clicked()
                    {
                        go = true;
                    }
                    if ui
                        .add(egui::Button::new("Cancel").min_size(egui::vec2(80.0, h)))
                        .clicked()
                    {
                        cancel = true;
                    }
                });
            });
            if go {
                self.prefs.models_note = format!("Setting default to {m} via {p}…");
                let mut body = json!({"scope": "main", "provider": p, "model": m});
                body["confirm_expensive_model"] = json!(true);
                let rx = self.prefs_call("POST", "/api/model/set".into(), Some(body));
                self.prefs.set_model_rx = Some(rx);
            }
            if cancel {
                self.prefs.confirm = None;
            }
        }
        ui.add_space(8.0);
        ui.add(
            egui::TextEdit::singleline(&mut self.prefs.model_q)
                .hint_text("Filter providers and models")
                .desired_width(f32::INFINITY),
        );
        let q = self.prefs.model_q.trim().to_lowercase();
        let providers = self.prefs.providers.clone();
        let open = self.prefs.open_provider.clone();
        let pick = self.prefs.pick.clone();
        let (mut open_next, mut pick_next): (Option<Option<String>>, Option<(String, String)>) =
            (None, None);
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                if providers.is_empty() {
                    ui.add(egui::Label::new(
                        RichText::new("No providers loaded yet.").color(dim(ui)),
                    ));
                }
                for pr in &providers {
                    if !provider_matches(pr, &q) {
                        continue;
                    }
                    let is_open = open.as_deref() == Some(pr.slug.as_str());
                    let label = format!("{}  ·  {}", pr.name, pr.slug);
                    let h = if wide { 32.0 } else { 44.0 };
                    let fill = if is_open {
                        ui.visuals().selection.bg_fill
                    } else {
                        ui.visuals().widgets.inactive.weak_bg_fill
                    };
                    let b = egui::Button::new(RichText::new(label).size(if wide {
                        14.0
                    } else {
                        15.0
                    }))
                    .fill(fill)
                    .corner_radius(8)
                    .min_size(egui::vec2(ui.available_width(), h));
                    if ui.add(b).clicked() {
                        open_next = Some(if is_open { None } else { Some(pr.slug.clone()) });
                    }
                    let tags = if is_open && !pr.warning.is_empty() {
                        format!("{} — {}", provider_tags(pr), pr.warning)
                    } else {
                        provider_tags(pr)
                    };
                    ui.add(egui::Label::new(RichText::new(tags).size(12.0).color(dim(ui))).wrap());
                    if is_open {
                        let prov_hit = q.is_empty()
                            || pr.slug.to_lowercase().contains(&q)
                            || pr.name.to_lowercase().contains(&q);
                        let models: Vec<&String> = pr
                            .models
                            .iter()
                            .filter(|m| prov_hit || m.to_lowercase().contains(&q))
                            .collect();
                        if pr.models.is_empty() {
                            hint(
                                ui,
                                "This provider offers no models in the gateway's current listing.",
                            );
                        } else if models.is_empty() {
                            hint(ui, "No models match the filter.");
                        } else {
                            let mh = if wide { 30.0 } else { 42.0 };
                            egui::ScrollArea::vertical()
                                .id_salt(("prefs-models", &pr.slug))
                                .max_height(300.0)
                                .show(ui, |ui| {
                                    for m in models {
                                        let selected = pick
                                            .as_ref()
                                            .is_some_and(|(pp, mm)| pp == &pr.slug && mm == m);
                                        let mfill = if selected {
                                            ui.visuals().selection.bg_fill
                                        } else {
                                            ui.visuals().widgets.inactive.weak_bg_fill
                                        };
                                        let mb = egui::Button::new(
                                            RichText::new(m.as_str()).size(if wide {
                                                13.0
                                            } else {
                                                14.0
                                            }),
                                        )
                                        .fill(mfill)
                                        .corner_radius(6)
                                        .min_size(egui::vec2(ui.available_width(), mh));
                                        if ui.add(mb).clicked() {
                                            pick_next = Some((pr.slug.clone(), m.clone()));
                                        }
                                    }
                                });
                        }
                    }
                }
            });
        if let Some(o) = open_next {
            self.prefs.open_provider = o;
        }
        if let Some(p) = pick_next {
            self.prefs.pick = Some(p);
            self.prefs.confirm = None;
        }
    }

    // ── Appearance ──

    fn appearance_tab(&mut self, ui: &mut egui::Ui) {
        let wide = self.wide;
        let before = self.prefs.look.clone();
        let mut look = before.clone();
        let mode_btn = |ui: &mut egui::Ui, label: &str, sel: bool| -> bool {
            let fill = if sel {
                ui.visuals().selection.bg_fill
            } else {
                ui.visuals().widgets.inactive.weak_bg_fill
            };
            let h = if wide { 32.0 } else { 44.0 };
            ui.add(
                egui::Button::new(RichText::new(label).size(15.0))
                    .fill(fill)
                    .corner_radius(8)
                    .min_size(egui::vec2(88.0, h)),
            )
            .clicked()
        };
        card(ui, wide).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Theme preset").size(15.0).color(dim(ui)));
            ui.horizontal_wrapped(|ui| {
                let h = if wide { 32.0 } else { 44.0 };
                let sel_app = look.preset == "app";
                let app_fill = ui.visuals().widgets.inactive.weak_bg_fill;
                let app_stroke = Stroke::new(
                    if sel_app { 2.0 } else { 1.0 },
                    if sel_app {
                        ui.visuals().hyperlink_color
                    } else {
                        ui.visuals().widgets.noninteractive.bg_stroke.color
                    },
                );
                let b = egui::Button::new(RichText::new("Hermes (built-in)").size(14.0))
                    .fill(app_fill)
                    .stroke(app_stroke)
                    .corner_radius(8)
                    .min_size(egui::vec2(0.0, h));
                if ui.add(b).clicked() {
                    look.preset = "app".into();
                }
                for p in PRESETS {
                    let pal = if look.mode == Mode::Dark {
                        p.dark
                    } else {
                        p.light
                    };
                    let sel = look.preset == p.id;
                    let stroke_col = if sel {
                        parse_hex(&look.accent).unwrap_or(pal.primary)
                    } else {
                        pal.border
                    };
                    let b = egui::Button::new(RichText::new(p.label).size(14.0).color(pal.fg))
                        .fill(pal.bg)
                        .stroke(Stroke::new(if sel { 2.0 } else { 1.0 }, stroke_col))
                        .corner_radius(8)
                        .min_size(egui::vec2(0.0, h));
                    if ui.add(b).clicked() {
                        look.preset = p.id.to_string();
                    }
                }
            });
            let dual = preset_by_id(&look.preset).map(|p| p.dual).unwrap_or(true);
            ui.add_space(8.0);
            ui.label(RichText::new("Mode").size(15.0).color(dim(ui)));
            if !dual {
                hint(
                    ui,
                    "This preset ships one palette; Light/Dark does not change it.",
                );
            }
            ui.add_enabled_ui(dual, |ui| {
                ui.horizontal(|ui| {
                    if mode_btn(ui, "Dark", look.mode == Mode::Dark) {
                        look.mode = Mode::Dark;
                    }
                    if mode_btn(ui, "Light", look.mode == Mode::Light) {
                        look.mode = Mode::Light;
                    }
                });
            });
            ui.add_space(8.0);
            ui.label(RichText::new("Accent").size(15.0).color(dim(ui)));
            ui.horizontal_wrapped(|ui| {
                let h = if wide { 30.0 } else { 42.0 };
                for (hex, name, col) in ACCENTS {
                    let sel = look.accent.eq_ignore_ascii_case(hex);
                    let fill = match col {
                        Some(n) => Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, *n as u8),
                        None => ui.visuals().widgets.inactive.weak_bg_fill,
                    };
                    let fg = match col {
                        Some(_) => Color32::WHITE,
                        None => ui.visuals().text_color(),
                    };
                    let stroke = Stroke::new(
                        if sel { 2.0 } else { 1.0 },
                        if sel {
                            ui.visuals().hyperlink_color
                        } else {
                            ui.visuals().widgets.noninteractive.bg_stroke.color
                        },
                    );
                    let b = egui::Button::new(RichText::new(*name).size(13.0).color(fg))
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(8)
                        .min_size(egui::vec2(0.0, h));
                    if ui.add(b).clicked() {
                        look.accent = (*hex).to_string();
                    }
                }
            });
            ui.add_space(8.0);
            let avail = ui.available_width();
            ui.spacing_mut().slider_width = (avail - 24.0).max(120.0);
            ui.label(
                RichText::new(format!("Font size  {:.0}%", look.font_scale * 100.0))
                    .size(15.0)
                    .color(dim(ui)),
            );
            ui.add(
                egui::Slider::new(&mut look.font_scale, 0.85..=1.30)
                    .step_by(0.05)
                    .show_value(false),
            );
            ui.add_space(8.0);
            ui.label(RichText::new("Density").size(15.0).color(dim(ui)));
            ui.horizontal(|ui| {
                for d in [Density::Compact, Density::Cozy, Density::Spacious] {
                    let label = match d {
                        Density::Compact => "Compact",
                        Density::Cozy => "Cozy",
                        Density::Spacious => "Spacious",
                    };
                    if mode_btn(ui, label, look.density == d) {
                        look.density = d;
                    }
                }
            });
            ui.add_space(6.0);
            if btn(ui, wide, "Reset to defaults", true) {
                look = Look::default();
            }
            if !self.prefs.persist_err.is_empty() {
                ui.add(
                    egui::Label::new(
                        RichText::new(format!(
                            "Failed: prefs not saved: {}",
                            self.prefs.persist_err
                        ))
                        .size(13.0)
                        .color(Color32::LIGHT_RED),
                    )
                    .wrap(),
                );
            }
        });
        if look != before {
            self.store_look(look);
        }
    }

    // ── Gateway ──

    fn gateway_tab(&mut self, ui: &mut egui::Ui) {
        let wide = self.wide;
        let (mut reload, mut refresh_m) = (false, false);
        let status = self.prefs.status.clone();
        let snote = self.prefs.status_note.clone();
        card(ui, wide).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                card_title(ui, "Gateway status");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let h = if wide { 28.0 } else { 40.0 };
                    if ui
                        .add_enabled(
                            self.prefs.status_rx.is_none(),
                            egui::Button::new("Reload").min_size(egui::vec2(0.0, h)),
                        )
                        .clicked()
                    {
                        reload = true;
                    }
                });
            });
            if !snote.is_empty() {
                let c = if snote.starts_with("Failed") {
                    Color32::LIGHT_RED
                } else {
                    dim(ui)
                };
                ui.add(egui::Label::new(RichText::new(&snote).size(13.0).color(c)).wrap());
            }
            match &status {
                None => hint(ui, "…"),
                Some(s) => {
                    for (k, v) in status_rows(s) {
                        kv_row(ui, &k, &v);
                    }
                }
            }
            kv_row(
                ui,
                "Address",
                if self.settings.base_url.trim().is_empty() {
                    "not set"
                } else {
                    self.settings.base_url.trim()
                },
            );
        });
        ui.add_space(8.0);
        let machines = self.prefs.machines.clone();
        let mnote = self.prefs.machines_note.clone();
        card(ui, wide).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                card_title(ui, "Hermes Cloud machines");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let h = if wide { 28.0 } else { 40.0 };
                    if ui.add_enabled(self.prefs.machines_rx.is_none(), egui::Button::new("Refresh").min_size(egui::vec2(0.0, h))).clicked() {
                        refresh_m = true;
                    }
                });
            });
            if !mnote.is_empty() {
                let c = if mnote.starts_with("Failed") { Color32::LIGHT_RED } else { dim(ui) };
                ui.add(egui::Label::new(RichText::new(&mnote).size(13.0).color(c)).wrap());
            }
            match &machines {
                None => hint(ui, "…"),
                Some(m) if m.accounts.is_empty() => hint(ui, "No Hermes Cloud account is signed in on this gateway (/api/cloud/machines returned no accounts)."),
                Some(m) => {
                    for a in &m.accounts {
                        ui.add_space(4.0);
                        ui.label(RichText::new(format!("{}  ·  {}", a.org, a.state)).size(15.0));
                        if !a.error.is_empty() {
                            ui.add(egui::Label::new(RichText::new(&a.error).size(13.0).color(Color32::LIGHT_RED)).wrap());
                        }
                        if a.machines.is_empty() {
                            hint(ui, "No machines listed for this account.");
                        }
                        for mc in &a.machines {
                            let mut line = format!("{}  ·  {}", mc.name, mc.status);
                            if !mc.health.is_empty() && mc.health != "HEALTHY" && mc.health != "UNKNOWN" {
                                line.push_str(&format!(" · {}", mc.health));
                            }
                            if mc.is_self {
                                line.push_str(" · this device");
                            }
                            if mc.missing {
                                line.push_str(" · saved link, not in listing");
                            } else if mc.disconnected {
                                line.push_str(" · disconnected");
                            }
                            ui.add(egui::Label::new(RichText::new(&line).size(14.0)).wrap());
                            if !mc.url.is_empty() {
                                hint(ui, &mc.url);
                            }
                        }
                    }
                }
            }
            if let Some(m) = &machines {
                if !m.self_id.is_empty() {
                    kv_row(ui, "This gateway's machine id", &m.self_id);
                }
            }
        });
        if reload {
            self.load_prefs_status();
        }
        if refresh_m {
            self.prefs.machines_note = "Refreshing machines…".into();
            let rx = self.prefs_call(
                "POST",
                "/api/cloud/machines/refresh".into(),
                Some(json!({})),
            );
            self.prefs.machines_rx = Some(rx);
        }
    }

    // ── Voice ──

    fn voice_tab(&mut self, ui: &mut egui::Ui) {
        let wide = self.wide;
        let mut reload = false;
        let live = self.prefs.voice_live.clone();
        let vcfg = self.prefs.voice_cfg.clone();
        card(ui, wide).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                card_title(ui, "Live voice");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let h = if wide { 28.0 } else { 40.0 };
                    if ui
                        .add_enabled(
                            self.prefs.voice_live_rx.is_none(),
                            egui::Button::new("Reload").min_size(egui::vec2(0.0, h)),
                        )
                        .clicked()
                    {
                        reload = true;
                    }
                });
            });
            match &live {
                None => hint(ui, "…"),
                Some(l) => {
                    kv_row(
                        ui,
                        "Selected",
                        if l.selected.is_empty() {
                            "none"
                        } else {
                            &l.selected
                        },
                    );
                    kv_row(ui, "Mode", if l.mode.is_empty() { "none" } else { &l.mode });
                    kv_row(ui, "Available", if l.available { "yes" } else { "no" });
                    if !l.reason.is_empty() {
                        hint(ui, &l.reason);
                    }
                    for (name, ok, why) in &l.engines {
                        let text = if *ok {
                            format!("{name}: ready")
                        } else if why.is_empty() {
                            format!("{name}: not ready")
                        } else {
                            format!("{name}: {why}")
                        };
                        ui.add(
                            egui::Label::new(RichText::new(text).size(13.0).color(if *ok {
                                dim(ui)
                            } else {
                                Color32::from_rgb(0xd2, 0x99, 0x22)
                            }))
                            .wrap(),
                        );
                    }
                }
            }
        });
        if reload {
            self.prefs.voice_live = None;
            self.prefs.voice_cfg = None;
            self.prefs.voice_live_rx = None;
            self.prefs.voice_cfg_rx = None;
            self.load_prefs_voice();
        }
        ui.add_space(8.0);
        card(ui, wide).show(ui, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "Speech input and output");
            match &vcfg {
                None => hint(ui, "…"),
                Some(v) => {
                    kv_row(
                        ui,
                        "STT",
                        if v.stt_mode.is_empty() {
                            "unknown"
                        } else {
                            &v.stt_mode
                        },
                    );
                    if !v.stt_reason.is_empty() {
                        hint(ui, &v.stt_reason);
                    }
                    kv_row(
                        ui,
                        "TTS",
                        if v.tts_mode.is_empty() {
                            "unknown"
                        } else {
                            &v.tts_mode
                        },
                    );
                    kv_row(
                        ui,
                        "TTS available",
                        if v.tts_available { "yes" } else { "no" },
                    );
                    if !v.tts_reason.is_empty() {
                        hint(ui, &v.tts_reason);
                    }
                }
            }
        });
        ui.add_space(8.0);
        card(ui, wide).show(ui, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "Voice settings (config.yaml)");
            if self.prefs.cfg.is_none() && self.prefs.cfg_note.is_empty() {
                hint(ui, "…");
            }
            self.fields_ui(ui, VOICE_KEYS);
            if !self.prefs.cfg_note.is_empty() {
                let c = if self.prefs.cfg_note.starts_with("Failed") {
                    Color32::LIGHT_RED
                } else {
                    dim(ui)
                };
                ui.add(
                    egui::Label::new(RichText::new(&self.prefs.cfg_note).size(13.0).color(c))
                        .wrap(),
                );
            }
        });
    }

    // ── Notifications ──

    fn notifications_tab(&mut self, ui: &mut egui::Ui) {
        let wide = self.wide;
        card(ui, wide).show(ui, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "This device");
            hint(
                ui,
                "Posts a local system notification. On desktop this is a no-op.",
            );
            let h = if wide { 32.0 } else { 44.0 };
            if ui
                .add(egui::Button::new("Send test notification").min_size(egui::vec2(0.0, h)))
                .clicked()
            {
                let sent = android::notify("Hermes", "Test notification from Settings");
                self.prefs.notify_note = if sent {
                    "Test notification posted.".into()
                } else {
                    "System notifications are not available on this device.".into()
                };
            }
            if !self.prefs.notify_note.is_empty() {
                hint(ui, &self.prefs.notify_note);
            }
        });
        ui.add_space(8.0);
        card(ui, wide).show(ui, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "Gateway notifications (config.yaml)");
            if self.prefs.cfg.is_none() && self.prefs.cfg_note.is_empty() {
                hint(ui, "…");
            }
            self.fields_ui(ui, NOTIFY_KEYS);
            if !self.prefs.cfg_note.is_empty() {
                let c = if self.prefs.cfg_note.starts_with("Failed") {
                    Color32::LIGHT_RED
                } else {
                    dim(ui)
                };
                ui.add(
                    egui::Label::new(RichText::new(&self.prefs.cfg_note).size(13.0).color(c))
                        .wrap(),
                );
            }
        });
    }

    // ── schema-driven config fields (Voice / Notifications) ──

    fn fields_ui(&mut self, ui: &mut egui::Ui, keys: &[&str]) {
        let wide = self.wide;
        let schema = self.prefs.schema.clone();
        let cfg = self.prefs.cfg.clone().unwrap_or(Value::Null);
        let mut put: Option<(String, Value)> = None;
        let mut bad: Option<String> = None;
        for key in keys {
            let def = schema.iter().find(|d| d.key == *key).cloned();
            let cur = cfg_at(&cfg, key);
            if def.is_none() && cur.is_none() {
                continue;
            }
            let label = def
                .as_ref()
                .map(|d| {
                    if d.desc.is_empty() {
                        key.to_string()
                    } else {
                        d.desc.clone()
                    }
                })
                .unwrap_or_else(|| (*key).to_string());
            let kind = def
                .as_ref()
                .map(|d| d.kind.clone())
                .unwrap_or_else(|| "string".into());
            let options = def.as_ref().map(|d| d.options.clone()).unwrap_or_default();
            ui.add_space(6.0);
            ui.add(egui::Label::new(RichText::new(label).size(15.0)).wrap());
            if kind == "boolean" {
                let mut b = cur.as_ref().and_then(|v| v.as_bool()).unwrap_or(false);
                let on = b;
                if ui.checkbox(&mut b, if on { "On" } else { "Off" }).changed() {
                    put = Some(((*key).to_string(), json!(b)));
                }
            } else if kind == "select" || !options.is_empty() {
                let mut opts = options.clone();
                let current = cur.as_ref().map(value_text).unwrap_or_default();
                if !current.is_empty() && !opts.contains(&current) {
                    opts.insert(0, current.clone());
                }
                let mut sel = current.clone();
                egui::ComboBox::from_id_salt(format!("prefs-sel-{key}"))
                    .selected_text(if sel.is_empty() {
                        "(unset)"
                    } else {
                        sel.as_str()
                    })
                    .show_ui(ui, |ui| {
                        for o in &opts {
                            if ui.selectable_value(&mut sel, o.clone(), o).changed() {
                                put = Some(((*key).to_string(), json!(o)));
                            }
                        }
                    });
            } else if kind == "list" {
                let text = cur
                    .as_ref()
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "[]".into());
                ui.add(egui::Label::new(RichText::new(text).monospace().size(13.0)).wrap());
            } else {
                let init = cur.as_ref().map(value_text).unwrap_or_default();
                let entry = self.prefs.drafts.entry((*key).to_string()).or_insert(init);
                let mut clicked = false;
                let mut val = String::new();
                let bh = if wide { 30.0 } else { 44.0 };
                let field_w = if wide {
                    (ui.available_width() - 90.0).max(160.0)
                } else {
                    (ui.available_width() - 86.0).max(120.0)
                };
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(entry).desired_width(field_w));
                    if ui
                        .add(egui::Button::new("Save").min_size(egui::vec2(64.0, bh)))
                        .clicked()
                    {
                        clicked = true;
                        val = entry.clone();
                    }
                });
                if clicked {
                    if kind == "number" {
                        match val.trim().parse::<f64>() {
                            Ok(n) => put = Some(((*key).to_string(), json!(n))),
                            Err(_) => bad = Some(format!("{key} must be a number")),
                        }
                    } else {
                        put = Some(((*key).to_string(), json!(val)));
                    }
                }
            }
        }
        if let Some(m) = bad {
            self.prefs.cfg_note = format!("Failed: {m}");
        }
        if let Some((k, v)) = put {
            self.put_field(&k, v);
        }
    }

    fn put_field(&mut self, key: &str, value: Value) {
        if !self.prefs_rest_ready() {
            self.prefs.cfg_note =
                "Failed: set a gateway address and token in Connection first".into();
            return;
        }
        let body = json!({ "config": nest(key, value) });
        self.prefs.cfg_note = format!("Saving {key}…");
        let rx = self.prefs_call("PUT", "/api/config".into(), Some(body));
        self.prefs.cfg_put_rx = Some(rx);
    }

    // ── Advanced ──

    fn advanced_tab(&mut self, ui: &mut egui::Ui) {
        let wide = self.wide;
        let client_on = self.client.is_some();
        let mut get_key = self.prefs.adv_key.clone();
        let mut set_key = self.prefs.adv_set_key.clone();
        let mut set_val = self.prefs.adv_set_val.clone();
        let (mut do_get, mut chip_get, mut do_set): (bool, Option<String>, bool) =
            (false, None, false);
        let busy_get = self.prefs.adv_get_rx.is_some();
        let busy_set = self.prefs.adv_set_rx.is_some();
        card(ui, wide).show(ui, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "Read config (config.get)");
            hint(
                ui,
                "Calls the gateway's config.get RPC with the key you choose or type.",
            );
            let ch = if wide { 26.0 } else { 36.0 };
            ui.horizontal_wrapped(|ui| {
                for k in GET_KEYS {
                    if ui
                        .add(
                            egui::Button::new(RichText::new(*k).size(12.0))
                                .min_size(egui::vec2(0.0, ch)),
                        )
                        .clicked()
                    {
                        get_key = (*k).to_string();
                        chip_get = Some((*k).to_string());
                    }
                }
            });
            let bh = if wide { 30.0 } else { 44.0 };
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut get_key)
                        .hint_text("config key")
                        .desired_width(220.0),
                );
                if ui
                    .add_enabled(
                        client_on && !busy_get,
                        egui::Button::new("Get").min_size(egui::vec2(70.0, bh)),
                    )
                    .clicked()
                {
                    do_get = true;
                }
            });
        });
        ui.add_space(8.0);
        card(ui, wide).show(ui, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "Write config (config.set)");
            hint(ui, "Sends config.set {key, value} as text; the gateway coerces the value (on/off, light/dark, …). Model defaults live on the Model & provider tab.");
            let bh = if wide { 30.0 } else { 44.0 };
            egui::ComboBox::from_id_salt("prefs-set-key").selected_text(set_key.as_str()).width(if wide { 260.0 } else { 190.0 }).show_ui(ui, |ui| {
                for k in SET_KEYS {
                    ui.selectable_value(&mut set_key, (*k).to_string(), *k);
                }
            });
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut set_val).hint_text("value").desired_width((ui.available_width() - 84.0).max(120.0)));
                if ui.add_enabled(client_on && !busy_set && !set_val.trim().is_empty(), egui::Button::new("Set").min_size(egui::vec2(70.0, bh))).clicked() {
                    do_set = true;
                }
            });
        });
        self.prefs.adv_key = get_key;
        self.prefs.adv_set_key = set_key;
        self.prefs.adv_set_val = set_val;
        if let Some(k) = chip_get {
            self.prefs.adv_key = k;
            if let Some(c) = &self.client {
                let key = self.prefs.adv_key.clone();
                self.prefs.adv_out = format!("config.get {key}…");
                let rx = c.call("config.get", json!({"key": key}));
                self.prefs.adv_get_rx = Some(rx);
            }
        } else if do_get {
            if let Some(c) = &self.client {
                let key = self.prefs.adv_key.clone();
                self.prefs.adv_out = format!("config.get {key}…");
                let rx = c.call("config.get", json!({"key": key}));
                self.prefs.adv_get_rx = Some(rx);
            }
        }
        if do_set {
            if let Some(c) = &self.client {
                let (key, val) = (
                    self.prefs.adv_set_key.clone(),
                    self.prefs.adv_set_val.clone(),
                );
                self.prefs.adv_out = format!("config.set {key} = {val}…");
                let rx = c.call("config.set", json!({"key": key, "value": val}));
                self.prefs.adv_set_rx = Some(rx);
            }
        }
        ui.add_space(8.0);
        if !self.prefs.adv_out.is_empty() {
            let bg = ui.visuals().extreme_bg_color;
            egui::Frame::new()
                .fill(bg)
                .corner_radius(10)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::vertical()
                        .id_salt("prefs-adv-out")
                        .max_height(260.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&self.prefs.adv_out).monospace().size(12.0),
                                )
                                .wrap()
                                .selectable(true),
                            );
                        });
                });
        }
    }

    // ── About ──

    fn about_tab(&mut self, ui: &mut egui::Ui) {
        let wide = self.wide;
        let model = if self.model_line.is_empty() {
            "…".to_string()
        } else {
            self.model_line.clone()
        };
        let machine = if self.machine.is_empty() {
            "…".to_string()
        } else {
            self.machine.clone()
        };
        let addr = if self.settings.base_url.trim().is_empty() {
            "not set".to_string()
        } else {
            self.settings.base_url.trim().to_string()
        };
        let conn = match self.conn {
            Conn::Off => "not connected",
            Conn::Connecting => "connecting",
            Conn::On => "connected",
        };
        let gw = self.prefs.status.as_ref().map(|s| {
            if s.release_date.is_empty() {
                s.version.clone()
            } else {
                format!("{} (released {})", s.version, s.release_date)
            }
        });
        let agents = self.profiles.len().to_string();
        let chats = self.sessions.len().to_string();
        card(ui, wide).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Hermes Mobile").font(FontId::new(20.0, bold())));
            kv_row(ui, "App version", env!("CARGO_PKG_VERSION"));
            kv_row(ui, "Gateway address", &addr);
            kv_row(ui, "Connection", conn);
            if let Some(g) = &gw {
                kv_row(
                    ui,
                    "Gateway version",
                    if g.is_empty() { "unknown" } else { g },
                );
            }
            kv_row(ui, "Model", &model);
            kv_row(ui, "Machine", &machine);
            kv_row(ui, "Agents", &agents);
            kv_row(ui, "Chats", &chats);
        });
        ui.add_space(8.0);
        card(ui, wide).show(ui, |ui| {
            ui.set_width(ui.available_width());
            card_title(ui, "About this app");
            hint(ui, "Hermes for phone and desktop in Rust + egui. Chat history lives on the gateway; this app stores only the connection settings and the local appearance.");
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn model_options_lists_every_provider_including_cli_and_sable() {
        let sample = json!({
            "model": "deepseek/deepseek-v4.1-flash-1214",
            "provider": "openrouter",
            "providers": [
                {"slug": "openrouter", "name": "OpenRouter", "models": ["anthropic/claude-sonnet-5.5", "openai/gpt-6.3-astra"], "total_models": 45, "authenticated": true, "is_current": true, "auth_type": "api_key"},
                {"slug": "sable", "name": "Sable", "models": [], "total_models": 0, "authenticated": false, "is_current": false, "auth_type": "api_key", "warning": "paste SABLE_API_KEY to activate"},
                {"slug": "claude-code-cli", "name": "Claude Code CLI", "models": ["sonnet", "opus", "haiku", "fable", "default"], "total_models": 5, "authenticated": true, "is_current": false, "auth_type": "external_process"},
                {"slug": "codex-cli", "name": "Codex CLI", "models": ["gpt-5.4"], "total_models": 10, "authenticated": true, "is_current": false, "auth_type": "external_process"},
                {"slug": "opencode-cli", "name": "OpenCode CLI", "models": ["opencode/big-pickle"], "total_models": 348, "authenticated": true, "is_current": false, "auth_type": "external_process"}
            ]
        });
        let (providers, model, provider) = parse_model_options(&sample);
        assert_eq!(
            providers.len(),
            5,
            "every provider the gateway returns must be kept"
        );
        assert_eq!(model, "deepseek/deepseek-v4.1-flash-1214");
        assert_eq!(provider, "openrouter");
        let slugs: Vec<&str> = providers.iter().map(|p| p.slug.as_str()).collect();
        for want in [
            "openrouter",
            "sable",
            "claude-code-cli",
            "codex-cli",
            "opencode-cli",
        ] {
            assert!(slugs.contains(&want), "missing provider {want}");
        }
        let sable = providers.iter().find(|p| p.slug == "sable").unwrap();
        assert!(sable.models.is_empty());
        assert!(!sable.authenticated);
        assert_eq!(sable.warning, "paste SABLE_API_KEY to activate");
        let oc = providers.iter().find(|p| p.slug == "opencode-cli").unwrap();
        assert!(oc.cli);
        assert_eq!(oc.total, 348);
        assert_eq!(oc.models, vec!["opencode/big-pickle"]);
        let cur = providers.iter().find(|p| p.is_current).unwrap();
        assert_eq!(cur.slug, "openrouter");
        assert!(provider_matches(oc, "pickle"));
        assert!(!provider_matches(oc, "zzz-nope"));
    }

    #[test]
    fn model_set_outcomes() {
        let done = parse_model_set(
            &json!({"ok": true, "provider": "openrouter", "model": "openai/gpt-6.3-astra"}),
        );
        assert_eq!(
            done,
            SetOutcome::Done("Default model set to openai/gpt-6.3-astra via openrouter.".into())
        );
        let cf = parse_model_set(
            &json!({"ok": false, "confirm_required": true, "confirm_message": "Expensive model"}),
        );
        assert_eq!(cf, SetOutcome::Confirm("Expensive model".into()));
        let fail = parse_model_set(&json!({"ok": false, "detail": "nope"}));
        assert_eq!(fail, SetOutcome::Failed("nope".into()));
        let empty = parse_model_set(&json!({"ok": false}));
        assert!(matches!(empty, SetOutcome::Failed(_)));
    }

    #[test]
    fn status_parses_real_fields() {
        let sample = json!({
            "version": "1.0.7",
            "release_date": "2026.9.24",
            "gateway_running": true,
            "gateway_state": "running",
            "active_agents": 4,
            "active_sessions": 0,
            "overall": "ok",
            "can_update_hermes": true,
            "gateway_platforms": {
                "signal": {"state": "connected"},
                "api_server": {"state": "connected"}
            },
            "memory": {"gateway_rss_mb": 961},
            "disk": {"used_percent": 63.0}
        });
        let s = parse_status(&sample);
        assert_eq!(s.version, "1.0.7");
        assert!(s.gateway_running);
        assert_eq!(s.gateway_state, "running");
        assert_eq!(s.active_agents, 4);
        assert_eq!(s.platforms.len(), 2);
        assert_eq!(s.gateway_rss_mb, 961);
        assert_eq!(s.disk_used_percent, 63.0);
        let rows = status_rows(&s);
        assert!(rows
            .iter()
            .any(|(k, v)| k == "Version" && v.contains("1.0.7")));
        let empty = parse_status(&json!({"gateway_running": false}));
        assert_eq!(empty.gateway_state, "stopped");
    }

    #[test]
    fn machines_parse_accounts_and_rows() {
        let sample = json!({
            "accounts": [{
                "account": {"label": null, "org": {"name": "Anonymous account (d5be15d8)", "slug": "d9127de1"}},
                "state": "ready",
                "error": null,
                "machines": [
                    {"id": "m1", "name": "hermes-1", "status": "RUNNING", "health": "HEALTHY", "self": true, "missing": false, "disconnected": false, "dashboardUrl": "https://m1.example"},
                    {"id": "m2", "name": "hermes-2", "status": "STOPPED", "health": "DEGRADED", "self": false, "missing": false, "disconnected": true, "dashboardUrl": ""}
                ]
            }],
            "self": {"machineId": "m1"}
        });
        let m = parse_machines(&sample);
        assert_eq!(m.accounts.len(), 1);
        assert_eq!(m.accounts[0].org, "Anonymous account (d5be15d8)");
        assert_eq!(m.accounts[0].machines.len(), 2);
        assert!(m.accounts[0].machines[0].is_self);
        assert_eq!(m.accounts[0].machines[1].status, "STOPPED");
        assert_eq!(m.self_id, "m1");
        let none = parse_machines(&json!({"accounts": []}));
        assert!(none.accounts.is_empty());
    }

    #[test]
    fn voice_payloads_parse() {
        let cfg = parse_voice_cfg(
            &json!({"ok": true, "stt": {"mode": "relay", "reason": "browser surface"}, "tts": {"mode": "relay", "reason": "browser surface", "available": true}}),
        );
        assert_eq!(cfg.stt_mode, "relay");
        assert_eq!(cfg.tts_mode, "relay");
        assert!(cfg.tts_available);
        let live = parse_voice_live(&json!({
            "selected": "chained", "mode": "chained", "available": false, "reason": null,
            "engines": {"gpt-live": {"available": false, "reason": "needs a key"}, "chained": {"available": true, "reason": null}}
        }));
        assert_eq!(live.selected, "chained");
        assert_eq!(live.engines.len(), 2);
        assert_eq!(live.engines[0].0, "chained");
        assert!(live.engines[0].1);
        assert_eq!(live.engines[1].2, "needs a key");
    }

    #[test]
    fn qr_parsing_cases() {
        assert_eq!(
            parse_qr("http://100.64.0.1:9120?token=abc123"),
            (Some("http://100.64.0.1:9120".into()), Some("abc123".into()))
        );
        assert_eq!(
            parse_qr("https://pc.ts.net/?token=abc&x=1"),
            (Some("https://pc.ts.net?x=1".into()), Some("abc".into()))
        );
        assert_eq!(
            parse_qr("http://100.64.0.1:9120#token=abc"),
            (Some("http://100.64.0.1:9120".into()), Some("abc".into()))
        );
        assert_eq!(
            parse_qr("{\"base_url\": \"http://h:9120\", \"token\": \"tok\"}"),
            (Some("http://h:9120".into()), Some("tok".into()))
        );
        assert_eq!(
            parse_qr("{\"url\":\"http://h:9120\",\"session_token\":\"tok\"}"),
            (Some("http://h:9120".into()), Some("tok".into()))
        );
        assert_eq!(
            parse_qr("http://h:9120 tok"),
            (Some("http://h:9120".into()), Some("tok".into()))
        );
        assert_eq!(
            parse_qr("http://h:9120"),
            (Some("http://h:9120".into()), None)
        );
        assert_eq!(
            parse_qr("only-a-token"),
            (None, Some("only-a-token".into()))
        );
        assert_eq!(parse_qr("   "), (None, None));
        assert_eq!(
            parse_qr("hermes://h:9120?token=t"),
            (Some("http://h:9120".into()), Some("t".into()))
        );
        assert_eq!(parse_qr("not json {"), (None, Some("not json {".into())));
    }

    #[test]
    fn schema_fields_and_config_paths() {
        let schema = parse_schema(&json!({"fields": {
            "tts.provider": {"type": "select", "description": "Text-to-speech provider", "options": ["edge", "openai"]},
            "display.bell_on_complete": {"type": "boolean", "description": "Display → Bell On Complete"},
            "agent.gateway_notify_interval": {"type": "number", "description": "Agent → Gateway Notify Interval"}
        }}));
        assert_eq!(schema.len(), 3);
        let tts = schema.iter().find(|f| f.key == "tts.provider").unwrap();
        assert_eq!(tts.kind, "select");
        assert_eq!(tts.options, vec!["edge", "openai"]);
        let cfg = json!({"display": {"skin": "hermes-purple", "bell_on_complete": false}, "tts": {"provider": "edge"}});
        assert_eq!(cfg_at(&cfg, "tts.provider"), Some(json!("edge")));
        assert_eq!(cfg_at(&cfg, "display.skin"), Some(json!("hermes-purple")));
        assert_eq!(cfg_at(&cfg, "display.missing"), None);
        assert_eq!(
            nest("display.skin", json!("nous")),
            json!({"display": {"skin": "nous"}})
        );
        assert_eq!(
            nest("agent.gateway_notify_interval", json!(30)),
            json!({"agent": {"gateway_notify_interval": 30}})
        );
        assert_eq!(value_text(&json!(true)), "true");
        assert_eq!(value_text(&json!("x")), "x");
        assert_eq!(value_text(&json!(12.5)), "12.5");
        assert_eq!(
            parse_hex("#4a84fe"),
            Some(Color32::from_rgb(0x4a, 0x84, 0xfe))
        );
        assert_eq!(parse_hex("#zzzzzz"), None);
    }

    #[test]
    fn presets_are_complete_and_unique() {
        assert!(PRESETS.len() >= 10);
        for want in ["nous", "github", "catppuccin", "noir", "solarized", "slate"] {
            assert!(preset_by_id(want).is_some(), "missing preset {want}");
        }
        let mut ids: Vec<&str> = PRESETS.iter().map(|p| p.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), PRESETS.len(), "duplicate preset id");
        let nous = preset_by_id("nous").unwrap();
        assert!(nous.dual);
        assert_ne!(
            nous.light.bg, nous.dark.bg,
            "nous must have distinct light and dark palettes"
        );
        assert_eq!(
            preset_by_id("slate").unwrap().light.bg,
            Color32::from_rgb(0x0d, 0x11, 0x17)
        );
    }

    #[test]
    fn visuals_follow_preset_mode_and_accent() {
        let look = Look {
            preset: "nous".into(),
            mode: Mode::Dark,
            accent: String::new(),
            font_scale: 1.0,
            density: Density::Cozy,
        };
        let v = build_visuals(&look, true);
        assert_eq!(v.panel_fill, Color32::from_rgb(0x0d, 0x11, 0x17));
        assert_eq!(
            v.override_text_color,
            Some(Color32::from_rgb(0xe6, 0xed, 0xf3))
        );
        assert_eq!(v.hyperlink_color, Color32::from_rgb(0x4a, 0x84, 0xfe));
        let light = Look {
            mode: Mode::Light,
            ..look.clone()
        };
        assert_eq!(
            build_visuals(&light, true).panel_fill,
            Color32::from_rgb(0xff, 0xff, 0xff)
        );
        let acc = Look {
            accent: "#f85149".into(),
            ..look.clone()
        };
        assert_eq!(
            build_visuals(&acc, true).hyperlink_color,
            Color32::from_rgb(0xf8, 0x51, 0x49)
        );
        let app = Look::default();
        assert_eq!(build_visuals(&app, true).panel_fill, D_BG);
        assert_eq!(build_visuals(&app, false).panel_fill, Color32::BLACK);
        assert_eq!(build_visuals(&app, true).hyperlink_color, D_PRIMARY);
    }

    #[test]
    fn look_roundtrips_through_json_with_defaults() {
        let look = Look {
            preset: "catppuccin".into(),
            mode: Mode::Light,
            accent: "#8b5cf6".into(),
            font_scale: 1.15,
            density: Density::Compact,
        };
        let s = serde_json::to_string(&look).unwrap();
        let back: Look = serde_json::from_str(&s).unwrap();
        assert_eq!(back, look);
        let partial: Look = serde_json::from_str("{\"preset\":\"noir\"}").unwrap();
        assert_eq!(partial.mode, Mode::Dark);
        assert_eq!(partial.font_scale, 1.0);
        assert_eq!(partial.density, Density::Cozy);
        let broken: Result<Look, _> = serde_json::from_str("not json");
        assert!(broken.is_err());
    }
}
