//! Stack screen. WORKER-OWNED FILE: edit only this file (see WORKERS.md). Everything in the parent module is reachable via `super::*`.
//!
//! Lists every repo in the local ~/Projects/hermes-stack stack from its stack.json manifest, with the
//! local path, git branch, dirty state and last commit, the crate version, and a button that opens
//! the repo's screen in the app. Desktop reads stack.json +`git` locally with std::process::Command;
//! phone cannot spawn processes, so it runs one shell command on the gateway host through the real
//! `shell.exec` method (needs a session id) and parses the compact lines it prints.
use super::*;

#[derive(Clone)]
struct StackInfo {
    root: String,
    version: String,
    updated: String,
    repo: String,
}

#[derive(Clone)]
struct RepoRow {
    name: String,
    path: String,
    url: String,
    role: String,
    tier: String,
    status: String,
    version: String,
    branch: String,
    dirty: usize,
    commit: String,
    date: String,
    subject: String,
    cloned: bool,
    screen: Option<Screen>,
}

#[cfg(not(target_os = "android"))]
type StackRx = Option<Receiver<Result<(StackInfo, Vec<RepoRow>), String>>>;

#[derive(Default)]
pub(crate) struct State {
    #[cfg(not(target_os = "android"))]
    rx: StackRx,
    #[cfg(target_os = "android")]
    rx: Option<Answer>,
    info: Option<StackInfo>,
    rows: Vec<RepoRow>,
    loading: bool,
    error: String,
}

/// Which app screen owns each stack repo. `None` when no screen covers it.
fn repo_screen(name: &str) -> Option<Screen> {
    match name {
        "hermes-powerkit" | "powerkit-android" => Some(Screen::Powerkit),
        "littlebit-hermes-rs" => Some(Screen::LittleBit),
        "lobby-hub-rs" | "lobby-multiplayer-rs" => Some(Screen::Lobby),
        "free-council-rs" => Some(Screen::Council),
        "hermes-tui-rs" => Some(Screen::Terminal),
        "researcher-loop-rs" => Some(Screen::Research),
        "audit-agent-rs" => Some(Screen::Audit),
        "platform-dev-rs" => Some(Screen::PlatformDev),
        "bot-avatars-rs" => Some(Screen::Agents),
        "config-ref-rs" | "claude-ref-rs" => Some(Screen::ClaudeRef),
        "host-exec-rs" => Some(Screen::HostExec),
        "jarvis-vr-rs" => Some(Screen::Jarvis),
        "privacy-shield" | "privacy-shield-rs" => Some(Screen::Privacy),
        "hermes-port-rs" => Some(Screen::Port),
        "artbridge-rs" | "craft-bridge-rs" => Some(Screen::Craft),
        "token-spend-rs" => Some(Screen::Spend),
        "errfix-rs" => Some(Screen::ErrFix),
        _ => None,
    }
}

fn screen_label(sc: Screen) -> &'static str {
    match sc {
        Screen::Powerkit => "Powerkit",
        Screen::LittleBit => "LittleBit",
        Screen::Lobby => "Multiplayer",
        Screen::Council => "Council",
        Screen::Terminal => "Terminal",
        Screen::Research => "Research",
        Screen::Audit => "Audit",
        Screen::PlatformDev => "Platform Dev",
        Screen::Agents => "Agents",
        Screen::ClaudeRef => "Claude Ref",
        Screen::HostExec => "Host Exec",
        Screen::Jarvis => "Jarvis Game",
        Screen::Privacy => "Privacy",
        Screen::Port => "Port",
        Screen::Craft => "Craft Studio",
        Screen::Spend => "Spend",
        Screen::ErrFix => "Report errors",
        _ => "screen",
    }
}

/// `version = "x"` inside `[package]` of a Cargo.toml. None for virtual manifests / workspace
/// version inheritance.
#[cfg(not(target_os = "android"))]
fn cargo_version(toml: &str) -> Option<String> {
    let mut in_package = false;
    for line in toml.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_package = t == "[package]";
            continue;
        }
        if !in_package {
            continue;
        }
        let Some(rest) = t.strip_prefix("version") else {
            continue;
        };
        let rest = rest.trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        let rest = rest.trim();
        let Some(rest) = rest.strip_prefix('"') else {
            continue;
        };
        let end = rest.find('"')?;
        return Some(rest[..end].to_string());
    }
    None
}

