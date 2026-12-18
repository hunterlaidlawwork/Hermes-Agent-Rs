//! LittleBit screen: LittleBit-Hermes, the abstain-first local skill runtime
//! (~/Projects/littlebit-hermes-rs).
//!
//! Integration route: the crate ships a hub HTTP server (`littlebit serve`, port 11437) and a
//! CLI whose every command prints JSON. Its library crates depend on rusqlite bundled, which
//! fails `cargo check --lib --target aarch64-linux-android` without the NDK (cc-rs cannot find
//! aarch64-linux-android-clang), so WORKERS.md section 4 rule 2 does not allow a path
//! dependency; this screen uses the crate's own hub and CLI surfaces instead.
//! State, packs and serving go through the hub on the PC; the dataset builds the hub does not
//! expose run the `littlebit` binary on the gateway machine through `shell.exec`, so the same
//! code works on phone and desktop.

use super::*;
use std::time::Instant;

const HUB_PORT: u16 = 11437;
/// Where the installed LittleBit keeps its data (README health line uses this root).
const DEFAULT_ROOT: &str = "~/.local/share/littlebit";
const DEFAULT_OUT: &str = "~/.local/share/littlebit/littlebit3/datasets/distill.jsonl";
/// gateway `shell.exec` has a fixed 30 s limit (`_captured_exec(..., 30, shell=True)`).
const SHELL_NOTE: &str = "Runs littlebit on the gateway machine via shell.exec. The gateway stops shell commands after 30 s, so a longer build ends as a timeout error - run it in the PC terminal instead.";

/// Result kinds, so the head line matches what the hub/CLI actually returned.
const K_SERVE: &str = "serve";
const K_STOP: &str = "stop";
const K_INSTALL: &str = "install";
const K_VERIFY: &str = "verify";
const K_BUILD: &str = "build";
const K_TRACES: &str = "traces";

type HubAnswer = Receiver<Result<(bool, String), String>>;

#[derive(Clone)]
struct PackRow {
    id: String,
    name: String,
    domain: String,
    desc: String,
    skills: u64,
    examples: u64,
}

struct Progress {
    label: String,
    t0: Instant,
}

struct RunOut {
    label: String,
    ok: bool,
    head: String,
    text: String,
    secs: u64,
}

/// All state for this screen lives here; add fields (receivers, lists, form text) as needed.
#[derive(Default)]
pub(crate) struct State {
    hub: String,
    health: Option<Result<(), String>>,
    health_rx: Option<HubAnswer>,
    srv: Option<Result<Value, String>>,
    srv_rx: Option<HubAnswer>,
    packs: Vec<PackRow>,
    packs_loaded: bool,
    packs_rx: Option<HubAnswer>,
    /// (total, mastered, learning, untrained) from /api/reflex/ledger.
    counts: Option<(u64, u64, u64, u64)>,
    ledger_rx: Option<HubAnswer>,
    models: Vec<String>,
    models_note: Option<String>,
    models_want: bool,
    models_rx: Option<Answer>,
    model: String,
    port: String,
    serve_rx: Option<HubAnswer>,
    stop_rx: Option<HubAnswer>,
    install_rx: Option<HubAnswer>,
    install_id: Option<String>,
    verify_rx: Option<HubAnswer>,
    confirm_install: Option<String>,
    /// One action at a time; label + start time for the spinner.
    progress: Option<Progress>,
    out: Option<RunOut>,
    root: String,
    out_path: String,
    scope: usize,
    dist_packs: String,
    build_rx: Option<Answer>,
    traces_rx: Option<Answer>,
}

/// Host part of the gateway address; the LittleBit hub runs on the same machine.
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

fn hub_from_base(base: &str) -> String {
    let h = host_of(base);
    let h = if h.is_empty() {
        "127.0.0.1".to_string()
    } else {
        h
    };
    let h = if h.contains(':') { format!("[{h}]") } else { h };
    format!("http://{h}:{HUB_PORT}")
}

fn parse_json(body: &str) -> Result<Value, String> {
    serde_json::from_str::<Value>(body).map_err(|e| format!("bad JSON from hub: {e}"))
}

/// Pull the JSON object the `littlebit` CLI printed (it prints only the JSON report).
fn parse_json_obj(s: &str) -> Option<Value> {
    let t = s.trim();
    if let Ok(v) = serde_json::from_str::<Value>(t) {
        if v.is_object() {
            return Some(v);
        }
    }
    let start = t.find('{')?;
    let end = t.rfind('}')?;
    if end <= start {
        return None;
    }
    serde_json::from_str::<Value>(&t[start..=end])
        .ok()
        .filter(|v| v.is_object())
}

/// Single-quote for sh, the way Files does it in lib.rs.
fn shq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Keep a leading `~` expandable by the shell while quoting the rest.
fn q_path(p: &str) -> String {
    let p = p.trim();
    if p == "~" {
        return "~".into();
    }
    if let Some(rest) = p.strip_prefix("~/") {
        return format!("~/{}", shq(rest));
    }
    shq(p)
}

fn root_or_default(s: &str) -> &str {
    let t = s.trim();
    if t.is_empty() {
        DEFAULT_ROOT
    } else {
        t
    }
}

/// List the `.gguf` files the crate's runtime would resolve under `<root>/models`.
fn models_cmd(root: &str) -> String {
    let r = q_path(root_or_default(root));
    format!("find {r}/models -type f -name '*.gguf' 2>/dev/null | sort | head -50")
}

/// `littlebit [--root R] distill build --out FILE --scope S [--packs a,b]` (cli main.rs).
fn distill_cmd(root: &str, out: &str, scope: &str, packs: &[String]) -> String {
    let mut c = format!(
        "littlebit --root {} distill build --out {} --scope {}",
        q_path(root_or_default(root)),
        q_path(out),
        shq(scope)
    );
    let list: Vec<&str> = packs
        .iter()
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .collect();
    if !list.is_empty() {
        c.push_str(&format!(" --packs {}", shq(&list.join(","))));
    }
    c
}

fn traces_cmd(root: &str, out: &str) -> String {
    format!(
        "littlebit --root {} distill traces --out {}",
        q_path(root_or_default(root)),
        q_path(out)
    )
}

