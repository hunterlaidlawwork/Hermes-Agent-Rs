//! One-stack screen. WORKER-OWNED FILE: edit only this file (see WORKERS.md).
//! Everything in the parent module is reachable via `super::*`.
//!
//! Shows the one-stack plugin status from the gateway REST route
//! `GET /api/plugins/one-stack/status`: current Claude route (`cli` = Hermes ->
//! claude-code-acp -> Claude Code CLI double stack, `direct` = Hermes -> Anthropic
//! with the same Claude Code login), estimated tokens saved from real usage
//! records, and prompt-cache hits (cache_read tokens / hit rate).
use super::*;

#[derive(Clone, Default)]
struct SessionStats {
    session_id: String,
    estimated_tokens_saved: u64,
    direct_calls: u64,
    cli_calls: u64,
    cache_read_tokens: u64,
    cache_hit_rate: f64,
}

#[derive(Clone, Default)]
struct Status {
    ok: bool,
    enabled: bool,
    route: String,
    provider: String,
    model: String,
    resolved_model: String,
    direct_provider: String,
    direct_registered: bool,
    cli_overhead_tokens: u64,
    cli_overhead_source: String,
    estimated_tokens_saved: u64,
    direct_calls: u64,
    cli_calls: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
    cache_hit_rate: f64,
    cli_usage_unreported: bool,
    session: Option<SessionStats>,
    config_errors: Vec<String>,
}

fn u64_of(v: &Value) -> u64 {
    v.as_u64()
        .or_else(|| v.as_i64().map(|n| n.max(0) as u64))
        .or_else(|| v.as_f64().map(|f| f.max(0.0) as u64))
        .unwrap_or(0)
}

fn f64_of(v: &Value) -> f64 {
    v.as_f64()
        .or_else(|| v.as_i64().map(|n| n as f64))
        .unwrap_or(0.0)
}

/// Parse the `GET /api/plugins/one-stack/status` JSON payload.
fn parse_status(v: &Value) -> Status {
    let savings = &v["savings"];
    let session = {
        let s = &v["session"];
        if s.is_object() {
            Some(SessionStats {
                session_id: text_of(&s["session_id"]),
                estimated_tokens_saved: u64_of(&s["estimated_tokens_saved"]),
                direct_calls: u64_of(&s["direct_calls"]),
                cli_calls: u64_of(&s["cli_calls"]),
                cache_read_tokens: u64_of(&s["direct_cache_read_tokens"]),
                cache_hit_rate: f64_of(&s["cache_hit_rate"]),
            })
        } else {
            None
        }
    };
    let config_errors = v["config_errors"]
        .as_array()
        .map(|a| a.iter().map(text_of).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();
    Status {
        ok: v["ok"].as_bool().unwrap_or(false),
        enabled: v["enabled"].as_bool().unwrap_or(true),
        route: text_of(&v["route"]),
        provider: text_of(&v["provider"]),
        model: text_of(&v["model"]),
        resolved_model: text_of(&v["resolved_model"]),
        direct_provider: text_of(&v["direct"]["provider"]),
        direct_registered: v["direct"]["registered"].as_bool().unwrap_or(false),
        cli_overhead_tokens: u64_of(&v["cli_overhead_tokens"]),
        cli_overhead_source: text_of(&v["cli_overhead_source"]),
        estimated_tokens_saved: u64_of(&savings["estimated_tokens_saved"]),
        direct_calls: u64_of(&savings["direct_calls"]),
        cli_calls: u64_of(&savings["cli_calls"]),
        cache_read_tokens: u64_of(&savings["direct_cache_read_tokens"]),
        cache_write_tokens: u64_of(&savings["direct_cache_write_tokens"]),
        cache_hit_rate: f64_of(&savings["cache_hit_rate"]),
        cli_usage_unreported: savings["cli_usage_unreported"].as_bool().unwrap_or(false),
        session,
        config_errors,
    }
}

fn route_label(route: &str) -> &'static str {
    match route {
        "direct" => "DIRECT (single stack)",
        "cli" => "CLI (double stack)",
        _ => "other",
    }
}

