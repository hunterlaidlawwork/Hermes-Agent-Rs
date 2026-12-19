//! Auto-use router screen: shortlist plugins/skills/apps/MCP/agents for a query, with a kill
//! switch. Catalog comes from the gateway RPCs; scoring is the pure `auto_route` port, so the
//! shortlist and the block match what the gateway injects server-side. No writes: this screen
//! only reads catalog data and scores locally.

use super::auto_route::{self, route, AutoEntry, Match};
use super::*;

fn enabled_id() -> egui::Id {
    egui::Id::NULL.with("hermes-autorouter-enabled")
}
const LIMIT: usize = 5;

#[derive(Default)]
pub struct State {
    pub query: String,
    pub entries: Vec<AutoEntry>,
    pub matches: Vec<Match>,
    pub block: String,
    pub status: String,
    pub enabled: bool,
    pub loading: bool,
    pub counts: [usize; 5],
    pub plugin_rx: Option<Answer>,
    pub skill_rx: Option<Answer>,
    pub mcp_rx: Option<Answer>,
    pub agent_rx: Option<Answer>,
    pub done: bool,
    pub attempts: u8,
    pub acc: Vec<AutoEntry>,
    pub acc_errors: Vec<String>,
}

impl State {
    pub fn count(&self, kind: &str) -> usize {
        let i = auto_route::KIND_ORDER
            .iter()
            .position(|k| *k == kind)
            .unwrap_or(4);
        self.counts[i]
    }
}

/// Score the query into `matches`/`block`. Pure, so it is testable without the app.
pub fn reroute(query: &str, entries: &[AutoEntry], matches: &mut Vec<Match>, block: &mut String) {
    let q = query.trim();
    if q.is_empty() {
        matches.clear();
        block.clear();
        return;
    }
    let r = route(q, entries, LIMIT, auto_route::DEFAULT_MIN_SCORE);
    *matches = r.matches;
    *block = r.block;
}

impl HermesApp {
    pub(crate) fn autoroute_open(&mut self) {
        let ctx = self.ctx.clone();
        self.autoroute.enabled = ctx
            .data_mut(|d| d.get_persisted::<bool>(enabled_id()))
            .unwrap_or(true);
        if self.autoroute.entries.is_empty() && !self.autoroute.loading {
            self.autoroute_load();
        }
    }

    fn autoroute_load(&mut self) {
        let Some(c) = &self.client else {
            self.autoroute.status = "Failed: not connected to the gateway yet.".into();
            return;
        };
        if self.autoroute.loading {
            return;
        }
        self.autoroute.loading = true;
        self.autoroute.done = false;
        self.autoroute.attempts += 1;
        self.autoroute.plugin_rx = Some(c.call("plugins.manage", json!({"action": "list"})));
        self.autoroute.skill_rx = Some(c.call("skills.manage", json!({"action": "list"})));
        self.autoroute.mcp_rx = Some(c.call("mcp.servers.list", json!({})));
        self.autoroute.agent_rx = Some(c.call("profiles.list", json!({"include_sessions": false})));
    }

