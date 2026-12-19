//! Settings. WORKER-OWNED FILE (prefs). Phone = grouped rounded cards like the official phone app, desktop = section list + page.
//! Look & Feel is stored in egui's persisted memory (eframe saves it), so lib.rs needs no new field.
//! The shell must call `self.prefs_apply(&ctx)` once at boot and again right after it resets visuals on a wide/narrow flip.
use super::*;
use egui::Id;
use serde_json::Map;
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
enum Mode {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
enum Density {
    Compact,
    #[default]
    Comfortable,
    Spacious,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct Prefs {
    /// "" = the built-in look (black phone / violet desktop); otherwise a preset id from `PRESETS`.
    preset: String,
    mode: Mode,
    accent: Option<[u8; 3]>,
    font: f32,
    density: Density,
    notify: bool,
    n_approvals: bool,
    n_done: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            preset: String::new(),
            mode: Mode::System,
            accent: None,
            font: 1.0,
            density: Density::Comfortable,
            notify: true,
            n_approvals: true,
            n_done: true,
        }
    }
}

/// background, foreground, card, muted, mutedForeground, primary, primaryForeground, border, destructive, userBubble, sidebarBackground.
/// Hexes are extracted from apps/shared/src/theme-presets.ts (nous-alt is skipped: its colours are computed tints).
/// Slots 4, 6 and 9 (muted text, on-primary text, user bubble) are kept for the shell/transcript to read.
#[allow(dead_code)]
struct Pal(u32, u32, u32, u32, u32, u32, u32, u32, u32, u32, u32);
struct Preset {
    id: &'static str,
    light: Option<Pal>,
    dark: Pal,
}

fn c32(h: u32) -> Color32 {
    Color32::from_rgb((h >> 16) as u8, (h >> 8) as u8, h as u8)
}

static PRESETS: &[Preset] = &[
    Preset {
        id: "nous",
        light: Some(Pal(
            0xffffff, 0x1f2328, 0xf6f8fa, 0xf6f6f6, 0x656d76, 0x0053fd, 0xffffff, 0xd0d7de,
            0xcf222e, 0xdae7fd, 0xf6f8fa,
        )),
        dark: Pal(
            0x0d1117, 0xe6edf3, 0x010409, 0x1a1e24, 0x7d8590, 0x4a84fe, 0x161616, 0x30363d,
            0xf85149, 0x07162c, 0x010409,
        ),
    },
    Preset {
        id: "github",
        light: Some(Pal(
            0xffffff, 0x1f2328, 0xf6f8fa, 0xf6f6f6, 0x656d76, 0x196d31, 0xffffff, 0xd0d7de,
            0xcf222e, 0xdbe7e2, 0xf6f8fa,
        )),
        dark: Pal(
            0x0d1117, 0xe6edf3, 0x010409, 0x1a1e24, 0x7d8590, 0x4f9e5e, 0xffffff, 0x30363d,
            0xf85149, 0x0f2018, 0x010409,
        ),
    },
    Preset {
        id: "catppuccin",
        light: Some(Pal(
            0xeff1f5, 0x4c4f69, 0xe6e9ef, 0xe8ebef, 0x4c4f69, 0x6d2ebf, 0xffffff, 0xacb0be,
            0xd20f39, 0xd7d3e9, 0xe6e9ef,
        )),
        dark: Pal(
            0x1e1e2e, 0xcdd6f4, 0x181825, 0x29293a, 0xcdd6f4, 0xcba6f7, 0xffffff, 0x585b70,
            0xf38ba8, 0x38324b, 0x181825,
        ),
    },
    Preset {
        id: "everforest",
        light: Some(Pal(
            0xfdf6e3, 0x5c6a72, 0xfdf6e3, 0xf7f0de, 0x939f91, 0x586b35, 0xffffff, 0xfdf6e3,
            0xf1706f, 0xe9e5ce, 0xfdf6e3,
        )),
        dark: Pal(
            0x2d353b, 0xd3c6aa, 0x2d353b, 0x373e42, 0x859289, 0xa7c080, 0xffffff, 0x2d353b,
            0xda6362, 0x434e47, 0x2d353b,
        ),
    },
    Preset {
        id: "solarized",
        light: Some(Pal(
            0xfdf6e3, 0x1f1f1f, 0xd3cbb7, 0xf4eddb, 0x9ca8a6, 0x675e34, 0xffffff, 0xddd6c1,
            0xe25563, 0xc6bea7, 0xeee8d5,
        )),
        dark: Pal(
            0x002b36, 0x839496, 0x002b36, 0x08313c, 0x586e75, 0x6ea1c4, 0xffffff, 0x234751,
            0xe35957, 0x144050, 0x001f26,
        ),
    },
    Preset {
        id: "midnight",
        light: None,
        dark: Pal(
            0x08081c, 0xddd6ff, 0x0d0d28, 0x13133a, 0x7c7ab0, 0xddd6ff, 0x08081c, 0x1e1e52,
            0xb03060, 0x14143a, 0x06061a,
        ),
    },
    Preset {
        id: "ember",
        light: None,
        dark: Pal(
            0x160800, 0xffd8b0, 0x1e0e04, 0x2a1408, 0xaa7a56, 0xffd8b0, 0x160800, 0x3a1c08,
            0xc43010, 0x2a1000, 0x100600,
        ),
    },
    Preset {
        id: "mono",
        light: None,
        dark: Pal(
            0x0e0e0e, 0xeaeaea, 0x141414, 0x1e1e1e, 0x808080, 0xeaeaea, 0x0e0e0e, 0x2a2a2a,
            0xa84040, 0x1a1a1a, 0x0a0a0a,
        ),
    },
    Preset {
        id: "cyberpunk",
        light: None,
        dark: Pal(
            0x000a00, 0x00ff41, 0x001200, 0x001a00, 0x1a8a30, 0x00ff41, 0x000a00, 0x003000,
            0xff003c, 0x001400, 0x000600,
        ),
    },
    Preset {
        id: "slate",
        light: None,
        dark: Pal(
            0x0d1117, 0xc9d1d9, 0x161b22, 0x21262d, 0x8b949e, 0xc9d1d9, 0x0d1117, 0x30363d,
            0xcf4848, 0x1e2a38, 0x090d13,
        ),
    },
];

#[derive(Clone, Copy, PartialEq)]
enum Sec {
    Connection,
    Notifications,
    Security,
    Look,
    Chat,
    Model,
    Providers,
    Voice,
    Memory,
    Delegation,
    Rules,
    Advanced,
    Gateway,
    About,
}

impl Sec {
    fn label(self) -> &'static str {
        match self {
            Sec::Connection => "Self-Hosted Instances",
            Sec::Notifications => "Notifications",
            Sec::Security => "Security",
            Sec::Look => "Look & Feel",
            Sec::Chat => "Chat",
            Sec::Model => "Model & provider",
            Sec::Providers => "Providers & keys",
            Sec::Voice => "Voice",
            Sec::Memory => "Memory & context",
            Sec::Delegation => "Delegation",
            Sec::Rules => "Rules router",
            Sec::Advanced => "Advanced",
            Sec::Gateway => "Gateway",
            Sec::About => "About",
        }
    }
}

/// One gateway config option shown as a row of choices. `key` = our id, `ckey` = the real `config.set` key,
/// `get` = the real `config.get` key. Words come from tui_gateway/methods_config_set.py.
struct Opt {
    key: &'static str,
    ckey: &'static str,
    get: &'static str,
    label: &'static str,
    choices: &'static [&'static str],
    /// Needs a live session id (config.get busy answers 4001 without one).
    session: bool,
}

const O_APPROVAL: Opt = Opt {
    key: "approval",
    ckey: "approvals.mode",
    get: "approval_mode",
    label: "Approvals",
    choices: &["manual", "smart", "off"],
    session: false,
};
const O_BUSY: Opt = Opt {
    key: "busy",
    ckey: "busy",
    get: "busy",
    label: "When busy, a new message will",
    choices: &["queue", "steer", "interrupt"],
    session: true,
};
const O_DETAILS: Opt = Opt {
    key: "details",
    ckey: "details_mode",
    get: "details_mode",
    label: "Tool details",
    choices: &["hidden", "collapsed", "expanded"],
    session: false,
};
const O_EFFORT: Opt = Opt {
    key: "effort",
    ckey: "reasoning",
    get: "reasoning",
    label: "Reasoning effort",
    choices: &["none", "minimal", "low", "medium", "high", "xhigh"],
    session: false,
};
const O_RSHOW: Opt = Opt {
    key: "rshow",
    ckey: "reasoning",
    get: "reasoning",
    label: "Reasoning display",
    choices: &["show", "hide", "full", "clamp"],
    session: false,
};
const O_INDICATOR: Opt = Opt {
    key: "indicator",
    ckey: "indicator",
    get: "indicator",
    label: "Status indicator",
    choices: &["ascii", "emoji", "kaomoji", "unicode"],
    session: false,
};
const O_THEME: Opt = Opt {
    key: "tuitheme",
    ckey: "theme",
    get: "theme",
    label: "Terminal UI theme",
    choices: &["auto", "light", "dark"],
    session: false,
};
const O_DAYBREAK: Opt = Opt {
    key: "daybreak",
    ckey: "daybreak",
    get: "daybreak",
    label: "Daybreak",
    choices: &["true", "false"],
    session: false,
};
const ALL_OPTS: [&Opt; 8] = [
    &O_APPROVAL,
    &O_BUSY,
    &O_DETAILS,
    &O_EFFORT,
    &O_INDICATOR,
    &O_THEME,
    &O_DAYBREAK,
    &O_RSHOW,
];
const VOICE_MODES: [&str; 6] = [
    "auto",
    "chained",
    "gpt-live",
    "grok-live",
    "gemini-live",
    "elevenlabs-live",
];

