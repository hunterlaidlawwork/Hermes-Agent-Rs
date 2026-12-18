//! Jarvis Game screen — "Jarvis Quest", a playable command-driven dungeon driven by the
//! jarvis-vr-rs hub (protocol 1 over WebSocket at `/ws`).
//!
//! You type a command; the hub classifies its intent (`voice-control`, `dev`, `game`, `device`,
//! `research`, `chat`) and the game maps that intent to a move (`Move`, `Look`, `Build`, `Open`,
//! `Scan`, `Ask`). Each of five chambers lists the moves it needs; a move it needs scores and
//! ticks a seal, anything else costs a turn. The run ends when the last seal is cleared (Won),
//! when the 18-turn budget is spent, when the 30 s per-turn lamp goes out, or on Give up.
//! The high score is persisted in the app's egui prefs (eframe saves it with app.ron).
//!
//! The hub is a separate binary (`jarvis serve`); desktop connects to it or starts it detached
//! (`jarvis` on PATH, then `~/.local/bin/jarvis`), with the log at `~/.jarvis/ui-hub-<port>.log`.
//! The phone cannot spawn processes, so it points at a hub running on the PC instead.
use super::*;
use egui::Id;
use std::net::TcpStream;
use std::sync::mpsc::Sender;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

const BIN: &str = "jarvis";
const DEFAULT_URL: &str = "http://127.0.0.1:7777";
const TURN_MS: u32 = 30_000;
const TURN_BUDGET: u32 = 18;
const TURN_BONUS: u32 = 25;
const LOG_MAX: usize = 120;

const GREEN: Color32 = Color32::from_rgb(63, 185, 80);
const RED: Color32 = Color32::from_rgb(248, 81, 73);
const AMBER: Color32 = Color32::from_rgb(210, 153, 34);
const GREY: Color32 = Color32::from_rgb(139, 148, 158);

// ── game rules (pure) ────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Action {
    Move,
    Look,
    Build,
    Open,
    Scan,
    Ask,
}

impl Action {
    pub(crate) const ALL: [Action; 6] = [
        Action::Move,
        Action::Look,
        Action::Build,
        Action::Open,
        Action::Scan,
        Action::Ask,
    ];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Action::Move => "Move",
            Action::Look => "Look",
            Action::Build => "Build",
            Action::Open => "Open",
            Action::Scan => "Scan",
            Action::Ask => "Ask",
        }
    }

    /// The hub intent that becomes this move.
    pub(crate) fn intent(self) -> &'static str {
        match self {
            Action::Move => "voice-control",
            Action::Look => "dev",
            Action::Build => "game",
            Action::Open => "device",
            Action::Scan => "research",
            Action::Ask => "chat",
        }
    }

    /// A phrase the hub's real classifier routes to this intent (from `jarvis routes`).
    pub(crate) fn example(self) -> &'static str {
        match self {
            Action::Move => "stop",
            Action::Look => "npm test is failing",
            Action::Build => "build me a ring toss game",
            Action::Open => "what battery is my headset on?",
            Action::Scan => "what's the latest news on fusion?",
            Action::Ask => "tell me a joke",
        }
    }
}

/// Hub intent -> game move. All six protocol intents map; anything else is not a move.
pub(crate) fn intent_action(intent: &str) -> Option<Action> {
    match intent.trim().to_ascii_lowercase().as_str() {
        "voice-control" => Some(Action::Move),
        "dev" => Some(Action::Look),
        "game" => Some(Action::Build),
        "device" => Some(Action::Open),
        "research" => Some(Action::Scan),
        "chat" => Some(Action::Ask),
        _ => None,
    }
}

pub(crate) struct Chamber {
    pub(crate) name: &'static str,
    pub(crate) blurb: &'static str,
    pub(crate) needs: &'static [Action],
}