fn model_lines(out: &str) -> Vec<String> {
    out.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

fn base_name(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

fn parse_packs(v: &Value) -> Vec<PackRow> {
    v["packs"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| PackRow {
            id: text_of(&p["pack_id"]),
            name: text_of(&p["name"]),
            domain: text_of(&p["domain"]),
            desc: text_of(&p["description"]),
            skills: p["skill_count"].as_u64().unwrap_or(0),
            examples: p["example_count"].as_u64().unwrap_or(0),
        })
        .filter(|p| !p.id.is_empty())
        .collect()
}

/// Counts from the ledger JSON (`skills` map with a per-record `status` field).
fn count_ledger(v: &Value) -> (u64, u64, u64, u64) {
    let Some(map) = v["skills"].as_object() else {
        return (0, 0, 0, 0);
    };
    let (mut mastered, mut learning, mut untrained) = (0u64, 0u64, 0u64);
    for r in map.values() {
        match r["status"].as_str().unwrap_or("") {
            "mastered" => mastered += 1,
            "learning" => learning += 1,
            "untrained" => untrained += 1,
            _ => {}
        }
    }
    (map.len() as u64, mastered, learning, untrained)
}

/// Plain lines for `/api/status` (`runtime::get_server_status`), real fields only.
fn serving_lines(v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let l = &v["linux"];
    let port = l["port"].as_u64().unwrap_or(0);
    if l["running"].as_bool() == Some(true) {
        let pid = l["pid"]
            .as_i64()
            .map(|p| format!("pid {p}"))
            .unwrap_or_else(|| "pid unknown".into());
        out.push(
            format!(
                "Local server running · {pid} · port {port} · {}",
                l["base_url"].as_str().unwrap_or("")
            )
            .trim_end_matches(" · ")
            .to_string(),
        );
    } else if l["foreign"].as_bool() == Some(true) {
        let alias = l["foreign_alias"].as_str().unwrap_or("");
        let who = if alias.is_empty() {
            "an unidentified process".to_string()
        } else {
            format!("model {alias}")
        };
        out.push(format!(
            "Port {port} is served by {who}, which littlebit did not start."
        ));
    } else {
        out.push(format!("Local server stopped (port {port})."));
    }
    for (key, label) in [
        ("model_path", "Model"),
        ("alias", "Alias"),
        ("log_file", "Log"),
    ] {
        let val = l[key].as_str().unwrap_or("");
        if !val.is_empty() {
            out.push(format!("{label}: {val}"));
        }
    }
    let loaded: Vec<&str> = l["loaded_models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str())
        .collect();
    if !loaded.is_empty() {
        out.push(format!("Loaded models: {}", loaded.join(", ")));
    }
    let b = &v["s25_ultra_bridge"];
    let bp = b["port"].as_u64().unwrap_or(0);
    if b["running"].as_bool() == Some(true) {
        out.push(
            format!(
                "S25 Ultra bridge running · port {bp} · {}",
                b["base_url"].as_str().unwrap_or("")
            )
            .trim_end_matches(" · ")
            .to_string(),
        );
        let mn = b["model_name"].as_str().unwrap_or("");
        if !mn.is_empty() {
            out.push(format!("Bridge model: {mn}"));
        }
    } else {
        out.push(format!("S25 Ultra bridge stopped (port {bp})."));
    }
    out
}

/// Short honest head line for a hub/CLI JSON report.
fn result_head(kind: &str, v: &Value) -> String {
    match kind {
        K_SERVE => {
            if v["ok"].as_bool() == Some(true) {
                let pid = v["pid"]
                    .as_i64()
                    .map(|p| format!("pid {p}"))
                    .unwrap_or_else(|| "pid unknown".into());
                format!("Started {pid} · {}", v["base_url"].as_str().unwrap_or(""))
                    .trim_end_matches(" ·")
                    .to_string()
            } else {
                format!(
                    "Not started: {}",
                    v["error"].as_str().unwrap_or("hub gave no reason")
                )
            }
        }
        K_STOP => {
            if v["stopped"].as_bool() == Some(true) {
                match v["pid"].as_i64() {
                    Some(p) => format!("Stopped the server this installation started (pid {p})."),
                    None => "Stopped: reaped an orphan llama-server on the port.".into(),
                }
            } else {
                "Nothing was running on that port.".into()
            }
        }
        K_INSTALL => format!(
            "{} skill(s) registered as learning from pack {} · {} example(s) staged to {}",
            v["installed_skills"].as_array().map_or(0, |a| a.len()),
            v["pack_id"].as_str().unwrap_or("?"),
            v["examples_staged"].as_u64().unwrap_or(0),
            v["examples_file"].as_str().unwrap_or("?"),
        ),
        K_VERIFY => {
            let n = v["pack_count"].as_u64().unwrap_or(0);
            let bad: Vec<String> = v["reports"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|r| r["ok"].as_bool() != Some(true))
                .map(|r| r["pack_id"].as_str().unwrap_or("?").to_string())
                .collect();
            if bad.is_empty() {
                format!("{n} pack(s) verified: all ok.")
            } else {
                format!("{n} pack(s) verified; failed: {}", bad.join(", "))
            }
        }
        K_BUILD => format!(
            "Dataset build ok={} · {} example(s) · {}",
            v["ok"].as_bool().unwrap_or(false),
            v["total_examples"].as_u64().unwrap_or(0),
            v["dataset_path"].as_str().unwrap_or("?"),
        ),
        K_TRACES => format!(
            "Trace export ok={} · {} sample(s) · {}",
            v["ok"].as_bool().unwrap_or(false),
            v["exported_samples"].as_u64().unwrap_or(0),
            v["out_jsonl"].as_str().unwrap_or("?"),
        ),
        _ => String::new(),
    }
}

fn hub_out(label: String, kind: &str, body: &str, secs: u64) -> RunOut {
    match serde_json::from_str::<Value>(body) {
        Ok(v) => {
            let ok = v["ok"].as_bool().unwrap_or(true);
            let head = result_head(kind, &v);
            let mut text = serde_json::to_string_pretty(&v).unwrap_or_else(|_| body.to_string());
            if let Some(h) = v["hint"].as_str() {
                if !h.trim().is_empty() {
                    text.push_str(&format!("\nhint: {h}"));
                }
            }
            RunOut {
                label,
                ok,
                head,
                text,
                secs,
            }
        }
        Err(_) => RunOut {
            label,
            ok: false,
            head: "Hub answered non-JSON.".into(),
            text: body.trim().to_string(),
            secs,
        },
    }
}

/// Result of a gateway `shell.exec` call: `{stdout, stderr, code}` or `{blocked, hint}`.
fn shell_out(label: String, kind: &str, r: Result<Value, String>, secs: u64) -> RunOut {
    match r {
        Err(e) => RunOut {
            label,
            ok: false,
            head: String::new(),
            text: e,
            secs,
        },
        Ok(v) => {
            if v["blocked"].as_bool() == Some(true) {
                return RunOut {
                    label,
                    ok: false,
                    head: "Blocked by the gateway.".into(),
                    text: text_of(&v["hint"]),
                    secs,
                };
            }
            let code = v["code"].as_i64().unwrap_or(-1);
            let stdout = text_of(&v["stdout"]);
            let stderr = text_of(&v["stderr"]);
            let parsed = parse_json_obj(&stdout);
            let head = match &parsed {
                Some(p) if code == 0 => result_head(kind, p),
                _ => {
                    let err = parsed
                        .as_ref()
                        .and_then(|p| p["error"].as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let msg = if err.is_empty() {
                        stderr.trim().to_string()
                    } else {
                        err
                    };
                    if msg.is_empty() {
                        format!("exit code {code}")
                    } else {
                        format!("exit code {code}: {msg}")
                    }
                }
            };
            let ok = code == 0
                && parsed
                    .as_ref()
                    .map(|p| p["ok"].as_bool() != Some(false))
                    .unwrap_or(true);
            let mut text = stdout.trim().to_string();
            if !stderr.trim().is_empty() {
                if !text.is_empty() {
                    text.push_str("\n\n");
                }
                text.push_str("stderr:\n");
                text.push_str(stderr.trim());
            }
            RunOut {
                label,
                ok,
                head,
                text,
                secs,
            }
        }
    }
}

/// Header text for an HTTP error body from the hub: prefer its own `error` field.
fn hub_error(status: u16, body: &str) -> String {
    let msg = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["error"].as_str().map(str::to_string))
        .unwrap_or_else(|| body.trim().to_string());
    format!("HTTP {status}: {msg}")
}

/// One call to the hub on a worker thread. Ok((http_ok, body)); HTTP errors are Err.
fn hub_spawn(
    ctx: &egui::Context,
    hub: &str,
    method: &'static str,
    path: String,
    body: Option<Value>,
    wait: Duration,
) -> HubAnswer {
    let (tx, rx) = std::sync::mpsc::channel();
    let (ctx, url) = (
        ctx.clone(),
        format!("{}{path}", hub.trim().trim_end_matches('/')),
    );
    std::thread::spawn(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(wait))
            .http_status_as_error(false)
            .build()
            .into();
        let r = match (method, body) {
            ("POST", Some(b)) => agent.post(&url).send_json(&b),
            ("POST", None) => agent.post(&url).send_empty(),
            _ => agent.get(&url).call(),
        };
        let res = match r {
            Err(e) => Err(format!("hub unreachable at {url}: {e}")),
            Ok(mut resp) => {
                let status = resp.status();
                match resp.body_mut().read_to_string() {
                    Ok(body) if status.is_success() => Ok((true, body)),
                    Ok(body) => Err(hub_error(status.as_u16(), &body)),
                    Err(e) => Err(format!("HTTP {status}: unreadable body ({e})")),
                }
            }
        };
        let _ = tx.send(res);
        ctx.request_repaint();
    });
    rx
}

/// One action result card, wide or phone look.
fn show_out(ui: &mut egui::Ui, o: &RunOut, wide: bool, copy: &mut bool) {
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        let (word, c) = if o.ok {
            ("OK", Color32::LIGHT_GREEN)
        } else {
            ("FAILED", Color32::LIGHT_RED)
        };
        ui.label(
            RichText::new(format!("{} - {word} after {}s", o.label, o.secs))
                .color(c)
                .strong(),
        );
        if ui
            .add_sized([80.0, 40.0], egui::Button::new("Copy"))
            .clicked()
        {
            *copy = true;
        }
    });
    if !o.head.is_empty() {
        ui.add(egui::Label::new(RichText::new(&o.head).size(14.0)).wrap());
    }
    egui::Frame::new()
        .fill(if wide { D_BG } else { Color32::BLACK })
        .corner_radius(10.0)
        .inner_margin(8.0)
        .show(ui, |ui| {
            egui::ScrollArea::both()
                .max_height(300.0)
                .id_salt("littlebit_out")
                .show(ui, |ui| {
                    let t = if o.text.trim().is_empty() {
                        "(no output)"
                    } else {
                        o.text.as_str()
                    };
                    ui.add(egui::Label::new(RichText::new(t).monospace().size(12.0)).extend());
                });
        });
}

