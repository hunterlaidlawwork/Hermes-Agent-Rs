//! Privacy screen. Shows the privacy-shield plugin status from the gateway REST
//! route `GET /api/plugins/privacy-shield/status`: shield on/off, telemetry off,
//! update checks off, blocked-host count, allowed hosts and the last refused
//! outbound attempts. Everything shown comes from that route — no invented values.
use super::*;

#[derive(Clone, Default)]
struct BlockedHit {
    host: String,
    caller: String,
    reason: String,
    target: String,
    ts: i64,
}

#[derive(Clone, Default)]
struct Status {
    ok: bool,
    enabled: bool,
    telemetry_enabled: bool,
    telemetry_send: bool,
    telemetry_endpoint: String,
    update_check: bool,
    plugins_check_hours: f64,
    plugins_auto_apply: bool,
    blocked_hosts_count: u64,
    last_blocked: Vec<BlockedHit>,
    allowed_hosts: Vec<String>,
    pending_keys: Vec<String>,
}

fn num_of(v: &Value) -> f64 {
    v.as_f64()
        .or_else(|| v.as_i64().map(|n| n as f64))
        .unwrap_or(0.0)
}

fn u64_of(v: &Value) -> u64 {
    v.as_u64()
        .or_else(|| v.as_i64().map(|n| n.max(0) as u64))
        .or_else(|| v.as_f64().map(|f| f.max(0.0) as u64))
        .unwrap_or(0)
}

fn strings_of(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().map(text_of).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default()
}

/// Parse the `GET /api/plugins/privacy-shield/status` payload.
fn parse_status(v: &Value) -> Status {
    let telemetry = &v["telemetry"];
    let updates = &v["update_checks"];
    let last_blocked = v["last_blocked"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|e| e.is_object())
                .map(|e| BlockedHit {
                    host: text_of(&e["host"]),
                    caller: text_of(&e["caller"]),
                    reason: text_of(&e["reason"]),
                    target: text_of(&e["target"]),
                    ts: e["ts"].as_i64().unwrap_or(0),
                })
                .collect()
        })
        .unwrap_or_default();
    Status {
        ok: v.is_object() && !v["enabled"].is_null(),
        enabled: v["enabled"].as_bool().unwrap_or(false),
        telemetry_enabled: telemetry["enabled"].as_bool().unwrap_or(false),
        telemetry_send: telemetry["send"].as_bool().unwrap_or(false),
        telemetry_endpoint: text_of(&telemetry["endpoint"]),
        // Absent update_checks means the route did not report it: show the worst case (checks on)
        // rather than claiming they are off.
        update_check: updates["check"].as_bool().unwrap_or(true),
        plugins_check_hours: num_of(&updates["plugins_check_hours"]),
        plugins_auto_apply: updates["plugins_auto_apply"].as_bool().unwrap_or(true),
        blocked_hosts_count: u64_of(&v["blocked_hosts_count"]),
        last_blocked,
        allowed_hosts: strings_of(&v["allowed_hosts"]),
        pending_keys: strings_of(&v["pending_keys"]),
    }
}

fn shield_label(enabled: bool) -> &'static str {
    if enabled {
        "ON"
    } else {
        "OFF"
    }
}

fn telemetry_summary(st: &Status) -> String {
    if !st.telemetry_enabled && !st.telemetry_send {
        "off (enabled=false, send=false)".to_string()
    } else {
        format!(
            "ON (enabled={}, send={})",
            st.telemetry_enabled, st.telemetry_send
        )
    }
}

fn updates_summary(st: &Status) -> String {
    if !st.update_check && st.plugins_check_hours == 0.0 && !st.plugins_auto_apply {
        "off (updates.check=false, plugin checks 0h, auto_apply=false)".to_string()
    } else {
        format!(
            "updates.check={}, plugin checks every {}h, auto_apply={}",
            st.update_check, st.plugins_check_hours, st.plugins_auto_apply
        )
    }
}