pub(crate) const CHAMBERS: [Chamber; 5] = [
    Chamber {
        name: "The Gatehouse",
        blurb:
            "A rusted portcullis blocks the stair down. Its winch is wired to a dead-man switch.",
        needs: &[Action::Open, Action::Move],
    },
    Chamber {
        name: "The Athenaeum",
        blurb: "Dust, broken shelves, and a ledger that hums when you look straight at it.",
        needs: &[Action::Scan, Action::Ask],
    },
    Chamber {
        name: "The Workshoppe",
        blurb: "A collapsed catwalk over a black pit. Bench, gears, and a far door with no handle.",
        needs: &[Action::Build, Action::Open, Action::Move],
    },
    Chamber {
        name: "The Observatory",
        blurb: "A brass orrery turns on its own. Something is writing on the wall behind it.",
        needs: &[Action::Scan, Action::Look, Action::Ask],
    },
    Chamber {
        name: "The Core",
        blurb: "The heart of the Vault: a sealed iris, a humming loom, and the way out.",
        needs: &[Action::Open, Action::Build, Action::Look, Action::Move],
    },
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Phase {
    Idle,
    Playing,
    Won,
    Lost,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Why {
    Turns,
    Timeout,
    GaveUp,
}

impl Why {
    pub(crate) fn text(self) -> &'static str {
        match self {
            Why::Turns => "out of turns",
            Why::Timeout => "the lamp went out",
            Why::GaveUp => "gave up",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Outcome {
    NotPlaying,
    Scored { points: u32, cleared_room: bool },
    Missed,
    Won { bonus: u32 },
    Lost(Why),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Game {
    pub(crate) phase: Phase,
    pub(crate) room: usize,
    /// One flag per required action in the current chamber (same order as `needs`).
    pub(crate) done: Vec<bool>,
    pub(crate) score: u32,
    pub(crate) turns_left: u32,
    /// Time left on this turn's lamp.
    pub(crate) turn_ms: u32,
    pub(crate) why: Option<Why>,
    pub(crate) last_bonus: u32,
    /// The run that just ended set a new high score.
    pub(crate) new_high: bool,
}

impl Default for Game {
    fn default() -> Self {
        Self {
            phase: Phase::Idle,
            room: 0,
            done: Vec::new(),
            score: 0,
            turns_left: TURN_BUDGET,
            turn_ms: TURN_MS,
            why: None,
            last_bonus: 0,
            new_high: false,
        }
    }
}

impl Game {
    pub(crate) fn chamber(&self) -> &'static Chamber {
        &CHAMBERS[self.room.min(CHAMBERS.len() - 1)]
    }

    pub(crate) fn start(&mut self) {
        self.phase = Phase::Playing;
        self.room = 0;
        self.done = vec![false; CHAMBERS[0].needs.len()];
        self.score = 0;
        self.turns_left = TURN_BUDGET;
        self.turn_ms = TURN_MS;
        self.why = None;
        self.last_bonus = 0;
        self.new_high = false;
    }

    /// Moves still needed in the current chamber, in the order the chamber lists them.
    pub(crate) fn remaining(&self) -> Vec<&'static str> {
        let ch = self.chamber();
        ch.needs
            .iter()
            .zip(self.done.iter())
            .filter(|(_, d)| !**d)
            .map(|(a, _)| a.name())
            .collect()
    }

    /// Applies one move. Every move costs a turn; a move the chamber needs scores and ticks its
    /// seal, a move it does not need only costs the turn. Clearing the last chamber wins.
    pub(crate) fn apply(&mut self, action: Action) -> Outcome {
        if self.phase != Phase::Playing {
            return Outcome::NotPlaying;
        }
        let lamp_left = self.turn_ms;
        self.turn_ms = TURN_MS;
        self.turns_left = self.turns_left.saturating_sub(1);
        let room = self.room;
        let needs = CHAMBERS[room].needs;
        let hit = (0..needs.len()).find(|&i| !self.done[i] && needs[i] == action);
        let Some(i) = hit else {
            if self.turns_left == 0 {
                self.phase = Phase::Lost;
                self.why = Some(Why::Turns);
                return Outcome::Lost(Why::Turns);
            }
            return Outcome::Missed;
        };
        self.done[i] = true;
        let points = 10 * (room as u32 + 1);
        self.score += points;
        if !self.done.iter().all(|d| *d) {
            if self.turns_left == 0 {
                self.phase = Phase::Lost;
                self.why = Some(Why::Turns);
                return Outcome::Lost(Why::Turns);
            }
            return Outcome::Scored {
                points,
                cleared_room: false,
            };
        }
        if room + 1 >= CHAMBERS.len() {
            let bonus = self.turns_left * TURN_BONUS + lamp_left / 1000;
            self.score += bonus;
            self.last_bonus = bonus;
            self.phase = Phase::Won;
            return Outcome::Won { bonus };
        }
        self.room = room + 1;
        self.done = vec![false; CHAMBERS[self.room].needs.len()];
        if self.turns_left == 0 {
            self.phase = Phase::Lost;
            self.why = Some(Why::Turns);
            return Outcome::Lost(Why::Turns);
        }
        Outcome::Scored {
            points,
            cleared_room: true,
        }
    }

    /// The per-turn lamp: drains while the player thinks. Only falls while Playing.
    /// Returns true when it just went out.
    pub(crate) fn tick(&mut self, dt_ms: u64) -> bool {
        if self.phase != Phase::Playing {
            return false;
        }
        self.turn_ms = self
            .turn_ms
            .saturating_sub(dt_ms.min(u32::MAX as u64) as u32);
        if self.turn_ms == 0 {
            self.phase = Phase::Lost;
            self.why = Some(Why::Timeout);
            true
        } else {
            false
        }
    }

    pub(crate) fn give_up(&mut self) {
        if self.phase == Phase::Playing {
            self.phase = Phase::Lost;
            self.why = Some(Why::GaveUp);
        }
    }
}

/// What the app persists in egui's saved memory (the same store prefs.rs uses; eframe writes it
/// into app.ron). Token is never persisted.
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
pub(crate) struct Save {
    pub(crate) high_score: u32,
    pub(crate) best_turns_left: u32,
    pub(crate) runs: u32,
    pub(crate) url: String,
}

impl Default for Save {
    fn default() -> Self {
        Self {
            high_score: 0,
            best_turns_left: 0,
            runs: 0,
            url: DEFAULT_URL.to_string(),
        }
    }
}

impl Save {
    /// Records a finished run; true when it set a new high score.
    pub(crate) fn record(&mut self, score: u32, turns_left: u32) -> bool {
        self.runs = self.runs.saturating_add(1);
        if score > self.high_score {
            self.high_score = score;
            self.best_turns_left = turns_left;
            true
        } else {
            false
        }
    }
}

fn save_id() -> Id {
    Id::NULL.with("hermes-jarvis-save")
}

fn load_save(ctx: &egui::Context) -> Save {
    let mut s = ctx
        .data_mut(|d| d.get_persisted::<Save>(save_id()))
        .unwrap_or_default();
    if s.url.trim().is_empty() {
        s.url = DEFAULT_URL.to_string();
    }
    s
}

fn store_save(ctx: &egui::Context, s: &Save) {
    ctx.data_mut(|d| d.insert_persisted(save_id(), s.clone()));
}

/// Records a finished run into the save and returns the log line for it ("" while still playing).
fn settle(save: &mut Save, game: &mut Game) -> String {
    match game.phase {
        Phase::Won => {
            let new_high = save.record(game.score, game.turns_left);
            game.new_high = new_high;
            format!(
                "Victory — you escaped the Vault with {} points (bonus {}).{}",
                game.score,
                game.last_bonus,
                if new_high { " New high score!" } else { "" }
            )
        }
        Phase::Lost => {
            let new_high = save.record(game.score, 0);
            game.new_high = new_high;
            format!(
                "Run over — {}. Score {}.{}",
                game.why.unwrap_or(Why::GaveUp).text(),
                game.score,
                if new_high { " New high score!" } else { "" }
            )
        }
        _ => String::new(),
    }
}

// ── protocol 1 (pure) ────────────────────────────────────────────────────────────────────────

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum ClientMsg {
    Hello,
    Say(String),
    /// Part of protocol 1; kept for parity and covered by the serialization tests.
    #[allow(dead_code)]
    Stop,
    Spoke,
    #[allow(dead_code)]
    Ping(u64),
}

impl ClientMsg {
    pub(crate) fn to_json(&self) -> String {
        match self {
            ClientMsg::Hello => json!({
                "type": "hello",
                "mode": "desktop",
                "capabilities": ["game"],
                "build": format!("hermes-mobile {}", env!("CARGO_PKG_VERSION")),
                "protocol": 1
            })
            .to_string(),
            ClientMsg::Say(text) => json!({"type": "say", "text": text}).to_string(),
            ClientMsg::Stop => json!({"type": "stop"}).to_string(),
            ClientMsg::Spoke => json!({"type": "spoke"}).to_string(),
            ClientMsg::Ping(n) => json!({"type": "ping", "n": n}).to_string(),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub(crate) struct ReplyFrame {
    pub(crate) id: String,
    pub(crate) intent: String,
    pub(crate) route: String,
    pub(crate) need: String,
    pub(crate) text: String,
    pub(crate) source: String,
    pub(crate) chunks: Vec<String>,
    pub(crate) action: Option<String>,
    pub(crate) research_topic: Option<String>,
    pub(crate) error: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum HubFrame {
    Welcome {
        protocol: u32,
        server: String,
        client_id: String,
    },
    Client {
        client_id: String,
        mode: String,
        clients: u64,
    },
    Listening {
        state: String,
        text: Option<String>,
    },
    Transcript {
        text: String,
        wake: bool,
    },
    Intent {
        intent: String,
        route: String,
        need: String,
    },
    Reply(ReplyFrame),
    Notice {
        text: String,
    },
    Error {
        code: String,
        text: String,
    },
    Pong {
        n: Option<i64>,
    },
    Unknown {
        kind: String,
    },
}

/// One text frame of protocol 1 -> typed frame. Tolerant of missing optional fields; rejects
/// non-JSON or a frame without a `type`.
pub(crate) fn parse_frame(line: &str) -> Result<HubFrame, String> {
    let v: Value = serde_json::from_str(line).map_err(|e| format!("bad JSON: {e}"))?;
    let ty = v["type"]
        .as_str()
        .ok_or_else(|| "frame has no type".to_string())?;
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    let opt = |k: &str| v[k].as_str().map(str::to_string);
    Ok(match ty {
        "welcome" => HubFrame::Welcome {
            protocol: v["protocol"].as_u64().unwrap_or(0) as u32,
            server: s("server"),
            client_id: s("client_id"),
        },
        "client" => HubFrame::Client {
            client_id: s("client_id"),
            mode: s("mode"),
            clients: v["clients"].as_u64().unwrap_or(0),
        },
        "listening" => HubFrame::Listening {
            state: s("state"),
            text: opt("text"),
        },
        "transcript" => HubFrame::Transcript {
            text: s("text"),
            wake: v["wake"].as_bool().unwrap_or(false),
        },
        "intent" => HubFrame::Intent {
            intent: s("intent"),
            route: s("route"),
            need: s("need"),
        },
        "reply" => HubFrame::Reply(ReplyFrame {
            id: s("id"),
            intent: s("intent"),
            route: s("route"),
            need: s("need"),
            text: s("text"),
            source: s("source"),
            chunks: v["chunks"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            action: opt("action"),
            research_topic: opt("research_topic"),
            error: opt("error"),
        }),
        "notice" => HubFrame::Notice { text: s("text") },
        "error" => HubFrame::Error {
            code: s("code"),
            text: s("text"),
        },
        "pong" => HubFrame::Pong { n: v["n"].as_i64() },
        other => HubFrame::Unknown {
            kind: other.to_string(),
        },
    })
}

fn pct(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// `http(s)://host[:port]` (or a `ws://` URL) -> the hub's WebSocket URL: `ws…/ws`, plus
/// `?token=` when a token is given.
pub(crate) fn ws_url(base: &str, token: &str) -> Result<String, String> {
    let b = base.trim().trim_end_matches('/');
    if b.is_empty() {
        return Err("no hub URL".into());
    }
    let ws = if let Some(rest) = b.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = b.strip_prefix("http://") {
        format!("ws://{rest}")
    } else if b.starts_with("ws://") || b.starts_with("wss://") {
        b.to_string()
    } else {
        return Err(format!(
            "hub URL must start with http://, https://, ws:// or wss:// (got {base:?})"
        ));
    };
    let ws = ws.trim_end_matches('/');
    let ws = if ws.ends_with("/ws") {
        ws.to_string()
    } else {
        format!("{ws}/ws")
    };
    let t = token.trim();
    if t.is_empty() {
        Ok(ws)
    } else {
        Ok(format!("{ws}?token={}", pct(t)))
    }
}

/// Split a hub URL into the bind host and port used to start `jarvis serve` locally.
pub(crate) fn parse_hub_addr(base: &str) -> Result<(String, u16), String> {
    let b = base.trim();
    let rest = b
        .strip_prefix("http://")
        .or_else(|| b.strip_prefix("https://"))
        .or_else(|| b.strip_prefix("ws://"))
        .or_else(|| b.strip_prefix("wss://"))
        .ok_or_else(|| format!("hub URL must start with http:// or ws:// (got {b:?})"))?;
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() {
        return Err("hub URL has no host".into());
    }
    if let Some(h) = authority.strip_prefix('[') {
        let (h6, after) = h
            .split_once(']')
            .ok_or_else(|| "bad IPv6 host".to_string())?;
        let port = after
            .strip_prefix(':')
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(7777);
        return Ok((format!("[{h6}]"), port));
    }
    if let Some((h, p)) = authority.rsplit_once(':') {
        let port = p
            .parse::<u16>()
            .map_err(|_| format!("bad port in {authority:?}"))?;
        return Ok((h.to_string(), port));
    }
    Ok((authority.to_string(), 7777))
}

pub(crate) fn is_local_host(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "[::1]" | "::1")
}

// ── WebSocket client (tungstenite, same stack as rpc.rs) ─────────────────────────────────────

#[allow(clippy::large_enum_variant)] // one queue item at a time; boxing adds a hop for nothing.
pub(crate) enum HubIn {
    Frame(HubFrame),
    Closed(String),
}

pub(crate) struct HubClient {
    out: Sender<String>,
    rx: Receiver<HubIn>,
}

fn connect_error(e: tungstenite::Error) -> String {
    match e {
        tungstenite::Error::Http(resp) => {
            let code = resp.status().as_u16();
            match code {
                401 => "hub rejected the token (HTTP 401) — check the token or clear it".into(),
                404 => "hub answered HTTP 404 — the hub's WebSocket path is /ws".into(),
                _ => format!("hub answered HTTP {code}"),
            }
        }
        tungstenite::Error::Url(e) => format!("bad hub URL: {e}"),
        tungstenite::Error::Io(e) => format!("cannot reach the hub: {e}"),
        other => format!("hub connect failed: {other}"),
    }
}

fn set_read_timeout(ws: &mut WebSocket<MaybeTlsStream<TcpStream>>) {
    // Short read timeout lets the socket thread flush outbound frames promptly.
    let t = Some(Duration::from_millis(50));
    match ws.get_mut() {
        MaybeTlsStream::Plain(s) => {
            let _ = s.set_read_timeout(t);
        }
        MaybeTlsStream::Rustls(s) => {
            let _ = s.get_mut().set_read_timeout(t);
        }
        _ => {}
    }
}

impl HubClient {
    /// Connects and spawns the socket thread. `wake` is called after each inbound frame so the
    /// UI repaints without polling.
    pub(crate) fn connect(
        url: &str,
        wake: impl Fn() + Send + 'static,
    ) -> Result<HubClient, String> {
        let (mut ws, _resp) = tungstenite::connect(url).map_err(connect_error)?;
        set_read_timeout(&mut ws);
        let (in_tx, in_rx) = channel::<HubIn>();
        let (out_tx, out_rx) = channel::<String>();
        std::thread::spawn(move || {
            let reason = 'outer: loop {
                while let Ok(line) = out_rx.try_recv() {
                    if ws.send(Message::text(line)).is_err() {
                        break 'outer "send failed".to_string();
                    }
                }
                match ws.read() {
                    Ok(Message::Text(t)) => {
                        for line in t.lines().filter(|l| !l.trim().is_empty()) {
                            let frame = parse_frame(line).unwrap_or(HubFrame::Unknown {
                                kind: "bad-frame".into(),
                            });
                            let _ = in_tx.send(HubIn::Frame(frame));
                        }
                        wake();
                    }
                    Ok(Message::Binary(_)) => {}
                    Ok(Message::Close(f)) => break 'outer format!("closed: {f:?}"),
                    Ok(_) => {}
                    Err(tungstenite::Error::Io(e))
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) => {}
                    Err(
                        tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed,
                    ) => {
                        break 'outer "closed".to_string();
                    }
                    Err(e) => break 'outer format!("socket: {e}"),
                }
            };
            let _ = in_tx.send(HubIn::Closed(reason));
            wake();
        });
        Ok(HubClient {
            out: out_tx,
            rx: in_rx,
        })
    }

    pub(crate) fn send(&self, msg: &ClientMsg) {
        let _ = self.out.send(msg.to_json());
    }

    pub(crate) fn try_recv(&self) -> Option<HubIn> {
        self.rx.try_recv().ok()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn recv_timeout(&self, d: Duration) -> Option<HubIn> {
        self.rx.recv_timeout(d).ok()
    }
}

// ── local hub helper (desktop only) ──────────────────────────────────────────────────────────

#[cfg(not(target_os = "android"))]
fn open_hub_log(port: u16) -> Result<std::fs::File, String> {
    let path = home_dir()
        .map(|h| h.join(".jarvis").join(format!("ui-hub-{port}.log")))
        .ok_or_else(|| "no home directory".to_string())?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("log dir: {e}"))?;
    }
    let mut oo = std::fs::OpenOptions::new();
    oo.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        oo.mode(0o600);
    }
    oo.open(&path)
        .map_err(|e| format!("log file {}: {e}", path.display()))
}

/// Spawn `jarvis serve` detached on this machine (never on the UI thread): `jarvis` on PATH
/// first, then `~/.local/bin/jarvis`. Output goes to `~/.jarvis/ui-hub-<port>.log`.
#[cfg(not(target_os = "android"))]
fn spawn_jarvis_serve(host: &str, port: u16, token: &str) -> Result<(), String> {
    let bind_host = host.trim_start_matches('[').trim_end_matches(']');
    let mut argv: Vec<String> = vec![
        "serve".into(),
        "--bind".into(),
        bind_host.into(),
        "--port".into(),
        port.to_string(),
    ];
    if !token.trim().is_empty() {
        argv.push("--token".into());
        argv.push(token.trim().into());
    }
    let build = |bin: &std::path::Path| -> Result<std::process::Child, std::io::Error> {
        let log = open_hub_log(port).map_err(std::io::Error::other)?;
        let log2 = log.try_clone()?;
        std::process::Command::new(bin)
            .args(&argv)
            .stdin(std::process::Stdio::null())
            .stdout(log)
            .stderr(log2)
            .spawn()
    };
    match build(std::path::Path::new(BIN)) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let alt = home_dir()
                .map(|h| h.join(".local/bin").join(BIN))
                .ok_or_else(|| format!("{BIN} is not installed on this machine ({e})"))?;
            build(&alt).map(|_| ()).map_err(|e2| {
                format!(
                    "{BIN} is not installed on this machine ({e2}) — install jarvis-vr-rs (install.sh) or run `{BIN} serve --port {port}` yourself"
                )
            })
        }
        Err(e) => Err(format!("{BIN} serve: {e}")),
    }
}

#[cfg(not(target_os = "android"))]
fn hub_reachable(host: &str, port: u16) -> bool {
    use std::net::ToSocketAddrs;
    let target = format!(
        "{}:{port}",
        host.trim_start_matches('[').trim_end_matches(']')
    );
    let Ok(mut addrs) = target.to_socket_addrs() else {
        return false;
    };
    let Some(addr) = addrs.next() else {
        return false;
    };
    TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok()
}

#[cfg(test)]
fn jarvis_bin() -> Option<std::path::PathBuf> {
    let on_path = std::process::Command::new(BIN)
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if on_path {
        return Some(std::path::PathBuf::from(BIN));
    }
    let alt = home_dir()?.join(".local/bin").join(BIN);
    if alt.is_file() {
        return Some(alt);
    }
    None
}

// ── screen state ─────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hub {
    Off,
    Connecting,
    On,
    Down,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tone {
    User,
    Hub,
    Game,
    System,
}

struct LogEntry {
    tone: Tone,
    text: String,
    chunks: Vec<String>,
}

pub(crate) struct State {
    url: String,
    token: String,
    hub: Hub,
    err: String,
    client: Option<HubClient>,
    connect_rx: Option<Receiver<Result<HubClient, String>>>,
    /// A connection attempt was already followed by an automatic hub start; do not loop.
    auto_tried: bool,
    server: String,
    client_id: String,
    game: Game,
    save: Save,
    loaded: bool,
    say: String,
    awaiting: bool,
    /// The last `intent` frame the hub sent for the pending turn.
    heard: String,
    log: Vec<LogEntry>,
    last_reply: String,
    last_tick: Option<Instant>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            url: DEFAULT_URL.to_string(),
            token: String::new(),
            hub: Hub::Off,
            err: String::new(),
            client: None,
            connect_rx: None,
            auto_tried: false,
            server: String::new(),
            client_id: String::new(),
            game: Game::default(),
            save: Save::default(),
            loaded: false,
            say: String::new(),
            awaiting: false,
            heard: String::new(),
            log: Vec::new(),
            last_reply: String::new(),
            last_tick: None,
        }
    }
}