impl HermesApp {
    /// Called each time the user navigates to this screen: kick off loads here.
    pub(crate) fn littlebit_open(&mut self) {
        if self.littlebit.hub.trim().is_empty() {
            self.littlebit.hub = hub_from_base(&self.settings.base_url);
        }
        if self.littlebit.root.trim().is_empty() {
            self.littlebit.root = DEFAULT_ROOT.into();
        }
        if self.littlebit.out_path.trim().is_empty() {
            self.littlebit.out_path = DEFAULT_OUT.into();
        }
        self.littlebit_refresh();
    }

    fn littlebit_refresh(&mut self) {
        let (ctx, hub) = (self.ctx.clone(), self.littlebit.hub.clone());
        let s = &mut self.littlebit;
        s.health = None;
        s.health_rx = Some(hub_spawn(
            &ctx,
            &hub,
            "GET",
            "/api/health".into(),
            None,
            Duration::from_secs(5),
        ));
        s.srv_rx = Some(hub_spawn(
            &ctx,
            &hub,
            "GET",
            "/api/status".into(),
            None,
            Duration::from_secs(12),
        ));
        s.packs_rx = Some(hub_spawn(
            &ctx,
            &hub,
            "GET",
            "/api/reflex/packs".into(),
            None,
            Duration::from_secs(15),
        ));
        s.ledger_rx = Some(hub_spawn(
            &ctx,
            &hub,
            "GET",
            "/api/reflex/ledger".into(),
            None,
            Duration::from_secs(15),
        ));
        s.models_want = true;
        self.littlebit_load_models();
    }

    /// List local `.gguf` files on the gateway machine through `shell.exec`. Waits for the
    /// utility session (created by refresh()) before calling; retried from poll until then.
    fn littlebit_load_models(&mut self) {
        if self.littlebit.models_rx.is_some() {
            return;
        }
        let Some(c) = self.client.clone() else {
            self.littlebit.models_note = Some("Not connected to the gateway.".into());
            self.littlebit.models_want = false;
            return;
        };
        let Some(sid) = self.util_sid.clone() else {
            return;
        }; // utility session not ready yet
        let cmd = models_cmd(&self.littlebit.root);
        let rx = c.call("shell.exec", json!({"session_id": sid, "command": cmd}));
        let s = &mut self.littlebit;
        s.models_rx = Some(rx);
        s.models_want = false;
        s.models_note = None;
    }