    fn poll_slot(
        slot: &mut Option<Answer>,
        out: &mut Vec<AutoEntry>,
        errors: &mut Vec<String>,
        push: fn(&mut Vec<AutoEntry>, &Value),
    ) {
        let Some(rx) = slot.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(v)) => {
                push(out, &v);
            }
            Ok(Err(e)) => errors.push(e),
            Err(std::sync::mpsc::TryRecvError::Empty) => *slot = Some(rx),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                errors.push("channel closed".into())
            }
        }
    }

    pub(crate) fn autoroute_poll(&mut self) {
        if self.autoroute.done {
            return;
        }
        Self::poll_slot(
            &mut self.autoroute.plugin_rx,
            &mut self.autoroute.acc,
            &mut self.autoroute.acc_errors,
            push_plugins,
        );
        Self::poll_slot(
            &mut self.autoroute.skill_rx,
            &mut self.autoroute.acc,
            &mut self.autoroute.acc_errors,
            push_skills,
        );
        Self::poll_slot(
            &mut self.autoroute.mcp_rx,
            &mut self.autoroute.acc,
            &mut self.autoroute.acc_errors,
            push_mcp,
        );
        Self::poll_slot(
            &mut self.autoroute.agent_rx,
            &mut self.autoroute.acc,
            &mut self.autoroute.acc_errors,
            push_agents,
        );
        let pending = self.autoroute.plugin_rx.is_some()
            || self.autoroute.skill_rx.is_some()
            || self.autoroute.mcp_rx.is_some()
            || self.autoroute.agent_rx.is_some();
        if pending {
            return;
        }
        let entries = std::mem::take(&mut self.autoroute.acc);
        let errors = std::mem::take(&mut self.autoroute.acc_errors);
        self.autoroute.loading = false;
        if entries.is_empty() && errors.is_empty() && self.autoroute.attempts < 3 {
            // Some catalog responses are still in flight under an older load; ask again.
            self.autoroute.attempts += 1;
            self.autoroute_load();
            return;
        }
        self.autoroute.done = true;
        if entries.is_empty() && errors.is_empty() {
            self.autoroute.status =
                "Catalog empty: no plugins, skills, MCP servers or agents came back.".into();
            return;
        }
        self.autoroute.entries = entries;
        self.autoroute.counts = [0; 5];
        for e in &self.autoroute.entries {
            if let Some(i) = auto_route::KIND_ORDER.iter().position(|k| *k == e.kind) {
                self.autoroute.counts[i] += 1;
            }
        }
        self.autoroute.status = if let Some(first) = errors.first() {
            format!("Partial catalog: {first}")
        } else {
            format!(
                "Catalog: {} plugins · {} skills · {} MCP · {} agents",
                self.autoroute.count("plugin"),
                self.autoroute.count("skill"),
                self.autoroute.count("mcp"),
                self.autoroute.count("agent"),
            )
        };
        self.autoroute.done = true;
        reroute(
            &self.autoroute.query,
            &self.autoroute.entries,
            &mut self.autoroute.matches,
            &mut self.autoroute.block,
        );
    }

    pub(crate) fn autoroute_ui(&mut self, ui: &mut egui::Ui) {
        if self.header(ui, "Auto router") {
            return;
        }
        self.status_line(ui);
        let wide = self.wide;
        let muted = MUTED;

        ui.group(|ui| {
            ui.set_width(if wide { 620.0 } else { ui.available_width() });
            let mut enabled = self.autoroute.enabled;
            let changed = ui.checkbox(&mut enabled, "Shortlist enabled (kill switch)").changed();
            if changed {
                self.autoroute.enabled = enabled;
                ui.ctx()
                    .data_mut(|d| d.insert_persisted(enabled_id(), enabled));
            }
            ui.add(
                egui::Label::new(
                    RichText::new("Off: no shortlist is computed and the prompt block stays empty. The gateway's own server-side kill switch is HERMES_AUTO_ROUTER=0 in the gateway environment; this toggle only stops this desktop from shortlisting.")
                        .color(muted)
                        .size(14.0),
                )
                .wrap(),
            );
        });

        if !self.autoroute.enabled {
            ui.label(
                RichText::new("Shortlist off. Enable it to score the catalog against a query.")
                    .color(MUTED),
            );
            return;
        }

        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.autoroute.query)
                    .hint_text("Query, e.g. make an image grid of a fox")
                    .desired_width(if wide { 520.0 } else { ui.available_width() }),
            );
            let shot = ui.button("Shortlist").clicked();
            let refresh = ui.button("Refresh catalog").clicked();
            if shot {
                reroute(
                    &self.autoroute.query,
                    &self.autoroute.entries,
                    &mut self.autoroute.matches,
                    &mut self.autoroute.block,
                );
            }
            if refresh {
                self.autoroute.entries.clear();
                self.autoroute.matches.clear();
                self.autoroute.block.clear();
                self.autoroute_load();
            }
        });

        ui.horizontal(|ui| {
            let err = self.autoroute.status.starts_with("Failed")
                || self.autoroute.status.starts_with("Partial");
            ui.label(
                RichText::new(&self.autoroute.status)
                    .color(if err { MUTED } else { muted })
                    .size(14.0),
            );
            if self.autoroute.loading {
                ui.spinner();
            }
        });

        if self.autoroute.loading {
            ui.label(RichText::new("Loading catalog from the gateway…").color(muted));
            return;
        }

        if self.autoroute.entries.is_empty() {
            ui.label(
                RichText::new(
                    "No catalog yet. Press Refresh catalog once the gateway is connected.",
                )
                .color(muted),
            );
            return;
        }

        if self.autoroute.query.trim().is_empty() {
            ui.label(
                RichText::new("Type a query and press Shortlist to see the top 5 (floor 2.0, cap 5, plugin/skill/app/MCP/agent order on ties).")
                    .color(muted),
            );
            return;
        }

        if self.autoroute.matches.is_empty() {
            ui.label(
                RichText::new("No matches for this query at or above the 2.0 floor.").color(MUTED),
            );
        } else {
            ui.label(
                RichText::new(format!(
                    "Shortlist ({} of {} catalog entries):",
                    self.autoroute.matches.len(),
                    self.autoroute.entries.len()
                ))
                .strong(),
            );
            egui::ScrollArea::vertical()
                .max_height(280.0)
                .show(ui, |ui| {
                    for m in &self.autoroute.matches {
                        ui.group(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(m.entry.kind.to_uppercase())
                                        .color(kind_color(&m.entry.kind))
                                        .monospace(),
                                );
                                ui.label(RichText::new(&m.entry.name).strong());
                                ui.label(RichText::new(format!("score {}", m.score)).color(muted));
                            });
                            if !m.matched.is_empty() {
                                ui.label(
                                    RichText::new(format!("matched: {}", m.matched.join(", ")))
                                        .color(muted)
                                        .size(14.0),
                                );
                            }
                            if !m.entry.description.is_empty() {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&m.entry.description).size(14.0),
                                    )
                                    .wrap(),
                                );
                            }
                            if !m.entry.invoke.is_empty() {
                                ui.label(
                                    RichText::new(format!("use: {}", m.entry.invoke))
                                        .monospace()
                                        .color(muted),
                                );
                            }
                        });
                    }
                });
        }

        if !self.autoroute.block.is_empty() {
            ui.collapsing("Prompt block the gateway would inject", |ui| {
                egui::ScrollArea::vertical()
                    .max_height(240.0)
                    .show(ui, |ui| {
                        ui.label(RichText::new(&self.autoroute.block).monospace().size(13.0));
                    });
            });
        }
    }
}