/// True when the hub is not reachable at all (vs. reachable but rejecting us, e.g. a token).
fn hub_unreachable(err: &str) -> bool {
    [
        "cannot reach the hub",
        "did not open",
        "not installed",
        "no home",
    ]
    .iter()
    .any(|m| err.contains(m))
}

fn hub_word(h: Hub, err: &str) -> (&'static str, Color32) {
    match h {
        Hub::Off => ("not connected", GREY),
        Hub::Connecting => ("connecting…", AMBER),
        Hub::On => ("connected", GREEN),
        Hub::Down if hub_unreachable(err) => ("hub not running", RED),
        Hub::Down => ("hub error", RED),
    }
}

fn phase_word(p: Phase) -> (&'static str, Color32) {
    match p {
        Phase::Idle => ("ready", GREY),
        Phase::Playing => ("playing", AMBER),
        Phase::Won => ("won", GREEN),
        Phase::Lost => ("lost", RED),
    }
}

impl HermesApp {
    fn jarvis_load(&mut self) {
        if self.jarvis.loaded {
            return;
        }
        self.jarvis.loaded = true;
        let s = load_save(&self.ctx);
        self.jarvis.url = s.url.clone();
        self.jarvis.save = s;
    }

    /// Called when the screen opens: load the saved high score / hub URL.
    pub(crate) fn jarvis_open(&mut self) {
        self.jarvis_load();
        self.jarvis.last_tick = Some(Instant::now());
    }

    fn jarvis_push(&mut self, tone: Tone, text: String, chunks: Vec<String>) {
        let s = &mut self.jarvis;
        s.log.push(LogEntry { tone, text, chunks });
        if s.log.len() > LOG_MAX {
            let cut = s.log.len() - LOG_MAX;
            s.log.drain(0..cut);
        }
    }

    /// Connect (or reconnect) to the hub WebSocket on a background thread.
    fn jarvis_connect(&mut self) {
        if self.jarvis.hub == Hub::Connecting {
            return;
        }
        self.jarvis.client = None;
        self.jarvis.awaiting = false;
        self.jarvis.err.clear();
        let url = self.jarvis.url.clone();
        let token = self.jarvis.token.clone();
        let ws = match ws_url(&url, &token) {
            Ok(w) => w,
            Err(e) => {
                self.jarvis.hub = Hub::Down;
                self.jarvis.err = e.clone();
                self.jarvis_push(Tone::System, format!("Hub URL error: {e}"), vec![]);
                return;
            }
        };
        self.jarvis.hub = Hub::Connecting;
        self.jarvis_push(Tone::System, format!("Connecting to {ws}…"), vec![]);
        let (tx, rx) = channel();
        let ctx = self.ctx.clone();
        let wake_ctx = ctx.clone();
        std::thread::spawn(move || {
            let res = HubClient::connect(&ws, move || wake_ctx.request_repaint());
            let _ = tx.send(res);
            ctx.request_repaint();
        });
        self.jarvis.connect_rx = Some(rx);
    }

    /// Start `jarvis serve` detached on this machine and connect once it accepts connections.
    fn jarvis_start_hub(&mut self) {
        if self.jarvis.hub == Hub::Connecting {
            return;
        }
        let url = self.jarvis.url.clone();
        let token = self.jarvis.token.clone();
        let (host, port) = match parse_hub_addr(&url) {
            Ok(a) => a,
            Err(e) => {
                self.jarvis.hub = Hub::Down;
                self.jarvis.err = e.clone();
                self.jarvis_push(Tone::System, format!("Hub URL error: {e}"), vec![]);
                return;
            }
        };
        if !is_local_host(&host) {
            self.jarvis.hub = Hub::Down;
            self.jarvis.err = format!(
                "hub URL {url} is not on this machine — run `{BIN} serve` there, or point the URL at 127.0.0.1"
            );
            self.jarvis_push(
                Tone::System,
                format!("Hub not running: {}", self.jarvis.err),
                vec![],
            );
            return;
        }

        #[cfg(target_os = "android")]
        {
            let _ = (token, host, port);
            self.jarvis.hub = Hub::Down;
            self.jarvis.err =
                "cannot start a local hub on the phone — run `jarvis serve` on the PC and point the URL at it".into();
            self.jarvis_push(
                Tone::System,
                format!("Hub not running: {}", self.jarvis.err),
                vec![],
            );
        }

        #[cfg(not(target_os = "android"))]
        {
            let ws = match ws_url(&url, &token) {
                Ok(w) => w,
                Err(e) => {
                    self.jarvis.hub = Hub::Down;
                    self.jarvis.err = e.clone();
                    self.jarvis_push(Tone::System, format!("Hub URL error: {e}"), vec![]);
                    return;
                }
            };
            self.jarvis.hub = Hub::Connecting;
            self.jarvis.err.clear();
            self.jarvis_push(
                Tone::System,
                format!("Starting `{BIN} serve --bind {host} --port {port}`…"),
                vec![],
            );
            let (tx, rx) = channel();
            let ctx = self.ctx.clone();
            let wake_ctx = ctx.clone();
            let host2 = host.clone();
            std::thread::spawn(move || {
                let res = match spawn_jarvis_serve(&host2, port, &token) {
                    Err(e) => Err(e),
                    Ok(()) => {
                        let deadline = Instant::now() + Duration::from_secs(5);
                        while Instant::now() < deadline && !hub_reachable(&host2, port) {
                            std::thread::sleep(Duration::from_millis(120));
                        }
                        if !hub_reachable(&host2, port) {
                            Err(format!(
                                "`{BIN} serve` did not open {host2}:{port} within 5s — check ~/.jarvis/ui-hub-{port}.log"
                            ))
                        } else {
                            HubClient::connect(&ws, move || wake_ctx.request_repaint())
                        }
                    }
                };
                let _ = tx.send(res);
                ctx.request_repaint();
            });
            self.jarvis.connect_rx = Some(rx);
        }
    }

    fn jarvis_disconnect(&mut self) {
        let was = self.jarvis.hub != Hub::Off;
        self.jarvis.client = None;
        self.jarvis.connect_rx = None;
        self.jarvis.hub = Hub::Off;
        self.jarvis.awaiting = false;
        self.jarvis.err.clear();
        self.jarvis.heard.clear();
        if was {
            self.jarvis_push(Tone::System, "Disconnected from the hub.".into(), vec![]);
        }
    }