enum Kind {
    MemSave,
    DelSave,
    RuleSave,
    SafeSave,
    Cfg(&'static str),
    Set(&'static str, String),
    Status,
    Facts,
    Models,
    ModelSet(String),
    Full,
    Raw,
    Test,
    VoiceSet(String),
    FbSave,
    KeySave(String),
    Discard(String),
    OAuthList,
    OAuthStart(String),
    OAuthSubmit(String),
    OAuthPoll((String, String)),
}

/// Memory & context settings as the gateway keeps them: `memory.*`, `context.engine`, `compression.*`.
/// Defaults mirror hermes_cli/config_defaults.py so an absent key shows what the agent really uses.
#[derive(Clone, PartialEq, Debug)]
struct MemCfg {
    memory_enabled: bool,
    user_profile_enabled: bool,
    write_approval: bool,
    memory_char_limit: u32,
    user_char_limit: u32,
    nudge_interval: u32,
    provider: String,
    engine: String,
    comp_enabled: bool,
    threshold: f32,
    target_ratio: f32,
    protect_last_n: u32,
    tail_mode: String,
}

impl Default for MemCfg {
    fn default() -> Self {
        MemCfg {
            memory_enabled: true,
            user_profile_enabled: true,
            write_approval: false,
            memory_char_limit: 2200,
            user_char_limit: 1375,
            nudge_interval: 8,
            provider: String::new(),
            engine: "compressor".into(),
            comp_enabled: true,
            threshold: 0.50,
            target_ratio: 0.20,
            protect_last_n: 20,
            tail_mode: "lean".into(),
        }
    }
}

const TAIL_MODES: [&str; 2] = ["lean", "legacy"];

/// Reads the memory/context/compression keys out of `config.get full`'s `config`; missing or mistyped keys keep their default.
fn mem_from(cfg: &Value) -> MemCfg {
    let d = MemCfg::default();
    let (m, c, z) = (&cfg["memory"], &cfg["context"], &cfg["compression"]);
    let b = |v: &Value, d: bool| v.as_bool().unwrap_or(d);
    let n = |v: &Value, d: u32| v.as_u64().map_or(d, |x| x.min(u32::MAX as u64) as u32);
    let f = |v: &Value, d: f32| v.as_f64().map_or(d, |x| x as f32);
    let t = |v: &Value, d: &str| v.as_str().map_or(d.to_string(), str::to_string);
    MemCfg {
        memory_enabled: b(&m["memory_enabled"], d.memory_enabled),
        user_profile_enabled: b(&m["user_profile_enabled"], d.user_profile_enabled),
        write_approval: b(&m["write_approval"], d.write_approval),
        memory_char_limit: n(&m["memory_char_limit"], d.memory_char_limit),
        user_char_limit: n(&m["user_char_limit"], d.user_char_limit),
        nudge_interval: n(&m["nudge_interval"], d.nudge_interval),
        provider: t(&m["provider"], &d.provider),
        engine: t(&c["engine"], &d.engine),
        comp_enabled: b(&z["enabled"], d.comp_enabled),
        threshold: f(&z["threshold"], d.threshold),
        target_ratio: f(&z["target_ratio"], d.target_ratio),
        protect_last_n: n(&z["protect_last_n"], d.protect_last_n),
        tail_mode: t(&z["tail_mode"], &d.tail_mode),
    }
}

/// Body for `PUT /api/config` (deep-merged over config.yaml by the gateway, so only these keys change).
fn mem_body(m: &MemCfg) -> Value {
    let r = |x: f32| (f64::from(x) * 100.0).round() / 100.0;
    json!({"config": {
        "memory": {
            "memory_enabled": m.memory_enabled,
            "user_profile_enabled": m.user_profile_enabled,
            "write_approval": m.write_approval,
            "memory_char_limit": m.memory_char_limit,
            "user_char_limit": m.user_char_limit,
            "nudge_interval": m.nudge_interval,
            "provider": m.provider,
        },
        "context": {"engine": m.engine},
        "compression": {
            "enabled": m.comp_enabled,
            "threshold": r(m.threshold),
            "target_ratio": r(m.target_ratio),
            "protect_last_n": m.protect_last_n,
            "tail_mode": m.tail_mode,
        },
    }})
}

/// Safety settings as the gateway keeps them: `approvals.timeout`, `approvals.mcp_reload_confirm`,
/// `approvals.destructive_slash_confirm`, `command_allowlist`, `checkpoints.*` and `security.redact_*`.
/// Defaults mirror hermes_cli/config_defaults.py so an absent key shows what the agent really uses.
#[derive(Clone, PartialEq, Debug)]
struct SafeCfg {
    timeout: u32,
    mcp_reload_confirm: bool,
    destructive_confirm: bool,
    command_allowlist: Vec<String>,
    ckpt_enabled: bool,
    ckpt_max_snapshots: u32,
    ckpt_max_total_mb: u32,
    redact_secrets: bool,
    redact_phones: bool,
    allow_private_urls: bool,
}

impl Default for SafeCfg {
    fn default() -> Self {
        SafeCfg {
            timeout: 300,
            mcp_reload_confirm: true,
            destructive_confirm: true,
            command_allowlist: vec![],
            ckpt_enabled: false,
            ckpt_max_snapshots: 20,
            ckpt_max_total_mb: 500,
            redact_secrets: true,
            redact_phones: true,
            allow_private_urls: false,
        }
    }
}

/// Reads the safety keys out of `config.get full`'s `config`; missing or mistyped keys keep their default.
fn safe_from(cfg: &Value) -> SafeCfg {
    let d = SafeCfg::default();
    let (a, k, s) = (&cfg["approvals"], &cfg["checkpoints"], &cfg["security"]);
    let b = |v: &Value, d: bool| v.as_bool().unwrap_or(d);
    let n = |v: &Value, d: u32| v.as_u64().map_or(d, |x| x.min(u32::MAX as u64) as u32);
    SafeCfg {
        timeout: n(&a["timeout"], d.timeout),
        mcp_reload_confirm: b(&a["mcp_reload_confirm"], d.mcp_reload_confirm),
        destructive_confirm: b(&a["destructive_slash_confirm"], d.destructive_confirm),
        command_allowlist: cfg["command_allowlist"]
            .as_array()
            .map_or(d.command_allowlist, |l| {
                l.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            }),
        ckpt_enabled: b(&k["enabled"], d.ckpt_enabled),
        ckpt_max_snapshots: n(&k["max_snapshots"], d.ckpt_max_snapshots),
        ckpt_max_total_mb: n(&k["max_total_size_mb"], d.ckpt_max_total_mb),
        redact_secrets: b(&s["redact_secrets"], d.redact_secrets),
        redact_phones: b(&s["redact_phone_numbers"], d.redact_phones),
        allow_private_urls: b(&s["allow_private_urls"], d.allow_private_urls),
    }
}

/// Body for `PUT /api/config`; deep-merged by the gateway, so only these keys change (the allowlist is replaced whole).
fn safe_body(c: &SafeCfg) -> Value {
    json!({"config": {
        "approvals": {
            "timeout": c.timeout,
            "mcp_reload_confirm": c.mcp_reload_confirm,
            "destructive_slash_confirm": c.destructive_confirm,
        },
        "command_allowlist": c.command_allowlist,
        "checkpoints": {
            "enabled": c.ckpt_enabled,
            "max_snapshots": c.ckpt_max_snapshots,
            "max_total_size_mb": c.ckpt_max_total_mb,
        },
        "security": {
            "redact_secrets": c.redact_secrets,
            "redact_phone_numbers": c.redact_phones,
            "allow_private_urls": c.allow_private_urls,
        },
    }})
}

/// Rules router settings as the gateway keeps them: `rules.routing.enabled`,
/// `rules.routing.max_chars`, `rules.routing.top_k` and `rules.routing.model`.
/// Defaults mirror hermes_cli/rules_router.py (routing_config) so an absent key shows what the agent
/// really uses: full SOUL, nothing routed, 8192 chars, top-12 pool, no model pick.
#[derive(Clone, PartialEq, Debug)]
struct RulesCfg {
    enabled: bool,
    /// Hard char cap for the routed core+pool block (200..=200_000 in the router).
    max_chars: u32,
    /// Max pool rules routed per task (1..=100 in the router).
    top_k: u32,
    /// Ask the local LittleBit seat to pick the pool instead of keyword scoring.
    model: bool,
}

impl Default for RulesCfg {
    fn default() -> Self {
        RulesCfg {
            enabled: false,
            max_chars: 8192,
            top_k: 12,
            model: false,
        }
    }
}

/// Reads `rules.routing.*` out of `config.get full`'s `config`; missing or mistyped keys keep their default.
fn rules_from(cfg: &Value) -> RulesCfg {
    let d = RulesCfg::default();
    let r = &cfg["rules"]["routing"];
    let b = |v: &Value, d: bool| v.as_bool().unwrap_or(d);
    let n = |v: &Value, d: u32| v.as_u64().map_or(d, |x| x.min(u32::MAX as u64) as u32);
    RulesCfg {
        enabled: b(&r["enabled"], d.enabled),
        max_chars: n(&r["max_chars"], d.max_chars),
        top_k: n(&r["top_k"], d.top_k),
        model: b(&r["model"], d.model),
    }
}

/// Body for `PUT /api/config` (deep-merged over config.yaml, so only these keys change).
/// Same bounds the router clamps to: max_chars 200..=200_000, top_k 1..=100.
fn rules_body(r: &RulesCfg) -> Value {
    json!({"config": {"rules": {"routing": {
        "enabled": r.enabled,
        "max_chars": r.max_chars.clamp(200, 200_000),
        "top_k": r.top_k.clamp(1, 100),
        "model": r.model,
    }}}})
}

/// Adds one pattern to the allowlist; returns false for blank input or a pattern already present.
fn allow_add(list: &mut Vec<String>, pat: &str) -> bool {
    let p = pat.trim();
    if p.is_empty() || list.iter().any(|x| x == p) {
        return false;
    }
    list.push(p.to_string());
    true
}

/// Subagent delegation settings as the gateway keeps them: `delegation.*`.
/// Defaults mirror hermes_cli/config_defaults.py so an absent key shows what the agent really uses.
#[derive(Clone, PartialEq, Debug)]
struct DelCfg {
    model: String,
    provider: String,
    /// Per-child iteration cap; 0 = unlimited (`null` in config.yaml).
    max_iterations: u32,
    max_concurrent_children: u32,
    /// Inactivity cap per child in seconds; 0 = no cap.
    child_timeout_seconds: u32,
    /// Empty = inherit the parent's effort.
    reasoning_effort: String,
    max_spawn_depth: u32,
    orchestrator_enabled: bool,
}

impl Default for DelCfg {
    fn default() -> Self {
        DelCfg {
            model: String::new(),
            provider: String::new(),
            max_iterations: 0,
            max_concurrent_children: 10,
            child_timeout_seconds: 0,
            reasoning_effort: String::new(),
            max_spawn_depth: 1,
            orchestrator_enabled: true,
        }
    }
}

/// `delegation.reasoning_effort` words, weakest first; empty means inherit.
const DELEGATION_EFFORTS: [&str; 9] = [
    "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra", "inherit",
];

/// Reads `delegation.*` out of `config.get full`'s `config`; missing or mistyped keys keep their default.
fn del_from(cfg: &Value) -> DelCfg {
    let d = DelCfg::default();
    let c = &cfg["delegation"];
    let n = |v: &Value, d: u32| v.as_u64().map_or(d, |x| x.min(u32::MAX as u64) as u32);
    let t = |v: &Value| v.as_str().unwrap_or_default().trim().to_string();
    DelCfg {
        model: t(&c["model"]),
        provider: t(&c["provider"]),
        max_iterations: n(&c["max_iterations"], d.max_iterations),
        max_concurrent_children: n(&c["max_concurrent_children"], d.max_concurrent_children).max(1),
        child_timeout_seconds: n(&c["child_timeout_seconds"], d.child_timeout_seconds),
        reasoning_effort: t(&c["reasoning_effort"]).to_lowercase(),
        max_spawn_depth: n(&c["max_spawn_depth"], d.max_spawn_depth).max(1),
        orchestrator_enabled: c["orchestrator_enabled"]
            .as_bool()
            .unwrap_or(d.orchestrator_enabled),
    }
}

/// Body for `PUT /api/config` (deep-merged over config.yaml, so only these keys change). The gateway floors
/// a nonzero timeout at 30 s, so we do too; an unlimited iteration cap is written as `null` like the default.
fn del_body(d: &DelCfg) -> Value {
    let timeout = if d.child_timeout_seconds == 0 {
        0
    } else {
        d.child_timeout_seconds.max(30)
    };
    json!({"config": {"delegation": {
        "model": d.model.trim(),
        "provider": d.provider.trim(),
        "max_iterations": if d.max_iterations == 0 { Value::Null } else { json!(d.max_iterations) },
        "max_concurrent_children": d.max_concurrent_children.max(1),
        "child_timeout_seconds": timeout,
        "reasoning_effort": d.reasoning_effort,
        "max_spawn_depth": d.max_spawn_depth.max(1),
        "orchestrator_enabled": d.orchestrator_enabled,
    }}})
}

/// One entry of the fallback chain: `fallback_providers` in config.yaml, each
/// `{provider, model, base_url?}`. `legacy` marks the old single-pair `fallback_model`, which the
/// gateway still honors when `fallback_providers` is absent.
#[derive(Clone, Debug, PartialEq)]
struct FbEntry {
    provider: String,
    model: String,
    base_url: String,
    legacy: bool,
}

fn fb_entry(o: &Map<String, Value>, legacy: bool) -> Option<FbEntry> {
    let provider = o
        .get("provider")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let model = o.get("model").and_then(Value::as_str).unwrap_or("").trim();
    // An entry needs both halves; a partial or mistyped row is dropped rather than sent.
    if provider.is_empty() || model.is_empty() {
        return None;
    }
    Some(FbEntry {
        provider: provider.into(),
        model: model.into(),
        base_url: o
            .get("base_url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string(),
        legacy,
    })
}

/// Reads the live chain out of `config.get full`'s `config`; a mistyped key yields an empty chain,
/// never a panic. The legacy `fallback_model` pair is shown as one entry when the plural list is empty.
fn fallback_from(cfg: &Value) -> Vec<FbEntry> {
    let mut out: Vec<FbEntry> = cfg["fallback_providers"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_object().and_then(|o| fb_entry(o, false)))
                .collect()
        })
        .unwrap_or_default();
    if out.is_empty() {
        if let Some(o) = cfg["fallback_model"].as_object() {
            if let Some(e) = fb_entry(o, true) {
                out.push(e);
            }
        }
    }
    out
}

/// PUT /api/config body for the chain: the gateway deep-merges `fallback_providers`, so sending the
/// whole list replaces it without touching any other key. `base_url` is omitted when empty.
fn fallback_body(entries: &[FbEntry]) -> Value {
    let list: Vec<Value> = entries
        .iter()
        .map(|e| {
            let mut o = serde_json::Map::new();
            o.insert("provider".into(), json!(e.provider.trim()));
            o.insert("model".into(), json!(e.model.trim()));
            let u = e.base_url.trim();
            if !u.is_empty() {
                o.insert("base_url".into(), json!(u));
            }
            Value::Object(o)
        })
        .collect();
    json!({"config": {"fallback_providers": list}})
}

/// One OAuth provider row from GET /api/providers/oauth: `{id, name, status:{logged_in, account_email}}`.
#[derive(Clone, Debug, Default)]
struct OAuthRow {
    id: String,
    name: String,
    logged_in: bool,
    account: String,
}

fn oauth_rows(v: &Value) -> Vec<OAuthRow> {
    let empty: &[Value] = &[];
    let arr = v["providers"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_else(|| v.as_array().map(Vec::as_slice).unwrap_or(empty));
    arr.iter()
        .filter_map(|p| {
            let id = p.get("id").and_then(Value::as_str).unwrap_or("").trim();
            if id.is_empty() {
                return None;
            }
            let s = &p["status"];
            Some(OAuthRow {
                id: id.into(),
                name: p
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string(),
                logged_in: s.get("logged_in").and_then(Value::as_bool).unwrap_or(false),
                account: s
                    .get("account_email")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string(),
            })
        })
        .collect()
}

/// Start response of POST /api/providers/oauth/<id>/start: a device_code flow (user_code +
/// verification_url) or an external flow the user pastes a code for.
#[derive(Clone, Debug, Default)]
struct OAuthStart {
    session_id: String,
    flow: String,
    user_code: String,
    verify_url: String,
    interval: u64,
}

fn oauth_start_from(v: &Value) -> Option<OAuthStart> {
    let session_id = v.get("session_id").and_then(Value::as_str)?.trim();
    if session_id.is_empty() {
        return None;
    }
    Some(OAuthStart {
        interval: v
            .get("poll_interval")
            .and_then(Value::as_u64)
            .unwrap_or(3)
            .max(2),
        session_id: session_id.into(),
        flow: v
            .get("flow")
            .and_then(Value::as_str)
            .unwrap_or("device_code")
            .to_string(),
        user_code: v
            .get("user_code")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string(),
        verify_url: v
            .get("verification_url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string(),
    })
}

/// (status, detail) from a poll: status is pending, approved, denied, expired, error or cancelled.
fn oauth_poll_from(v: &Value) -> (String, String) {
    let status = v
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    let detail = v
        .get("error_message")
        .or_else(|| v.get("reason"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    (status, detail)
}

/// An open device-code flow: what to show and where to poll next.
#[derive(Clone)]
struct OAuthFlow {
    provider: String,
    session_id: String,
    poll_url: String,
    flow: String,
    user_code: String,
    verify_url: String,
    interval: u64,
    next: Instant,
    status: String,
    detail: String,
}

#[derive(Clone, Debug, Default)]
struct MoaSlot {
    provider: String,
    model: String,
    reasoning_effort: String,
}

fn moa_slot(v: &Value) -> MoaSlot {
    let t = |k: &str| {
        v.get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    MoaSlot {
        provider: t("provider"),
        model: t("model"),
        reasoning_effort: t("reasoning_effort"),
    }
}

/// `moa.presets.<name>` from `config.get full`, sorted by name so the page is stable.
fn moa_presets(cfg: &Value) -> Vec<(String, Value)> {
    let mut out: Vec<(String, Value)> = cfg["moa"]["presets"]
        .as_object()
        .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        .unwrap_or_default();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

#[derive(Default)]
pub(crate) struct State {
    del: DelCfg,
    del_loaded: bool,
    rules: RulesCfg,
    rules_loaded: bool,
    mem: MemCfg,
    mem_loaded: bool,
    safe: SafeCfg,
    safe_loaded: bool,
    allow_new: String,
    p: Prefs,
    loaded: bool,
    sec: Option<Sec>,
    pend: Vec<(Kind, Answer)>,
    cfg: HashMap<&'static str, String>,
    cfg_err: HashMap<&'static str, String>,
    gw: Option<Value>,
    facts: Option<Value>,
    models: Option<Value>,
    voice_mode: String,
    model_filter: String,
    confirm: Option<(String, String)>,
    confirm_off: bool,
    raw_key: String,
    raw_val: String,
    raw_out: String,
    note: String,
    /// Last `config.get full` body: fallback chain, MoA presets and safety keys are read from it.
    full: Option<Value>,
    /// Open device-code sign-in (provider, session, poll URL, next poll time).
    oauth: Option<OAuthFlow>,
    /// GET /api/providers/oauth snapshot (the signed-in list).
    oauth_list: Option<Value>,
    /// Slug whose API key field is open, and the key typed into it (never persisted).
    key_slug: String,
    key_draft: String,
    /// Fallback chain being edited, plus the three fields of the pending add.
    fb: Vec<FbEntry>,
    fb_add: [String; 3],
}

/// Pulls (base_url, token) out of scanned text. The official QR format is not documented anywhere I can read,
/// so accept the three shapes that make sense: URL with `token=`, bare URL, bare token.
fn parse_qr(t: &str) -> (Option<String>, Option<String>) {
    let t = t.trim();
    if let Some(i) = t.find("token=") {
        let tok: String = t[i + 6..]
            .chars()
            .take_while(|c| *c != '&' && *c != '#')
            .collect();
        let base = t[..i].trim_end_matches(['?', '#', '&']).to_string();
        let base = if base.starts_with("http") {
            Some(base)
        } else {
            None
        };
        return (base, if tok.is_empty() { None } else { Some(tok) });
    }
    if t.starts_with("http://") || t.starts_with("https://") {
        return (Some(t.trim_end_matches('/').to_string()), None);
    }
    if t.is_empty() || t.contains(char::is_whitespace) {
        return (None, None);
    }
    (None, Some(t.to_string()))
}

/// Value string for `config.set model` that changes the profile default (needs a live session id, see _set_model).
fn model_value(model: &str, slug: &str) -> String {
    format!("{model} --provider {slug} --global")
}

fn cap(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

fn open_link(ctx: &egui::Context, url: &str) {
    if !android::open_url(url) {
        ctx.open_url(egui::OpenUrl::new_tab(url));
    }
}

fn card<R>(ui: &mut egui::Ui, wide: bool, f: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let (fill, r) = if wide { (D_CARD, 14) } else { (CARD, 28) };
    egui::Frame::new()
        .fill(fill)
        .corner_radius(r)
        .inner_margin(egui::Margin::symmetric(14, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            f(ui)
        })
        .inner
}

/// Menu row: round letter badge, label, value, chevron. 60px tall on phone (touch), 44px on desktop.
fn menu_row(ui: &mut egui::Ui, wide: bool, label: &str, value: &str, last: bool) -> egui::Response {
    let h = if wide { 44.0 } else { 60.0 };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), h), Sense::click());
    let (muted, fg, line) = if wide {
        (D_SUB, D_FG, D_BORDER)
    } else {
        (
            MUTED,
            Color32::from_rgb(236, 236, 238),
            Color32::from_gray(48),
        )
    };
    let p = ui.painter_at(rect);
    if resp.is_pointer_button_down_on() {
        p.rect_filled(
            rect.shrink2(egui::vec2(0.0, 4.0)),
            12.0,
            Color32::from_white_alpha(10),
        );
    }
    let cy = rect.center().y;
    p.circle_filled(
        egui::pos2(rect.left() + 22.0, cy),
        15.0,
        if wide { D_BADGE } else { BUBBLE },
    );
    let initial = label.chars().next().unwrap_or(' ').to_string();
    p.text(
        egui::pos2(rect.left() + 22.0, cy),
        Align2::CENTER_CENTER,
        initial,
        FontId::new(16.0, bold()),
        if wide { D_HEAD } else { ACCENT },
    );
    p.text(
        egui::pos2(rect.left() + 50.0, cy),
        Align2::LEFT_CENTER,
        label,
        FontId::new(19.0, FontFamily::Proportional),
        fg,
    );
    let (cx, s) = (rect.right() - 12.0, Stroke::new(2.0, muted));
    p.line_segment([egui::pos2(cx - 4.0, cy - 6.0), egui::pos2(cx, cy)], s);
    p.line_segment([egui::pos2(cx, cy), egui::pos2(cx - 4.0, cy + 6.0)], s);
    if !value.is_empty() {
        p.text(
            egui::pos2(cx - 14.0, cy),
            Align2::RIGHT_CENTER,
            value,
            FontId::new(18.0, FontFamily::Proportional),
            muted,
        );
    }
    if !last {
        p.line_segment(
            [
                egui::pos2(rect.left() + 50.0, rect.bottom()),
                egui::pos2(rect.right(), rect.bottom()),
            ],
            Stroke::new(1.0, line),
        );
    }
    resp
}

fn chip(ui: &mut egui::Ui, wide: bool, text: &str, on: bool) -> egui::Response {
    ui.add(
        egui::Button::new(text)
            .selected(on)
            .min_size(egui::vec2(0.0, if wide { 28.0 } else { 44.0 })),
    )
}

impl HermesApp {
    pub(crate) fn prefs_open(&mut self) {
        self.prefs.sec = None;
        self.prefs.note.clear();
        self.prefs_fetch();
    }

    /// Loads the saved look from egui memory once.
    fn prefs_load(&mut self, ctx: &egui::Context) {
        if !self.prefs.loaded {
            self.prefs.loaded = true;
            if let Some(p) =
                ctx.data_mut(|d| d.get_persisted::<Prefs>(Id::NULL.with("hermes-prefs")))
            {
                self.prefs.p = p;
            }
        }
    }

    fn prefs_save(&self, ctx: &egui::Context) {
        ctx.data_mut(|d| d.insert_persisted(Id::NULL.with("hermes-prefs"), self.prefs.p.clone()));
    }

    /// Per-frame hook: re-applies the look only on the first frame and when the layout flips narrow/wide
    /// (the shell resets visuals then). Settings changes call `prefs_apply` directly.
    pub(crate) fn prefs_apply_look(&mut self, ctx: &egui::Context) {
        let id = Id::NULL.with("hermes-prefs-applied-wide");
        let last: Option<bool> = ctx.data(|d| d.get_temp(id));
        if last != Some(self.wide) {
            ctx.data_mut(|d| d.insert_temp(id, self.wide));
            self.prefs_apply(ctx);
        }
    }

    /// Applies preset, light/dark, accent, font size and density to egui. Call at boot and after the shell resets visuals.
    pub(crate) fn prefs_apply(&mut self, ctx: &egui::Context) {
        self.prefs_load(ctx);
        let p = self.prefs.p.clone();
        let mut v = if self.wide {
            desktop_visuals()
        } else {
            phone_visuals()
        };
        if let Some(pr) = PRESETS.iter().find(|x| x.id == p.preset) {
            let want_dark = match p.mode {
                Mode::Dark => true,
                Mode::Light => false,
                Mode::System => ctx.system_theme().is_none_or(|t| t == egui::Theme::Dark),
            };
            let (pal, dark) = match (&pr.light, want_dark) {
                (Some(l), false) => (l, false),
                _ => (&pr.dark, true),
            };
            v = if dark {
                egui::Visuals::dark()
            } else {
                egui::Visuals::light()
            };
            v.override_text_color = Some(c32(pal.1));
            v.panel_fill = c32(pal.0);
            v.window_fill = c32(pal.2);
            v.extreme_bg_color = c32(pal.10);
            v.window_stroke = Stroke::new(1.0, c32(pal.7));
            v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, c32(pal.7));
            v.widgets.inactive.bg_fill = c32(pal.2);
            v.widgets.inactive.weak_bg_fill = c32(pal.2);
            v.widgets.hovered.weak_bg_fill = c32(pal.3);
            v.selection.bg_fill = c32(pal.5).gamma_multiply(0.5);
            v.hyperlink_color = c32(pal.5);
            v.error_fg_color = c32(pal.8);
        }
        if let Some([r, g, b]) = p.accent {
            let a = Color32::from_rgb(r, g, b);
            v.selection.bg_fill = a.gamma_multiply(0.5);
            v.hyperlink_color = a;
        }
        ctx.set_visuals(v);
        // Base sizes are the ones install_theme in lib.rs sets (18/18/26/14/15).
        let k = p.font.clamp(0.8, 1.4);
        let sp = match p.density {
            Density::Compact => 6.0,
            Density::Comfortable => 10.0,
            Density::Spacious => 14.0,
        };
        ctx.global_style_mut(|s| {
            s.text_styles.insert(
                TextStyle::Body,
                FontId::new(18.0 * k, FontFamily::Proportional),
            );
            s.text_styles.insert(
                TextStyle::Button,
                FontId::new(18.0 * k, FontFamily::Proportional),
            );
            s.text_styles
                .insert(TextStyle::Heading, FontId::new(26.0 * k, bold()));
            s.text_styles.insert(
                TextStyle::Small,
                FontId::new(14.0 * k, FontFamily::Proportional),
            );
            s.text_styles.insert(
                TextStyle::Monospace,
                FontId::new(15.0 * k, FontFamily::Monospace),
            );
            s.spacing.item_spacing = egui::vec2(sp, sp);
        });
    }

    /// Starts every read-only request the pages need. Needs a connection; otherwise only the Connection page works.
    fn prefs_fetch(&mut self) {
        let Some(c) = self.client.clone() else { return };
        self.prefs.pend.clear();
        for o in ALL_OPTS {
            if o.key == "rshow" {
                continue;
            }
            let mut p = json!({"key": o.get});
            if o.session {
                match &self.util_sid {
                    Some(s) => p["session_id"] = json!(s),
                    None => continue,
                }
            }
            self.prefs
                .pend
                .push((Kind::Cfg(o.key), c.call("config.get", p)));
        }
        self.prefs
            .pend
            .push((Kind::Facts, c.call("machine.facts", json!({}))));
        self.prefs
            .pend
            .push((Kind::Models, c.call("model.options", json!({}))));
        self.prefs
            .pend
            .push((Kind::Full, c.call("config.get", json!({"key": "full"}))));
        self.prefs
            .pend
            .push((Kind::Status, self.rest("GET", "/api/status".into(), None)));
    }

    fn prefs_set(&mut self, o: &'static Opt, val: &str) {
        let Some(c) = self.client.clone() else {
            self.status = "Failed: not connected".into();
            return;
        };
        let mut p = json!({"key": o.ckey, "value": val});
        if o.session {
            if let Some(s) = &self.util_sid {
                p["session_id"] = json!(s);
            }
        }
        self.prefs
            .pend
            .push((Kind::Set(o.key, val.to_string()), c.call("config.set", p)));
    }

    fn prefs_poll(&mut self) {
        use std::sync::mpsc::TryRecvError;
        let mut done = vec![];
        for (k, rx) in std::mem::take(&mut self.prefs.pend) {
            match rx.try_recv() {
                Ok(r) => done.push((k, r)),
                Err(TryRecvError::Empty) => self.prefs.pend.push((k, rx)),
                Err(_) => self.status = "Failed: the request was dropped".into(),
            }
        }
        for (k, r) in done {
            match (k, r) {
                (Kind::Cfg(key), Ok(v)) => {
                    self.prefs.cfg.insert(key, text_of(&v["value"]));
                    if key == "effort" {
                        self.prefs.cfg.insert("rshow", text_of(&v["display"]));
                    }
                    self.prefs.cfg_err.remove(key);
                }
                (Kind::Cfg(key), Err(e)) => {
                    self.prefs.cfg_err.insert(key, e);
                }
                (Kind::Set(key, val), Ok(v)) => {
                    let shown = if v["value"].is_null() {
                        val
                    } else {
                        text_of(&v["value"])
                    };
                    self.prefs.cfg.insert(key, shown.clone());
                    self.status = format!("Saved {key} = {shown}");
                }
                (Kind::Set(key, _), Err(e)) => self.status = format!("Failed: {key}: {e}"),
                (Kind::Status, Ok(v)) => self.prefs.gw = Some(v),
                (Kind::Status, Err(e)) => self.prefs.note = format!("Failed: gateway status: {e}"),
                (Kind::Facts, Ok(v)) => self.prefs.facts = Some(v),
                (Kind::Models, Ok(v)) => self.prefs.models = Some(v),
                (Kind::Facts | Kind::Models, Err(e)) => self.prefs.note = format!("Failed: {e}"),
                (Kind::MemSave, Ok(_)) => self.status = "Saved memory & context settings".into(),
                (Kind::MemSave, Err(e)) => self.status = format!("Failed: memory & context: {e}"),
                (Kind::DelSave, Ok(_)) => self.status = "Saved delegation settings".into(),
                (Kind::DelSave, Err(e)) => {
                    self.status = format!("Failed: delegation settings: {e}")
                }
                (Kind::RuleSave, Ok(_)) => self.status = "Saved rules router settings".into(),
                (Kind::RuleSave, Err(e)) => {
                    self.status = format!("Failed: rules router settings: {e}")
                }
                (Kind::SafeSave, Ok(_)) => self.status = "Saved safety settings".into(),
                (Kind::SafeSave, Err(e)) => self.status = format!("Failed: safety settings: {e}"),
                (Kind::Full, Ok(v)) => {
                    self.prefs.full = Some(v["config"].clone());
                    self.prefs.del = del_from(&v["config"]);
                    self.prefs.del_loaded = true;
                    self.prefs.mem = mem_from(&v["config"]);
                    self.prefs.mem_loaded = true;
                    self.prefs.safe = safe_from(&v["config"]);
                    self.prefs.safe_loaded = true;
                    self.prefs.fb = fallback_from(&v["config"]);
                    self.prefs.rules = rules_from(&v["config"]);
                    self.prefs.rules_loaded = true;
                    let m = text_of(&v["config"]["voice"]["voice_chat_mode"]);
                    self.prefs.voice_mode = if m.is_empty() { "auto".into() } else { m };
                }
                (Kind::Full, Err(e)) => self.prefs.note = format!("Failed: config: {e}"),
                (Kind::VoiceSet(m), Ok(_)) => {
                    self.status = format!("Saved voice chat mode = {m}");
                    self.prefs.voice_mode = m;
                }
                (Kind::VoiceSet(_), Err(e)) => self.status = format!("Failed: voice mode: {e}"),
                (Kind::ModelSet(raw), Ok(v)) => {
                    if v["confirm_required"].as_bool() == Some(true) {
                        self.prefs.confirm = Some((raw, text_of(&v["confirm_message"])));
                    } else {
                        let m = text_of(&v["value"]);
                        self.status = format!("Default model set: {m}");
                        self.prefs.confirm = None;
                        self.prefs_fetch_models();
                    }
                }
                (Kind::ModelSet(_), Err(e)) => self.status = format!("Failed: {e}"),
                (Kind::Raw, Ok(v)) => {
                    self.prefs.raw_out = serde_json::to_string_pretty(&v).unwrap_or_default()
                }
                (Kind::Raw, Err(e)) => self.prefs.raw_out = format!("Failed: {e}"),
                (Kind::Test, Ok(v)) => {
                    self.prefs.note = format!(
                        "Gateway answered: version {}, gateway {}",
                        text_of(&v["version"]),
                        text_of(&v["gateway_state"])
                    )
                }
                (Kind::Test, Err(e)) => self.prefs.note = format!("Failed: {e}"),
                (Kind::FbSave, Ok(_)) => {
                    self.status = "Saved fallback chain".into();
                    self.prefs_fetch();
                }
                (Kind::FbSave, Err(e)) => self.status = format!("Failed: fallback chain: {e}"),
                (Kind::KeySave(slug), Ok(v)) => {
                    let auth = v["authenticated"].as_bool().unwrap_or(false);
                    self.status = if auth {
                        format!("Key saved for {slug}.")
                    } else {
                        format!("{slug} is still not signed in")
                    };
                    self.prefs_fetch_models();
                }
                (Kind::KeySave(slug), Err(e)) => self.status = format!("Failed: {slug}: {e}"),
                (Kind::Discard(slug), Ok(_)) => {
                    self.status = format!("Disconnected {slug}.");
                    self.prefs_fetch_models();
                }
                (Kind::Discard(slug), Err(e)) => {
                    self.status = format!("Failed: disconnect {slug}: {e}")
                }
                (Kind::OAuthList, Ok(v)) => self.prefs.oauth_list = Some(v),
                (Kind::OAuthList, Err(e)) => {
                    self.prefs.note = format!("Failed: OAuth providers: {e}")
                }
                (Kind::OAuthStart(id), Ok(v)) => match oauth_start_from(&v) {
                    Some(s) => {
                        let poll_url =
                            format!("/api/providers/oauth/{}/poll/{}?wait=25", id, s.session_id);
                        self.prefs.oauth = Some(OAuthFlow {
                            provider: id.clone(),
                            session_id: s.session_id.clone(),
                            poll_url,
                            user_code: s.user_code,
                            verify_url: s.verify_url,
                            flow: s.flow,
                            interval: s.interval,
                            next: Instant::now() + Duration::from_secs(s.interval),
                            status: "pending".into(),
                            detail: String::new(),
                        });
                        self.status = format!("Waiting for approval in the browser ({id}).");
                    }
                    None => self.status = "Failed: the gateway returned no OAuth session".into(),
                },
                (Kind::OAuthStart(_), Err(e)) => {
                    self.status = format!("Failed: OAuth sign-in: {e}")
                }
                (Kind::OAuthSubmit(id), Ok(v)) => {
                    let (st, det) = oauth_poll_from(&v);
                    if let Some(f) = self.prefs.oauth.as_mut() {
                        if f.provider == id {
                            f.status = st.clone();
                            f.detail = det.clone();
                        }
                    }
                    if !matches!(st.as_str(), "pending") {
                        self.finish_oauth(&id, &st, &det);
                    }
                }
                (Kind::OAuthSubmit(_), Err(e)) => self.status = format!("Failed: OAuth code: {e}"),
                (Kind::OAuthPoll((provider, session)), Ok(v)) => {
                    let (st, det) = oauth_poll_from(&v);
                    let pending = st == "pending";
                    if let Some(f) = self.prefs.oauth.as_mut() {
                        if f.provider == provider && f.session_id == session {
                            f.status = st.clone();
                            f.detail = det.clone();
                            if pending {
                                f.next = Instant::now() + Duration::from_secs(f.interval);
                            }
                        }
                    }
                    if !pending {
                        self.finish_oauth(&provider, &st, &det);
                    }
                }
                (Kind::OAuthPoll(_), Err(e)) => {
                    // A dead session (expired, revoked) must not poll forever.
                    self.prefs.oauth = None;
                    self.status = format!("Failed: OAuth poll: {e}");
                }
            }
        }
    }

    /// Close an OAuth flow that reached a terminal status: refresh the model list and the
    /// signed-in list so the next draw shows the real state.
    fn finish_oauth(&mut self, provider: &str, status: &str, detail: &str) {
        let label = if detail.is_empty() {
            status.to_string()
        } else {
            format!("{status}: {detail}")
        };
        self.status = format!("OAuth {provider}: {label}");
        self.prefs.oauth = None;
        self.prefs_fetch_models();
        let rx = self.rest("GET", "/api/providers/oauth".into(), None);
        self.prefs.pend.push((Kind::OAuthList, rx));
    }

    /// Providers & keys page: API-key accounts, OAuth sign-ins, the fallback chain and MoA presets.
    /// Keys go to the gateway (`model.save_key`) and are never kept on the device; OAuth uses the
    /// gateway's device-code routes; the chain is read/written through config.get and PUT /api/config.
    fn prefs_providers(&mut self, ui: &mut egui::Ui) {
        let (wide, muted) = (self.wide, self.prefs_muted());
        let h = if wide { 28.0 } else { 44.0 };
        self.prefs_accounts(ui, wide, muted, h);
        self.prefs_fallback(ui, wide, muted, h);
        self.prefs_moa(ui, wide, muted, h);
    }

    /// Accounts card: every `model.options` provider with its auth state, a key entry per provider,
    /// and the gateway's OAuth sign-ins with device-code start/poll/submit and disconnect.
    fn prefs_accounts(&mut self, ui: &mut egui::Ui, wide: bool, muted: Color32, h: f32) {
        // Poll an open flow once its interval has elapsed; the poll result lands in prefs_poll.
        let due = self
            .prefs
            .oauth
            .as_ref()
            .map(|f| f.status == "pending" && Instant::now() >= f.next)
            .unwrap_or(false);
        if due {
            if let Some(f) = self.prefs.oauth.as_ref() {
                let url = f.poll_url.clone();
                let rx = self.rest("GET", url, None);
                let key = (f.provider.clone(), f.session_id.clone());
                self.prefs.pend.push((Kind::OAuthPoll(key), rx));
                if let Some(f) = self.prefs.oauth.as_mut() {
                    f.next = Instant::now() + Duration::from_secs(f.interval);
                }
            }
        }
        let mut refresh = false;
        let mut save_key: Option<(String, String)> = None;
        let mut disconnect: Option<String> = None;
        let mut oauth_start: Option<String> = None;
        let mut oauth_submit: Option<(String, String)> = None;
        card(ui, wide, |ui| {
            if self.prefs_need_conn(ui) {
                return;
            }
            ui.label(
                RichText::new("Provider accounts & OAuth")
                    .color(muted)
                    .size(15.0),
            );
            ui.horizontal(|ui| {
                if ui
                    .add(egui::Button::new("Refresh").min_size(egui::vec2(0.0, h)))
                    .clicked()
                {
                    refresh = true;
                }
                if ui
                    .add(egui::Button::new("Check API keys").min_size(egui::vec2(0.0, h)))
                    .clicked()
                {
                    self.prefs_fetch_models();
                }
            });
            // API-key accounts from model.options: slug, auth state, key entry, save, disconnect.
            if let Some(m) = self.prefs.models.clone() {
                let ok = Color32::from_rgb(90, 220, 130);
                for p in m["providers"].as_array().into_iter().flatten() {
                    let slug = text_of(&p["slug"]);
                    if slug.is_empty() {
                        continue;
                    }
                    let auth = p["authenticated"].as_bool() == Some(true);
                    let editing = self.prefs.key_slug == slug;
                    let mut draft = self.prefs.key_draft.clone();
                    ui.add_space(3.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(if auth { "●" } else { "○" }).color(if auth {
                            ok
                        } else {
                            muted
                        }));
                        ui.label(RichText::new(slug.clone()).monospace().size(14.0));
                        ui.label(
                            RichText::new(if auth { "signed in" } else { "no key" })
                                .color(muted)
                                .size(13.0),
                        );
                        if auth && ui.button("Disconnect").clicked() {
                            disconnect = Some(slug.clone());
                        }
                        if !auth && !editing && ui.button("Add key").clicked() {
                            self.prefs.key_slug = slug.clone();
                            self.prefs.key_draft.clear();
                        }
                    });
                    if editing {
                        ui.add(
                            egui::TextEdit::singleline(&mut draft)
                                .hint_text(format!(
                                    "API key for {slug} — sent to the gateway, never kept here"
                                ))
                                .password(true)
                                .desired_width(f32::INFINITY),
                        );
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    !draft.trim().is_empty(),
                                    egui::Button::new("Save key").min_size(egui::vec2(0.0, h)),
                                )
                                .clicked()
                            {
                                save_key = Some((slug.clone(), draft.trim().to_string()));
                                self.prefs.key_slug.clear();
                                self.prefs.key_draft.clear();
                            }
                            if ui.button("Cancel").clicked() {
                                self.prefs.key_slug.clear();
                                self.prefs.key_draft.clear();
                            }
                        });
                    }
                }
            }
            // OAuth sign-ins from GET /api/providers/oauth (device_code and external flows).
            ui.add_space(6.0);
            ui.label(RichText::new("OAuth sign-ins").color(muted).size(15.0));
            let rows: Vec<OAuthRow> = self
                .prefs
                .oauth_list
                .as_ref()
                .map(oauth_rows)
                .unwrap_or_default();
            if rows.is_empty() {
                ui.label(
                    RichText::new("Not loaded — press Refresh.")
                        .color(muted)
                        .size(13.0),
                );
            }
            for r in &rows {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&r.name).size(14.0));
                    ui.label(
                        RichText::new(if r.logged_in {
                            format!("signed in {}", r.account)
                        } else {
                            "signed out".to_string()
                        })
                        .color(muted)
                        .size(13.0),
                    );
                    if r.logged_in {
                        if ui.button("Disconnect").clicked() {
                            disconnect = Some(r.id.clone());
                        }
                    } else if ui.button("Sign in").clicked() {
                        oauth_start = Some(r.id.clone());
                    }
                });
            }
            // The open flow: code to type, URL to open, then the gateway is polled.
            if let Some(f) = self.prefs.oauth.clone() {
                ui.add_space(4.0);
                ui.group(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "Signing in to {} — {}",
                            f.provider,
                            if f.status == "pending" { "waiting for approval" } else { f.status.as_str() }
                        ))
                        .size(14.0),
                    );
                    if !f.user_code.is_empty() {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Code").monospace());
                            ui.label(RichText::new(&f.user_code).monospace().size(18.0));
                        });
                    }
                    if !f.verify_url.is_empty()
                        && ui.button("Open verification page").clicked()
                    {
                        open_link(ui.ctx(), &f.verify_url);
                    }
                    if f.flow == "external" {
                        let mut code = String::new();
                        ui.horizontal(|ui| {
                            ui.label("Paste code");
                            ui.add(
                                egui::TextEdit::singleline(&mut code)
                                    .desired_width(200.0),
                            );
                            if ui
                                .add_enabled(
                                    !code.trim().is_empty(),
                                    egui::Button::new("Submit").min_size(egui::vec2(0.0, h)),
                                )
                                .clicked()
                            {
                                oauth_submit = Some((f.provider.clone(), code.trim().to_string()));
                            }
                        });
                    }
                    ui.label(
                        RichText::new("Approve it in the browser; this page polls the gateway until it closes.")
                            .color(muted)
                            .size(12.0),
                    );
                    if !f.detail.is_empty() {
                        ui.label(RichText::new(&f.detail).color(Color32::LIGHT_RED).size(13.0));
                    }
                });
            }
            self.status_line(ui);
        });
        if refresh {
            self.prefs_fetch_models();
            let rx = self.rest("GET", "/api/providers/oauth".into(), None);
            self.prefs.pend.push((Kind::OAuthList, rx));
        }
        if let Some((slug, key)) = save_key {
            let Some(c) = self.client.clone() else {
                self.status = "Failed: not connected".into();
                return;
            };
            self.status = format!("Saving key for {slug}…");
            self.prefs.pend.push((
                Kind::KeySave(slug.clone()),
                c.call("model.save_key", json!({"slug": slug, "api_key": key})),
            ));
        }
        if let Some(slug) = disconnect {
            let Some(c) = self.client.clone() else {
                self.status = "Failed: not connected".into();
                return;
            };
            self.prefs.pend.push((
                Kind::Discard(slug.clone()),
                c.call("model.disconnect", json!({"slug": slug})),
            ));
        }
        if let Some(id) = oauth_start {
            let rx = self.rest(
                "POST",
                format!("/api/providers/oauth/{}/start", id),
                Some(json!({})),
            );
            self.prefs.pend.push((Kind::OAuthStart(id), rx));
        }
        if let Some((id, code)) = oauth_submit {
            let session = self
                .prefs
                .oauth
                .as_ref()
                .map(|f| f.session_id.clone())
                .unwrap_or_default();
            let rx = self.rest(
                "POST",
                format!("/api/providers/oauth/{}/submit", id),
                Some(json!({"session_id": session, "code": code})),
            );
            self.prefs.pend.push((Kind::OAuthSubmit(id), rx));
        }
    }

    /// Fallback card: the `fallback_providers` chain (or the legacy `fallback_model` pair), with
    /// add/remove/clear, saved with one PUT /api/config that replaces only that key.
    fn prefs_fallback(&mut self, ui: &mut egui::Ui, wide: bool, muted: Color32, h: f32) {
        let mut save = false;
        let mut reload = false;
        let mut remove: Option<usize> = None;
        let mut add = false;
        card(ui, wide, |ui| {
            if self.prefs_need_conn(ui) {
                return;
            }
            ui.label(
                RichText::new("Fallback providers (fallback_providers)")
                    .color(muted)
                    .size(15.0),
            );
            ui.add(
                egui::Label::new(
                    RichText::new("Tried in order when the primary model fails; the primary is restored each turn. An empty list means no fallback.")
                        .color(muted)
                        .size(13.0),
                )
                .wrap(),
            );
            if self.prefs.fb.is_empty() {
                ui.label(
                    RichText::new("No fallback configured.")
                        .color(muted)
                        .size(14.0),
                );
            }
            for (i, e) in self.prefs.fb.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{}.", i + 1)).monospace().size(14.0));
                    ui.label(
                        RichText::new(format!("{} / {}", e.provider, e.model))
                            .monospace()
                            .size(14.0),
                    );
                    if !e.base_url.is_empty() {
                        ui.label(RichText::new("custom endpoint").color(muted).size(12.0));
                    }
                    if e.legacy {
                        ui.label(
                            RichText::new("legacy fallback_model")
                                .color(Color32::from_rgb(255, 190, 90))
                                .size(12.0),
                        );
                    }
                    if ui.button("Remove").clicked() {
                        remove = Some(i);
                    }
                });
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("Provider");
                ui.add(
                    egui::TextEdit::singleline(&mut self.prefs.fb_add[0])
                        .hint_text("openrouter")
                        .desired_width(150.0),
                );
                ui.label("Model");
                ui.add(
                    egui::TextEdit::singleline(&mut self.prefs.fb_add[1])
                        .hint_text("anthropic/claude-sonnet-4")
                        .desired_width(210.0),
                );
                ui.label("Base URL (optional)");
                ui.add(
                    egui::TextEdit::singleline(&mut self.prefs.fb_add[2])
                        .hint_text("https://…")
                        .desired_width(190.0),
                );
            });
            ui.horizontal(|ui| {
                let ok = !self.prefs.fb_add[0].trim().is_empty()
                    && !self.prefs.fb_add[1].trim().is_empty();
                if ui
                    .add_enabled(ok, egui::Button::new("Add").min_size(egui::vec2(0.0, h)))
                    .clicked()
                {
                    add = true;
                }
                if ui
                    .add_enabled(
                        !self.prefs.fb.is_empty(),
                        egui::Button::new("Clear").min_size(egui::vec2(0.0, h)),
                    )
                    .clicked()
                {
                    self.prefs.fb.clear();
                }
                if ui
                    .add(egui::Button::new("Save").min_size(egui::vec2(0.0, h)))
                    .clicked()
                {
                    save = true;
                }
                if ui
                    .add(egui::Button::new("Reload").min_size(egui::vec2(0.0, h)))
                    .clicked()
                {
                    reload = true;
                }
            });
            self.status_line(ui);
        });
        if add {
            self.prefs.fb.push(FbEntry {
                provider: self.prefs.fb_add[0].trim().to_string(),
                model: self.prefs.fb_add[1].trim().to_string(),
                base_url: self.prefs.fb_add[2].trim().to_string(),
                legacy: false,
            });
            self.prefs.fb_add = [String::new(), String::new(), String::new()];
        }
        if let Some(i) = remove {
            self.prefs.fb.remove(i);
        }
        if save {
            let rx = self.rest(
                "PUT",
                "/api/config".into(),
                Some(fallback_body(&self.prefs.fb)),
            );
            self.prefs.pend.push((Kind::FbSave, rx));
        }
        if reload {
            self.prefs_fetch();
        }
    }

    /// MoA card: the presets in `moa.presets` and their aggregator/references, with "Use as
    /// default" selecting the preset through the same model path as the Model & provider page.
    fn prefs_moa(&mut self, ui: &mut egui::Ui, wide: bool, muted: Color32, h: f32) {
        let mut use_preset: Option<String> = None;
        card(ui, wide, |ui| {
            if self.prefs_need_conn(ui) {
                return;
            }
            ui.label(RichText::new("Mixture of Agents").color(muted).size(15.0));
            let presets: Vec<(String, Value)> = self
                .prefs
                .full
                .as_ref()
                .map(moa_presets)
                .unwrap_or_default();
            if presets.is_empty() {
                ui.label(
                    RichText::new("No presets yet — add a moa.presets block in config.yaml.")
                        .color(muted)
                        .size(14.0),
                );
            }
            for (name, p) in &presets {
                let agg = moa_slot(&p["aggregator"]);
                let refs = p["reference_models"]
                    .as_array()
                    .map(|a| a.len())
                    .unwrap_or(0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(name).monospace().size(14.0));
                    ui.label(
                        RichText::new(format!(
                            "aggregator {} / {}{}",
                            agg.provider,
                            agg.model,
                            if agg.reasoning_effort.is_empty() {
                                String::new()
                            } else {
                                format!(" · {}", agg.reasoning_effort)
                            }
                        ))
                        .color(muted)
                        .size(13.0),
                    );
                    ui.label(
                        RichText::new(format!("{refs} references"))
                            .color(muted)
                            .size(13.0),
                    );
                    if ui.button("Use as default").clicked() {
                        use_preset = Some(name.clone());
                    }
                });
            }
            ui.add(
                egui::Label::new(
                    RichText::new("Selecting a preset makes --provider moa the default; /moa runs the default preset for one prompt. Custom endpoints and keys live under providers: and show in Model & provider as custom:<name>.")
                        .color(muted)
                        .size(12.0),
                )
                .wrap(),
            );
            self.status_line(ui);
        });
        if let Some(name) = use_preset {
            self.prefs_set_model(&model_value(&name, "moa"), false);
        }
        let _ = h;
    }

    fn prefs_fetch_models(&mut self) {
        if let Some(c) = self.client.clone() {
            self.prefs
                .pend
                .push((Kind::Models, c.call("model.options", json!({}))));
            self.model_rx = Some(c.call("model.options", json!({})));
        }
    }

    fn prefs_menu_value(&self, s: Sec) -> String {
        match s {
            Sec::Connection => match self.conn {
                Conn::On => "Connected".into(),
                Conn::Connecting => "Connecting".into(),
                Conn::Off => "Off".into(),
            },
            Sec::Security => self
                .prefs
                .cfg
                .get("approval")
                .map(|s| cap(s))
                .unwrap_or_default(),
            Sec::Look => match (self.prefs.p.preset.as_str(), self.prefs.p.mode) {
                ("", _) => "Default".into(),
                (_, Mode::System) => "System".into(),
                (_, Mode::Light) => "Light".into(),
                (_, Mode::Dark) => "Dark".into(),
            },
            Sec::Chat => self
                .prefs
                .cfg
                .get("effort")
                .map(|s| cap(s))
                .unwrap_or_default(),
            Sec::Model => self
                .prefs
                .models
                .as_ref()
                .map(|m| text_of(&m["provider"]))
                .unwrap_or_default(),
            Sec::Voice => self.prefs.voice_mode.clone(),
            Sec::Memory if self.prefs.mem_loaded => if self.prefs.mem.memory_enabled {
                "On"
            } else {
                "Off"
            }
            .into(),
            Sec::Delegation if self.prefs.del_loaded => {
                let d = &self.prefs.del;
                if d.model.is_empty() {
                    "Inherit".into()
                } else {
                    d.model.clone()
                }
            }
            Sec::Rules if self.prefs.rules_loaded => {
                if self.prefs.rules.enabled {
                    "On".into()
                } else {
                    "Off".into()
                }
            }
            Sec::Providers => self
                .prefs
                .models
                .as_ref()
                .and_then(|m| m["providers"].as_array())
                .map(|a| {
                    let n = a
                        .iter()
                        .filter(|p| p["authenticated"].as_bool() == Some(true))
                        .count();
                    if n > 0 {
                        format!("{n} signed in")
                    } else {
                        "No provider signed in".to_string()
                    }
                })
                .unwrap_or_default(),
            Sec::Gateway => self
                .prefs
                .gw
                .as_ref()
                .map(|g| text_of(&g["gateway_state"]))
                .unwrap_or_default(),
            Sec::About => format!("v{}", env!("CARGO_PKG_VERSION")),
            _ => String::new(),
        }
    }

    pub(crate) fn prefs_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.prefs_load(ctx);
        self.prefs_poll();
        if self.conn == Conn::On
            && self.prefs.gw.is_none()
            && self.prefs.pend.is_empty()
            && self.prefs.cfg.is_empty()
        {
            self.prefs_fetch();
        }
        if self.wide {
            if self.header(ui, "Settings") {
                return;
            }
            let sec = self.prefs.sec.unwrap_or(Sec::Connection);
            let mut pick = None;
            // allocate_ui inherits horizontal_top's left-to-right layout, which laid every nav row side by side
            // (only the first stayed visible); a top-down layout at the page height stacks them.
            let page_h = ui.available_height();
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(240.0, page_h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("prefs-nav")
                            .show(ui, |ui| {
                                for s in [
                                    Sec::Connection,
                                    Sec::Model,
                                    Sec::Providers,
                                    Sec::Look,
                                    Sec::Chat,
                                    Sec::Voice,
                                    Sec::Memory,
                                    Sec::Delegation,
                                    Sec::Rules,
                                    Sec::Notifications,
                                    Sec::Security,
                                    Sec::Gateway,
                                    Sec::Advanced,
                                    Sec::About,
                                ] {
                                    if nav_row(ui, s.label(), s == sec).clicked() {
                                        pick = Some(s);
                                    }
                                }
                                ui.separator();
                                if nav_row(ui, "Documentation", false).clicked() {
                                    open_link(ctx, "https://hermes-agent.nousresearch.com/docs");
                                }
                                if nav_row(ui, "Contact (Discord)", false).clicked() {
                                    open_link(ctx, "https://discord.gg/NousResearch");
                                }
                            });
                    },
                );
                ui.vertical(|ui| {
                    ui.heading(sec.label());
                    self.status_line(ui);
                    egui::ScrollArea::vertical()
                        .id_salt("prefs-body")
                        .auto_shrink(false)
                        .show(ui, |ui| self.prefs_body(ui, ctx, sec));
                });
            });
            if let Some(s) = pick {
                self.prefs.sec = Some(s);
            }
            return;
        }
        match self.prefs.sec {
            None => self.prefs_menu(ui, ctx),
            Some(sec) => {
                let mut back = false;
                ui.horizontal(|ui| {
                    back = round_btn(ui, Icon::Back).clicked();
                    ui.heading(sec.label());
                });
                if back {
                    self.prefs.sec = None;
                    return;
                }
                self.status_line(ui);
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| self.prefs_body(ui, ctx, sec));
            }
        }
    }

    /// Phone landing page: same grouping as the official app (Agents / Self-Hosted, Notifications / Security,
    /// Look & Feel / Chat, Advanced, Contact / Documentation), plus the rows this app has extra.
    fn prefs_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.header(ui, "Settings") {
            return;
        }
        let mut go = None;
        let mut agents = false;
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                // Portal banner: the official one opens the Nous Portal.
                let (rect, r) =
                    ui.allocate_exact_size(egui::vec2(ui.available_width(), 64.0), Sense::click());
                ui.painter().rect(
                    rect,
                    32.0,
                    Color32::from_rgb(10, 22, 70),
                    Stroke::new(2.0, Color32::from_rgb(150, 170, 255)),
                    egui::StrokeKind::Inside,
                );
                ui.painter().text(
                    rect.left_center() + egui::vec2(24.0, 0.0),
                    Align2::LEFT_CENTER,
                    "NOUS PORTAL",
                    FontId::new(20.0, bold()),
                    Color32::from_rgb(200, 210, 255),
                );
                ui.painter().text(
                    rect.right_center() - egui::vec2(24.0, 0.0),
                    Align2::RIGHT_CENTER,
                    "PAY AS YOU GO  ›",
                    FontId::new(14.0, FontFamily::Proportional),
                    Color32::WHITE,
                );
                if r.clicked() {
                    open_link(ctx, "https://portal.nousresearch.com");
                }
                ui.add_space(6.0);
                card(ui, false, |ui| {
                    agents = menu_row(ui, false, "Agents", &self.profiles.len().to_string(), false)
                        .clicked();
                    if menu_row(
                        ui,
                        false,
                        Sec::Connection.label(),
                        &self.prefs_menu_value(Sec::Connection),
                        true,
                    )
                    .clicked()
                    {
                        go = Some(Sec::Connection);
                    }
                });
                for group in [
                    vec![Sec::Notifications, Sec::Security],
                    vec![
                        Sec::Look,
                        Sec::Chat,
                        Sec::Model,
                        Sec::Providers,
                        Sec::Voice,
                        Sec::Memory,
                        Sec::Delegation,
                        Sec::Rules,
                    ],
                    vec![Sec::Advanced, Sec::Gateway],
                ] {
                    card(ui, false, |ui| {
                        let n = group.len();
                        for (i, s) in group.into_iter().enumerate() {
                            if menu_row(ui, false, s.label(), &self.prefs_menu_value(s), i + 1 == n)
                                .clicked()
                            {
                                go = Some(s);
                            }
                        }
                    });
                }
                card(ui, false, |ui| {
                    if menu_row(ui, false, "Contact", "Discord", false).clicked() {
                        open_link(ctx, "https://discord.gg/NousResearch");
                    }
                    if menu_row(ui, false, "Documentation", "", false).clicked() {
                        open_link(ctx, "https://hermes-agent.nousresearch.com/docs");
                    }
                    if menu_row(ui, false, "About", &self.prefs_menu_value(Sec::About), true)
                        .clicked()
                    {
                        go = Some(Sec::About);
                    }
                });
                ui.add_space(24.0);
            });
        if agents {
            self.open_screen(Screen::Agents);
        }
        if go.is_some() {
            self.prefs.sec = go;
        }
    }

    fn prefs_muted(&self) -> Color32 {
        if self.wide {
            D_SUB
        } else {
            MUTED
        }
    }

    fn prefs_need_conn(&self, ui: &mut egui::Ui) -> bool {
        if self.conn == Conn::On {
            return false;
        }
        ui.label(
            RichText::new("Not connected. Connect under Self-Hosted Instances first.")
                .color(self.prefs_muted()),
        );
        true
    }

    fn prefs_opt(&mut self, ui: &mut egui::Ui, o: &'static Opt) {
        let muted = self.prefs_muted();
        ui.label(RichText::new(o.label).color(muted).size(15.0));
        let cur = self.prefs.cfg.get(o.key).cloned();
        let wide = self.wide;
        let mut pick = None;
        ui.horizontal_wrapped(|ui| {
            for ch in o.choices {
                if chip(ui, wide, ch, cur.as_deref() == Some(*ch)).clicked() {
                    pick = Some(*ch);
                }
            }
        });
        if cur.is_none() && o.key != "rshow" {
            let why = if let Some(e) = self.prefs.cfg_err.get(o.key) {
                format!("Failed: {e}")
            } else if o.session && self.util_sid.is_none() {
                "Needs an open chat session to read.".to_string()
            } else {
                "Loading…".to_string()
            };
            ui.label(RichText::new(why).color(muted).size(14.0));
        }
        if let Some(v) = pick {
            if o.key == "approval" && v == "off" && !self.prefs.confirm_off {
                self.prefs.confirm_off = true;
            } else {
                self.prefs.confirm_off = false;
                self.prefs_set(o, v);
            }
        }
        if o.key == "approval" && self.prefs.confirm_off {
            ui.label(
                RichText::new(
                    "Off lets the agent run tools without asking you. Tap Off again to confirm.",
                )
                .color(Color32::LIGHT_RED)
                .size(15.0),
            );
        }
    }

    /// Delegation page: `delegation.*` (subagent model, provider, iterations, concurrency, timeout, reasoning),
    /// saved with one `PUT /api/config`.
    fn prefs_delegation(&mut self, ui: &mut egui::Ui) {
        let (wide, muted) = (self.wide, self.prefs_muted());
        let h = if wide { 28.0 } else { 44.0 };
        let mut save = false;
        let mut reload = false;
        card(ui, wide, |ui| {
            if self.prefs_need_conn(ui) {
                return;
            }
            let d = &mut self.prefs.del;
            ui.label(
                RichText::new("Subagent model (delegation.*)")
                    .color(muted)
                    .size(15.0),
            );
            ui.horizontal_wrapped(|ui| {
                ui.label("Model");
                ui.add(
                    egui::TextEdit::singleline(&mut d.model)
                        .hint_text("inherit parent")
                        .desired_width(240.0),
                );
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Provider");
                ui.add(
                    egui::TextEdit::singleline(&mut d.provider)
                        .hint_text("inherit parent")
                        .desired_width(160.0),
                );
            });
            ui.add(egui::Label::new(RichText::new("Empty model and provider make delegated children use the parent's, with its credentials.").color(muted).size(14.0)).wrap());
            ui.separator();
            ui.label(RichText::new("Reasoning effort").color(muted).size(15.0));
            ui.horizontal_wrapped(|ui| {
                for e in DELEGATION_EFFORTS {
                    let inherit = e == "inherit";
                    let on = if inherit {
                        d.reasoning_effort.is_empty()
                    } else {
                        d.reasoning_effort == e
                    };
                    if chip(ui, wide, e, on).clicked() {
                        d.reasoning_effort = if inherit {
                            String::new()
                        } else {
                            e.to_string()
                        };
                    }
                }
            });
        });
        card(ui, wide, |ui| {
            if self.conn != Conn::On {
                return;
            }
            let d = &mut self.prefs.del;
            ui.label(RichText::new("Limits").color(muted).size(15.0));
            ui.horizontal_wrapped(|ui| {
                ui.label("Iterations per child");
                ui.add(
                    egui::DragValue::new(&mut d.max_iterations)
                        .range(0..=1000)
                        .custom_formatter(|n, _| {
                            if n == 0.0 {
                                "unlimited".into()
                            } else {
                                format!("{n:.0}")
                            }
                        }),
                );
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Parallel children");
                ui.add(egui::DragValue::new(&mut d.max_concurrent_children).range(1..=50));
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Inactivity timeout");
                ui.add(
                    egui::DragValue::new(&mut d.child_timeout_seconds)
                        .range(0..=7200)
                        .custom_formatter(|n, _| {
                            if n == 0.0 {
                                "no cap".into()
                            } else {
                                format!("{n:.0} s")
                            }
                        }),
                );
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Spawn depth");
                ui.add(egui::DragValue::new(&mut d.max_spawn_depth).range(1..=5));
            });
            ui.checkbox(&mut d.orchestrator_enabled, "Allow orchestrator children");
            ui.add(egui::Label::new(RichText::new("The timeout counts time with no progress, not total runtime (30 s minimum when set). Depth 1 keeps children flat; each deeper level multiplies cost.").color(muted).size(14.0)).wrap());
            ui.horizontal(|ui| {
                save = ui
                    .add(egui::Button::new("Save").min_size(egui::vec2(0.0, h)))
                    .clicked();
                reload = ui
                    .add(egui::Button::new("Reload").min_size(egui::vec2(0.0, h)))
                    .clicked();
            });
            self.status_line(ui);
        });
        if save {
            let body = del_body(&self.prefs.del);
            let rx = self.rest("PUT", "/api/config".into(), Some(body));
            self.prefs.pend.push((Kind::DelSave, rx));
        }
        if reload {
            self.prefs_fetch();
        }
    }

    /// Rules router page: `rules.routing.enabled/max_chars/top_k/model`, saved with one `PUT /api/config`.
    fn prefs_rules(&mut self, ui: &mut egui::Ui) {
        let (wide, muted) = (self.wide, self.prefs_muted());
        let h = if wide { 28.0 } else { 44.0 };
        let mut save = false;
        let mut reload = false;
        card(ui, wide, |ui| {
            if self.prefs_need_conn(ui) {
                return;
            }
            let r = &mut self.prefs.rules;
            ui.label(
                RichText::new("Rules router (rules.routing.*)")
                    .color(muted)
                    .size(15.0),
            );
            ui.add(
                egui::Label::new(
                    RichText::new("When on, only the always-on core rules plus the top-k pool rules (inside max_chars) go into the ephemeral task context; the full SOUL stays on disk. Off sends the full SOUL and changes nothing.")
                        .color(muted)
                        .size(14.0),
                )
                .wrap(),
            );
            ui.checkbox(&mut r.enabled, "Route rules instead of the full SOUL");
            ui.checkbox(
                &mut r.model,
                "Ask the local LittleBit seat to pick the pool",
            );
            ui.horizontal_wrapped(|ui| {
                ui.label("Max chars for the routed block");
                ui.add(egui::DragValue::new(&mut r.max_chars).range(200..=200_000));
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Pool rules per task");
                ui.add(egui::DragValue::new(&mut r.top_k).range(1..=100));
            });
            ui.add(
                egui::Label::new(
                    RichText::new("The gateway clamps both numbers (max_chars 200..=200_000, top_k 1..=100); the router defaults are 8192 / 12 with routing off.")
                        .color(muted)
                        .size(14.0),
                )
                .wrap(),
            );
            ui.horizontal(|ui| {
                save = ui
                    .add(egui::Button::new("Save").min_size(egui::vec2(0.0, h)))
                    .clicked();
                reload = ui
                    .add(egui::Button::new("Reload").min_size(egui::vec2(0.0, h)))
                    .clicked();
            });
            self.status_line(ui);
        });
        if save {
            let body = rules_body(&self.prefs.rules);
            let rx = self.rest("PUT", "/api/config".into(), Some(body));
            self.prefs.pend.push((Kind::RuleSave, rx));
        }
        if reload {
            self.prefs_fetch();
        }
    }

    /// Memory & context page: `memory.*`, `context.engine` and `compression.*`, saved with one `PUT /api/config`.
    fn prefs_memory(&mut self, ui: &mut egui::Ui) {
        let (wide, muted) = (self.wide, self.prefs_muted());
        let h = if wide { 28.0 } else { 44.0 };
        let mut save = false;
        let mut reload = false;
        let mut engines = vec!["compressor".to_string()];
        if !engines.contains(&self.prefs.mem.engine) {
            engines.push(self.prefs.mem.engine.clone());
        }
        card(ui, wide, |ui| {
            if self.prefs_need_conn(ui) {
                return;
            }
            let m = &mut self.prefs.mem;
            ui.label(RichText::new("Memory (memory.*)").color(muted).size(15.0));
            ui.checkbox(&mut m.memory_enabled, "Agent memory (MEMORY.md notes)");
            ui.checkbox(&mut m.user_profile_enabled, "User profile (USER.md)");
            ui.checkbox(&mut m.write_approval, "Ask before the agent writes memory");
            ui.horizontal_wrapped(|ui| {
                ui.label("Memory limit");
                ui.add(
                    egui::DragValue::new(&mut m.memory_char_limit)
                        .range(200..=20000)
                        .suffix(" chars"),
                );
                ui.label("Profile limit");
                ui.add(
                    egui::DragValue::new(&mut m.user_char_limit)
                        .range(200..=20000)
                        .suffix(" chars"),
                );
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Review nudge every");
                ui.add(
                    egui::DragValue::new(&mut m.nudge_interval)
                        .range(0..=500)
                        .suffix(" turns"),
                );
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Memory provider plugin");
                ui.add(
                    egui::TextEdit::singleline(&mut m.provider)
                        .hint_text("built-in")
                        .desired_width(160.0),
                );
            });
            ui.add(egui::Label::new(RichText::new("Nudge 0 turns off the periodic review. An empty provider keeps the built-in memory.").color(muted).size(14.0)).wrap());
        });
        card(ui, wide, |ui| {
            if self.conn != Conn::On {
                return;
            }
            let m = &mut self.prefs.mem;
            ui.label(
                RichText::new("Context engine (context.engine)")
                    .color(muted)
                    .size(15.0),
            );
            ui.horizontal_wrapped(|ui| {
                for e in &engines {
                    if chip(ui, wide, e, m.engine == *e).clicked() {
                        m.engine = e.clone();
                    }
                }
            });
            ui.separator();
            ui.label(
                RichText::new("Compression (compression.*)")
                    .color(muted)
                    .size(15.0),
            );
            ui.checkbox(&mut m.comp_enabled, "Compress long conversations");
            ui.add(
                egui::Slider::new(&mut m.threshold, 0.10..=0.95).text("Compress at context usage"),
            );
            ui.add(egui::Slider::new(&mut m.target_ratio, 0.05..=0.60).text("Recent tail kept"));
            ui.horizontal_wrapped(|ui| {
                ui.label("Always keep last");
                ui.add(
                    egui::DragValue::new(&mut m.protect_last_n)
                        .range(0..=200)
                        .suffix(" messages"),
                );
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Tail mode");
                for t in TAIL_MODES {
                    if chip(ui, wide, t, m.tail_mode == t).clicked() {
                        m.tail_mode = t.to_string();
                    }
                }
            });
            ui.horizontal(|ui| {
                save = ui
                    .add(egui::Button::new("Save").min_size(egui::vec2(0.0, h)))
                    .clicked();
                reload = ui
                    .add(egui::Button::new("Reload").min_size(egui::vec2(0.0, h)))
                    .clicked();
            });
            self.status_line(ui);
        });
        if save {
            let body = mem_body(&self.prefs.mem);
            let rx = self.rest("PUT", "/api/config".into(), Some(body));
            self.prefs.pend.push((Kind::MemSave, rx));
        }
        if reload {
            self.prefs_fetch();
        }
    }

    /// Security page: approval mode, then the safety extras saved with one `PUT /api/config`.
    fn prefs_security(&mut self, ui: &mut egui::Ui) {
        let (wide, muted) = (self.wide, self.prefs_muted());
        let h = if wide { 28.0 } else { 44.0 };
        card(ui, wide, |ui| {
            if self.prefs_need_conn(ui) {
                return;
            }
            self.prefs_opt(ui, &O_APPROVAL);
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "manual asks every time, smart asks for risky actions, off never asks.",
                    )
                    .color(muted)
                    .size(14.0),
                )
                .wrap(),
            );
        });
        if self.conn != Conn::On {
            return;
        }
        let (mut save, mut reload) = (false, false);
        card(ui, wide, |ui| {
            let c = &mut self.prefs.safe;
            ui.label(
                RichText::new("Approvals (approvals.*)")
                    .color(muted)
                    .size(15.0),
            );
            ui.horizontal_wrapped(|ui| {
                ui.label("Unanswered prompt fails closed after");
                ui.add(
                    egui::DragValue::new(&mut c.timeout)
                        .range(30..=3600)
                        .suffix(" s"),
                );
            });
            ui.checkbox(
                &mut c.mcp_reload_confirm,
                "Confirm before /reload mcp rebuilds the MCP tools",
            );
            ui.checkbox(
                &mut c.destructive_confirm,
                "Confirm before /clear, /new, /reset, /undo discard state",
            );
            ui.add(egui::Label::new(RichText::new("Reloading MCP invalidates the prompt cache, so it asks first. Timeout is 30 s to 1 h.").color(muted).size(14.0)).wrap());
            ui.separator();
            ui.label(
                RichText::new("Command allowlist (command_allowlist)")
                    .color(muted)
                    .size(15.0),
            );
            let mut drop = None;
            for (i, p) in c.command_allowlist.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(p).monospace().size(14.0));
                    if ui.small_button("Remove").clicked() {
                        drop = Some(i);
                    }
                });
            }
            if let Some(i) = drop {
                c.command_allowlist.remove(i);
            }
            if c.command_allowlist.is_empty() {
                ui.label(
                    RichText::new("No permanently allowed dangerous commands.")
                        .color(muted)
                        .size(14.0),
                );
            }
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.prefs.allow_new)
                        .hint_text("pattern the agent may always run")
                        .desired_width(220.0),
                );
                if ui
                    .add(egui::Button::new("Add").min_size(egui::vec2(0.0, h)))
                    .clicked()
                    && allow_add(&mut c.command_allowlist, &self.prefs.allow_new)
                {
                    self.prefs.allow_new.clear();
                }
            });
            ui.separator();
            ui.label(
                RichText::new("Checkpoints (checkpoints.*)")
                    .color(muted)
                    .size(15.0),
            );
            ui.checkbox(
                &mut c.ckpt_enabled,
                "Snapshot the working directory before the agent edits files (/rollback)",
            );
            ui.horizontal_wrapped(|ui| {
                ui.label("Keep");
                ui.add(
                    egui::DragValue::new(&mut c.ckpt_max_snapshots)
                        .range(1..=500)
                        .suffix(" per directory"),
                );
                ui.label("Size cap");
                ui.add(
                    egui::DragValue::new(&mut c.ckpt_max_total_mb)
                        .range(0..=100_000)
                        .suffix(" MB"),
                );
            });
            ui.separator();
            ui.label(
                RichText::new("Redaction & network (security.*)")
                    .color(muted)
                    .size(15.0),
            );
            ui.checkbox(
                &mut c.redact_secrets,
                "Redact API keys and tokens in tool output and logs",
            );
            ui.checkbox(
                &mut c.redact_phones,
                "Redact phone numbers in model context",
            );
            ui.checkbox(
                &mut c.allow_private_urls,
                "Let web tools reach private-network addresses",
            );
            if !c.redact_secrets {
                ui.label(
                    RichText::new("Secrets will reach the model and the chat unmasked.")
                        .color(Color32::LIGHT_RED)
                        .size(14.0),
                );
            }
            ui.horizontal(|ui| {
                save = ui
                    .add_enabled(
                        self.prefs.safe_loaded,
                        egui::Button::new("Save").min_size(egui::vec2(0.0, h)),
                    )
                    .clicked();
                reload = ui
                    .add(egui::Button::new("Reload").min_size(egui::vec2(0.0, h)))
                    .clicked();
            });
            self.status_line(ui);
        });
        if save {
            let body = safe_body(&self.prefs.safe);
            let rx = self.rest("PUT", "/api/config".into(), Some(body));
            self.prefs.pend.push((Kind::SafeSave, rx));
        }
        if reload {
            self.prefs_fetch();
        }
    }

    fn prefs_body(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, sec: Sec) {
        let wide = self.wide;
        let muted = self.prefs_muted();
        match sec {
            Sec::Connection => {
                // Persist straight to prefs.json + the secret store on every edit: eframe never
                // calls save() on Android (no storage path), so edits made before Connect would
                // otherwise be lost on force-stop.
                let mut dirty = false;
                card(ui, wide, |ui| {
                    ui.label(RichText::new("Hermes address").color(muted).size(15.0));
                    dirty |= ui
                        .add(
                            egui::TextEdit::singleline(&mut self.settings.base_url)
                                .desired_width(f32::INFINITY),
                        )
                        .changed();
                    ui.label(RichText::new("Session token").color(muted).size(15.0));
                    dirty |= ui
                        .add(
                            egui::TextEdit::singleline(&mut self.settings.token)
                                .password(true)
                                .desired_width(f32::INFINITY),
                        )
                        .changed();
                    ui.horizontal_wrapped(|ui| {
                        #[cfg(target_os = "android")]
                        {
                            if ui.add(egui::Button::new("Paste token").min_size(egui::vec2(0.0, 44.0))).clicked() {
                                match android_clipboard() {
                                    Some(t) => {
                                        self.settings.token = t.trim().to_string();
                                        dirty = true;
                                    }
                                    None => self.status = "Failed: the clipboard is empty".into(),
                                }
                            }
                        }
                        if ui.add(egui::Button::new("Scan QR").min_size(egui::vec2(0.0, if wide { 28.0 } else { 44.0 }))).clicked() {
                            match android::scan_qr() {
                                Some(t) => {
                                    let (b, k) = parse_qr(&t);
                                    if let Some(b) = &b {
                                        self.settings.base_url = b.clone();
                                    }
                                    if let Some(k) = &k {
                                        self.settings.token = k.clone();
                                    }
                                    dirty = b.is_some() || k.is_some();
                                    self.status = if b.is_none() && k.is_none() { "Failed: the QR code holds no address or token".into() } else { format!("QR read: {}{}", if b.is_some() { "address " } else { "" }, if k.is_some() { "token" } else { "" }) };
                                }
                                None => self.status = "No QR code was scanned (scanning works on the phone build only).".into(),
                            }
                        }
                        ui.label(RichText::new(format!("{} characters", self.settings.token.trim().len())).color(muted).size(14.0));
                    });
                    if dirty {
                        self.persist_settings();
                    }
                    ui.horizontal_wrapped(|ui| {
                        let h = if wide { 28.0 } else { 44.0 };
                        let label = if self.conn == Conn::On {
                            "Reconnect"
                        } else {
                            "Connect"
                        };
                        if ui
                            .add_enabled(
                                self.conn != Conn::Connecting,
                                egui::Button::new(label).min_size(egui::vec2(0.0, h)),
                            )
                            .clicked()
                        {
                            self.connect(ctx);
                        }
                        if ui
                            .add_enabled(
                                self.conn != Conn::Off,
                                egui::Button::new("Disconnect").min_size(egui::vec2(0.0, h)),
                            )
                            .clicked()
                        {
                            self.client = None;
                            self.incoming = None;
                            self.sid = None;
                            self.conn = Conn::Off;
                            self.status = "Disconnected.".into();
                        }
                        if ui
                            .add(egui::Button::new("Test").min_size(egui::vec2(0.0, h)))
                            .clicked()
                        {
                            self.prefs.note = "Testing…".into();
                            let rx = self.rest("GET", "/api/status".into(), None);
                            self.prefs.pend.push((Kind::Test, rx));
                        }
                    });
                    self.status_line(ui);
                    if !self.prefs.note.is_empty() {
                        let c = if self.prefs.note.starts_with("Failed") {
                            Color32::LIGHT_RED
                        } else {
                            muted
                        };
                        ui.add(
                            egui::Label::new(RichText::new(&self.prefs.note).color(c).size(15.0))
                                .wrap(),
                        );
                    }
                });
            }
            Sec::Notifications => {
                card(ui, wide, |ui| {
                    if !wide {
                        ui.spacing_mut().interact_size.y = 44.0;
                    }
                    let mut ch = false;
                    ch |= ui
                        .checkbox(&mut self.prefs.p.notify, "Show system notifications")
                        .changed();
                    ui.add_enabled_ui(self.prefs.p.notify, |ui| {
                        ch |= ui
                            .checkbox(&mut self.prefs.p.n_approvals, "Approval requests")
                            .changed();
                        ch |= ui
                            .checkbox(&mut self.prefs.p.n_done, "Finished background work")
                            .changed();
                    });
                    if ch {
                        self.prefs_save(ctx);
                    }
                    if ui
                        .add(
                            egui::Button::new("Send test notification")
                                .min_size(egui::vec2(0.0, if wide { 28.0 } else { 44.0 })),
                        )
                        .clicked()
                    {
                        self.status = if android::notify("Hermes", "Test notification") {
                            "Notification sent.".into()
                        } else {
                            "Not shown: system notifications work on the Android build only.".into()
                        };
                    }
                    self.status_line(ui);
                });
            }
            Sec::Security => self.prefs_security(ui),
            Sec::Look => self.prefs_look(ui, ctx),
            Sec::Chat => {
                card(ui, wide, |ui| {
                    if self.prefs_need_conn(ui) {
                        return;
                    }
                    for o in [&O_BUSY, &O_DETAILS, &O_EFFORT, &O_RSHOW, &O_INDICATOR] {
                        self.prefs_opt(ui, o);
                    }
                });
            }
            Sec::Model => self.prefs_model(ui),
            Sec::Providers => self.prefs_providers(ui),
            Sec::Voice => {
                card(ui, wide, |ui| {
                    if self.prefs_need_conn(ui) {
                        return;
                    }
                    ui.label(
                        RichText::new("Voice chat engine (applies to the next conversation)")
                            .color(muted)
                            .size(15.0),
                    );
                    let mut pick = None;
                    ui.horizontal_wrapped(|ui| {
                        for m in VOICE_MODES {
                            if chip(ui, wide, m, self.prefs.voice_mode == m).clicked() {
                                pick = Some(m);
                            }
                        }
                    });
                    if let (Some(m), Some(c)) = (pick, self.client.clone()) {
                        let rx = c.call(
                            "config.set",
                            json!({"key": "voice.voice_chat_mode", "value": m}),
                        );
                        self.prefs.pend.push((Kind::VoiceSet(m.to_string()), rx));
                    }
                });
                card(ui, wide, |ui| {
                    ui.label(RichText::new("Dictation").color(muted).size(15.0));
                    if ui
                        .add(
                            egui::Button::new("Start / stop dictation")
                                .min_size(egui::vec2(0.0, if wide { 28.0 } else { 44.0 })),
                        )
                        .clicked()
                    {
                        self.voice_toggle();
                    }
                    self.status_line(ui);
                });
            }
            Sec::Memory => self.prefs_memory(ui),
            Sec::Delegation => self.prefs_delegation(ui),
            Sec::Rules => self.prefs_rules(ui),
            Sec::Advanced => {
                card(ui, wide, |ui| {
                    if self.prefs_need_conn(ui) {
                        return;
                    }
                    self.prefs_opt(ui, &O_THEME);
                    self.prefs_opt(ui, &O_DAYBREAK);
                });
                card(ui, wide, |ui| {
                    if self.conn != Conn::On {
                        return;
                    }
                    ui.label(
                        RichText::new("Raw config (config.get / config.set)")
                            .color(muted)
                            .size(15.0),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut self.prefs.raw_key)
                            .hint_text("key, e.g. details_mode")
                            .desired_width(f32::INFINITY),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut self.prefs.raw_val)
                            .hint_text("value (for Set)")
                            .desired_width(f32::INFINITY),
                    );
                    let h = if wide { 28.0 } else { 44.0 };
                    ui.horizontal(|ui| {
                        let ok = !self.prefs.raw_key.trim().is_empty();
                        let c = self.client.clone();
                        if ui.add_enabled(ok, egui::Button::new("Get").min_size(egui::vec2(0.0, h))).clicked() {
                            if let Some(c) = &c {
                                let rx = c.call("config.get", json!({"key": self.prefs.raw_key.trim()}));
                                self.prefs.pend.push((Kind::Raw, rx));
                            }
                        }
                        if ui.add_enabled(ok, egui::Button::new("Set").min_size(egui::vec2(0.0, h))).clicked() {
                            if let Some(c) = &c {
                                let rx = c.call("config.set", json!({"key": self.prefs.raw_key.trim(), "value": self.prefs.raw_val.trim()}));
                                self.prefs.pend.push((Kind::Raw, rx));
                            }
                        }
                    });
                    if !self.prefs.raw_out.is_empty() {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&self.prefs.raw_out).monospace().size(13.0),
                            )
                            .wrap()
                            .selectable(true),
                        );
                    }
                });
            }
            Sec::Gateway => {
                card(ui, wide, |ui| {
                    if self.prefs_need_conn(ui) {
                        return;
                    }
                    let mut rows: Vec<(String, String)> =
                        vec![("Connection".into(), "connected".into())];
                    if let Some(g) = &self.prefs.gw {
                        rows.push((
                            "Hermes version".into(),
                            format!(
                                "{} ({})",
                                text_of(&g["version"]),
                                text_of(&g["release_date"])
                            ),
                        ));
                        rows.push(("Gateway".into(), text_of(&g["gateway_state"])));
                        rows.push(("Config version".into(), text_of(&g["config_version"])));
                        if let Some(pl) = g["gateway_platforms"].as_object() {
                            for (k, v) in pl {
                                rows.push((format!("Platform {k}"), text_of(&v["state"])));
                            }
                        }
                    }
                    if let Some(f) = &self.prefs.facts {
                        let m = &f["machine"];
                        rows.push((
                            "Machine".into(),
                            format!(
                                "{} · {} GB · {} {}",
                                text_of(&m["cpu_model"]),
                                text_of(&m["ram_gb"]),
                                text_of(&m["os_family"]),
                                text_of(&m["os_release"])
                            ),
                        ));
                    }
                    for (k, v) in rows {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(k).color(muted));
                            ui.label(v);
                        });
                    }
                    ui.label(
                        RichText::new(
                            "Cloud machines (machines.*) are not served by this gateway.",
                        )
                        .color(muted)
                        .size(14.0),
                    );
                    if ui
                        .add(
                            egui::Button::new("Refresh")
                                .min_size(egui::vec2(0.0, if wide { 28.0 } else { 44.0 })),
                        )
                        .clicked()
                    {
                        self.prefs_fetch();
                    }
                });
            }
            Sec::About => {
                card(ui, wide, |ui| {
                    let rows = [
                        (
                            "App",
                            format!("Hermes (Rust) v{}", env!("CARGO_PKG_VERSION")),
                        ),
                        (
                            "Gateway version",
                            self.prefs
                                .gw
                                .as_ref()
                                .map(|g| text_of(&g["version"]))
                                .unwrap_or_else(|| "unknown (not connected)".into()),
                        ),
                        (
                            "Model",
                            if self.model_line.is_empty() {
                                "…".into()
                            } else {
                                self.model_line.clone()
                            },
                        ),
                        (
                            "Machine",
                            if self.machine.is_empty() {
                                "…".into()
                            } else {
                                self.machine.clone()
                            },
                        ),
                        ("Agents", self.profiles.len().to_string()),
                        ("Chats", self.sessions.len().to_string()),
                    ];
                    for (k, v) in rows {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(k).color(muted));
                            ui.label(v);
                        });
                    }
                });
            }
        }
    }

    fn prefs_look(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let wide = self.wide;
        let muted = self.prefs_muted();
        let mut changed = false;
        card(ui, wide, |ui| {
            ui.label(RichText::new("Theme").color(muted).size(15.0));
            ui.horizontal_wrapped(|ui| {
                let tile = |ui: &mut egui::Ui, id: &str, cols: [Color32; 3], on: bool| -> bool {
                    let (rect, r) = ui.allocate_exact_size(egui::vec2(150.0, 56.0), Sense::click());
                    let p = ui.painter_at(rect);
                    p.rect(
                        rect,
                        12.0,
                        cols[0],
                        Stroke::new(
                            if on { 3.0 } else { 1.0 },
                            if on { cols[2] } else { Color32::from_gray(70) },
                        ),
                        egui::StrokeKind::Inside,
                    );
                    p.rect_filled(
                        egui::Rect::from_min_size(
                            rect.min + egui::vec2(10.0, 10.0),
                            egui::vec2(18.0, 18.0),
                        ),
                        4.0,
                        cols[1],
                    );
                    p.rect_filled(
                        egui::Rect::from_min_size(
                            rect.min + egui::vec2(34.0, 10.0),
                            egui::vec2(18.0, 18.0),
                        ),
                        4.0,
                        cols[2],
                    );
                    let lum = cols[0].r() as u32 + cols[0].g() as u32 + cols[0].b() as u32;
                    p.text(
                        rect.left_bottom() + egui::vec2(10.0, -8.0),
                        Align2::LEFT_BOTTOM,
                        id,
                        FontId::new(14.0, FontFamily::Proportional),
                        if lum > 380 {
                            Color32::BLACK
                        } else {
                            Color32::WHITE
                        },
                    );
                    r.clicked()
                };
                let (dbg, dcard, dacc) = if wide {
                    (D_BG, D_CARD, D_PRIMARY)
                } else {
                    (Color32::BLACK, CARD, ACCENT)
                };
                if tile(
                    ui,
                    "default",
                    [dbg, dcard, dacc],
                    self.prefs.p.preset.is_empty(),
                ) {
                    self.prefs.p.preset.clear();
                    changed = true;
                }
                for pr in PRESETS {
                    let dark_now = match self.prefs.p.mode {
                        Mode::Dark => true,
                        Mode::Light => false,
                        Mode::System => ctx.system_theme().is_none_or(|t| t == egui::Theme::Dark),
                    };
                    let pal = match (&pr.light, dark_now) {
                        (Some(l), false) => l,
                        _ => &pr.dark,
                    };
                    if tile(
                        ui,
                        pr.id,
                        [c32(pal.0), c32(pal.2), c32(pal.5)],
                        self.prefs.p.preset == pr.id,
                    ) {
                        self.prefs.p.preset = pr.id.into();
                        changed = true;
                    }
                }
            });
            ui.label(RichText::new("Mode (presets with a light palette: nous, github, catppuccin, everforest, solarized)").color(muted).size(15.0));
            ui.horizontal_wrapped(|ui| {
                for (m, l) in [
                    (Mode::System, "System"),
                    (Mode::Light, "Light"),
                    (Mode::Dark, "Dark"),
                ] {
                    if chip(ui, wide, l, self.prefs.p.mode == m).clicked() {
                        self.prefs.p.mode = m;
                        changed = true;
                    }
                }
            });
            ui.label(RichText::new("Accent").color(muted).size(15.0));
            ui.horizontal(|ui| {
                let mut a = self.prefs.p.accent.unwrap_or([0x6d, 0x28, 0xd9]);
                if ui.color_edit_button_srgb(&mut a).changed() {
                    self.prefs.p.accent = Some(a);
                    changed = true;
                }
                if ui
                    .add_enabled(
                        self.prefs.p.accent.is_some(),
                        egui::Button::new("Use theme accent"),
                    )
                    .clicked()
                {
                    self.prefs.p.accent = None;
                    changed = true;
                }
            });
            ui.label(RichText::new("Text size").color(muted).size(15.0));
            if ui
                .add(egui::Slider::new(&mut self.prefs.p.font, 0.8..=1.4).fixed_decimals(2))
                .changed()
            {
                changed = true;
            }
            ui.label(RichText::new("Layout density").color(muted).size(15.0));
            ui.horizontal_wrapped(|ui| {
                for (d, l) in [
                    (Density::Compact, "Compact"),
                    (Density::Comfortable, "Comfortable"),
                    (Density::Spacious, "Spacious"),
                ] {
                    if chip(ui, wide, l, self.prefs.p.density == d).clicked() {
                        self.prefs.p.density = d;
                        changed = true;
                    }
                }
            });
            if ui
                .add(
                    egui::Button::new("Reset to default look")
                        .min_size(egui::vec2(0.0, if wide { 28.0 } else { 44.0 })),
                )
                .clicked()
            {
                self.prefs.p = Prefs {
                    notify: self.prefs.p.notify,
                    n_approvals: self.prefs.p.n_approvals,
                    n_done: self.prefs.p.n_done,
                    ..Prefs::default()
                };
                changed = true;
            }
            ui.add(egui::Label::new(RichText::new("Presets recolour egui surfaces; panels the shell paints with fixed colours keep the built-in look until the shell reads these values.").color(muted).size(13.0)).wrap());
        });
        if changed {
            self.prefs_save(ctx);
            self.prefs_apply(ctx);
        }
    }

    fn prefs_model(&mut self, ui: &mut egui::Ui) {
        let (wide, muted) = (self.wide, self.prefs_muted());
        card(ui, wide, |ui| {
            if self.prefs_need_conn(ui) {
                return;
            }
            let Some(m) = self.prefs.models.clone() else {
                ui.label(RichText::new("Loading…").color(muted));
                return;
            };
            ui.label(RichText::new("Default model").color(muted).size(15.0));
            ui.label(
                RichText::new(format!(
                    "{} via {}",
                    text_of(&m["model"]),
                    text_of(&m["provider"])
                ))
                .font(FontId::new(19.0, bold())),
            );
            if let Some((raw, msg)) = self.prefs.confirm.clone() {
                ui.add(egui::Label::new(RichText::new(msg).color(Color32::LIGHT_RED)).wrap());
                ui.horizontal(|ui| {
                    if ui.button("Confirm").clicked() {
                        self.prefs_set_model(&raw, true);
                    }
                    if ui.button("Cancel").clicked() {
                        self.prefs.confirm = None;
                    }
                });
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.prefs.model_filter)
                    .hint_text("Filter models")
                    .desired_width(f32::INFINITY),
            );
            let f = self.prefs.model_filter.trim().to_lowercase();
            let mut pick = None;
            for p in m["providers"].as_array().into_iter().flatten() {
                let (slug, auth) = (
                    text_of(&p["slug"]),
                    p["authenticated"].as_bool() == Some(true),
                );
                let models: Vec<&str> = p["models"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|x| x.as_str())
                    .filter(|x| f.is_empty() || x.to_lowercase().contains(&f))
                    .collect();
                if !f.is_empty() && models.is_empty() {
                    continue;
                }
                let title = format!(
                    "{} ({}){}",
                    text_of(&p["name"]),
                    models.len(),
                    if auth { "" } else { " · not signed in" }
                );
                egui::CollapsingHeader::new(title)
                    .id_salt(&slug)
                    .default_open(p["is_current"].as_bool() == Some(true) || !f.is_empty())
                    .show(ui, |ui| {
                        for name in models.iter().take(300) {
                            let cur = p["is_current"].as_bool() == Some(true)
                                && *name == text_of(&m["model"]);
                            let price = &p["pricing"][*name];
                            let sub = if price["free"].as_bool() == Some(true) {
                                "free".to_string()
                            } else if price["input"].is_null() {
                                String::new()
                            } else {
                                format!(
                                    "in {} · out {}",
                                    text_of(&price["input"]),
                                    text_of(&price["output"])
                                )
                            };
                            let r = ui.add_enabled(
                                auth,
                                egui::Button::new(format!(
                                    "{}{}   {}",
                                    if cur { "● " } else { "" },
                                    name,
                                    sub
                                ))
                                .min_size(egui::vec2(
                                    ui.available_width(),
                                    if wide { 28.0 } else { 44.0 },
                                ))
                                .selected(cur),
                            );
                            if r.clicked() {
                                pick = Some(model_value(name, &slug));
                            }
                        }
                    });
            }
            if let Some(raw) = pick {
                self.prefs_set_model(&raw, false);
            }
        });
    }

    fn prefs_set_model(&mut self, raw: &str, confirmed: bool) {
        let (Some(c), Some(sid)) = (self.client.clone(), self.util_sid.clone()) else {
            self.status =
                "Failed: changing the default model needs a live session; open a chat first."
                    .into();
            return;
        };
        let mut p = json!({"key": "model", "value": raw, "session_id": sid});
        if confirmed {
            p["confirm_expensive_model"] = json!(true);
        }
        self.status = "Setting default model…".into();
        self.prefs
            .pend
            .push((Kind::ModelSet(raw.to_string()), c.call("config.set", p)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_shapes() {
        assert_eq!(
            parse_qr("https://pc.ts.net:9120?token=abc&x=1"),
            (Some("https://pc.ts.net:9120".into()), Some("abc".into()))
        );
        assert_eq!(
            parse_qr("http://192.168.1.2:9120/"),
            (Some("http://192.168.1.2:9120".into()), None)
        );
        assert_eq!(parse_qr("tok123"), (None, Some("tok123".into())));
        assert_eq!(parse_qr("two words"), (None, None));
    }

    #[test]
    fn model_value_is_global() {
        assert_eq!(
            model_value("a/b", "openrouter"),
            "a/b --provider openrouter --global"
        );
    }

    #[test]
    fn prefs_roundtrip_and_partial() {
        let p = Prefs {
            preset: "nous".into(),
            mode: Mode::Dark,
            accent: Some([1, 2, 3]),
            ..Prefs::default()
        };
        let s = serde_json::to_string(&p).unwrap();
        let q: Prefs = serde_json::from_str(&s).unwrap();
        assert_eq!((q.preset.as_str(), q.accent), ("nous", Some([1, 2, 3])));
        let d: Prefs = serde_json::from_str("{\"preset\":\"slate\"}").unwrap();
        assert_eq!((d.font, d.notify), (1.0, true));
    }

    #[test]
    fn presets_are_unique_and_real() {
        let mut ids: Vec<_> = PRESETS.iter().map(|p| p.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), PRESETS.len());
        assert_eq!(
            PRESETS.iter().find(|p| p.id == "nous").unwrap().dark.5,
            0x4a84fe
        );
    }

    #[test]
    fn fallback_reads_plural_and_legacy() {
        let cfg = json!({
            "fallback_providers": [
                {"provider": "openrouter", "model": "anthropic/claude-sonnet-4"},
                {"provider": "my-relay", "model": "m", "base_url": "https://relay.example/v1"}
            ]
        });
        let fb = fallback_from(&cfg);
        assert_eq!(fb.len(), 2);
        assert_eq!(fb[0].provider, "openrouter");
        assert_eq!(fb[0].model, "anthropic/claude-sonnet-4");
        assert_eq!(fb[1].base_url, "https://relay.example/v1");
        assert!(!fb[1].legacy);

        let legacy =
            json!({"fallback_model": {"provider": "anthropic", "model": "claude-sonnet-4"}});
        let fb = fallback_from(&legacy);
        assert_eq!(fb.len(), 1);
        assert!(fb[0].legacy);
        assert_eq!(fb[0].provider, "anthropic");

        // The plural list wins when both are set.
        let both = json!({
            "fallback_providers": [{"provider": "a", "model": "b"}],
            "fallback_model": {"provider": "c", "model": "d"}
        });
        assert_eq!(fallback_from(&both).len(), 1);
        assert_eq!(fallback_from(&both)[0].provider, "a");
    }

    #[test]
    fn fallback_body_replaces_only_the_chain() {
        let fb = vec![
            FbEntry {
                provider: "openrouter".into(),
                model: "m".into(),
                base_url: String::new(),
                legacy: false,
            },
            FbEntry {
                provider: "relay".into(),
                model: "m2".into(),
                base_url: "https://r/v1".into(),
                legacy: false,
            },
        ];
        let body = fallback_body(&fb);
        let list = body["config"]["fallback_providers"].as_array().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["provider"], "openrouter");
        // base_url is omitted when empty, so the gateway keeps its own default.
        assert!(list[0].get("base_url").is_none());
        assert_eq!(list[1]["base_url"], "https://r/v1");
        assert!(body["config"].get("fallback_model").is_none());
        // An empty chain clears it instead of sending a stale one.
        let body = fallback_body(&[]);
        assert!(body["config"]["fallback_providers"]
            .as_array()
            .unwrap()
            .is_empty());
    }

    #[test]
    fn fallback_drops_partial_or_mistyped_rows() {
        let cfg = json!({"fallback_providers": [
            "nope",
            {"provider": ""},
            {"model": "only-model"},
            {"provider": "ok", "model": "pair"},
            3,
            null
        ]});
        let fb = fallback_from(&cfg);
        assert_eq!(fb.len(), 1);
        assert_eq!(fb[0].provider, "ok");
        assert_eq!(fb[0].model, "pair");
        assert!(fallback_from(&json!({})).is_empty());
    }

    #[test]
    fn oauth_rows_and_start_poll_parse() {
        let list = json!({"providers": [
            {"id": "nous", "name": "Nous Portal", "status": {"logged_in": true, "account_email": "a@example.com"}},
            {"id": "openai-codex", "name": "ChatGPT", "status": {"logged_in": false}}
        ]});
        let rows = oauth_rows(&list);
        assert_eq!(rows.len(), 2);
        assert!(rows[0].logged_in);
        assert_eq!(rows[0].account, "a@example.com");
        assert!(!rows[1].logged_in);
        assert!(oauth_rows(&json!({})).is_empty());

        let start = oauth_start_from(&json!({
            "session_id": "s1",
            "flow": "device_code",
            "user_code": "ABCD-1234",
            "verification_url": "https://example.com/verify",
            "poll_interval": 5
        }))
        .unwrap();
        assert_eq!(start.session_id, "s1");
        assert_eq!(start.user_code, "ABCD-1234");
        assert_eq!(start.interval, 5);
        assert!(oauth_start_from(&json!({"session_id": ""})).is_none());

        let (st, det) =
            oauth_poll_from(&json!({"status": "approved", "account_email": "a@example.com"}));
        assert_eq!(st, "approved");
        assert!(det.is_empty());
        let (st, det) =
            oauth_poll_from(&json!({"status": "error", "error_message": "denied by user"}));
        assert_eq!(st, "error");
        assert_eq!(det, "denied by user");
    }

    #[test]
    fn moa_presets_read_aggregator_and_references() {
        let cfg = json!({"moa": {"presets": {
            "zeta": {
                "aggregator": {"provider": "openai", "model": "gpt-5"},
                "reference_models": [
                    {"provider": "a", "model": "m1"},
                    {"provider": "b", "model": "m2"}
                ]
            },
            "alpha": {
                "aggregator": {"provider": "x", "model": "y"},
                "reference_models": []
            }
        }}});
        let presets = moa_presets(&cfg);
        assert_eq!(presets.len(), 2);
        assert_eq!(presets[0].0, "alpha"); // sorted by name
        let (name, p) = &presets[1];
        assert_eq!(name, "zeta");
        assert_eq!(moa_slot(&p["aggregator"]).model, "gpt-5");
        assert_eq!(p["reference_models"].as_array().unwrap().len(), 2);
        assert!(moa_presets(&json!({})).is_empty());
    }

    #[test]
    fn del_defaults_when_config_is_empty() {
        assert_eq!(del_from(&json!({})), DelCfg::default());
        assert_eq!(del_from(&json!({"delegation": 7})), DelCfg::default());
    }

    #[test]
    fn del_reads_real_config_keys() {
        let d = del_from(&json!({"delegation": {
            "model": " google/gemini-3-flash ", "provider": "openrouter", "max_iterations": 30,
            "max_concurrent_children": 4, "child_timeout_seconds": 300, "reasoning_effort": "High",
            "max_spawn_depth": 2, "orchestrator_enabled": false}}));
        assert_eq!(
            (d.model.as_str(), d.provider.as_str()),
            ("google/gemini-3-flash", "openrouter")
        );
        assert_eq!(
            (
                d.max_iterations,
                d.max_concurrent_children,
                d.child_timeout_seconds
            ),
            (30, 4, 300)
        );
        assert_eq!(d.reasoning_effort, "high");
        assert_eq!(d.max_spawn_depth, 2);
        assert!(!d.orchestrator_enabled);
        // null iterations (the shipped default) means unlimited; a zero child count is floored to 1
        let z = del_from(
            &json!({"delegation": {"max_iterations": null, "max_concurrent_children": 0}}),
        );
        assert_eq!((z.max_iterations, z.max_concurrent_children), (0, 1));
    }

    #[test]
    fn del_body_roundtrips_and_clamps() {
        let d = DelCfg {
            model: "m".into(),
            provider: "p".into(),
            max_iterations: 25,
            reasoning_effort: "low".into(),
            child_timeout_seconds: 10,
            ..DelCfg::default()
        };
        let body = del_body(&d);
        assert_eq!(
            body["config"]["delegation"]["child_timeout_seconds"],
            json!(30)
        );
        assert_eq!(body["config"]["delegation"]["max_iterations"], json!(25));
        assert_eq!(
            del_from(&body["config"]),
            DelCfg {
                child_timeout_seconds: 30,
                ..d
            }
        );
        let open = del_body(&DelCfg::default());
        assert!(open["config"]["delegation"]["max_iterations"].is_null());
        assert_eq!(
            open["config"]["delegation"]["child_timeout_seconds"],
            json!(0)
        );
    }

    #[test]
    fn rules_defaults_when_config_is_empty() {
        assert_eq!(rules_from(&json!({})), RulesCfg::default());
        assert_eq!(
            rules_from(&json!({"rules": 3, "routing": 7})),
            RulesCfg::default()
        );
    }

    #[test]
    fn rules_reads_real_config_keys() {
        let r = rules_from(&json!({"rules": {"routing": {
            "enabled": true,
            "max_chars": 4096,
            "top_k": 5,
            "model": true,
        }}}));
        assert_eq!(
            r,
            RulesCfg {
                enabled: true,
                max_chars: 4096,
                top_k: 5,
                model: true,
            }
        );
        // absent keys fall back to the router defaults (8192 / 12 / off / off)
        let partial = rules_from(&json!({"rules": {"routing": {"enabled": true}}}));
        assert_eq!(
            (partial.max_chars, partial.top_k, partial.model),
            (8192, 12, false)
        );
    }

    #[test]
    fn rules_body_roundtrips_and_clamps() {
        let r = RulesCfg {
            enabled: true,
            max_chars: 4096,
            top_k: 5,
            model: true,
        };
        let body = rules_body(&r);
        assert_eq!(
            body["config"]["rules"]["routing"],
            json!({"enabled": true, "max_chars": 4096, "top_k": 5, "model": true})
        );
        assert_eq!(rules_from(&body["config"]), r);
        // the same bounds the router clamps to
        let wide = rules_body(&RulesCfg {
            max_chars: 10,
            top_k: 0,
            ..RulesCfg::default()
        });
        assert_eq!(wide["config"]["rules"]["routing"]["max_chars"], json!(200));
        assert_eq!(wide["config"]["rules"]["routing"]["top_k"], json!(1));
        let huge = rules_body(&RulesCfg {
            max_chars: 999_999,
            top_k: 1_000,
            ..RulesCfg::default()
        });
        assert_eq!(
            huge["config"]["rules"]["routing"]["max_chars"],
            json!(200_000)
        );
        assert_eq!(huge["config"]["rules"]["routing"]["top_k"], json!(100));
    }

    #[test]
    fn mem_defaults_when_config_is_empty() {
        assert_eq!(mem_from(&json!({})), MemCfg::default());
        assert_eq!(
            mem_from(&json!({"memory": "junk", "compression": 3})),
            MemCfg::default()
        );
    }

    #[test]
    fn mem_reads_real_config_keys() {
        let m = mem_from(&json!({
            "memory": {"memory_enabled": false, "nudge_interval": 4, "provider": "mem0", "memory_char_limit": 3000},
            "context": {"engine": "lcm"},
            "compression": {"enabled": false, "threshold": 0.7, "target_ratio": 0.3, "protect_last_n": 12, "tail_mode": "legacy"},
        }));
        assert!(!m.memory_enabled && m.user_profile_enabled);
        assert_eq!(
            (m.nudge_interval, m.provider.as_str(), m.memory_char_limit),
            (4, "mem0", 3000)
        );
        assert_eq!(m.engine, "lcm");
        assert!(!m.comp_enabled);
        assert_eq!(
            (m.threshold, m.target_ratio, m.protect_last_n),
            (0.7, 0.3, 12)
        );
        assert_eq!(m.tail_mode, "legacy");
    }

    #[test]
    fn mem_body_roundtrips_and_targets_config_put() {
        let m = MemCfg {
            threshold: 0.55,
            target_ratio: 0.25,
            engine: "lcm".into(),
            provider: "mem0".into(),
            ..MemCfg::default()
        };
        let body = mem_body(&m);
        assert_eq!(body["config"]["compression"]["threshold"], json!(0.55));
        assert_eq!(body["config"]["context"]["engine"], json!("lcm"));
        assert_eq!(body["config"]["memory"]["provider"], json!("mem0"));
        assert_eq!(mem_from(&body["config"]), m);
    }

    #[test]
    fn safe_defaults_when_config_is_empty() {
        assert_eq!(safe_from(&json!({})), SafeCfg::default());
        assert_eq!(
            safe_from(&json!({"approvals": 7, "command_allowlist": "x", "security": []})),
            SafeCfg::default()
        );
    }

    #[test]
    fn safe_reads_real_config_keys() {
        let c = safe_from(&json!({
            "approvals": {"timeout": 90, "mcp_reload_confirm": false, "destructive_slash_confirm": false},
            "command_allowlist": ["git push*", 4, "rm -rf build"],
            "checkpoints": {"enabled": true, "max_snapshots": 5, "max_total_size_mb": 0},
            "security": {"redact_secrets": false, "redact_phone_numbers": false, "allow_private_urls": true},
        }));
        assert_eq!(c.timeout, 90);
        assert!(!c.mcp_reload_confirm && !c.destructive_confirm);
        assert_eq!(c.command_allowlist, ["git push*", "rm -rf build"]);
        assert!(c.ckpt_enabled);
        assert_eq!((c.ckpt_max_snapshots, c.ckpt_max_total_mb), (5, 0));
        assert!(!c.redact_secrets && !c.redact_phones && c.allow_private_urls);
    }

    #[test]
    fn safe_body_roundtrips_and_keeps_real_key_names() {
        let c = SafeCfg {
            timeout: 120,
            command_allowlist: vec!["make install".into()],
            ckpt_enabled: true,
            redact_secrets: false,
            ..SafeCfg::default()
        };
        let body = safe_body(&c);
        assert_eq!(body["config"]["approvals"]["timeout"], json!(120));
        assert_eq!(body["config"]["command_allowlist"], json!(["make install"]));
        assert_eq!(
            body["config"]["checkpoints"]["max_total_size_mb"],
            json!(500)
        );
        assert_eq!(body["config"]["security"]["redact_secrets"], json!(false));
        assert_eq!(safe_from(&body["config"]), c);
    }

    #[test]
    fn allow_add_rejects_blank_and_duplicates() {
        let mut l = vec![];
        assert!(allow_add(&mut l, "  git push*  "));
        assert!(!allow_add(&mut l, "git push*"));
        assert!(!allow_add(&mut l, "   "));
        assert_eq!(l, ["git push*"]);
    }

    #[test]
    fn cap_words() {
        assert_eq!(cap("off"), "Off");
        assert_eq!(cap(""), "");
    }
}