    fn littlebit_start(&mut self) {
        if self.littlebit.progress.is_some() {
            return;
        }
        let model = self.littlebit.model.trim().to_string();
        if model.is_empty() {
            self.status = "Failed: enter a model name or path first".into();
            return;
        }
        let mut body = json!({"model": model});
        let port_s = self.littlebit.port.trim().to_string();
        if !port_s.is_empty() {
            match port_s.parse::<u16>() {
                Ok(p) => body["port"] = json!(p),
                Err(_) => {
                    self.status = format!("Failed: port '{port_s}' is not a number");
                    return;
                }
            }
        }
        let rx = hub_spawn(
            &self.ctx,
            &self.littlebit.hub,
            "POST",
            "/api/serve".into(),
            Some(body),
            Duration::from_secs(60),
        );
        let s = &mut self.littlebit;
        s.serve_rx = Some(rx);
        s.progress = Some(Progress {
            label: "Start model".into(),
            t0: Instant::now(),
        });
        s.out = None;
    }

    fn littlebit_stop(&mut self) {
        if self.littlebit.progress.is_some() {
            return;
        }
        let mut body = json!({});
        let port_s = self.littlebit.port.trim().to_string();
        if !port_s.is_empty() {
            match port_s.parse::<u16>() {
                Ok(p) => body["port"] = json!(p),
                Err(_) => {
                    self.status = format!("Failed: port '{port_s}' is not a number");
                    return;
                }
            }
        }
        let rx = hub_spawn(
            &self.ctx,
            &self.littlebit.hub,
            "POST",
            "/api/stop".into(),
            Some(body),
            Duration::from_secs(20),
        );
        let s = &mut self.littlebit;
        s.stop_rx = Some(rx);
        s.progress = Some(Progress {
            label: "Stop server".into(),
            t0: Instant::now(),
        });
        s.out = None;
    }

    fn littlebit_install(&mut self, id: &str) {
        if self.littlebit.progress.is_some() {
            return;
        }
        let rx = hub_spawn(
            &self.ctx,
            &self.littlebit.hub,
            "POST",
            "/api/reflex/install_pack".into(),
            Some(json!({"pack_id": id})),
            Duration::from_secs(30),
        );
        let s = &mut self.littlebit;
        s.install_rx = Some(rx);
        s.install_id = Some(id.to_string());
        s.progress = Some(Progress {
            label: format!("Install {id}"),
            t0: Instant::now(),
        });
        s.out = None;
    }

    fn littlebit_verify(&mut self) {
        if self.littlebit.progress.is_some() {
            return;
        }
        let rx = hub_spawn(
            &self.ctx,
            &self.littlebit.hub,
            "POST",
            "/api/packs/verify".into(),
            Some(json!({})),
            Duration::from_secs(60),
        );
        let s = &mut self.littlebit;
        s.verify_rx = Some(rx);
        s.progress = Some(Progress {
            label: "Verify packs".into(),
            t0: Instant::now(),
        });
        s.out = None;
    }

    /// Run a distill command through the gateway's `shell.exec` (same route on phone and desktop).
    fn littlebit_distill(&mut self, traces: bool) {
        if self.littlebit.progress.is_some() {
            return;
        }
        let out = self.littlebit.out_path.trim().to_string();
        if out.is_empty() {
            self.status = "Failed: output path is empty".into();
            return;
        }
        let Some(c) = self.client.clone() else {
            self.status = "Failed: not connected".into();
            return;
        };
        let Some(sid) = self.util_sid.clone() else {
            self.status = "Failed: no utility session yet, wait a moment and retry".into();
            return;
        };
        let (cmd, label) = if traces {
            (traces_cmd(&self.littlebit.root, &out), "Distill traces")
        } else {
            let packs: Vec<String> = self
                .littlebit
                .dist_packs
                .split(',')
                .map(|p| p.trim().to_string())
                .filter(|p| !p.is_empty())
                .collect();
            let scope = ["all", "parts", "focused"][self.littlebit.scope.min(2)];
            (
                distill_cmd(&self.littlebit.root, &out, scope, &packs),
                "Distill build",
            )
        };
        let rx = c.call("shell.exec", json!({"session_id": sid, "command": cmd}));
        let s = &mut self.littlebit;
        if traces {
            s.traces_rx = Some(rx);
        } else {
            s.build_rx = Some(rx);
        }
        s.progress = Some(Progress {
            label: label.to_string(),
            t0: Instant::now(),
        });
        s.out = None;
    }