    fn jarvis_start_game(&mut self) {
        if self.jarvis.hub != Hub::On || self.jarvis.client.is_none() {
            self.jarvis_push(
                Tone::System,
                "Connect to the Jarvis hub first.".into(),
                vec![],
            );
            return;
        }
        self.jarvis.game.start();
        self.jarvis.awaiting = false;
        self.jarvis.heard.clear();
        self.jarvis.last_reply.clear();
        self.jarvis.last_tick = Some(Instant::now());
        let ch = self.jarvis.game.chamber();
        self.jarvis_push(
            Tone::Game,
            format!(
                "Jarvis Quest begins — {} chambers, {} turns, {}s a turn. Chamber 1: {}. Needs: {}. {}",
                CHAMBERS.len(),
                TURN_BUDGET,
                TURN_MS / 1000,
                ch.name,
                ch.needs.iter().map(|a| a.name()).collect::<Vec<_>>().join(", "),
                ch.blurb
            ),
            vec![],
        );
    }

    fn jarvis_say(&mut self) {
        let text = self.jarvis.say.trim().to_string();
        if text.is_empty() || self.jarvis.game.phase != Phase::Playing || self.jarvis.awaiting {
            return;
        }
        if self.jarvis.hub != Hub::On || self.jarvis.client.is_none() {
            self.jarvis_push(
                Tone::System,
                "Connect to the Jarvis hub first.".into(),
                vec![],
            );
            return;
        }
        if let Some(c) = &self.jarvis.client {
            c.send(&ClientMsg::Say(text.clone()));
        }
        self.jarvis.say.clear();
        self.jarvis.awaiting = true;
        self.jarvis.heard.clear();
        self.jarvis.last_tick = Some(Instant::now());
        self.jarvis_push(Tone::User, format!("You: {text}"), vec![]);
    }

    fn jarvis_give_up(&mut self) {
        if self.jarvis.game.phase != Phase::Playing {
            return;
        }
        self.jarvis.awaiting = false;
        self.jarvis.game.give_up();
        let line = settle(&mut self.jarvis.save, &mut self.jarvis.game);
        store_save(&self.ctx, &self.jarvis.save);
        self.jarvis_push(Tone::Game, line, vec![]);
    }

    /// Read the last hub reply aloud (phone TTS, or the gateway `voice.tts` on desktop), then
    /// tell the hub we finished speaking (`spoke` opens the follow-up window).
    fn jarvis_talk(&mut self) {
        let text = self.jarvis.last_reply.clone();
        if text.is_empty() {
            return;
        }
        self.voice_speak(&text);
        if let Some(c) = &self.jarvis.client {
            c.send(&ClientMsg::Spoke);
        }
    }

    fn jarvis_frame(&mut self, f: HubFrame) {
        match f {
            HubFrame::Welcome {
                protocol,
                server,
                client_id,
            } => {
                self.jarvis.server = server.clone();
                self.jarvis.client_id = client_id.clone();
                self.jarvis_push(
                    Tone::System,
                    format!("Hub: {server} · protocol {protocol} · client {client_id}"),
                    vec![],
                );
                if protocol != 1 {
                    self.jarvis_push(
                        Tone::System,
                        format!("Hub speaks protocol {protocol}; this screen speaks protocol 1."),
                        vec![],
                    );
                }
            }
            HubFrame::Client {
                client_id,
                mode,
                clients,
            } => {
                self.jarvis.client_id = client_id.clone();
                self.jarvis_push(
                    Tone::System,
                    format!("Hello accepted: {mode} client {client_id} ({clients} connected)"),
                    vec![],
                );
            }
            HubFrame::Intent {
                intent,
                route,
                need,
            } => {
                self.jarvis.heard = format!("{intent} → {route} (needs {need})");
            }
            HubFrame::Transcript { text, wake } => {
                self.jarvis_push(
                    Tone::Hub,
                    format!(
                        "Transcript ({}): {text}",
                        if wake { "wake word" } else { "no wake word" }
                    ),
                    vec![],
                );
            }
            HubFrame::Reply(r) => self.jarvis_reply(r),
            HubFrame::Listening { state, text } => {
                if state == "ignored" {
                    if self.jarvis.awaiting {
                        self.jarvis.awaiting = false;
                    }
                    let t = text.unwrap_or_default();
                    self.jarvis_push(Tone::Hub, format!("Ignored: {t}"), vec![]);
                }
            }
            HubFrame::Notice { text } => {
                if self.jarvis.awaiting && text.starts_with("ignored:") {
                    self.jarvis.awaiting = false;
                }
                self.jarvis_push(Tone::Hub, format!("Notice: {text}"), vec![]);
            }
            HubFrame::Error { code, text } => {
                if self.jarvis.awaiting {
                    self.jarvis.awaiting = false;
                }
                self.jarvis_push(Tone::System, format!("Hub error [{code}]: {text}"), vec![]);
            }
            HubFrame::Pong { .. } => {}
            HubFrame::Unknown { kind } => {
                if kind == "bad-frame" {
                    self.jarvis_push(
                        Tone::System,
                        "Unreadable frame from the hub.".into(),
                        vec![],
                    );
                }
            }
        }
    }

    fn jarvis_reply(&mut self, r: ReplyFrame) {
        let action = intent_action(&r.intent);
        let shown = format!(
            "Jarvis [{} → {}]: {}",
            r.intent,
            action.map(Action::name).unwrap_or("?"),
            r.text
        );
        self.jarvis.last_reply = if r.chunks.is_empty() {
            r.text.clone()
        } else {
            r.chunks.join(" ")
        };
        if !self.jarvis.awaiting {
            self.jarvis_push(Tone::Hub, shown, r.chunks);
            return;
        }
        self.jarvis.awaiting = false;
        self.jarvis_push(Tone::Hub, shown, r.chunks);
        let Some(a) = action else {
            self.jarvis_push(
                Tone::System,
                format!(
                    "The game has no move for intent `{}` — turn not spent.",
                    r.intent
                ),
                vec![],
            );
            return;
        };
        let outcome = self.jarvis.game.apply(a);
        self.jarvis_after(outcome);
    }