fn fmt_int(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn model_line(st: &Status) -> String {
    if st.resolved_model.is_empty() || st.resolved_model == st.model {
        st.model.clone()
    } else {
        format!("{} -> {}", st.model, st.resolved_model)
    }
}

#[derive(Default)]
pub(crate) struct State {
    rx: Option<Answer>,
    status: Option<Status>,
    loading: bool,
    error: String,
}

impl HermesApp {
    /// Called each time the user navigates to this screen: kick off the status read.
    pub(crate) fn onestack_open(&mut self) {
        self.onestack_load();
    }

    fn onestack_load(&mut self) {
        self.onestack.error.clear();
        self.onestack.loading = true;
        self.onestack.rx = Some(self.rest("GET", "/api/plugins/one-stack/status".into(), None));
    }

    fn onestack_poll(&mut self) {
        let mut done: Option<Result<Value, String>> = None;
        if let Some(rx) = &self.onestack.rx {
            if let Ok(r) = rx.try_recv() {
                done = Some(r);
            }
        }
        if let Some(r) = done {
            self.onestack.rx = None;
            self.onestack.loading = false;
            match r {
                Ok(v) => self.onestack.status = Some(parse_status(&v)),
                Err(e) => self.onestack.error = format!("Failed: {e}"),
            }
        }
    }

    pub(crate) fn onestack_ui(&mut self, ui: &mut egui::Ui) {
        self.onestack_poll();
        if self.header(ui, "One Stack") {
            return;
        }
        let wide = self.wide;
        self.status_line(ui);
        let (fg, sub, card, border) = if wide {
            (D_FG, D_SUB, D_CARD, D_BORDER)
        } else {
            (Color32::WHITE, MUTED, CARD, Color32::from_rgb(52, 52, 56))
        };
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!self.onestack.loading, egui::Button::new("Refresh"))
                .clicked()
            {
                self.onestack_load();
            }
            if self.onestack.loading {
                ui.spinner();
            }
            ui.label(
                RichText::new("/api/plugins/one-stack/status")
                    .monospace()
                    .color(sub)
                    .size(12.5),
            );
        });
        if !self.onestack.error.is_empty() {
            ui.add(
                egui::Label::new(
                    RichText::new(&self.onestack.error)
                        .color(Color32::LIGHT_RED)
                        .size(15.0),
                )
                .wrap(),
            );
        }
        let Some(st) = self.onestack.status.clone() else {
            if !self.onestack.loading && self.onestack.error.is_empty() {
                ui.label(
                    RichText::new("No status yet. Press Refresh.")
                        .color(sub)
                        .size(15.0),
                );
            }
            return;
        };

        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            // Route card
            egui::Frame::new()
                .fill(card)
                .corner_radius(10)
                .stroke(Stroke::new(1.0, border))
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Route").color(sub).size(13.0));
                        let (label, color) = if st.route == "direct" {
                            (route_label(&st.route), Color32::from_rgb(0x2e, 0xa0, 0x43))
                        } else if st.route == "cli" {
                            (route_label(&st.route), Color32::from_rgb(0xd2, 0x99, 0x22))
                        } else {
                            (route_label(&st.route), sub)
                        };
                        ui.label(RichText::new(label).color(color).size(18.0).strong());
                    });
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("{} · {}", st.provider, model_line(&st)))
                                .color(fg)
                                .size(15.0),
                        )
                        .wrap(),
                    );
                    let direct = if st.direct_registered {
                        "ready (Claude Code login)"
                    } else {
                        "not registered"
                    };
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!(
                                "one-stack target: {} — {}",
                                if st.direct_provider.is_empty() { "claude-direct" } else { &st.direct_provider },
                                direct
                            ))
                            .color(sub)
                            .size(13.5),
                        )
                        .wrap(),
                    );
                    if !st.enabled {
                        ui.label(
                            RichText::new("one-stack plugin is disabled in config (one_stack.enabled: false)")
                                .color(Color32::from_rgb(0xd2, 0x99, 0x22))
                                .size(13.5),
                        );
                    }
                });
            ui.add_space(6.0);

            // Savings + cache cards
            egui::Frame::new()
                .fill(card)
                .corner_radius(10)
                .stroke(Stroke::new(1.0, border))
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new("Estimated tokens saved").color(sub).size(13.0));
                    ui.label(
                        RichText::new(format!("~{} tokens", fmt_int(st.estimated_tokens_saved)))
                            .color(fg)
                            .size(22.0)
                            .strong(),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!(
                                "{} direct calls x {} CLI overhead tokens ({} CLI calls recorded)",
                                fmt_int(st.direct_calls),
                                fmt_int(st.cli_overhead_tokens),
                                fmt_int(st.cli_calls)
                            ))
                            .color(sub)
                            .size(13.0),
                        )
                        .wrap(),
                    );
                    if st.cli_usage_unreported {
                        ui.add(
                            egui::Label::new(
                                RichText::new(
                                    "CLI-route calls report 0 usage tokens (ACP client), so saved is an estimate from direct calls.",
                                )
                                .color(MUTED)
                                .size(12.5),
                            )
                            .wrap(),
                        );
                    }
                });
            ui.add_space(6.0);

            egui::Frame::new()
                .fill(card)
                .corner_radius(10)
                .stroke(Stroke::new(1.0, border))
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new("Prompt-cache hits").color(sub).size(13.0));
                    ui.label(
                        RichText::new(format!(
                            "{} read · {} written · {:.1}% hit rate",
                            fmt_int(st.cache_read_tokens),
                            fmt_int(st.cache_write_tokens),
                            st.cache_hit_rate * 100.0
                        ))
                        .color(fg)
                        .size(17.0),
                    );
                    if let Some(sess) = &st.session {
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!(
                                    "this session {}: saved ~{} · cache read {} ({:.1}%) · {} direct / {} cli calls",
                                    if sess.session_id.is_empty() { "—" } else { &sess.session_id },
                                    fmt_int(sess.estimated_tokens_saved),
                                    fmt_int(sess.cache_read_tokens),
                                    sess.cache_hit_rate * 100.0,
                                    fmt_int(sess.direct_calls),
                                    fmt_int(sess.cli_calls)
                                ))
                                .color(sub)
                                .size(13.0),
                            )
                            .wrap(),
                        );
                    }
                });
            ui.add_space(6.0);

            if !st.cli_overhead_source.is_empty() {
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("overhead source: {}", st.cli_overhead_source))
                            .color(MUTED)
                            .size(12.0),
                    )
                    .wrap(),
                );
            }
            if !st.config_errors.is_empty() {
                ui.add(
                    egui::Label::new(
                        RichText::new(format!(
                            "config errors: {}",
                            st.config_errors.join("; ")
                        ))
                        .color(Color32::LIGHT_RED)
                        .size(13.0),
                    )
                    .wrap(),
                );
            }
            if st.route != "direct" {
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(
                            "To flip: back up config.yaml, set model.provider: claude-direct and model.default: sonnet, then restart the gateway. Same Claude Code login, one stack.",
                        )
                        .color(sub)
                        .size(13.0),
                    )
                    .wrap(),
                );
            }
            if !st.ok && st.config_errors.is_empty() {
                ui.label(
                    RichText::new("Plugin answered not-ok.")
                        .color(Color32::from_rgb(0xd2, 0x99, 0x22))
                        .size(13.0),
                );
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Value {
        json!({
            "ok": true,
            "plugin": "one-stack",
            "version": "1.0.0",
            "enabled": true,
            "route": "cli",
            "provider": "claude-code-cli",
            "model": "sonnet",
            "resolved_model": "claude-sonnet-5-5",
            "direct": {"provider": "claude-direct", "registered": true, "login": "claude_code", "api_mode": "anthropic_messages", "base_url": "https://api.anthropic.com"},
            "cli_overhead_tokens": 19234,
            "cli_overhead_source": "median prompt of fresh Claude Code first calls",
            "savings": {
                "sessions": 2,
                "direct_calls": 3,
                "cli_calls": 1,
                "estimated_tokens_saved": 57702,
                "direct_cache_read_tokens": 48000,
                "direct_cache_write_tokens": 2000,
                "cache_hit_rate": 0.923,
                "cli_usage_unreported": true
            },
            "session": {
                "session_id": "local-abc",
                "estimated_tokens_saved": 19234,
                "direct_calls": 1,
                "cli_calls": 0,
                "direct_cache_read_tokens": 16000,
                "cache_hit_rate": 0.8
            },
            "config_errors": [],
            "generated_at": 1797612999.0
        })
    }

    #[test]
    fn parse_status_extracts_route_savings_and_cache() {
        let st = parse_status(&sample());
        assert!(st.ok && st.enabled);
        assert_eq!(st.route, "cli");
        assert_eq!(st.provider, "claude-code-cli");
        assert_eq!(st.model, "sonnet");
        assert_eq!(st.resolved_model, "claude-sonnet-5-5");
        assert!(st.direct_registered);
        assert_eq!(st.direct_provider, "claude-direct");
        assert_eq!(st.estimated_tokens_saved, 57702);
        assert_eq!(st.direct_calls, 3);
        assert_eq!(st.cli_calls, 1);
        assert_eq!(st.cache_read_tokens, 48000);
        assert!((st.cache_hit_rate - 0.923).abs() < 1e-9);
        assert!(st.cli_usage_unreported);
        let sess = st.session.expect("session present");
        assert_eq!(sess.session_id, "local-abc");
        assert_eq!(sess.estimated_tokens_saved, 19234);
        assert_eq!(sess.cache_read_tokens, 16000);
    }

    #[test]
    fn parse_status_tolerates_missing_and_bad_fields() {
        let st = parse_status(
            &json!({"route": "direct", "config_errors": ["one_stack.enabled must be bool"]}),
        );
        assert_eq!(st.route, "direct");
        assert!(!st.ok);
        assert!(!st.direct_registered);
        assert_eq!(st.estimated_tokens_saved, 0);
        assert!(st.session.is_none());
        assert_eq!(st.config_errors.len(), 1);
        assert!(st.enabled); // absent enabled defaults to true
    }

    #[test]
    fn formatting_helpers() {
        assert_eq!(fmt_int(0), "0");
        assert_eq!(fmt_int(57702), "57,702");
        assert_eq!(fmt_int(19234), "19,234");
        let st = parse_status(&sample());
        assert_eq!(model_line(&st), "sonnet -> claude-sonnet-5-5");
        assert_eq!(route_label("direct"), "DIRECT (single stack)");
        assert_eq!(route_label("cli"), "CLI (double stack)");
    }
}