    fn littlebit_poll(&mut self) {
        if self.littlebit.models_want && self.littlebit.models_rx.is_none() {
            self.littlebit_load_models();
        }
        let mut reload = false;
        {
            let s = &mut self.littlebit;
            if let Some(rx) = &s.health_rx {
                if let Ok(r) = rx.try_recv() {
                    s.health_rx = None;
                    s.health = Some(r.map(|_| ()));
                }
            }
            if let Some(rx) = &s.srv_rx {
                if let Ok(r) = rx.try_recv() {
                    s.srv_rx = None;
                    s.srv = Some(r.and_then(|(_, b)| parse_json(&b)));
                }
            }
            if let Some(rx) = &s.packs_rx {
                if let Ok(r) = rx.try_recv() {
                    s.packs_rx = None;
                    match r {
                        Ok((_, b)) => match parse_json(&b) {
                            Ok(v) => {
                                s.packs = parse_packs(&v);
                                s.packs_loaded = true;
                            }
                            Err(e) => {
                                s.packs.clear();
                                s.packs_loaded = false;
                                self.status = format!("Failed: packs: {e}");
                            }
                        },
                        Err(e) => {
                            s.packs.clear();
                            s.packs_loaded = false;
                            self.status = format!("Failed: {e}");
                        }
                    }
                }
            }
            if let Some(rx) = &s.ledger_rx {
                if let Ok(r) = rx.try_recv() {
                    s.ledger_rx = None;
                    if let Ok((_, b)) = r {
                        if let Ok(v) = parse_json(&b) {
                            s.counts = Some(count_ledger(&v));
                        }
                    }
                }
            }
            if let Some(rx) = &s.models_rx {
                if let Ok(r) = rx.try_recv() {
                    s.models_rx = None;
                    match r {
                        Ok(v) => {
                            let code = v["code"].as_i64().unwrap_or(0);
                            let out = text_of(&v["stdout"]);
                            let err = text_of(&v["stderr"]).trim().to_string();
                            s.models = model_lines(&out);
                            if s.models.is_empty() {
                                s.models_note = Some(if code != 0 && !err.is_empty() {
                                    format!("Failed: {err}")
                                } else {
                                    format!(
                                        "No .gguf files under {}/models.",
                                        root_or_default(&s.root)
                                    )
                                });
                            } else {
                                s.models_note = None;
                            }
                        }
                        Err(e) => {
                            s.models.clear();
                            s.models_note = Some(format!("Failed: models: {e}"));
                        }
                    }
                }
            }
            if let Some(rx) = &s.serve_rx {
                if let Ok(r) = rx.try_recv() {
                    s.serve_rx = None;
                    let secs = s.progress.take().map_or(0, |p| p.t0.elapsed().as_secs());
                    s.out = Some(match r {
                        Ok((_, b)) => hub_out("Start model".into(), K_SERVE, &b, secs),
                        Err(e) => RunOut {
                            label: "Start model".into(),
                            ok: false,
                            head: String::new(),
                            text: e,
                            secs,
                        },
                    });
                    reload = true;
                }
            }
            if let Some(rx) = &s.stop_rx {
                if let Ok(r) = rx.try_recv() {
                    s.stop_rx = None;
                    let secs = s.progress.take().map_or(0, |p| p.t0.elapsed().as_secs());
                    s.out = Some(match r {
                        Ok((_, b)) => hub_out("Stop server".into(), K_STOP, &b, secs),
                        Err(e) => RunOut {
                            label: "Stop server".into(),
                            ok: false,
                            head: String::new(),
                            text: e,
                            secs,
                        },
                    });
                    reload = true;
                }
            }
            if let Some(rx) = &s.install_rx {
                if let Ok(r) = rx.try_recv() {
                    s.install_rx = None;
                    let id = s.install_id.take().unwrap_or_default();
                    let secs = s.progress.take().map_or(0, |p| p.t0.elapsed().as_secs());
                    let label = if id.is_empty() {
                        "Install pack".to_string()
                    } else {
                        format!("Install {id}")
                    };
                    s.out = Some(match r {
                        Ok((_, b)) => hub_out(label, K_INSTALL, &b, secs),
                        Err(e) => RunOut {
                            label,
                            ok: false,
                            head: String::new(),
                            text: e,
                            secs,
                        },
                    });
                    reload = true;
                }
            }
            if let Some(rx) = &s.verify_rx {
                if let Ok(r) = rx.try_recv() {
                    s.verify_rx = None;
                    let secs = s.progress.take().map_or(0, |p| p.t0.elapsed().as_secs());
                    s.out = Some(match r {
                        Ok((_, b)) => hub_out("Verify packs".into(), K_VERIFY, &b, secs),
                        Err(e) => RunOut {
                            label: "Verify packs".into(),
                            ok: false,
                            head: String::new(),
                            text: e,
                            secs,
                        },
                    });
                }
            }
            if let Some(rx) = &s.build_rx {
                if let Ok(r) = rx.try_recv() {
                    s.build_rx = None;
                    let secs = s.progress.take().map_or(0, |p| p.t0.elapsed().as_secs());
                    s.out = Some(shell_out("Distill build".into(), K_BUILD, r, secs));
                }
            }
            if let Some(rx) = &s.traces_rx {
                if let Ok(r) = rx.try_recv() {
                    s.traces_rx = None;
                    let secs = s.progress.take().map_or(0, |p| p.t0.elapsed().as_secs());
                    s.out = Some(shell_out("Distill traces".into(), K_TRACES, r, secs));
                }
            }
        }
        if reload {
            self.littlebit_refresh();
        }
    }