    fn jarvis_after(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::NotPlaying => {}
            Outcome::Missed => {
                let msg = format!(
                    "Wrong move — 1 turn spent. {} still needs: {}.",
                    self.jarvis.game.chamber().name,
                    self.jarvis.game.remaining().join(", ")
                );
                self.jarvis_push(Tone::Game, msg, vec![]);
            }
            Outcome::Scored {
                points,
                cleared_room,
            } => {
                let msg = if cleared_room {
                    let ch = self.jarvis.game.chamber();
                    format!(
                        "+{points} points — chamber cleared. Next: {} (needs {}). {}",
                        ch.name,
                        ch.needs
                            .iter()
                            .map(|a| a.name())
                            .collect::<Vec<_>>()
                            .join(", "),
                        ch.blurb
                    )
                } else {
                    format!(
                        "+{points} points. {} still needs: {}.",
                        self.jarvis.game.chamber().name,
                        self.jarvis.game.remaining().join(", ")
                    )
                };
                self.jarvis_push(Tone::Game, msg, vec![]);
            }
            Outcome::Won { .. } | Outcome::Lost(_) => {
                let line = settle(&mut self.jarvis.save, &mut self.jarvis.game);
                store_save(&self.ctx, &self.jarvis.save);
                self.jarvis_push(Tone::Game, line, vec![]);
            }
        }
    }

    /// Per-frame: move the lamp, pick up the connect result, drain hub frames.
    fn jarvis_poll(&mut self) {
        let now = Instant::now();
        let dt = self
            .jarvis
            .last_tick
            .map(|t| now.duration_since(t).as_millis() as u64)
            .unwrap_or(0);
        self.jarvis.last_tick = Some(now);
        if self.jarvis.game.phase == Phase::Playing
            && !self.jarvis.awaiting
            && dt > 0
            && self.jarvis.game.tick(dt)
        {
            let line = settle(&mut self.jarvis.save, &mut self.jarvis.game);
            store_save(&self.ctx, &self.jarvis.save);
            self.jarvis_push(Tone::Game, line, vec![]);
        }

        let mut conn_done: Option<Result<HubClient, String>> = None;
        if let Some(rx) = &self.jarvis.connect_rx {
            if let Ok(r) = rx.try_recv() {
                conn_done = Some(r);
            }
        }
        if let Some(res) = conn_done {
            self.jarvis.connect_rx = None;
            match res {
                Ok(c) => {
                    c.send(&ClientMsg::Hello);
                    self.jarvis.client = Some(c);
                    self.jarvis.hub = Hub::On;
                    self.jarvis.err.clear();
                    self.jarvis_push(
                        Tone::System,
                        "WebSocket connected — said hello.".into(),
                        vec![],
                    );
                }
                Err(e) => {
                    let refused = e.contains("cannot reach the hub");
                    self.jarvis.hub = Hub::Down;
                    self.jarvis.err = e.clone();
                    self.jarvis_push(Tone::System, format!("Hub not running: {e}"), vec![]);
                    if refused && !self.jarvis.auto_tried && !cfg!(target_os = "android") {
                        self.jarvis.auto_tried = true;
                        self.jarvis_start_hub();
                    }
                }
            }
        }

        let mut items: Vec<HubIn> = Vec::new();
        if let Some(c) = &self.jarvis.client {
            while let Some(it) = c.try_recv() {
                items.push(it);
            }
        }
        for it in items {
            match it {
                HubIn::Frame(f) => self.jarvis_frame(f),
                HubIn::Closed(reason) => {
                    self.jarvis.client = None;
                    self.jarvis.hub = Hub::Down;
                    self.jarvis.awaiting = false;
                    self.jarvis.err = reason.clone();
                    self.jarvis_push(
                        Tone::System,
                        format!("Hub connection closed: {reason}"),
                        vec![],
                    );
                }
            }
        }
    }

    pub(crate) fn jarvis_ui(&mut self, ui: &mut egui::Ui) {
        if self.header(ui, "Jarvis Game") {
            return;
        }
        self.jarvis_load();
        if self.jarvis.last_tick.is_none() {
            self.jarvis.last_tick = Some(Instant::now());
        }
        self.jarvis_poll();

        let phone = cfg!(target_os = "android");
        let wide = self.wide;
        if self.jarvis.game.phase == Phase::Playing {
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        }
        self.status_line(ui);

        let card_bg = if wide { D_CARD } else { CARD };
        let fg = if wide {
            D_FG
        } else {
            Color32::from_rgb(236, 236, 238)
        };
        let sub = if wide { D_SUB } else { MUTED };
        let accent = if wide { D_PRIMARY } else { ACCENT };
        let border = if wide {
            D_BORDER
        } else {
            Color32::from_gray(52)
        };

        let mut act_connect = false;
        let mut act_start_hub = false;
        let mut act_disconnect = false;
        let mut act_start_game = false;
        let mut act_give_up = false;
        let mut act_say = false;
        let mut act_talk = false;

        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .id_salt("jarvis-scroll")
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(
                            "Jarvis Quest — a command-driven dungeon. Type a command; the jarvis hub classifies its intent and the game turns that intent into a move. Clear five chambers before the turns or the lamp runs out.",
                        )
                        .color(sub)
                        .size(14.0),
                    )
                    .wrap(),
                );
                ui.add_space(6.0);

                // ── Jarvis hub panel ──
                jcard(ui, card_bg, border, wide, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new("Jarvis hub")
                                .font(FontId::new(16.0, bold()))
                                .color(fg),
                        );
                        let (w, c) = hub_word(self.jarvis.hub, &self.jarvis.err);
                        ui.label(RichText::new(w).color(c).size(13.0));
                    });
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut self.jarvis.url)
                            .hint_text(DEFAULT_URL)
                            .desired_width(f32::INFINITY),
                    );
                    if r.changed() {
                        self.status.clear();
                    }
                    ui.add(
                        egui::TextEdit::singleline(&mut self.jarvis.token)
                            .password(true)
                            .hint_text("token (optional — only when the hub runs with --token)")
                            .desired_width(f32::INFINITY),
                    );
                    ui.horizontal_wrapped(|ui| {
                        let on = self.jarvis.hub == Hub::On;
                        let connecting = self.jarvis.hub == Hub::Connecting;
                        if !connecting
                            && jbtn(
                                ui,
                                if on { "Reconnect" } else { "Connect" },
                                phone,
                                true,
                                accent,
                                card_bg,
                                true,
                            )
                        {
                            act_connect = true;
                        }
                        if self.jarvis.hub != Hub::Off
                            && jbtn(ui, "Disconnect", phone, false, accent, card_bg, true)
                        {
                            act_disconnect = true;
                        }
                        if cfg!(not(target_os = "android"))
                            && self.jarvis.hub == Hub::Down
                            && jbtn(ui, "Start hub", phone, false, accent, card_bg, true)
                        {
                            act_start_hub = true;
                        }
                    });
                    if self.jarvis.hub == Hub::Connecting {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new("Connecting…").color(sub).size(13.0));
                        });
                    }
                    let endpoint = ws_url(&self.jarvis.url, "").unwrap_or_else(|_| self.jarvis.url.clone());
                    jkv(ui, "endpoint", &endpoint, sub, fg);
                    if self.jarvis.hub == Hub::On && !self.jarvis.server.is_empty() {
                        jkv(
                            ui,
                            "hub",
                            &format!(
                                "{} · protocol 1 · client {}",
                                self.jarvis.server, self.jarvis.client_id
                            ),
                            sub,
                            fg,
                        );
                    }
                    if self.jarvis.hub == Hub::Down && !self.jarvis.err.is_empty() {
                        let head = if hub_unreachable(&self.jarvis.err) {
                            "Hub not running"
                        } else {
                            "Hub error"
                        };
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("{head}: {}", self.jarvis.err))
                                    .color(RED)
                                    .size(13.0),
                            )
                            .wrap()
                            .selectable(true),
                        );
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!(
                                    "The hub is a separate binary: run `{BIN} serve --bind 127.0.0.1 --port 7777` (or press Start hub on desktop)."
                                ))
                                .color(sub)
                                .size(12.0),
                            )
                            .wrap(),
                        );
                    }
                });
                ui.add_space(8.0);

                // ── Game ──
                jcard(ui, card_bg, border, wide, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new("Jarvis Quest")
                                .font(FontId::new(16.0, bold()))
                                .color(fg),
                        );
                        let (pw, pc) = phase_word(self.jarvis.game.phase);
                        ui.label(RichText::new(pw).color(pc).size(13.0));
                        if self.jarvis.game.phase == Phase::Playing {
                            ui.label(
                                RichText::new(format!(
                                    "Chamber {}/{}",
                                    self.jarvis.game.room + 1,
                                    CHAMBERS.len()
                                ))
                                .color(sub)
                                .size(13.0),
                            );
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        jstat(ui, "Score", &self.jarvis.game.score.to_string(), fg, sub);
                        jstat(ui, "High", &self.jarvis.save.high_score.to_string(), fg, sub);
                        if matches!(self.jarvis.game.phase, Phase::Playing | Phase::Lost) {
                            let turns = self.jarvis.game.turns_left;
                            jstat(
                                ui,
                                "Turns",
                                &turns.to_string(),
                                if turns <= 4 { RED } else { fg },
                                sub,
                            );
                        }
                        if self.jarvis.game.phase == Phase::Playing {
                            let lamp = self.jarvis.game.turn_ms;
                            jstat(
                                ui,
                                "Lamp",
                                &format!("{:.0}s", lamp as f32 / 1000.0),
                                if lamp <= 8000 { RED } else { fg },
                                sub,
                            );
                        }
                    });

                    match self.jarvis.game.phase {
                        Phase::Idle => {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!(
                                        "{} chambers, {} turns, {} seconds a turn. Start a run, then type commands — the hub decides the intent and the room decides whether that move helps. High scores are saved in the app.",
                                        CHAMBERS.len(),
                                        TURN_BUDGET,
                                        TURN_MS / 1000
                                    ))
                                    .color(sub)
                                    .size(13.0),
                                )
                                .wrap(),
                            );
                            let on = self.jarvis.hub == Hub::On;
                            if jbtn(ui, "Start game", phone, true, accent, card_bg, on) {
                                act_start_game = true;
                            }
                            if !on {
                                ui.label(
                                    RichText::new("Connect to the Jarvis hub first.")
                                        .color(sub)
                                        .size(12.5),
                                );
                            }
                        }
                        Phase::Playing => {
                            let ch = self.jarvis.game.chamber();
                            ui.label(
                                RichText::new(ch.name)
                                    .font(FontId::new(if phone { 18.0 } else { 15.0 }, bold()))
                                    .color(fg),
                            );
                            ui.add(
                                egui::Label::new(RichText::new(ch.blurb).color(sub).size(13.0))
                                    .wrap(),
                            );
                            ui.horizontal_wrapped(|ui| {
                                for (i, a) in ch.needs.iter().enumerate() {
                                    let done = self.jarvis.game.done.get(i).copied().unwrap_or(false);
                                    let (mark, col) = if done { ("✓", GREEN) } else { ("○", fg) };
                                    ui.label(
                                        RichText::new(format!("{mark} {}", a.name()))
                                            .color(col)
                                            .size(14.0),
                                    );
                                }
                            });
                            ui.horizontal_wrapped(|ui| {
                                let w = if phone {
                                    ui.available_width()
                                } else {
                                    (ui.available_width() - 190.0).max(220.0)
                                };
                                let r = ui.add(
                                    egui::TextEdit::singleline(&mut self.jarvis.say)
                                        .hint_text("Say a command… e.g. stop · build me a ring toss game · what battery is my headset on?")
                                        .desired_width(w)
                                        .font(FontId::new(
                                            if phone { 17.0 } else { 14.5 },
                                            FontFamily::Proportional,
                                        )),
                                );
                                let entered =
                                    r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                let can_say = self.jarvis.hub == Hub::On
                                    && !self.jarvis.awaiting
                                    && !self.jarvis.say.trim().is_empty();
                                if jbtn(ui, "Say", phone, true, accent, card_bg, can_say)
                                    || (entered && can_say)
                                {
                                    act_say = true;
                                }
                                if jbtn(ui, "Give up", phone, false, accent, card_bg, true) {
                                    act_give_up = true;
                                }
                            });
                            if self.jarvis.awaiting {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    let heard = if self.jarvis.heard.is_empty() {
                                        "Jarvis is listening…".to_string()
                                    } else {
                                        format!("Jarvis hears: {}", self.jarvis.heard)
                                    };
                                    ui.label(RichText::new(heard).color(sub).size(13.0));
                                });
                            } else {
                                let rem: Vec<String> = self
                                    .jarvis
                                    .game
                                    .remaining()
                                    .into_iter()
                                    .map(str::to_string)
                                    .collect();
                                ui.label(
                                    RichText::new(format!("Turn needs: {}.", rem.join(", ")))
                                        .color(sub)
                                        .size(12.5),
                                );
                            }
                        }
                        Phase::Won => {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!(
                                        "You escaped the Vault with {} points (final bonus {}).{}",
                                        self.jarvis.game.score,
                                        self.jarvis.game.last_bonus,
                                        if self.jarvis.game.new_high {
                                            " New high score!"
                                        } else {
                                            ""
                                        }
                                    ))
                                    .color(GREEN)
                                    .size(14.0),
                                )
                                .wrap(),
                            );
                            if jbtn(
                                ui,
                                "Play again",
                                phone,
                                true,
                                accent,
                                card_bg,
                                self.jarvis.hub == Hub::On,
                            ) {
                                act_start_game = true;
                            }
                        }
                        Phase::Lost => {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!(
                                        "Run over — {}. Score {}.{}",
                                        self.jarvis.game.why.unwrap_or(Why::GaveUp).text(),
                                        self.jarvis.game.score,
                                        if self.jarvis.game.new_high {
                                            " New high score!"
                                        } else {
                                            ""
                                        }
                                    ))
                                    .color(RED)
                                    .size(14.0),
                                )
                                .wrap(),
                            );
                            if jbtn(
                                ui,
                                "Try again",
                                phone,
                                true,
                                accent,
                                card_bg,
                                self.jarvis.hub == Hub::On,
                            ) {
                                act_start_game = true;
                            }
                        }
                    }
                });
                ui.add_space(8.0);

                // ── Legend: intent -> move ──
                jcard(ui, card_bg, border, wide, |ui| {
                    ui.label(
                        RichText::new("How Jarvis hears you")
                            .font(FontId::new(16.0, bold()))
                            .color(fg),
                    );
                    for a in Action::ALL {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(a.name()).color(accent).size(13.5));
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!(
                                        "← {} intent · say \"{}\"",
                                        a.intent(),
                                        a.example()
                                    ))
                                    .color(sub)
                                    .size(13.0),
                                )
                                .wrap(),
                            );
                        });
                    }
                    ui.add(
                        egui::Label::new(
                            RichText::new(
                                "The hub decides the intent from what you type; the game only sees the intent. An unknown intent does not cost a turn.",
                            )
                            .color(sub)
                            .size(12.0),
                        )
                        .wrap(),
                    );
                });
                ui.add_space(8.0);

                // ── Log ──
                jcard(ui, card_bg, border, wide, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!("Jarvis log ({})", self.jarvis.log.len()))
                                .font(FontId::new(16.0, bold()))
                                .color(fg),
                        );
                        if jbtn(
                            ui,
                            "Read aloud",
                            phone,
                            false,
                            accent,
                            card_bg,
                            !self.jarvis.last_reply.is_empty(),
                        ) {
                            act_talk = true;
                        }
                    });
                    if self.jarvis.log.is_empty() {
                        ui.label(
                            RichText::new("Nothing yet — connect, start a run, then say a command.")
                                .color(sub)
                                .size(13.0),
                        );
                    }
                    egui::ScrollArea::vertical()
                        .id_salt("jarvis-log")
                        .max_height(320.0)
                        .auto_shrink(false)
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            for e in &self.jarvis.log {
                                let col = match e.tone {
                                    Tone::User => accent,
                                    Tone::Hub => fg,
                                    Tone::Game => GREEN,
                                    Tone::System => sub,
                                };
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&e.text)
                                            .color(col)
                                            .size(if phone { 15.0 } else { 13.0 }),
                                    )
                                    .wrap()
                                    .selectable(true),
                                );
                                if !e.chunks.is_empty() {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!("speak: {}", e.chunks.join(" · ")))
                                                .color(sub)
                                                .monospace()
                                                .size(if phone { 13.0 } else { 11.5 }),
                                        )
                                        .wrap()
                                        .selectable(true),
                                    );
                                }
                            }
                        });
                });
                ui.add_space(6.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(format!(
                            "Hub: {BIN} serve --bind 127.0.0.1 --port 7777 [--token T] — protocol 1 over ws://…/ws (jarvis-vr-rs)."
                        ))
                        .color(sub)
                        .size(12.0),
                    )
                    .wrap(),
                );
            });

        // Persist the hub URL alongside the high score.
        if self.jarvis.save.url != self.jarvis.url {
            self.jarvis.save.url = self.jarvis.url.clone();
            store_save(&self.ctx, &self.jarvis.save);
        }

        if act_disconnect {
            self.jarvis_disconnect();
        }
        if act_connect {
            self.jarvis.auto_tried = false;
            self.jarvis_connect();
        }
        if act_start_hub {
            self.jarvis.auto_tried = true;
            self.jarvis_start_hub();
        }
        if act_say {
            self.jarvis_say();
        }
        if act_start_game {
            self.jarvis_start_game();
        }
        if act_give_up {
            self.jarvis_give_up();
        }
        if act_talk {
            self.jarvis_talk();
        }
    }
}