#[cfg(not(target_os = "android"))]
fn load_desktop(ctx: egui::Context) -> Receiver<Result<(StackInfo, Vec<RepoRow>), String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(gather_desktop());
        ctx.request_repaint();
    });
    rx
}

#[cfg(not(target_os = "android"))]
fn git(dir: &std::path::Path, args: &[&str]) -> Result<String, String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[cfg(not(target_os = "android"))]
fn gather_desktop() -> Result<(StackInfo, Vec<RepoRow>), String> {
    let home = std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| "HOME not set".to_string())?;
    let root = home.join("Projects/hermes-stack");
    let manifest = root.join("stack.json");
    let text =
        std::fs::read_to_string(&manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("stack.json: {e}"))?;
    let info = StackInfo {
        root: root.display().to_string(),
        version: text_of(&v["version"]),
        updated: text_of(&v["updated"]),
        repo: text_of(&v["repo"]),
    };
    let mut rows = Vec::new();
    for part in v["parts"].as_array().into_iter().flatten() {
        let name = text_of(&part["name"]);
        let rel = text_of(&part["path"]);
        let dir = root.join(if rel.is_empty() { &name } else { &rel });
        let cloned = dir.join(".git").exists();
        let mut row = RepoRow {
            name: name.clone(),
            path: dir.display().to_string(),
            url: text_of(&part["repo"]),
            role: text_of(&part["role"]),
            tier: text_of(&part["tier"]),
            status: text_of(&part["status"]),
            version: "—".into(),
            branch: "—".into(),
            dirty: 0,
            commit: String::new(),
            date: String::new(),
            subject: String::new(),
            cloned,
            screen: repo_screen(&name),
        };
        if cloned {
            if let Ok(b) = git(&dir, &["rev-parse", "--abbrev-ref", "HEAD"]) {
                if !b.is_empty() {
                    row.branch = b;
                }
            }
            row.dirty = git(&dir, &["status", "--porcelain"])
                .map(|s| s.lines().count())
                .unwrap_or(0);
            if let Ok(log) = git(&dir, &["log", "-1", "--format=%h%x1f%cs%x1f%s"]) {
                let mut it = log.splitn(3, '\x1f');
                row.commit = it.next().unwrap_or("").into();
                row.date = it.next().unwrap_or("").into();
                row.subject = it.next().unwrap_or("").into();
            }
            if let Ok(toml) = std::fs::read_to_string(dir.join("Cargo.toml")) {
                if let Some(ver) = cargo_version(&toml) {
                    row.version = ver;
                }
            }
        }
        rows.push(row);
    }
    Ok((info, rows))
}

/// The one shell command run on the gateway host by the phone. Prints compact tab-separated lines:
/// `H` manifest header, `P` path+role pairs from stack.json, `R` one per git repo.
#[cfg(any(target_os = "android", test))]
fn phone_command() -> String {
    r#"cd "$HOME/Projects/hermes-stack" 2>/dev/null || { echo "!!missing"; exit 0; }
awk -F'"' '/^  "version": /{v=$4} /^  "updated": /{u=$4} /^  "repo": /{r=$4} END{print "H\t" v "\t" u "\t" r}' stack.json
awk -F'"' '/^      "role": /{r=$4} /^      "path": /{print "P\t" $4 "\t" r}' stack.json
for d in */; do
  d=${d%/}
  [ -e "$d/.git" ] || continue
  b=$(git -C "$d" rev-parse --abbrev-ref HEAD 2>/dev/null)
  n=$(git -C "$d" status --porcelain 2>/dev/null | wc -l | tr -d ' ')
  c=$(git -C "$d" log -1 --format='%h%x1f%cs%x1f%s' 2>/dev/null)
  v=$(sed -n 's/^version *= *"\([^"]*\)".*/\1/p' "$d/Cargo.toml" 2>/dev/null | head -1)
  printf 'R\t%s\t%s\t%s\t%s\t%s\n' "$d" "$b" "$n" "$v" "$c"
done"#
        .to_string()
}

