//! Command catalog: Hermes slash commands + skills (live, from `commands.catalog`), the `hermes` CLI
//! (baked table, run through `cli.exec`), and noname's own commands (reference only).
use serde_json::Value;
use std::collections::HashMap;

#[path = "commands_data.rs"]
mod data;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Slash,
    Skill,
    Cli,
    Noname,
}

impl Kind {
    pub fn tag(self) -> &'static str {
        match self {
            Kind::Slash => "slash",
            Kind::Skill => "skill",
            Kind::Cli => "hermes",
            Kind::Noname => "noname",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Cmd {
    pub name: String,
    pub desc: String,
    pub group: String,
    pub kind: Kind,
    /// false = the gateway refuses slash.exec for it; run it through command.dispatch.
    pub slash_exec: bool,
    /// Known sub-command / option values (from the catalog `sub` map).
    pub subs: Vec<String>,
}

/// CLI and noname entries ship inside the app; they do not need the gateway to list.
pub fn baked() -> Vec<Cmd> {
    let cli = data::HERMES_CLI.iter().map(|(n, d)| Cmd {
        name: (*n).into(),
        desc: (*d).into(),
        group: "Hermes CLI".into(),
        kind: Kind::Cli,
        slash_exec: false,
        subs: vec![],
    });
    let nn = data::NONAME.iter().map(|(n, d)| Cmd {
        name: (*n).into(),
        desc: (*d).into(),
        group: "noname".into(),
        kind: Kind::Noname,
        slash_exec: false,
        subs: vec![],
    });
    cli.chain(nn).collect()
}

/// Turns a `commands.catalog` reply into slash and skill entries.
/// Shapes (measured live): `commands` {name: {slash_exec}}, `skills` {name: {origin, usage}},
/// `plugin_commands` {name: description}, `sub` {name: [options]}, `categories` [{name, pairs}], `pairs` [[name, desc]].
pub fn parse_catalog(v: &Value) -> Vec<Cmd> {
    let mut descs: HashMap<&str, &str> = HashMap::new();
    for p in v["pairs"].as_array().into_iter().flatten() {
        if let (Some(n), Some(d)) = (p[0].as_str(), p[1].as_str()) {
            descs.insert(n, d);
        }
    }
    let subs_of = |n: &str| -> Vec<String> {
        v["sub"][n]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect()
    };
    let exec_of = |n: &str| v["commands"][n]["slash_exec"].as_bool().unwrap_or(true);
    let mut seen: HashMap<String, ()> = HashMap::new();
    let mut out = Vec::new();
    for cat in v["categories"].as_array().into_iter().flatten() {
        let group = cat["name"].as_str().unwrap_or("Other");
        for p in cat["pairs"].as_array().into_iter().flatten() {
            if let (Some(n), Some(d)) = (p[0].as_str(), p[1].as_str()) {
                if seen.insert(n.to_string(), ()).is_none() {
                    out.push(Cmd {
                        name: n.into(),
                        desc: d.into(),
                        group: group.into(),
                        kind: Kind::Slash,
                        slash_exec: exec_of(n),
                        subs: subs_of(n),
                    });
                }
            }
        }
    }
    for n in v["commands"].as_object().into_iter().flat_map(|m| m.keys()) {
        if seen.insert(n.clone(), ()).is_none() {
            out.push(Cmd {
                name: n.clone(),
                desc: descs.get(n.as_str()).copied().unwrap_or("").into(),
                group: "Other".into(),
                kind: Kind::Slash,
                slash_exec: exec_of(n),
                subs: subs_of(n),
            });
        }
    }
    for (n, d) in v["plugin_commands"].as_object().into_iter().flatten() {
        let name = format!("/{}", n.trim_start_matches('/'));
        if seen.insert(name.clone(), ()).is_none() {
            out.push(Cmd {
                name,
                desc: d.as_str().unwrap_or("Plugin command").into(),
                group: "Plugins".into(),
                kind: Kind::Slash,
                slash_exec: false,
                subs: vec![],
            });
        }
    }
    let mut skills: Vec<(&String, i64, &str)> = v["skills"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(n, m)| {
            (
                n,
                m["usage"].as_i64().unwrap_or(0),
                m["origin"].as_str().unwrap_or(""),
            )
        })
        .collect();
    skills.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    for (n, _, origin) in skills {
        if seen.insert(n.clone(), ()).is_none() {
            let group = if origin.is_empty() {
                "Skills".to_string()
            } else {
                format!("Skills · {origin}")
            };
            out.push(Cmd {
                name: n.clone(),
                desc: descs.get(n.as_str()).copied().unwrap_or("").into(),
                group,
                kind: Kind::Skill,
                slash_exec: false,
                subs: vec![],
            });
        }
    }
    out
}

/// Commands that change or stop things need a second click.
pub fn risky(c: &Cmd) -> bool {
    const SLASH: &[&str] = &[
        "/restart",
        "/yolo",
        "/quit",
        "/clear",
        "/rollback",
        "/discard",
        "/update",
        "/stop",
        "/new",
    ];
    const CLI: &[&str] = &[
        "uninstall",
        "logout",
        "update",
        "import",
        "cloud",
        "migrate",
        "egress",
        "pause",
        "resume",
        "secrets",
        "vault",
        "backup",
    ];
    match c.kind {
        Kind::Slash => SLASH.contains(&c.name.as_str()),
        Kind::Cli => CLI.contains(&c.name.as_str()),
        _ => false,
    }
}

/// Text to show for a gateway reply to slash.exec, command.dispatch or cli.exec.
pub fn render_reply(v: &Value) -> String {
    if v["blocked"].as_bool() == Some(true) {
        return format!(
            "Blocked by the gateway.\n{}",
            v["hint"].as_str().unwrap_or("")
        );
    }
    if let Some(o) = v["output"].as_str() {
        return match v["code"].as_i64() {
            Some(c) if c != 0 => format!("exit {c}\n{o}"),
            _ => o.to_string(),
        };
    }
    for k in ["message", "text", "content"] {
        if let Some(s) = v[k].as_str() {
            return s.to_string();
        }
    }
    serde_json::to_string_pretty(v).unwrap_or_default()
}

/// Filter by free text over name, description and group.
pub fn matches(c: &Cmd, q: &str) -> bool {
    if q.is_empty() {
        return true;
    }
    let q = q.to_lowercase();
    c.name.to_lowercase().contains(&q)
        || c.desc.to_lowercase().contains(&q)
        || c.group.to_lowercase().contains(&q)
}