// ── small UI helpers ─────────────────────────────────────────────────────────────────────────

fn jcard(
    ui: &mut egui::Ui,
    bg: Color32,
    border: Color32,
    wide: bool,
    add: impl FnOnce(&mut egui::Ui),
) {
    egui::Frame::new()
        .fill(bg)
        .corner_radius(if wide { 14 } else { 20 })
        .stroke(Stroke::new(1.0, border))
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

#[allow(clippy::too_many_arguments)]
fn jbtn(
    ui: &mut egui::Ui,
    label: &str,
    phone: bool,
    primary: bool,
    accent: Color32,
    card_bg: Color32,
    enabled: bool,
) -> bool {
    let fill = if primary { accent } else { card_bg };
    let text = RichText::new(label)
        .size(if phone { 17.0 } else { 14.0 })
        .color(Color32::WHITE);
    let b = egui::Button::new(text)
        .fill(fill)
        .stroke(Stroke::new(
            1.0,
            if primary {
                accent
            } else {
                Color32::from_gray(58)
            },
        ))
        .corner_radius(if phone { 18 } else { 8 })
        .min_size(egui::vec2(0.0, if phone { 44.0 } else { 30.0 }));
    ui.add_enabled(enabled, b).clicked()
}

fn jkv(ui: &mut egui::Ui, k: &str, v: &str, sub: Color32, fg: Color32) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(k).color(sub).size(13.0));
        ui.add(
            egui::Label::new(RichText::new(v).color(fg).size(13.0))
                .wrap()
                .selectable(true),
        );
    });
}

fn jstat(ui: &mut egui::Ui, label: &str, value: &str, fg: Color32, sub: Color32) {
    ui.label(RichText::new(label).color(sub).size(12.0));
    ui.label(RichText::new(value).color(fg).size(15.0).strong());
    ui.add_space(10.0);
}