#[cfg(any(target_os = "android", test))]
fn parse_phone_stack(stdout: &str) -> Result<(StackInfo, Vec<RepoRow>), String> {
    if stdout.lines().any(|l| l.trim() == "!!missing") {
        return Err("~/Projects/hermes-stack not found on the gateway host".into());
    }
    let mut info = StackInfo {
        root: "~/Projects/hermes-stack".into(),
        version: String::new(),
        updated: String::new(),
        repo: String::new(),
    };
    let mut roles: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut rows: Vec<RepoRow> = Vec::new();
    for line in stdout.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        match f.first().copied() {
            Some("H") if f.len() >= 4 => {
                info.version = f[1].to_string();
                info.updated = f[2].to_string();
                info.repo = f[3].to_string();
            }
            Some("P") if f.len() >= 3 => {
                roles.insert(f[1].to_string(), f[2].to_string());
            }
            Some("R") if f.len() >= 6 => {
                let name = f[1].to_string();
                let mut it = f[5].splitn(3, '\x1f');
                let commit = it.next().unwrap_or("").to_string();
                let date = it.next().unwrap_or("").to_string();
                let subject = it.next().unwrap_or("").to_string();
                let version = if f[4].is_empty() {
                    "—".to_string()
                } else {
                    f[4].to_string()
                };
                let branch = if f[2].is_empty() {
                    "—".to_string()
                } else {
                    f[2].to_string()
                };
                let screen = repo_screen(&name);
                rows.push(RepoRow {
                    path: format!("~/Projects/hermes-stack/{name}"),
                    url: String::new(),
                    role: roles.get(&name).cloned().unwrap_or_default(),
                    tier: String::new(),
                    status: String::new(),
                    version,
                    branch,
                    dirty: f[3].parse().unwrap_or(0),
                    commit,
                    date,
                    subject,
                    cloned: true,
                    screen,
                    name,
                });
            }
            _ => {}
        }
    }
    if rows.is_empty() {
        return Err("no stack repos found under ~/Projects/hermes-stack".into());
    }
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    Ok((info, rows))
}

impl HermesApp {
    /// Called each time the user navigates to this screen: kick off loads here.
    pub(crate) fn stackhub_open(&mut self) {
        self.stackhub_load();
    }

    fn stackhub_load(&mut self) {
        self.stackhub.error.clear();
        self.stackhub.loading = true;
        #[cfg(not(target_os = "android"))]
        {
            self.stackhub.rx = Some(load_desktop(self.ctx.clone()));
        }
        #[cfg(target_os = "android")]
        {
            let client = self.client.clone();
            let sid = self.sid.clone().or_else(|| self.util_sid.clone());
            match (client, sid) {
                (Some(c), Some(sid)) => {
                    self.stackhub.rx = Some(c.call(
                        "shell.exec",
                        json!({"session_id": sid, "command": phone_command()}),
                    ));
                }
                (Some(_), None) => {
                    self.stackhub.loading = false;
                    self.stackhub.error =
                        "Failed: no gateway session yet — open a chat first".into();
                }
                (None, _) => {
                    self.stackhub.loading = false;
                    self.stackhub.error = "Failed: not connected".into();
                }
            }
        }
    }

    fn stackhub_poll(&mut self) {
        #[cfg(not(target_os = "android"))]
        if let Some(rx) = &self.stackhub.rx {
            if let Ok(r) = rx.try_recv() {
                self.stackhub.rx = None;
                self.stackhub.loading = false;
                match r {
                    Ok((info, rows)) => {
                        self.stackhub.info = Some(info);
                        self.stackhub.rows = rows;
                    }
                    Err(e) => self.stackhub.error = format!("Failed: {e}"),
                }
            }
        }
        #[cfg(target_os = "android")]
        if let Some(rx) = &self.stackhub.rx {
            if let Ok(r) = rx.try_recv() {
                self.stackhub.rx = None;
                self.stackhub.loading = false;
                match r {
                    Ok(v) => {
                        let stdout = text_of(&v["stdout"]);
                        let stderr = text_of(&v["stderr"]);
                        let code = v["code"].as_i64().unwrap_or(0);
                        if code != 0 && stdout.trim().is_empty() {
                            let why = if stderr.trim().is_empty() {
                                format!("shell.exec exited {code}")
                            } else {
                                stderr.trim().to_string()
                            };
                            self.stackhub.error = format!("Failed: {why}");
                        } else {
                            match parse_phone_stack(&stdout) {
                                Ok((info, rows)) => {
                                    self.stackhub.info = Some(info);
                                    self.stackhub.rows = rows;
                                }
                                Err(e) => self.stackhub.error = format!("Failed: {e}"),
                            }
                        }
                    }
                    Err(e) => self.stackhub.error = format!("Failed: {e}"),
                }
            }
        }
    }