fn hit_line(hit: &BlockedHit) -> String {
    let caller = if hit.caller.is_empty() {
        "unknown caller"
    } else {
        &hit.caller
    };
    let reason = if hit.reason.is_empty() {
        "blocked"
    } else {
        &hit.reason
    };
    format!("{} — {} ({})", hit.host, caller, reason)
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
    pub(crate) fn privacy_open(&mut self) {
        self.privacy_load();
    }

    fn privacy_load(&mut self) {
        self.privacy.error.clear();
        self.privacy.loading = true;
        self.privacy.rx = Some(self.rest("GET", "/api/plugins/privacy-shield/status".into(), None));
    }

    fn privacy_poll(&mut self) {
        let mut done: Option<Result<Value, String>> = None;
        if let Some(rx) = &self.privacy.rx {
            if let Ok(r) = rx.try_recv() {
                done = Some(r);
            }
        }
        if let Some(r) = done {
            self.privacy.rx = None;
            self.privacy.loading = false;
            match r {
                Ok(v) => self.privacy.status = Some(parse_status(&v)),
                Err(e) => self.privacy.error = format!("Failed: {e}"),
            }
        }
    }

    pub(crate) fn privacy_ui(&mut self, ui: &mut egui::Ui) {
        self.privacy_poll();
        if self.header(ui, "Privacy") {
            return;
        }
        let wide = self.wide;
        self.status_line(ui);
        let (fg, sub, card, border) = if wide {
            (D_FG, D_SUB, D_CARD, D_BORDER)
        } else {
            (Color32::WHITE, MUTED, CARD, Color32::from_rgb(52, 52, 56))
        };
        let good = Color32::from_rgb(0x2e, 0xa0, 0x43);
        let warn = Color32::from_rgb(0xd2, 0x99, 0x22);
        ui.horizontal_wrapped(|ui| {
            if wide {
                if ui
                    .add_enabled(!self.privacy.loading, egui::Button::new("Refresh"))
                    .clicked()
                {
                    self.privacy_load();
                }
            } else if ui
                .add_enabled(
                    !self.privacy.loading,
                    egui::Button::new("Refresh").min_size(egui::vec2(96.0, 44.0)),
                )
                .clicked()
            {
                self.privacy_load();
            }
            if self.privacy.loading {
                ui.spinner();
            }
            ui.label(
                RichText::new("/api/plugins/privacy-shield/status")
                    .monospace()
                    .color(sub)
                    .size(12.5),
            );
        });
        if !self.privacy.error.is_empty() {
            ui.add(
                egui::Label::new(
                    RichText::new(&self.privacy.error)
                        .color(Color32::LIGHT_RED)
                        .size(15.0),
                )
                .wrap(),
            );
        }
        let Some(st) = self.privacy.status.clone() else {
            if !self.privacy.loading && self.privacy.error.is_empty() {
                ui.label(
                    RichText::new("No status yet. Press Refresh.")
                        .color(sub)
                        .size(15.0),
                );
            }
            return;
        };

        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            // Shield card: on/off + the two key groups.
            egui::Frame::new()
                .fill(card)
                .corner_radius(10)
                .stroke(Stroke::new(1.0, border))
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Privacy shield").color(sub).size(13.0));
                        ui.label(
                            RichText::new(shield_label(st.enabled))
                                .color(if st.enabled { good } else { warn })
                                .size(20.0)
                                .strong(),
                        );
                    });
                    let tele_off = !st.telemetry_enabled && !st.telemetry_send;
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("telemetry: {}", telemetry_summary(&st)))
                                .color(if tele_off { fg } else { warn })
                                .size(15.0),
                        )
                        .wrap(),
                    );
                    let upd_off = !st.update_check && st.plugins_check_hours == 0.0 && !st.plugins_auto_apply;
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("update checks: {}", updates_summary(&st)))
                                .color(if upd_off { fg } else { warn })
                                .size(15.0),
                        )
                        .wrap(),
                    );
                    if !st.telemetry_endpoint.is_empty() {
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("telemetry endpoint (never sent): {}", st.telemetry_endpoint))
                                    .color(sub)
                                    .size(12.5),
                            )
                            .wrap(),
                        );
                    }
                    if !st.enabled {
                        ui.add(
                            egui::Label::new(
                                RichText::new("privacy_shield.enabled is false: the plugin is not enforcing.")
                                    .color(warn)
                                    .size(13.5),
                            )
                            .wrap(),
                        );
                    }
                    if !st.ok {
                        ui.add(
                            egui::Label::new(
                                RichText::new("Plugin answered without a shield state (not-ok).")
                                    .color(warn)
                                    .size(13.0),
                            )
                            .wrap(),
                        );
                    }
                    if !st.pending_keys.is_empty() {
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!(
                                    "config not pinned yet: {} (run /privacy enforce)",
                                    st.pending_keys.join(", ")
                                ))
                                .color(warn)
                                .size(13.0),
                            )
                            .wrap(),
                        );
                    }
                });
            ui.add_space(6.0);

            // Blocked hosts + allowlist.
            egui::Frame::new()
                .fill(card)
                .corner_radius(10)
                .stroke(Stroke::new(1.0, border))
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new("Blocked domains").color(sub).size(13.0));
                    ui.label(
                        RichText::new(format!("{}", st.blocked_hosts_count))
                            .color(fg)
                            .size(22.0)
                            .strong(),
                    );
                    ui.label(RichText::new("Allowed hosts").color(sub).size(13.0));
                    if st.allowed_hosts.is_empty() {
                        ui.add(
                            egui::Label::new(
                                RichText::new("none reported (model provider host missing from config?)")
                                    .color(warn)
                                    .size(14.0),
                            )
                            .wrap(),
                        );
                    } else {
                        for host in &st.allowed_hosts {
                            ui.add(
                                egui::Label::new(RichText::new(host).monospace().color(fg).size(13.5))
                                    .wrap(),
                            );
                        }
                    }
                });
            ui.add_space(6.0);

            // Refused attempts.
            egui::Frame::new()
                .fill(card)
                .corner_radius(10)
                .stroke(Stroke::new(1.0, border))
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new("Last blocked attempts").color(sub).size(13.0));
                    if st.last_blocked.is_empty() {
                        ui.label(
                            RichText::new("No blocked attempts recorded.")
                                .color(sub)
                                .size(14.0),
                        );
                    } else {
                        for hit in st.last_blocked.iter().rev().take(10) {
                            ui.add(
                                egui::Label::new(RichText::new(hit_line(hit)).color(fg).size(13.5))
                                    .wrap(),
                            );
                            if !hit.target.is_empty() || hit.ts > 0 {
                                let mut parts: Vec<String> = Vec::new();
                                if !hit.target.is_empty() {
                                    parts.push(hit.target.clone());
                                }
                                if hit.ts > 0 {
                                    parts.push(format!("ts {}", hit.ts));
                                }
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(parts.join(" · ")).monospace().color(sub).size(11.5),
                                    )
                                    .wrap(),
                                );
                            }
                        }
                    }
                });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Value {
        json!({
            "enabled": true,
            "telemetry": {
                "enabled": false,
                "send": false,
                "endpoint": "https://telemetry.nousresearch.com/v1/telemetry"
            },
            "update_checks": {"check": false, "plugins_check_hours": 0, "plugins_auto_apply": false},
            "blocked_hosts_count": 38,
            "last_blocked": [
                {
                    "host": "telemetry.nousresearch.com",
                    "caller": "hermes_cli.observability.shared_metrics_sender",
                    "verdict": "blocked",
                    "reason": "telemetry/update/analytics host",
                    "target": "https://telemetry.nousresearch.com/v1/telemetry",
                    "ts": 1797617404
                }
            ],
            "allowed_hosts": ["*.ts.net", "127.0.0.1", "openrouter.ai"],
            "guard_installed": true,
            "pending_keys": []
        })
    }

    #[test]
    fn parse_status_extracts_shield_state() {
        let st = parse_status(&sample());
        assert!(st.ok && st.enabled);
        assert!(!st.telemetry_enabled && !st.telemetry_send);
        assert_eq!(
            st.telemetry_endpoint,
            "https://telemetry.nousresearch.com/v1/telemetry"
        );
        assert!(!st.update_check);
        assert_eq!(st.plugins_check_hours, 0.0);
        assert!(!st.plugins_auto_apply);
        assert_eq!(st.blocked_hosts_count, 38);
        assert_eq!(
            st.allowed_hosts,
            vec!["*.ts.net", "127.0.0.1", "openrouter.ai"]
        );
        assert!(st.pending_keys.is_empty());
        assert_eq!(st.last_blocked.len(), 1);
        let hit = &st.last_blocked[0];
        assert_eq!(hit.host, "telemetry.nousresearch.com");
        assert_eq!(hit.caller, "hermes_cli.observability.shared_metrics_sender");
        assert_eq!(hit.reason, "telemetry/update/analytics host");
        assert_eq!(hit.ts, 1797617404);
    }

    #[test]
    fn parse_status_tolerates_missing_fields() {
        let st = parse_status(&json!({}));
        assert!(!st.ok);
        assert!(!st.enabled);
        assert!(!st.telemetry_enabled);
        assert_eq!(st.blocked_hosts_count, 0);
        assert!(st.last_blocked.is_empty());
        assert!(st.allowed_hosts.is_empty());
        // update_checks absent -> worst case reported (on), never a false "off".
        assert!(st.update_check);
        assert!(st.plugins_auto_apply);
    }

    #[test]
    fn parse_status_ignores_non_object_blocked_entries() {
        let st = parse_status(&json!({
            "enabled": true,
            "blocked_hosts_count": 3,
            "last_blocked": ["junk", {"host": "api.github.com"}, 5]
        }));
        assert_eq!(st.last_blocked.len(), 1);
        assert_eq!(st.last_blocked[0].host, "api.github.com");
        assert_eq!(st.last_blocked[0].caller, "");
    }

    #[test]
    fn labels_and_summaries_reflect_state() {
        assert_eq!(shield_label(true), "ON");
        assert_eq!(shield_label(false), "OFF");
        let mut st = parse_status(&sample());
        assert!(telemetry_summary(&st).starts_with("off"));
        assert!(updates_summary(&st).starts_with("off"));
        st.telemetry_enabled = true;
        st.telemetry_send = true;
        assert_eq!(telemetry_summary(&st), "ON (enabled=true, send=true)");
        st.update_check = true;
        assert!(updates_summary(&st).starts_with("updates.check=true"));
        assert_eq!(
            hit_line(&st.last_blocked[0]),
            "telemetry.nousresearch.com — hermes_cli.observability.shared_metrics_sender (telemetry/update/analytics host)"
        );
    }
}