// ── tests ────────────────────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intent_action_maps_every_hub_intent() {
        assert_eq!(intent_action("voice-control"), Some(Action::Move));
        assert_eq!(intent_action("dev"), Some(Action::Look));
        assert_eq!(intent_action("game"), Some(Action::Build));
        assert_eq!(intent_action("device"), Some(Action::Open));
        assert_eq!(intent_action("research"), Some(Action::Scan));
        assert_eq!(intent_action("chat"), Some(Action::Ask));
        assert_eq!(intent_action("  Chat "), Some(Action::Ask));
        assert_eq!(intent_action("greeting"), None);
        assert_eq!(intent_action(""), None);
    }

    #[test]
    fn action_meta_round_trips_to_intent() {
        for a in Action::ALL {
            assert_eq!(intent_action(a.intent()), Some(a));
            assert!(!a.name().is_empty());
            assert!(!a.example().is_empty());
        }
    }

    #[test]
    fn chambers_use_every_action_and_fit_the_budget() {
        let total: usize = CHAMBERS.iter().map(|c| c.needs.len()).sum();
        assert!(total <= TURN_BUDGET as usize, "{total} moves > budget");
        for a in Action::ALL {
            assert!(
                CHAMBERS.iter().any(|c| c.needs.contains(&a)),
                "{} never required",
                a.name()
            );
        }
        assert!(CHAMBERS
            .iter()
            .all(|c| !c.needs.is_empty() && !c.name.is_empty()));
    }

    #[test]
    fn start_sets_a_fresh_playing_state() {
        let mut g = Game::default();
        assert_eq!(g.phase, Phase::Idle);
        g.start();
        assert_eq!(g.phase, Phase::Playing);
        assert_eq!(g.room, 0);
        assert_eq!(g.score, 0);
        assert_eq!(g.turns_left, TURN_BUDGET);
        assert_eq!(g.turn_ms, TURN_MS);
        assert_eq!(g.done, vec![false; CHAMBERS[0].needs.len()]);
        assert_eq!(
            g.remaining(),
            CHAMBERS[0]
                .needs
                .iter()
                .map(|a| a.name())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn correct_moves_score_and_advance_to_a_win() {
        let mut g = Game::default();
        g.start();
        let mut base = 0u32;
        let mut lamp_bonus = 0u32;
        for (room, ch) in CHAMBERS.iter().enumerate() {
            for (i, a) in ch.needs.iter().enumerate() {
                let before = g.score;
                let out = g.apply(*a);
                if room == CHAMBERS.len() - 1 && i + 1 == ch.needs.len() {
                    let bonus = (TURN_BUDGET - 14) * TURN_BONUS + TURN_MS / 1000;
                    assert_eq!(out, Outcome::Won { bonus });
                    base += 10 * (room as u32 + 1);
                    lamp_bonus += bonus;
                    assert_eq!(g.phase, Phase::Won);
                } else {
                    let cleared = i + 1 == ch.needs.len();
                    assert_eq!(
                        out,
                        Outcome::Scored {
                            points: 10 * (room as u32 + 1),
                            cleared_room: cleared
                        }
                    );
                    assert_eq!(g.score, before + 10 * (room as u32 + 1));
                    base += 10 * (room as u32 + 1);
                    if cleared {
                        assert_eq!(g.room, room + 1);
                        assert_eq!(g.phase, Phase::Playing);
                    }
                }
            }
        }
        assert_eq!(g.score, base + lamp_bonus);
        assert_eq!(g.score, 600);
        assert!(!g.new_high, "settle() has not run yet");
    }

    #[test]
    fn wrong_move_costs_a_turn_and_scores_nothing() {
        let mut g = Game::default();
        g.start();
        // Chamber 0 needs Open + Move; Ask is wrong.
        let out = g.apply(Action::Ask);
        assert_eq!(out, Outcome::Missed);
        assert_eq!(g.score, 0);
        assert_eq!(g.turns_left, TURN_BUDGET - 1);
        assert_eq!(g.room, 0);
        assert!(g.done.iter().all(|d| !*d));
        // The same seal cannot be ticked twice.
        assert_eq!(
            g.apply(Action::Open),
            Outcome::Scored {
                points: 10,
                cleared_room: false
            }
        );
        assert_eq!(g.apply(Action::Open), Outcome::Missed);
        assert_eq!(g.score, 10);
    }

    #[test]
    fn spending_the_budget_loses() {
        let mut g = Game::default();
        g.start();
        for _ in 0..TURN_BUDGET {
            let out = g.apply(Action::Ask);
            assert_ne!(out, Outcome::NotPlaying);
        }
        assert_eq!(g.phase, Phase::Lost);
        assert_eq!(g.why, Some(Why::Turns));
        assert_eq!(g.turns_left, 0);
        assert_eq!(g.apply(Action::Open), Outcome::NotPlaying);
    }

    #[test]
    fn lamp_timeout_loses_and_only_ticks_while_playing() {
        let mut g = Game::default();
        assert!(!g.tick(1_000_000), "idle must not time out");
        g.start();
        assert!(!g.tick(10_000));
        assert_eq!(g.turn_ms, TURN_MS - 10_000);
        // A move resets the lamp.
        g.apply(Action::Open);
        assert_eq!(g.turn_ms, TURN_MS);
        assert!(g.tick(TURN_MS as u64 + 5));
        assert_eq!(g.phase, Phase::Lost);
        assert_eq!(g.why, Some(Why::Timeout));
        assert!(!g.tick(1_000), "lost must not time out again");
        assert_eq!(g.apply(Action::Open), Outcome::NotPlaying);
    }

    #[test]
    fn winning_on_the_last_turn_still_wins_and_the_lamp_adds_to_the_bonus() {
        let mut g = Game::default();
        g.start();
        // Reach the final chamber, clearing everything but its last seal.
        for (room, ch) in CHAMBERS.iter().enumerate() {
            for (i, a) in ch.needs.iter().enumerate() {
                if room == CHAMBERS.len() - 1 && i + 1 == ch.needs.len() {
                    continue;
                }
                g.apply(*a);
            }
        }
        assert_eq!(g.phase, Phase::Playing);
        assert_eq!(g.room, CHAMBERS.len() - 1);
        g.turns_left = 1;
        // Burn 12 s of the lamp so the time part of the bonus is smaller.
        g.tick(12_000);
        let score_before = g.score;
        let last = *CHAMBERS[CHAMBERS.len() - 1].needs.last().unwrap();
        let out = g.apply(last);
        // 0 turns left after the move + 18 s of lamp.
        assert_eq!(out, Outcome::Won { bonus: 18 });
        assert_eq!(g.phase, Phase::Won);
        assert_eq!(g.score, score_before + 50 + 18);
        assert_eq!(g.turns_left, 0);
    }

    #[test]
    fn give_up_ends_a_run_once() {
        let mut g = Game::default();
        g.give_up();
        assert_eq!(g.phase, Phase::Idle, "idle cannot give up");
        g.start();
        g.give_up();
        assert_eq!(g.phase, Phase::Lost);
        assert_eq!(g.why, Some(Why::GaveUp));
        g.give_up();
        assert_eq!(g.why, Some(Why::GaveUp));
    }

    #[test]
    fn settle_records_high_scores_only_when_beaten() {
        let mut save = Save::default();
        let mut g = Game::default();
        g.start();
        g.score = 300;
        g.turns_left = 5;
        g.phase = Phase::Won;
        let line = settle(&mut save, &mut g);
        assert!(line.contains("Victory"));
        assert!(line.contains("New high score"));
        assert!(g.new_high);
        assert_eq!(save.high_score, 300);
        assert_eq!(save.best_turns_left, 5);
        assert_eq!(save.runs, 1);

        // A worse run does not replace the high score.
        let mut g2 = Game::default();
        g2.start();
        g2.score = 120;
        g2.give_up();
        let line = settle(&mut save, &mut g2);
        assert!(line.contains("gave up"));
        assert!(!g2.new_high);
        assert_eq!(save.high_score, 300);
        assert_eq!(save.runs, 2);

        // A better run replaces it.
        let mut g3 = Game::default();
        g3.start();
        g3.score = 640;
        g3.phase = Phase::Won;
        g3.turns_left = 4;
        let line = settle(&mut save, &mut g3);
        assert!(line.contains("New high score"));
        assert!(g3.new_high);
        assert_eq!(save.high_score, 640);
        assert_eq!(save.best_turns_left, 4);
        assert_eq!(save.runs, 3);
    }

    #[test]
    fn save_serde_roundtrip_and_partial_json() {
        let s = Save {
            high_score: 512,
            best_turns_left: 3,
            runs: 7,
            url: "http://127.0.0.1:7777".into(),
        };
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<Save>(&json).unwrap(), s);
        let d: Save = serde_json::from_str("{\"high_score\": 42}").unwrap();
        assert_eq!(d.high_score, 42);
        assert_eq!(d.url, DEFAULT_URL);
        let d2: Save = serde_json::from_str("{\"url\": \"\"}").unwrap();
        assert_eq!(d2.url, "");
    }

    #[test]
    fn high_score_persists_in_egui_app_prefs() {
        let ctx = egui::Context::default();
        assert_eq!(load_save(&ctx), Save::default());
        let mut s = Save::default();
        s.record(321, 6);
        s.url = "http://127.0.0.1:7788".into();
        store_save(&ctx, &s);
        let got = load_save(&ctx);
        assert_eq!(got.high_score, 321);
        assert_eq!(got.best_turns_left, 6);
        assert_eq!(got.runs, 1);
        assert_eq!(got.url, "http://127.0.0.1:7788");
        // A blank url falls back to the default.
        store_save(
            &ctx,
            &Save {
                url: String::new(),
                ..Save::default()
            },
        );
        assert_eq!(load_save(&ctx).url, DEFAULT_URL);
    }

    #[test]
    fn client_frames_match_protocol_one() {
        let hello: Value = serde_json::from_str(&ClientMsg::Hello.to_json()).unwrap();
        assert_eq!(hello["type"], "hello");
        assert_eq!(hello["mode"], "desktop");
        assert_eq!(hello["protocol"], 1);
        assert!(hello["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x == "game"));
        assert!(hello["build"]
            .as_str()
            .unwrap()
            .starts_with("hermes-mobile "));

        let say: Value =
            serde_json::from_str(&ClientMsg::Say("tell me a \"joke\"\n".into()).to_json()).unwrap();
        assert_eq!(say["type"], "say");
        assert_eq!(say["text"], "tell me a \"joke\"\n");

        let stop: Value = serde_json::from_str(&ClientMsg::Stop.to_json()).unwrap();
        assert_eq!(stop["type"], "stop");
        let spoke: Value = serde_json::from_str(&ClientMsg::Spoke.to_json()).unwrap();
        assert_eq!(spoke["type"], "spoke");
        let ping: Value = serde_json::from_str(&ClientMsg::Ping(7).to_json()).unwrap();
        assert_eq!(
            (ping["type"].as_str(), ping["n"].as_u64()),
            (Some("ping"), Some(7))
        );
    }

    #[test]
    fn parses_every_protocol_one_frame() {
        let w = parse_frame(
            r#"{"type":"welcome","protocol":1,"server":"jarvis-vr 0.1.0","client_id":"c_1"}"#,
        )
        .unwrap();
        assert_eq!(
            w,
            HubFrame::Welcome {
                protocol: 1,
                server: "jarvis-vr 0.1.0".into(),
                client_id: "c_1".into()
            }
        );
        let c = parse_frame(r#"{"type":"client","client_id":"c_1","mode":"desktop","clients":1}"#)
            .unwrap();
        assert_eq!(
            c,
            HubFrame::Client {
                client_id: "c_1".into(),
                mode: "desktop".into(),
                clients: 1
            }
        );
        let i =
            parse_frame(r#"{"type":"intent","intent":"chat","route":"chat","need":"provider"}"#)
                .unwrap();
        assert_eq!(
            i,
            HubFrame::Intent {
                intent: "chat".into(),
                route: "chat".into(),
                need: "provider".into()
            }
        );
        let r = parse_frame(
            r#"{"type":"reply","id":"r_1","intent":"voice-control","route":"voice.control","need":"local","text":"Stopped.","source":"local","chunks":["Stopped."],"action":"stop_speaking"}"#,
        )
        .unwrap();
        assert_eq!(
            r,
            HubFrame::Reply(ReplyFrame {
                id: "r_1".into(),
                intent: "voice-control".into(),
                route: "voice.control".into(),
                need: "local".into(),
                text: "Stopped.".into(),
                source: "local".into(),
                chunks: vec!["Stopped.".into()],
                action: Some("stop_speaking".into()),
                research_topic: None,
                error: None,
            })
        );
        let rr = parse_frame(
            r#"{"type":"reply","id":"r_2","intent":"research","route":"research.lookup","need":"provider","text":"Mock","source":"mock","chunks":["Mock"],"research_topic":"fusion"}"#,
        )
        .unwrap();
        match rr {
            HubFrame::Reply(f) => {
                assert_eq!(f.research_topic.as_deref(), Some("fusion"));
                assert_eq!(f.action, None);
            }
            other => panic!("expected reply, got {other:?}"),
        }
        let e = parse_frame(
            r#"{"type":"reply","id":"r_3","intent":"dev","route":"dev.workspace","need":"provider","text":"The brain could not answer: boom","source":"local","chunks":[],"error":"boom"}"#,
        )
        .unwrap();
        match e {
            HubFrame::Reply(f) => {
                assert_eq!(f.error.as_deref(), Some("boom"));
                assert!(f.chunks.is_empty());
            }
            other => panic!("expected reply, got {other:?}"),
        }
        let l = parse_frame(r#"{"type":"listening","state":"ignored","text":"what time is it"}"#)
            .unwrap();
        assert_eq!(
            l,
            HubFrame::Listening {
                state: "ignored".into(),
                text: Some("what time is it".into())
            }
        );
        let l2 = parse_frame(r#"{"type":"listening","state":"idle"}"#).unwrap();
        assert_eq!(
            l2,
            HubFrame::Listening {
                state: "idle".into(),
                text: None
            }
        );
        assert_eq!(
            parse_frame(r#"{"type":"transcript","text":"hey jarvis","wake":true}"#).unwrap(),
            HubFrame::Transcript {
                text: "hey jarvis".into(),
                wake: true
            }
        );
        assert_eq!(
            parse_frame(r#"{"type":"notice","text":"ignored: no_wake_word"}"#).unwrap(),
            HubFrame::Notice {
                text: "ignored: no_wake_word".into()
            }
        );
        assert_eq!(
            parse_frame(r#"{"type":"error","code":"bad_message","text":"missing field"}"#).unwrap(),
            HubFrame::Error {
                code: "bad_message".into(),
                text: "missing field".into()
            }
        );
        assert_eq!(
            parse_frame(r#"{"type":"pong","n":4}"#).unwrap(),
            HubFrame::Pong { n: Some(4) }
        );
        assert_eq!(
            parse_frame(r#"{"type":"something_new","x":1}"#).unwrap(),
            HubFrame::Unknown {
                kind: "something_new".into()
            }
        );
        assert!(parse_frame("not json").is_err());
        assert!(parse_frame(r#"{"no_type":"x"}"#).is_err());
    }

    #[test]
    fn ws_url_builds_the_hub_endpoint() {
        assert_eq!(
            ws_url("http://127.0.0.1:7777", "").unwrap(),
            "ws://127.0.0.1:7777/ws"
        );
        assert_eq!(
            ws_url("http://127.0.0.1:7777/", "").unwrap(),
            "ws://127.0.0.1:7777/ws"
        );
        assert_eq!(
            ws_url("https://hub.local", "").unwrap(),
            "wss://hub.local/ws"
        );
        assert_eq!(
            ws_url("ws://127.0.0.1:7777/ws", "").unwrap(),
            "ws://127.0.0.1:7777/ws"
        );
        assert_eq!(
            ws_url("http://127.0.0.1:7777", "a b&c").unwrap(),
            "ws://127.0.0.1:7777/ws?token=a%20b%26c"
        );
        assert_eq!(
            ws_url("http://127.0.0.1:7777", "  ").unwrap(),
            "ws://127.0.0.1:7777/ws"
        );
        assert!(ws_url("", "").is_err());
        assert!(ws_url("127.0.0.1:7777", "").is_err());
        assert!(ws_url("ftp://x", "").is_err());
    }

    #[test]
    fn parse_hub_addr_splits_host_and_port() {
        assert_eq!(
            parse_hub_addr("http://127.0.0.1:7777").unwrap(),
            ("127.0.0.1".into(), 7777)
        );
        assert_eq!(
            parse_hub_addr("ws://127.0.0.1:7788/ws").unwrap(),
            ("127.0.0.1".into(), 7788)
        );
        assert_eq!(
            parse_hub_addr("http://localhost").unwrap(),
            ("localhost".into(), 7777)
        );
        assert_eq!(
            parse_hub_addr("http://[::1]:7799/ws").unwrap(),
            ("[::1]".into(), 7799)
        );
        assert!(parse_hub_addr("127.0.0.1:7777").is_err());
        assert!(parse_hub_addr("http://127.0.0.1:notaport").is_err());
        assert!(is_local_host("127.0.0.1"));
        assert!(is_local_host("localhost"));
        assert!(!is_local_host("192.168.1.5"));
    }

    #[cfg(not(target_os = "android"))]
    fn free_port() -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    }

    /// Real wire test: spawn `jarvis serve --mock` on a random port, say hello, say one turn,
    /// and check the frames. Skips (passes) when the jarvis binary is not installed.
    #[cfg(not(target_os = "android"))]
    #[test]
    fn real_hub_wire_when_available() {
        let Some(bin) = jarvis_bin() else {
            eprintln!("skipped: jarvis binary is not installed");
            return;
        };
        let port = free_port();
        let Ok(mut child) = std::process::Command::new(&bin)
            .args([
                "serve",
                "--bind",
                "127.0.0.1",
                "--port",
                &port.to_string(),
                "--mock",
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        else {
            eprintln!("skipped: cannot spawn {bin:?}");
            return;
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && !hub_reachable("127.0.0.1", port) {
            std::thread::sleep(Duration::from_millis(80));
        }
        let ready = hub_reachable("127.0.0.1", port);
        let outcome = if !ready {
            Err(format!("jarvis serve did not open port {port}"))
        } else {
            let url = ws_url(&format!("http://127.0.0.1:{port}"), "").unwrap();
            match HubClient::connect(&url, || {}) {
                Err(e) => Err(format!("connect: {e}")),
                Ok(client) => {
                    client.send(&ClientMsg::Hello);
                    let mut welcome = None;
                    let mut client_ack = false;
                    let mut reply = None;
                    let mut said = false;
                    let mut closed = None;
                    let deadline = Instant::now() + Duration::from_secs(5);
                    while Instant::now() < deadline && reply.is_none() && closed.is_none() {
                        let Some(item) = client.recv_timeout(Duration::from_millis(300)) else {
                            continue;
                        };
                        match item {
                            HubIn::Frame(HubFrame::Welcome {
                                protocol,
                                server,
                                client_id,
                            }) => welcome = Some((protocol, server, client_id)),
                            HubIn::Frame(HubFrame::Client { .. }) => client_ack = true,
                            HubIn::Frame(HubFrame::Reply(r)) => reply = Some(r),
                            HubIn::Frame(_) => {}
                            HubIn::Closed(r) => closed = Some(r),
                        }
                        if client_ack && !said && closed.is_none() {
                            client.send(&ClientMsg::Say("tell me a joke".into()));
                            said = true;
                        }
                    }
                    let out = (|| -> Result<(u32, String, ReplyFrame), String> {
                        if let Some(r) = closed {
                            return Err(format!("closed: {r}"));
                        }
                        let (protocol, _server, _id) = welcome.ok_or("no welcome frame")?;
                        if !client_ack {
                            return Err("no client ack".into());
                        }
                        let r = reply.ok_or("no reply frame")?;
                        Ok((protocol, url, r))
                    })();
                    finish_hub(&mut child, out)
                }
            }
        };
        let (protocol, _url, r) = outcome.expect("real hub wire");
        assert_eq!(protocol, 1);
        assert_eq!(r.intent, "chat");
        assert_eq!(r.route, "chat");
        assert_eq!(r.source, "mock");
        assert!(!r.text.is_empty());
        assert!(!r.chunks.is_empty());
        assert!(r.text.contains("tell me a joke"));
    }

    /// Real end-to-end session: a full winning run against a live `jarvis serve --mock`, using
    /// the phrases shown in the screen's legend. Run with `--nocapture` to see the session log.
    /// Skips (passes) when the jarvis binary is not installed.
    #[cfg(not(target_os = "android"))]
    #[test]
    fn real_hub_full_game_when_available() {
        let Some(bin) = jarvis_bin() else {
            eprintln!("skipped: jarvis binary is not installed");
            return;
        };
        let port = free_port();
        let Ok(mut child) = std::process::Command::new(&bin)
            .args([
                "serve",
                "--bind",
                "127.0.0.1",
                "--port",
                &port.to_string(),
                "--mock",
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        else {
            eprintln!("skipped: cannot spawn {bin:?}");
            return;
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && !hub_reachable("127.0.0.1", port) {
            std::thread::sleep(Duration::from_millis(80));
        }
        let ready = hub_reachable("127.0.0.1", port);
        let outcome: Result<(Game, Save), String> = if !ready {
            Err(format!("jarvis serve did not open port {port}"))
        } else {
            let url = ws_url(&format!("http://127.0.0.1:{port}"), "").unwrap();
            match HubClient::connect(&url, || {}) {
                Err(e) => Err(format!("connect: {e}")),
                Ok(client) => (|| -> Result<(Game, Save), String> {
                    client.send(&ClientMsg::Hello);
                    let deadline = Instant::now() + Duration::from_secs(5);
                    let mut acked = false;
                    while Instant::now() < deadline && !acked {
                        match client.recv_timeout(Duration::from_millis(300)) {
                            Some(HubIn::Frame(HubFrame::Client { .. })) => acked = true,
                            Some(HubIn::Frame(_)) | None => {}
                            Some(HubIn::Closed(r)) => return Err(format!("closed: {r}")),
                        }
                    }
                    if !acked {
                        return Err("hello was not acknowledged".into());
                    }
                    let mut g = Game::default();
                    let mut save = Save::default();
                    g.start();
                    println!("== Jarvis Quest against a live hub ({url}) ==");
                    let mut moves = 0;
                    while g.phase == Phase::Playing {
                        let want = g
                            .chamber()
                            .needs
                            .iter()
                            .enumerate()
                            .find(|(i, _)| !g.done[*i])
                            .map(|(_, a)| *a)
                            .ok_or("chamber has no open need")?;
                        let phrase = want.example();
                        client.send(&ClientMsg::Say(phrase.into()));
                        let deadline = Instant::now() + Duration::from_secs(5);
                        let mut reply = None;
                        while Instant::now() < deadline && reply.is_none() {
                            match client.recv_timeout(Duration::from_millis(300)) {
                                Some(HubIn::Frame(HubFrame::Reply(r))) => reply = Some(r),
                                Some(HubIn::Frame(_)) | None => {}
                                Some(HubIn::Closed(r)) => return Err(format!("closed: {r}")),
                            }
                        }
                        let r = reply.ok_or_else(|| format!("no reply for {phrase:?}"))?;
                        let got = intent_action(&r.intent);
                        if got != Some(want) {
                            return Err(format!(
                                "{phrase:?} -> intent {:?}, wanted {}",
                                r.intent,
                                want.name()
                            ));
                        }
                        let out = g.apply(want);
                        moves += 1;
                        println!("{moves:2}. say {phrase:?}");
                        println!(
                            "    hub: intent={} route={} source={} chunks={:?}",
                            r.intent, r.route, r.source, r.chunks
                        );
                        println!(
                            "    game: {} (+{}) -> score={} turns_left={} room={}/{} phase={:?}",
                            want.name(),
                            match out {
                                Outcome::Scored { points, .. } => points.to_string(),
                                Outcome::Won { bonus } => format!("{bonus} bonus"),
                                _ => "0".into(),
                            },
                            g.score,
                            g.turns_left,
                            g.room + 1,
                            CHAMBERS.len(),
                            g.phase
                        );
                    }
                    let line = settle(&mut save, &mut g);
                    println!("{line}");
                    println!(
                        "end: moves={moves} score={} high={} runs={}",
                        g.score, save.high_score, save.runs
                    );
                    Ok((g, save))
                })(),
            }
        };
        let _ = child.kill();
        let _ = child.wait();
        let (g, save) = outcome.expect("full game against the live hub");
        assert_eq!(g.phase, Phase::Won);
        assert_eq!(g.score, 600);
        assert_eq!(save.high_score, 600);
        assert_eq!(save.runs, 1);
        assert!(g.new_high);
    }

    #[cfg(not(target_os = "android"))]
    fn finish_hub<T>(child: &mut std::process::Child, r: Result<T, String>) -> Result<T, String> {
        let _ = child.kill();
        let _ = child.wait();
        r
    }

    /// The token gate: wrong token -> 401 with a readable message; right token -> welcome.
    #[cfg(not(target_os = "android"))]
    #[test]
    fn real_hub_token_gate_when_available() {
        let Some(bin) = jarvis_bin() else {
            eprintln!("skipped: jarvis binary is not installed");
            return;
        };
        let port = free_port();
        let Ok(mut child) = std::process::Command::new(&bin)
            .args([
                "serve",
                "--bind",
                "127.0.0.1",
                "--port",
                &port.to_string(),
                "--mock",
                "--token",
                "s3cret",
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        else {
            eprintln!("skipped: cannot spawn {bin:?}");
            return;
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && !hub_reachable("127.0.0.1", port) {
            std::thread::sleep(Duration::from_millis(80));
        }
        let ready = hub_reachable("127.0.0.1", port);
        let outcome = (|| -> Result<(), String> {
            if !ready {
                return Err(format!("jarvis serve did not open port {port}"));
            }
            let base = format!("http://127.0.0.1:{port}");
            let wrong = ws_url(&base, "nope").unwrap();
            let err = match HubClient::connect(&wrong, || {}) {
                Ok(_) => return Err("wrong token was accepted".into()),
                Err(e) => e,
            };
            if !err.contains("401") {
                return Err(format!("unexpected error for wrong token: {err}"));
            }
            let right = ws_url(&base, "s3cret").unwrap();
            let client = HubClient::connect(&right, || {}).map_err(|e| format!("connect: {e}"))?;
            client.send(&ClientMsg::Hello);
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut saw_welcome = false;
            while Instant::now() < deadline && !saw_welcome {
                if let Some(HubIn::Frame(HubFrame::Welcome { protocol, .. })) =
                    client.recv_timeout(Duration::from_millis(300))
                {
                    if protocol != 1 {
                        return Err(format!("protocol {protocol}"));
                    }
                    saw_welcome = true;
                }
            }
            if !saw_welcome {
                return Err("no welcome with the right token".into());
            }
            Ok(())
        })();
        let _ = child.kill();
        let _ = child.wait();
        outcome.expect("token gate");
    }
}