    pub(crate) fn littlebit_ui(&mut self, ui: &mut egui::Ui) {
        if self.header(ui, "LittleBit") {
            return;
        }
        self.littlebit_poll();
        self.status_line(ui);
        let wide = self.wide;
        let card = if wide { D_CARD } else { CARD };
        let stroke = if wide {
            Stroke::new(1.0, D_BORDER)
        } else {
            Stroke::NONE
        };
        let sub = if wide { D_SUB } else { MUTED };
        let loading = self.littlebit.health_rx.is_some()
            || self.littlebit.packs_rx.is_some()
            || self.littlebit.srv_rx.is_some();
        let busy = self.littlebit.progress.is_some();

        // One action at a time; spinner stays visible above the scroll area.
        if let Some(p) = &self.littlebit.progress {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("{} ... {}s", p.label, p.t0.elapsed().as_secs()))
                            .size(14.0),
                    )
                    .wrap(),
                );
            });
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }

        let mut refresh = false;
        let mut start = false;
        let mut stop = false;
        let mut verify = false;
        let mut install: Option<String> = None;
        let mut ask_install: Option<String> = None;
        let mut cancel_install = false;
        let mut pick_model: Option<String> = None;
        let mut build = false;
        let mut traces = false;

        egui::Frame::new().fill(card).stroke(stroke).corner_radius(14.0).inner_margin(12.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("LittleBit hub").color(sub).size(14.0));
            ui.add(egui::TextEdit::singleline(&mut self.littlebit.hub).desired_width(f32::INFINITY).hint_text("http://host:11437"));
            ui.horizontal(|ui| {
                if ui.add_sized([110.0, 44.0], egui::Button::new("Reconnect")).clicked() {
                    refresh = true;
                }
                if loading {
                    ui.spinner();
                }
                match &self.littlebit.health {
                    Some(Ok(())) => ui.label(RichText::new("hub ok").color(Color32::LIGHT_GREEN)),
                    Some(Err(_)) => ui.label(RichText::new("hub not reachable").color(Color32::LIGHT_RED)),
                    None => ui.label(RichText::new("checking...").color(sub)),
                };
            });
            if let Some(Err(e)) = &self.littlebit.health {
                ui.add(egui::Label::new(RichText::new(e).color(Color32::LIGHT_RED).size(13.0)).wrap());
                ui.add(
                    egui::Label::new(
                        RichText::new(format!(
                            "Start it on the PC: littlebit --root {} serve  (hub on 127.0.0.1:{HUB_PORT}). Phone: use the PC's LAN or tailnet address.",
                            root_or_default(&self.littlebit.root)
                        ))
                        .color(sub)
                        .size(13.0),
                    )
                    .wrap(),
                );
            }
        });
        if refresh {
            self.littlebit_refresh();
        }
        ui.add_space(8.0);

        let mut copy = false;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            // ── Serving ────────────────────────────────────────────────────────────────
            ui.label(RichText::new("Serving").size(18.0).family(bold()));
            egui::Frame::new().fill(card).stroke(stroke).corner_radius(12.0).inner_margin(10.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                match &self.littlebit.srv {
                    None => {
                        let t = if self.littlebit.srv_rx.is_some() { "Loading status..." } else { "No status yet." };
                        ui.label(RichText::new(t).color(sub));
                    }
                    Some(Err(e)) => {
                        ui.add(egui::Label::new(RichText::new(format!("Status failed: {e}")).color(Color32::LIGHT_RED).size(13.0)).wrap());
                    }
                    Some(Ok(v)) => {
                        for line in serving_lines(v) {
                            ui.add(egui::Label::new(RichText::new(line).size(14.0)).wrap());
                        }
                    }
                }
            });
            ui.add_space(6.0);
            egui::Frame::new().fill(card).stroke(stroke).corner_radius(12.0).inner_margin(10.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Model to serve").color(sub).size(13.0));
                ui.add(egui::TextEdit::singleline(&mut self.littlebit.model).desired_width(f32::INFINITY).hint_text("name in models/ or a .gguf path"));
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.littlebit.port).desired_width(90.0).hint_text("port"));
                    let can_start = !self.littlebit.model.trim().is_empty() && !busy;
                    let go = ui.add_enabled_ui(can_start, |ui| ui.add_sized([96.0, 44.0], egui::Button::new("Start")));
                    if go.inner.clicked() {
                        start = true;
                    }
                    let go = ui.add_enabled_ui(!busy, |ui| ui.add_sized([96.0, 44.0], egui::Button::new("Stop")));
                    if go.inner.clicked() {
                        stop = true;
                    }
                });
                ui.add(egui::Label::new(RichText::new("Start = hub POST /api/serve {model, port?}; Stop = POST /api/stop {port?}. llama-server must already be installed under the LittleBit root.").color(sub).size(12.0)).wrap());
            });

            // ── Models ────────────────────────────────────────────────────────────────
            ui.add_space(10.0);
            ui.label(RichText::new("Local models").size(18.0).family(bold()));
            ui.add(egui::Label::new(RichText::new(format!("Scanned on the gateway machine: {}/models", root_or_default(&self.littlebit.root))).color(sub).size(12.0)).wrap());
            if self.littlebit.models.is_empty() {
                let t = match &self.littlebit.models_note {
                    Some(n) => n.clone(),
                    None => {
                        if self.littlebit.models_rx.is_some() || self.littlebit.models_want {
                            "Loading models...".into()
                        } else {
                            "No local models listed.".into()
                        }
                    }
                };
                let c = if t.starts_with("Failed") { Color32::LIGHT_RED } else { sub };
                ui.add(egui::Label::new(RichText::new(t).color(c).size(13.0)).wrap());
            } else {
                for m in &self.littlebit.models {
                    let label = format!("{}  ({})", base_name(m), m);
                    if ui.add_sized([ui.available_width().max(120.0), 40.0], egui::Button::new(RichText::new(label).size(13.0)).wrap()).clicked() {
                        pick_model = Some(m.clone());
                    }
                }
            }

            // ── Packs ─────────────────────────────────────────────────────────────────
            ui.add_space(10.0);
            ui.label(RichText::new(format!("Packs ({})", self.littlebit.packs.len())).size(18.0).family(bold()));
            if let Some((total, mastered, learning, untrained)) = self.littlebit.counts {
                let other = total.saturating_sub(mastered + learning + untrained);
                let mut line = format!("{total} skills: {mastered} mastered, {learning} learning, {untrained} untrained");
                if other > 0 {
                    line.push_str(&format!(", {other} other"));
                }
                ui.add(egui::Label::new(RichText::new(format!("{line}. Installing or hot-loading only makes skills learning; nothing runs until trained and eval-verified.")).color(sub).size(13.0)).wrap());
            }
            let vbusy = ui.add_enabled_ui(!busy && !self.littlebit.packs.is_empty(), |ui| ui.add_sized([150.0, 44.0], egui::Button::new("Verify all packs")));
            if vbusy.inner.clicked() {
                verify = true;
            }

            if let Some(id) = &self.littlebit.confirm_install {
                ui.add_space(6.0);
                egui::Frame::new().fill(card).stroke(Stroke::new(1.0, Color32::from_rgb(200, 150, 60))).corner_radius(14.0).inner_margin(12.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(format!("Install pack \"{id}\"?")).strong().size(17.0));
                    ui.add(egui::Label::new(RichText::new("Registers the pack's skills in the ledger as learning and stages its examples. They still abstain until trained and eval-verified.").color(sub)).wrap());
                    ui.horizontal(|ui| {
                        let go = ui.add_enabled_ui(!busy, |ui| ui.add_sized([120.0, 46.0], egui::Button::new("Install it")));
                        if go.inner.clicked() {
                            install = Some(id.clone());
                        }
                        if ui.add_sized([120.0, 46.0], egui::Button::new("Cancel")).clicked() {
                            cancel_install = true;
                        }
                    });
                });
            }

            if self.littlebit.packs.is_empty() {
                let t = if self.littlebit.packs_rx.is_some() {
                    "Loading packs..."
                } else if self.littlebit.packs_loaded {
                    "No packs in the hub's packs directory."
                } else {
                    "No packs loaded: hub not reachable."
                };
                ui.label(RichText::new(t).color(sub));
            }
            for p in &self.littlebit.packs {
                let installing = self.littlebit.install_id.as_deref() == Some(p.id.as_str()) && self.littlebit.install_rx.is_some();
                egui::Frame::new().fill(card).stroke(stroke).corner_radius(12.0).inner_margin(10.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width((ui.available_width() - 104.0).max(80.0));
                            ui.add(egui::Label::new(RichText::new(&p.name).size(16.0)).wrap());
                            ui.add(egui::Label::new(RichText::new(format!("{} · {} · {} skill(s) · {} example(s)", p.id, p.domain, p.skills, p.examples)).color(sub).size(13.0)).wrap());
                            if !p.desc.is_empty() {
                                ui.add(egui::Label::new(RichText::new(&p.desc).color(sub).size(12.0)).wrap());
                            }
                        });
                        let go = ui.add_enabled_ui(!busy, |ui| ui.add_sized([92.0, 44.0], egui::Button::new(if installing { "Installing" } else { "Install" })));
                        if go.inner.clicked() {
                            ask_install = Some(p.id.clone());
                        }
                    });
                });
                ui.add_space(4.0);
            }

            // ── Distill ───────────────────────────────────────────────────────────────
            ui.add_space(10.0);
            ui.label(RichText::new("Distill").size(18.0).family(bold()));
            egui::Frame::new().fill(card).stroke(stroke).corner_radius(12.0).inner_margin(10.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("LittleBit root on the PC (CLI --root; also where models/ is scanned)").color(sub).size(13.0));
                ui.add(egui::TextEdit::singleline(&mut self.littlebit.root).desired_width(f32::INFINITY).hint_text(DEFAULT_ROOT));
                ui.label(RichText::new("Output file").color(sub).size(13.0));
                ui.add(egui::TextEdit::singleline(&mut self.littlebit.out_path).desired_width(f32::INFINITY).hint_text(DEFAULT_OUT));
                ui.label(RichText::new("Scope").color(sub).size(13.0));
                ui.horizontal(|ui| {
                    for (i, label) in ["all", "parts", "focused"].iter().enumerate() {
                        if ui.selectable_label(self.littlebit.scope == i, *label).clicked() {
                            self.littlebit.scope = i;
                        }
                    }
                });
                ui.label(RichText::new("Packs (optional, comma separated)").color(sub).size(13.0));
                ui.add(egui::TextEdit::singleline(&mut self.littlebit.dist_packs).desired_width(f32::INFINITY).hint_text("e.g. writer,career"));
                ui.horizontal(|ui| {
                    let go = ui.add_enabled_ui(!busy, |ui| ui.add_sized([140.0, 44.0], egui::Button::new("Build dataset")));
                    if go.inner.clicked() {
                        build = true;
                    }
                    let go = ui.add_enabled_ui(!busy, |ui| ui.add_sized([140.0, 44.0], egui::Button::new("Export traces")));
                    if go.inner.clicked() {
                        traces = true;
                    }
                });
                ui.add(egui::Label::new(RichText::new(SHELL_NOTE).color(sub).size(12.0)).wrap());
            });

            // ── Last result ───────────────────────────────────────────────────────────
            if let Some(o) = &self.littlebit.out {
                ui.add_space(10.0);
                ui.label(RichText::new("Result").size(18.0).family(bold()));
                show_out(ui, o, wide, &mut copy);
            }
        });

        if cancel_install {
            self.littlebit.confirm_install = None;
        }
        if let Some(id) = ask_install {
            self.littlebit.confirm_install = Some(id);
        }
        if let Some(id) = install {
            self.littlebit.confirm_install = None;
            self.littlebit_install(&id);
        }
        if let Some(m) = pick_model {
            self.littlebit.model = m;
        }
        if start {
            self.littlebit_start();
        }
        if stop {
            self.littlebit_stop();
        }
        if verify {
            self.littlebit_verify();
        }
        if build {
            self.littlebit_distill(false);
        }
        if traces {
            self.littlebit_distill(true);
        }
        if copy {
            if let Some(o) = &self.littlebit.out {
                ui.ctx().copy_text(o.text.clone());
                self.status = "Copied output".into();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hub_url_from_gateway_address() {
        assert_eq!(
            hub_from_base("http://127.0.0.1:9120/"),
            "http://127.0.0.1:11437"
        );
        assert_eq!(
            hub_from_base("https://your-pc.your-tailnet.ts.net"),
            "http://your-pc.your-tailnet.ts.net:11437"
        );
        assert_eq!(
            hub_from_base("http://user@10.0.0.5:9120/x"),
            "http://10.0.0.5:11437"
        );
        assert_eq!(hub_from_base("http://[::1]:9120"), "http://[::1]:11437");
        assert_eq!(hub_from_base(""), "http://127.0.0.1:11437");
    }

    #[test]
    fn parses_packs_json_like_the_hub() {
        let v: Value = serde_json::json!({"packs": [
            {"pack_id": "career", "name": "Career Pack", "domain": "career", "description": "CV help", "skill_count": 21, "example_count": 10, "path": "/x/career.json"},
            {"name": "no id", "skill_count": 1}
        ]});
        let p = parse_packs(&v);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].id, "career");
        assert_eq!(p[0].skills, 21);
        assert_eq!(p[0].examples, 10);
        assert!(parse_packs(&serde_json::json!({})).is_empty());
    }

    #[test]
    fn counts_ledger_statuses_from_real_shape() {
        let v: Value = serde_json::json!({"schema_version": 1, "skills": {
            "a": {"status": "learning", "examples_collected": 3},
            "b": {"status": "untrained", "examples_collected": 0},
            "c": {"status": "mastered", "examples_trained": 9},
            "d": {"status": "untrained", "examples_collected": 0}
        }});
        assert_eq!(count_ledger(&v), (4, 1, 1, 2));
        assert_eq!(count_ledger(&serde_json::json!({})), (0, 0, 0, 0));
    }

    #[test]
    fn serving_lines_report_real_status() {
        let v: Value = serde_json::json!({
            "linux": {"running": false, "foreign": false, "foreign_alias": "", "pid": null, "port": 11435,
                      "base_url": "http://127.0.0.1:11435/v1", "model_path": "", "alias": "", "health": null, "loaded_models": []},
            "s25_ultra_bridge": {"running": false, "foreign": false, "port": 11436, "base_url": "http://127.0.0.1:11436/v1", "model_name": ""}
        });
        let l = serving_lines(&v);
        assert_eq!(l[0], "Local server stopped (port 11435).");
        assert!(l.contains(&"S25 Ultra bridge stopped (port 11436).".to_string()));

        let v: Value = serde_json::json!({
            "linux": {"running": true, "foreign": false, "pid": 4321, "port": 11435,
                      "base_url": "http://127.0.0.1:11435/v1", "model_path": "/root/models/tiny.gguf", "alias": "tiny",
                      "loaded_models": ["tiny"]},
            "s25_ultra_bridge": {"running": false, "port": 11436}
        });
        let l = serving_lines(&v);
        assert_eq!(
            l[0],
            "Local server running · pid 4321 · port 11435 · http://127.0.0.1:11435/v1"
        );
        assert!(l.contains(&"Model: /root/models/tiny.gguf".to_string()));
        assert!(l.contains(&"Loaded models: tiny".to_string()));

        let foreign: Value = serde_json::json!({
            "linux": {"running": false, "foreign": true, "foreign_alias": "some-model", "port": 11435},
            "s25_ultra_bridge": {}
        });
        let l = serving_lines(&foreign);
        assert_eq!(
            l[0],
            "Port 11435 is served by model some-model, which littlebit did not start."
        );
    }

    #[test]
    fn result_heads_use_only_returned_fields() {
        let v: Value =
            serde_json::json!({"ok": true, "pid": 99, "base_url": "http://127.0.0.1:11435/v1"});
        assert_eq!(
            result_head(K_SERVE, &v),
            "Started pid 99 · http://127.0.0.1:11435/v1"
        );
        let bad: Value =
            serde_json::json!({"ok": false, "error": "Model not found locally: x.gguf"});
        assert_eq!(
            result_head(K_SERVE, &bad),
            "Not started: Model not found locally: x.gguf"
        );

        let stop: Value = serde_json::json!({"ok": true, "stopped": true, "pid": 77});
        assert_eq!(
            result_head(K_STOP, &stop),
            "Stopped the server this installation started (pid 77)."
        );
        let stop: Value = serde_json::json!({"ok": true, "stopped": false, "pid": null});
        assert_eq!(
            result_head(K_STOP, &stop),
            "Nothing was running on that port."
        );

        let inst: Value = serde_json::json!({"ok": true, "pack_id": "career", "installed_skills": [{"skill_id": "a"}, {"skill_id": "b"}], "examples_staged": 10, "examples_file": "/d/pack_career.jsonl"});
        assert_eq!(result_head(K_INSTALL, &inst), "2 skill(s) registered as learning from pack career · 10 example(s) staged to /d/pack_career.jsonl");

        let ver: Value = serde_json::json!({"ok": false, "pack_count": 3, "reports": [{"pack_id": "a", "ok": true}, {"pack_id": "b", "ok": false}]});
        assert_eq!(result_head(K_VERIFY, &ver), "3 pack(s) verified; failed: b");
        let ver: Value = serde_json::json!({"ok": true, "pack_count": 3, "reports": []});
        assert_eq!(result_head(K_VERIFY, &ver), "3 pack(s) verified: all ok.");

        let b: Value = serde_json::json!({"ok": true, "total_examples": 412, "dataset_path": "/d/train.jsonl"});
        assert_eq!(
            result_head(K_BUILD, &b),
            "Dataset build ok=true · 412 example(s) · /d/train.jsonl"
        );
        let t: Value =
            serde_json::json!({"ok": true, "exported_samples": 12, "out_jsonl": "/d/traces.jsonl"});
        assert_eq!(
            result_head(K_TRACES, &t),
            "Trace export ok=true · 12 sample(s) · /d/traces.jsonl"
        );
    }

    #[test]
    fn shell_paths_are_quoted_and_keep_tilde_expandable() {
        assert_eq!(shq("a b"), "'a b'");
        assert_eq!(shq("it's"), "'it'\\''s'");
        assert_eq!(
            q_path("~/.local/share/littlebit"),
            "~/'.local/share/littlebit'"
        );
        assert_eq!(q_path("~"), "~");
        assert_eq!(q_path("/opt/lb root"), "'/opt/lb root'");
        assert_eq!(root_or_default("  "), DEFAULT_ROOT);
        assert_eq!(
            models_cmd("~/.local/share/littlebit"),
            "find ~/'.local/share/littlebit'/models -type f -name '*.gguf' 2>/dev/null | sort | head -50"
        );
        assert_eq!(
            distill_cmd("~/.local/share/littlebit", "/tmp/out.jsonl", "all", &[]),
            "littlebit --root ~/'.local/share/littlebit' distill build --out '/tmp/out.jsonl' --scope 'all'"
        );
        assert_eq!(
            distill_cmd("~/.local/share/littlebit", "/tmp/out.jsonl", "parts", &["writer".to_string(), " career ".to_string(), String::new()]),
            "littlebit --root ~/'.local/share/littlebit' distill build --out '/tmp/out.jsonl' --scope 'parts' --packs 'writer,career'"
        );
        assert_eq!(
            traces_cmd("~/.local/share/littlebit", "/tmp/t.jsonl"),
            "littlebit --root ~/'.local/share/littlebit' distill traces --out '/tmp/t.jsonl'"
        );
    }

    #[test]
    fn shell_output_is_read_honestly() {
        let ok = serde_json::json!({"code": 0, "stdout": "{\n  \"ok\": true,\n  \"total_examples\": 7,\n  \"dataset_path\": \"/d/train.jsonl\"\n}\n", "stderr": ""});
        let o = shell_out("Distill build".into(), K_BUILD, Ok(ok), 4);
        assert!(o.ok);
        assert_eq!(
            o.head,
            "Dataset build ok=true · 7 example(s) · /d/train.jsonl"
        );
        assert!(o.text.contains("\"total_examples\": 7"));

        let fail = serde_json::json!({"code": 1, "stdout": "{\"ok\": false, \"error\": \"Hermes state.db not found at /h/state.db\"}", "stderr": ""});
        let o = shell_out("Distill build".into(), K_BUILD, Ok(fail), 1);
        assert!(!o.ok);
        assert_eq!(
            o.head,
            "exit code 1: Hermes state.db not found at /h/state.db"
        );

        let timed = serde_json::json!({"code": -1, "stdout": "", "stderr": "timeout"});
        let o = shell_out("Distill build".into(), K_BUILD, Ok(timed), 30);
        assert!(!o.ok);
        assert_eq!(o.head, "exit code -1: timeout");

        let blocked =
            serde_json::json!({"blocked": true, "hint": "not allowed", "code": -1, "output": ""});
        let o = shell_out("Distill build".into(), K_BUILD, Ok(blocked), 0);
        assert!(!o.ok);
        assert_eq!(o.head, "Blocked by the gateway.");
        assert_eq!(o.text, "not allowed");

        let err = shell_out(
            "Distill build".into(),
            K_BUILD,
            Err("shell.exec: timed out".into()),
            30,
        );
        assert!(!err.ok);
        assert_eq!(err.text, "shell.exec: timed out");
    }

    #[test]
    fn hub_result_and_error_bodies() {
        let o = hub_out(
            "Start model".into(),
            K_SERVE,
            "{\"ok\": true, \"pid\": 5, \"base_url\": \"http://127.0.0.1:11435/v1\"}",
            7,
        );
        assert!(o.ok);
        assert_eq!(o.head, "Started pid 5 · http://127.0.0.1:11435/v1");
        let o = hub_out("Start model".into(), K_SERVE, "{\"ok\": false, \"error\": \"Runtime binary missing: /r/llama-server\", \"hint\": \"install it\"}", 0);
        assert!(!o.ok);
        assert!(o.text.contains("hint: install it"));
        let o = hub_out("Stop server".into(), K_STOP, "not json", 1);
        assert!(!o.ok);
        assert_eq!(o.head, "Hub answered non-JSON.");

        assert_eq!(
            hub_error(400, "{\"error\": \"Pack not found: x\"}"),
            "HTTP 400: Pack not found: x"
        );
        assert_eq!(hub_error(404, "plain"), "HTTP 404: plain");
    }

    #[test]
    fn model_list_reads_find_output() {
        let out = "/root/models/tiny.gguf\n/root/models/q4/model.gguf\n\n";
        let l = model_lines(out);
        assert_eq!(l.len(), 2);
        assert_eq!(base_name(&l[0]), "tiny.gguf");
        assert_eq!(base_name(&l[1]), "model.gguf");
        assert!(model_lines("  \n").is_empty());
    }

    #[test]
    fn json_obj_parser_finds_the_cli_report() {
        let v = parse_json_obj("\n{\n \"ok\": true,\n \"x\": [1,2]\n}\n").unwrap();
        assert_eq!(v["x"][1], 2);
        assert!(parse_json_obj("no json here").is_none());
        assert!(parse_json_obj("[1,2,3]").is_none());
    }
}