fn kind_color(kind: &str) -> egui::Color32 {
    match kind {
        "plugin" => egui::Color32::from_rgb(120, 170, 255),
        "skill" => egui::Color32::from_rgb(140, 220, 170),
        "app" => egui::Color32::from_rgb(240, 190, 120),
        "mcp" => egui::Color32::from_rgb(200, 160, 240),
        _ => egui::Color32::from_rgb(160, 200, 240),
    }
}

fn push_plugins(out: &mut Vec<AutoEntry>, v: &Value) {
    for p in v["plugins"].as_array().into_iter().flatten() {
        let name = text_of(&p["name"]);
        if name.is_empty() {
            continue;
        }
        let desc = text_of(&p["description"]);
        let triggers = auto_route::plugin_triggers(&name, &desc);
        out.push(auto_route::plugin_entry(&name, &desc, triggers, Vec::new()));
    }
}

fn push_skills(out: &mut Vec<AutoEntry>, v: &Value) {
    if let Some(map) = v["skills"].as_object() {
        // `skills.manage list` returns category -> [skill names]; each skill is its own entry,
        // tagged with its category the way the OG catalog does.
        for (category, names) in map {
            let names: Vec<&str> = names
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|t| t.as_str())
                .collect();
            for name in names {
                let tags = vec![category.clone()];
                out.push(auto_route::skill_entry(name, "", &tags));
            }
        }
    }
}

fn push_mcp(out: &mut Vec<AutoEntry>, v: &Value) {
    let array = v["servers"]
        .as_array()
        .or_else(|| v["mcp"].as_array())
        .cloned()
        .unwrap_or_default();
    if array.is_empty() {
        if let Some(map) = v["servers"].as_object().or_else(|| v["mcp"].as_object()) {
            for (name, spec) in map {
                let spec = spec.as_object().cloned().unwrap_or_default();
                let spec_value = Value::Object(spec);
                let desc = field_str(&spec_value, "description");
                let url = field_str(&spec_value, "url");
                let command = field_str(&spec_value, "command");
                let target = if url.is_empty() { command } else { url };
                let desc = mcp_desc(name, &desc, &target);
                let tools = string_list(&spec_value["tools"]);
                out.push(auto_route::mcp_entry(name, &desc, &tools));
            }
        }
        return;
    }
    for s in array {
        let name = text_of(&s["name"]);
        if name.is_empty() {
            continue;
        }
        let desc = text_of(&s["description"]).trim().to_string();
        let url = text_of(&s["url"]).trim().to_string();
        let command = text_of(&s["command"]).trim().to_string();
        let target = if url.is_empty() { command } else { url };
        let desc = mcp_desc(&name, &desc, &target);
        let tools = string_list(&s["tools"]);
        out.push(auto_route::mcp_entry(&name, &desc, &tools));
    }
}