    pub(crate) fn stackhub_ui(&mut self, ui: &mut egui::Ui) {
        self.stackhub_poll();
        if self.header(ui, "Stack") {
            return;
        }
        let wide = self.wide;
        self.status_line(ui);
        let mut refresh = false;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!self.stackhub.loading, egui::Button::new("Refresh"))
                .clicked()
            {
                refresh = true;
            }
            if let Some(info) = &self.stackhub.info {
                let mut bits = vec![info.root.clone()];
                if !info.version.is_empty() {
                    bits.push(format!("stack v{}", info.version));
                }
                if !info.updated.is_empty() {
                    bits.push(format!("updated {}", info.updated));
                }
                ui.label(
                    RichText::new(bits.join(" · "))
                        .color(if wide { D_SUB } else { MUTED })
                        .size(14.0),
                );
            }
        });
        if self.stackhub.loading {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new("Reading stack and git state…")
                        .color(MUTED)
                        .size(14.0),
                );
            });
        }
        if !self.stackhub.error.is_empty() {
            ui.add(
                egui::Label::new(
                    RichText::new(&self.stackhub.error)
                        .color(Color32::LIGHT_RED)
                        .size(15.0),
                )
                .wrap(),
            );
        }
        #[cfg(target_os = "android")]
        ui.add(
            egui::Label::new(
                RichText::new(
                    "Read from ~/Projects/hermes-stack on the gateway host via shell.exec.",
                )
                .color(MUTED)
                .size(13.0),
            )
            .wrap(),
        );
        if self.stackhub.rows.is_empty() && !self.stackhub.loading && self.stackhub.error.is_empty()
        {
            ui.label(RichText::new("No stack repos yet.").color(MUTED).size(15.0));
        }
        let mut open: Option<Screen> = None;
        let mut open_url: Option<String> = None;
        if wide {
            if let Some(info) = &self.stackhub.info {
                if !info.repo.is_empty() && ui.link("Stack repo").clicked() {
                    open_url = Some(info.repo.clone());
                }
            }
        }
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                for r in &self.stackhub.rows {
                    let frame = if wide {
                        egui::Frame::new()
                            .fill(D_CARD)
                            .corner_radius(10)
                            .stroke(Stroke::new(1.0, D_BORDER))
                            .inner_margin(12)
                    } else {
                        egui::Frame::new()
                            .fill(CARD)
                            .corner_radius(20)
                            .inner_margin(14)
                    };
                    frame.show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            let name = RichText::new(&r.name)
                                .font(FontId::new(if wide { 19.0 } else { 20.0 }, bold()));
                            ui.label(if wide {
                                name.color(D_HEAD)
                            } else {
                                name.color(Color32::WHITE)
                            });
                            if !r.tier.is_empty() {
                                let tag = if r.status.is_empty() {
                                    r.tier.clone()
                                } else {
                                    format!("{} · {}", r.tier, r.status)
                                };
                                ui.label(RichText::new(tag).color(MUTED).size(13.0));
                            }
                        });
                        if !r.role.is_empty() {
                            ui.add(
                                egui::Label::new(RichText::new(&r.role).color(MUTED).size(14.0))
                                    .wrap(),
                            );
                        }
                        ui.add(
                            egui::Label::new(
                                RichText::new(&r.path)
                                    .monospace()
                                    .color(if wide { D_SUB } else { MUTED })
                                    .size(12.5),
                            )
                            .wrap(),
                        );
                        if !r.cloned {
                            ui.label(
                                RichText::new("not cloned")
                                    .color(Color32::from_rgb(0xd2, 0x99, 0x22))
                                    .size(14.0),
                            );
                        } else {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(format!("branch {}", r.branch))
                                        .monospace()
                                        .color(D_FG)
                                        .size(12.5),
                                );
                                if r.dirty == 0 {
                                    ui.label(
                                        RichText::new("clean")
                                            .color(Color32::from_rgb(0x2e, 0xa0, 0x43))
                                            .size(13.0),
                                    );
                                } else {
                                    ui.label(
                                        RichText::new(format!("{} changed", r.dirty))
                                            .color(Color32::from_rgb(0xd2, 0x99, 0x22))
                                            .size(13.0),
                                    );
                                }
                                ui.label(
                                    RichText::new(format!(
                                        "v{}",
                                        r.version.trim_start_matches('v')
                                    ))
                                    .color(MUTED)
                                    .size(13.0),
                                );
                            });
                            if r.commit.is_empty() {
                                ui.label(RichText::new("no commits yet").color(MUTED).size(13.0));
                            } else {
                                let line = format!("{} · {} · {}", r.commit, r.date, r.subject);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(line)
                                            .color(if wide { D_SUB } else { MUTED })
                                            .size(13.0),
                                    )
                                    .wrap(),
                                );
                            }
                        }
                        ui.horizontal_wrapped(|ui| {
                            if let Some(sc) = r.screen {
                                let btn = egui::Button::new(format!("Open {}", screen_label(sc)));
                                let btn = if wide {
                                    btn
                                } else {
                                    btn.min_size(egui::vec2(0.0, 44.0))
                                };
                                if ui.add(btn).clicked() {
                                    open = Some(sc);
                                }
                            }
                            if wide && !r.url.is_empty() && ui.link("repo").clicked() {
                                open_url = Some(r.url.clone());
                            }
                        });
                    });
                    ui.add_space(4.0);
                }
            });
        if refresh {
            self.stackhub_load();
        }
        if let Some(sc) = open {
            self.open_screen(sc);
        }
        if let Some(url) = open_url {
            if !android::open_url(&url) {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
        }
    }
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::*;

    #[test]
    fn cargo_version_from_package_section() {
        let t = "[package]\nname = \"x\"\nversion = \"1.2.3\"\n\n[dependencies]\nserde = { version = \"1\" }\n";
        assert_eq!(cargo_version(t), Some("1.2.3".into()));
        let deps_first = "[dependencies]\nversion = \"9.9.9\"\n[package]\nversion = \"0.1.0\"\n";
        assert_eq!(cargo_version(deps_first), Some("0.1.0".into()));
        assert_eq!(
            cargo_version("[package]\nname = \"x\"\nversion.workspace = true\n"),
            None
        );
        assert_eq!(cargo_version(""), None);
    }

    #[test]
    fn repo_screen_mapping() {
        assert!(matches!(
            repo_screen("hermes-powerkit"),
            Some(Screen::Powerkit)
        ));
        assert!(matches!(
            repo_screen("powerkit-android"),
            Some(Screen::Powerkit)
        ));
        assert!(matches!(
            repo_screen("littlebit-hermes-rs"),
            Some(Screen::LittleBit)
        ));
        assert!(matches!(repo_screen("lobby-hub-rs"), Some(Screen::Lobby)));
        assert!(matches!(
            repo_screen("lobby-multiplayer-rs"),
            Some(Screen::Lobby)
        ));
        assert!(matches!(
            repo_screen("free-council-rs"),
            Some(Screen::Council)
        ));
        assert!(matches!(
            repo_screen("hermes-tui-rs"),
            Some(Screen::Terminal)
        ));
        assert!(matches!(
            repo_screen("researcher-loop-rs"),
            Some(Screen::Research)
        ));
        assert!(matches!(repo_screen("audit-agent-rs"), Some(Screen::Audit)));
        assert!(matches!(
            repo_screen("platform-dev-rs"),
            Some(Screen::PlatformDev)
        ));
        assert!(matches!(
            repo_screen("config-ref-rs"),
            Some(Screen::ClaudeRef)
        ));
        assert!(matches!(
            repo_screen("host-exec-rs"),
            Some(Screen::HostExec)
        ));
        assert!(matches!(repo_screen("jarvis-vr-rs"), Some(Screen::Jarvis)));
        assert!(matches!(repo_screen("token-spend-rs"), Some(Screen::Spend)));
        assert!(matches!(repo_screen("errfix-rs"), Some(Screen::ErrFix)));
        assert!(matches!(
            repo_screen("bot-avatars-rs"),
            Some(Screen::Agents)
        ));
        assert!(repo_screen("something-else").is_none());
    }

    #[test]
    fn phone_command_covers_manifest_and_git() {
        let c = phone_command();
        assert!(c.contains("stack.json"));
        assert!(c.contains("status --porcelain"));
        assert!(c.contains("git -C \"$d\" rev-parse --abbrev-ref HEAD"));
        assert!(c.contains("Cargo.toml"));
    }

    #[test]
    fn parse_phone_stack_reads_roles_and_git() {
        let sample = [
            "H\t0.1.0\t2026-12-18\thttps://github.com/x/hermes-stack",
            "P\thermes-tui-rs\tterminal front-end",
            "P\taudit-agent-rs\trepo and stack audit CLI",
            "R\taudit-agent-rs\tmain\t2\t0.1.0\tabc1234\u{1f}2026-12-18\u{1f}add audit gates",
            "R\thermes-tui-rs\tmain\t0\t0.1.0\tdef5678\u{1f}2026-12-17\u{1f}fix markdown",
        ]
        .join("\n");
        let (info, rows) = parse_phone_stack(&sample).unwrap();
        assert_eq!(info.version, "0.1.0");
        assert_eq!(info.updated, "2026-12-18");
        assert_eq!(info.repo, "https://github.com/x/hermes-stack");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "audit-agent-rs");
        assert_eq!(rows[0].role, "repo and stack audit CLI");
        assert_eq!(rows[0].branch, "main");
        assert_eq!(rows[0].dirty, 2);
        assert_eq!(rows[0].version, "0.1.0");
        assert_eq!(rows[0].commit, "abc1234");
        assert_eq!(rows[0].date, "2026-12-18");
        assert_eq!(rows[0].subject, "add audit gates");
        assert_eq!(rows[1].dirty, 0);
        assert_eq!(rows[1].branch, "main");
        assert!(matches!(rows[1].screen, Some(Screen::Terminal)));
    }

    #[test]
    fn parse_phone_stack_handles_missing_dir_and_empty() {
        assert!(parse_phone_stack("!!missing\n").is_err());
        assert!(parse_phone_stack("").is_err());
    }

    /// Version of the real stack manifest on this host (never hardcode it in assertions).
    fn real_stack_version() -> String {
        let home = std::env::var("HOME").unwrap_or_default();
        let raw = std::fs::read_to_string(format!("{home}/Projects/hermes-stack/stack.json"))
            .unwrap_or_default();
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap_or(serde_json::Value::Null);
        v.get("version")
            .and_then(|x| x.as_str())
            .unwrap_or("0.1.0")
            .to_string()
    }

    fn has_stack() -> bool {
        std::env::var("HOME")
            .map(|h| {
                std::path::Path::new(&format!("{h}/Projects/hermes-stack/stack.json")).exists()
            })
            .unwrap_or(false)
    }

    #[test]
    fn gather_desktop_reads_the_real_stack_when_present() {
        if !has_stack() {
            return;
        }
        let (info, rows) = gather_desktop().unwrap();
        assert_eq!(info.version, real_stack_version());
        assert!(
            rows.len() >= 9,
            "expected every stack part, got {}",
            rows.len()
        );
        let tui = rows.iter().find(|r| r.name == "hermes-tui-rs").unwrap();
        assert!(!tui.commit.is_empty());
        assert!(!tui.branch.is_empty());
        assert!(!tui.role.is_empty());
        assert_eq!(tui.version, "0.1.0");
    }

    #[test]
    fn phone_command_output_parses_with_real_shell() {
        if !has_stack() {
            return;
        }
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(phone_command())
            .output()
            .unwrap();
        assert!(out.status.success());
        let (info, rows) = parse_phone_stack(&String::from_utf8_lossy(&out.stdout)).unwrap();
        assert_eq!(info.version, real_stack_version());
        assert!(
            rows.len() >= 9,
            "expected every stack repo, got {}",
            rows.len()
        );
        let tui = rows.iter().find(|r| r.name == "hermes-tui-rs").unwrap();
        assert!(!tui.branch.is_empty());
        assert!(!tui.commit.is_empty());
        assert!(!tui.role.is_empty());
        assert_eq!(tui.version, "0.1.0");
    }
}