fn field_str(v: &Value, key: &str) -> String {
    text_of(&v[key]).trim().to_string()
}

fn string_list(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t.as_str().map(str::to_string))
        .collect()
}

fn mcp_desc(name: &str, desc: &str, target: &str) -> String {
    if !desc.is_empty() {
        return desc.to_string();
    }
    if target.is_empty() {
        format!("MCP server {name}")
    } else {
        format!("MCP server {name} ({target})")
    }
}

fn push_agents(out: &mut Vec<AutoEntry>, v: &Value) {
    for p in v["profiles"].as_array().into_iter().flatten() {
        let name = text_of(&p["name"]);
        if name.is_empty() || name == "default" {
            continue;
        }
        let desc = text_of(&p["description"]);
        out.push(auto_route::agent_entry(&name, &desc));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_catalog() -> Vec<AutoEntry> {
        vec![
            auto_route::plugin_entry(
                "host-exec",
                "Token-gated localhost host-command bridge.",
                auto_route::plugin_triggers(
                    "host-exec",
                    "Token-gated localhost host-command bridge: run fixed-argv host commands.",
                ),
                Vec::new(),
            ),
            auto_route::skill_entry(
                "doca-dms",
                "Operate NVIDIA DOCA Management Service on a BlueField, Arm/x86 host, or Kubernetes pod.",
                &["doca".to_string(), "host".to_string(), "kubernetes".to_string()],
            ),
            auto_route::mcp_entry(
                "fetch",
                "Search the web and fetch pages",
                &["fetch".to_string(), "search".to_string()],
            ),
            auto_route::agent_entry("writer", "Writes copy and reports"),
        ]
    }

    #[test]
    fn catalog_builders_produce_routeable_entries() {
        let entries = sample_catalog();
        assert_eq!(entries.len(), 4);
        let mut matches = Vec::new();
        let mut block = String::new();
        reroute(
            "run a command on the host",
            &entries,
            &mut matches,
            &mut block,
        );
        assert_eq!(matches[0].entry.kind, "plugin");
        assert_eq!(matches[0].entry.name, "host-exec");
        assert!(block.starts_with("Auto-selected for this task"));
    }

    #[test]
    fn parsers_tolerate_real_shapes() {
        let mut plugins = Vec::new();
        push_plugins(
            &mut plugins,
            &json!({"plugins": [{"name": "a", "description": "does things"}, {"name": "", "description": "skip"}]}),
        );
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].name, "a");

        let mut skills = Vec::new();
        push_skills(
            &mut skills,
            &json!({"skills": {"cat-a": ["one", "two"], "cat-b": []}}),
        );
        assert_eq!(skills.len(), 2);
        assert_eq!(skills[0].name, "one");
        assert_eq!(skills[0].tags, vec!["cat-a".to_string()]);
        assert_eq!(skills[1].name, "two");

        let mut mcps = Vec::new();
        push_mcp(
            &mut mcps,
            &json!({"servers": [{"name": "fs", "description": "Filesystem", "tools": ["read"]}]}),
        );
        assert_eq!(mcps.len(), 1);
        assert_eq!(mcps[0].kind, "mcp");
        assert_eq!(mcps[0].tools, vec!["read".to_string()]);

        let mut agents = Vec::new();
        push_agents(
            &mut agents,
            &json!({"profiles": [{"name": "default", "description": "x"}, {"name": "writer", "description": "Writes"}]}),
        );
        assert_eq!(agents.len(), 1);
        assert_eq!(agents[0].name, "writer");
    }

    #[test]
    fn empty_query_clears_the_shortlist() {
        let mut matches = Vec::new();
        let mut block = String::new();
        reroute("   ", &sample_catalog(), &mut matches, &mut block);
        assert!(matches.is_empty());
        assert!(block.is_empty());
    }

    #[test]
    fn no_match_below_floor_returns_empty_block() {
        let mut matches = Vec::new();
        let mut block = String::new();
        reroute("xyzzy plugh", &sample_catalog(), &mut matches, &mut block);
        assert!(matches.is_empty());
        assert!(block.is_empty());
    }
}
