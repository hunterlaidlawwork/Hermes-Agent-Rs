//! Chat composer: pill input, attachments, model + reasoning pickers, slash autocomplete, queue/steer/stop,
//! approval and clarify cards. WORKER-OWNED FILE (see WORKERS.md). Everything in the parent module is reachable via `super::*`.
//!
//! HermesApp has no composer field and lib.rs is not ours, so the state lives in one process-wide
//! `Mutex<State>` (the app has exactly one composer). `composer_ui` is the entry point.
use super::*;
use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::{Mutex, MutexGuard, OnceLock};

// ── state ────────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Image,
    Pdf,
    Media,
    File,
}

enum AttState {
    Uploading,
    Ready,
    Failed(String),
}

struct Att {
    name: String,
    kind: Kind,
    state: AttState,
    /// Gateway-side paths (image.detach takes these).
    paths: Vec<String>,
    /// `@file:` reference to put in the prompt (file.attach only).
    ref_text: String,
    rx: Option<Answer>,
}

/// Result of the file picker thread: (file name, kind, request body without session_id).
type Picked = Result<(String, Kind, Value), String>;

/// Capability flags for one model, read from `model.options` `capabilities[model]` and
/// supplemented by well-known model-family names when the gateway catalog is silent.
#[derive(Clone, Debug, PartialEq)]
struct ModelCaps {
    reasoning: bool,
    can_disable: bool,
    chat: bool,
    vision: bool,
    image: bool,
    video: bool,
    audio: bool,
    embeddings: bool,
    code: bool,
}

impl Default for ModelCaps {
    fn default() -> Self {
        Self {
            reasoning: true,
            can_disable: false,
            chat: true,
            vision: false,
            image: false,
            video: false,
            audio: false,
            embeddings: false,
            code: false,
        }
    }
}

/// Model filters in picker order; "All" is the empty filter. Only capabilities present in the
/// catalog are shown as chips.
const CAP_FILTERS: [&str; 7] = [
    "chat",
    "vision",
    "image",
    "video",
    "audio",
    "embeddings",
    "code",
];

fn cap_label(cap: &str) -> &'static str {
    match cap {
        "chat" => "Chat",
        "vision" => "Vision",
        "image" => "Image",
        "video" => "Video",
        "audio" => "Audio",
        "embeddings" => "Embeddings",
        "code" => "Code",
        _ => "All",
    }
}

fn cap_hint(cap: &str) -> &'static str {
    match cap {
        "chat" => "Text chat models",
        "vision" => "Models that understand images",
        "image" => "Image generation models (Imagen, DALL-E, …)",
        "video" => "Video generation models (Veo, Sora, …)",
        "audio" => "Speech, TTS and transcription models",
        "embeddings" => "Embedding models",
        "code" => "Coding-focused models",
        _ => "All models",
    }
}

impl ModelCaps {
    fn has(&self, cap: &str) -> bool {
        match cap {
            "chat" => self.chat,
            "vision" => self.vision,
            "image" => self.image,
            "video" => self.video,
            "audio" => self.audio,
            "embeddings" => self.embeddings,
            "code" => self.code,
            _ => true,
        }
    }

    /// Best-known capability flags from the model id alone (lowercase substring families).
    fn from_name(model: &str) -> Self {
        let lower = model.to_ascii_lowercase();
        let name = lower.rsplit('/').next().unwrap_or(&lower);
        let has = |parts: &[&str]| parts.iter().any(|p| name.contains(p));
        let embeddings = has(&["embed"]);
        let image = has(&[
            "imagen",
            "dall-e",
            "dalle",
            "stable-diffusion",
            "flux",
            "seedream",
            "nano-banana",
            "gpt-image",
        ]) || name.ends_with("-image")
            || name.contains("-image-")
            || name.starts_with("image-");
        let video = has(&[
            "veo",
            "sora",
            "kling",
            "runway",
            "hailuo",
            "vidu",
            "wan2",
            "wan-2",
            "text-to-video",
        ]);
        let audio = has(&[
            "whisper",
            "parakeet",
            "tts",
            "-audio",
            "voxtral",
            "speech",
            "transcrib",
        ]);
        let vision = has(&[
            "vision",
            "llava",
            "pixtral",
            "qwen-vl",
            "qwen2-vl",
            "qwen2.5-vl",
            "qwen3-vl",
            "-vl",
            "omni",
            "gemma-3",
            "gpt-4o",
            "gpt-4.1",
            "gpt-5",
            "gemini",
            "claude-3",
            "claude-4",
            "claude-sonnet",
            "claude-opus",
            "claude-haiku",
        ]);
        let code = has(&[
            "codex",
            "codestral",
            "coder",
            "devstral",
            "starcoder",
            "-code",
        ]);
        // Pure media / embedding families are not chat models.
        let pure_media = name.starts_with("imagen")
            || name.starts_with("dall-e")
            || name.starts_with("dalle")
            || name.starts_with("gpt-image")
            || name.starts_with("veo")
            || name.starts_with("sora")
            || name.starts_with("whisper")
            || name.starts_with("parakeet")
            || name.starts_with("tts");
        Self {
            embeddings,
            image,
            video,
            audio,
            vision,
            code,
            chat: !(embeddings || pure_media),
            ..Self::default()
        }
    }
}

fn cap_obj_flag(obj: &serde_json::Map<String, Value>, aliases: &[&str], fallback: bool) -> bool {
    for a in aliases {
        if let Some(b) = obj.get(*a).and_then(Value::as_bool) {
            return b;
        }
    }
    fallback
}

/// Parses `capabilities[model]` into [`ModelCaps`]. Accepts booleans under common aliases,
/// modality arrays (`input_modalities` / `output_modalities` / `modalities`) and a string
/// category; explicit `false` beats the name heuristic.
fn parse_model_caps(c: &Value, model: &str) -> ModelCaps {
    let mut out = ModelCaps::from_name(model);
    let Some(obj) = c.as_object() else {
        if let Some(arr) = c.as_array() {
            for item in arr.iter().filter_map(Value::as_str) {
                mark_modality(&mut out, item);
            }
        }
        return out;
    };
    if let Some(b) = obj.get("reasoning").and_then(Value::as_bool) {
        out.reasoning = b;
    }
    if let Some(b) = obj.get("can_disable_reasoning").and_then(Value::as_bool) {
        out.can_disable = b;
    }
    out.chat = cap_obj_flag(obj, &["chat", "text"], out.chat);
    out.vision = cap_obj_flag(
        obj,
        &["vision", "supports_vision", "image_input", "attachment"],
        out.vision,
    );
    out.image = cap_obj_flag(
        obj,
        &[
            "image",
            "image_generation",
            "image_output",
            "generate_image",
            "supports_image_generation",
        ],
        out.image,
    );
    out.video = cap_obj_flag(
        obj,
        &[
            "video",
            "video_generation",
            "video_output",
            "generate_video",
            "supports_video_generation",
        ],
        out.video,
    );
    out.audio = cap_obj_flag(
        obj,
        &[
            "audio",
            "audio_generation",
            "audio_output",
            "tts",
            "transcription",
            "speech",
            "supports_audio",
        ],
        out.audio,
    );
    out.embeddings = cap_obj_flag(obj, &["embeddings", "embedding", "embed"], out.embeddings);
    out.code = cap_obj_flag(obj, &["code", "coding"], out.code);
    for key in ["modalities", "input_modalities", "output_modalities"] {
        if let Some(arr) = obj.get(key).and_then(Value::as_array) {
            for item in arr.iter().filter_map(Value::as_str) {
                mark_modality(&mut out, item);
            }
        }
    }
    for key in ["modality", "type", "category"] {
        if let Some(s) = obj.get(key).and_then(Value::as_str) {
            mark_modality(&mut out, s);
        }
    }
    out
}

fn mark_modality(c: &mut ModelCaps, raw: &str) {
    match raw.trim().to_ascii_lowercase().as_str() {
        "image" | "images" | "vision" | "vlm" => c.vision = true,
        "image_generation" | "image_output" | "image-gen" => c.image = true,
        "video" | "video_generation" | "video_output" => c.video = true,
        "audio" | "speech" | "tts" | "transcription" | "audio_output" => c.audio = true,
        "embedding" | "embeddings" => c.embeddings = true,
        "code" | "coding" => c.code = true,
        "text" | "chat" | "completion" | "chat.completion" => c.chat = true,
        _ => {}
    }
}

struct Prov {
    slug: String,
    name: String,
    authed: bool,
    models: Vec<String>,
    /// model -> capability flags (reasoning, modalities, …)
    caps: HashMap<String, ModelCaps>,
}

impl Prov {
    fn caps_for(&self, model: &str) -> ModelCaps {
        self.caps
            .get(model)
            .cloned()
            .unwrap_or_else(|| ModelCaps::from_name(model))
    }

    fn has_cap(&self, model: &str, cap: &str) -> bool {
        self.caps_for(model).has(cap)
    }
}

#[derive(Default)]
struct Models {
    model: String,
    provider: String,
    provs: Vec<Prov>,
}

struct Sl {
    text: String,
    display: String,
    meta: String,
}

struct Question {
    qid: String,
    text: String,
    choices: Vec<String>,
    multi: bool,
}

struct Clarify {
    request_id: String,
    qs: Vec<Question>,
    cur: usize,
    typed: String,
    picked: Vec<bool>,
}

#[derive(Default)]
struct State {
    sid: Option<String>,
    /// Current chat's agent mode: chat | plan | build.
    mode: String,
    /// sid -> mode, kept across tab switches (the gateway is the durable copy via session.info).
    modes: HashMap<String, String>,
    mode_open: bool,
    mode_rx: Option<Answer>,
    /// Writing style name (concise … custom), kept per sid; gateway `session.style` is durable.
    style: String,
    styles: HashMap<String, String>,
    /// Free-text style used when style == "custom".
    style_custom: String,
    style_customs: HashMap<String, String>,
    style_custom_edit: String,
    /// True while the Custom style's free-text field is being edited (before Use).
    style_custom_editing: bool,
    style_open: bool,
    style_rx: Option<Answer>,
    style_get_rx: Option<Answer>,
    style_synced_for: String,
    /// Model capability filter ("" = All).
    cap_filter: String,
    /// Undo snapshot from the last local spelling fix (cleared when the draft is edited).
    spell_prev: Option<String>,
    spell_after: String,
    /// "Next" suggestion chips under the input: gateway `composer.suggest` with local fallback.
    sugs: Vec<String>,
    sugs_rx: Option<Answer>,
    sugs_rx_key: String,
    sugs_key: String,
    sugs_at: Option<Instant>,
    atts: Vec<Att>,
    pick_rx: Option<Receiver<Picked>>,
    menu: bool,
    path_open: bool,
    path: String,
    models: Option<Models>,
    models_rx: Option<Answer>,
    model_open: bool,
    model_q: String,
    set_rx: Option<Answer>,
    /// A model pick waiting for the user to confirm an expensive switch: (value, message).
    confirm: Option<(String, String)>,
    reason_open: bool,
    reason: String,
    reason_rx: Option<Answer>,
    slash: Vec<Sl>,
    slash_for: String,
    slash_rx: Option<Answer>,
    slash_sel: usize,
    slash_dismissed: String,
    /// Prompts queued while busy; shown above the box and moved into the transcript when the turn ends.
    queued: Vec<String>,
    was_busy: bool,
    ops: Vec<(&'static str, Answer)>,
    clarify: Option<Clarify>,
}

fn state() -> MutexGuard<'static, State> {
    static ST: OnceLock<Mutex<State>> = OnceLock::new();
    ST.get_or_init(|| Mutex::new(State::default()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

// ── pure helpers (unit-tested) ───────────────────────────────────────────────────────────────

/// Standard base64 (no crate: the gateway wants `content_base64` / a data URL).
fn b64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if c.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Which gateway attach method a file needs, by extension (lists copied from the gateway:
/// `cli._IMAGE_EXTENSIONS`, `agent/media_input.py`).
fn kind_of(name: &str) -> Kind {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" => Kind::Image,
        "pdf" => Kind::Pdf,
        "wav" | "mp3" | "m4a" | "aac" | "ogg" | "oga" | "opus" | "flac" | "weba" | "aiff"
        | "aif" | "amr" | "mp4" | "mov" | "m4v" | "mkv" | "avi" | "mpeg" | "mpg" | "3gp"
        | "wmv" | "flv" | "webm" => Kind::Media,
        _ => Kind::File,
    }
}

/// Gateway limits are 25 MB images, 50 MB pdf, 64 MB media; one JSON frame over the socket this big is
/// already heavy, so the app stops at 20 MB and says so.
const MAX_BYTES: usize = 20 * 1024 * 1024;

/// `(method, body)` for an attach upload; the caller adds `session_id`.
fn attach_request(name: &str, kind: Kind, bytes: &[u8]) -> Result<(&'static str, Value), String> {
    if bytes.is_empty() {
        return Err(format!("{name} is empty"));
    }
    if bytes.len() > MAX_BYTES {
        return Err(format!(
            "{name} is {} MB; the app sends up to {} MB",
            bytes.len() / 1_048_576,
            MAX_BYTES / 1_048_576
        ));
    }
    let data = b64(bytes);
    Ok(match kind {
        Kind::Image => (
            "image.attach_bytes",
            json!({"filename": name, "content_base64": data}),
        ),
        Kind::Pdf => (
            "pdf.attach",
            json!({"filename": name, "content_base64": data}),
        ),
        Kind::Media => (
            "media.attach_bytes",
            json!({"filename": name, "content_base64": data}),
        ),
        Kind::File => (
            "file.attach",
            json!({"name": name, "data_url": format!("data:application/octet-stream;base64,{data}")}),
        ),
    })
}

fn method_of(kind: Kind) -> &'static str {
    match kind {
        Kind::Image => "image.attach_bytes",
        Kind::Pdf => "pdf.attach",
        Kind::Media => "media.attach_bytes",
        Kind::File => "file.attach",
    }
}

/// Reads an attach reply: gateway paths (for detach) and the `@file:` ref.
fn parse_attach(kind: Kind, v: &Value) -> (Vec<String>, String) {
    let mut paths = vec![];
    if kind == Kind::Pdf {
        for p in v["pages"].as_array().into_iter().flatten() {
            if let Some(s) = p["path"].as_str() {
                paths.push(s.to_string());
            }
        }
    } else if let Some(s) = v["path"].as_str() {
        paths.push(s.to_string());
    }
    (paths, v["ref_text"].as_str().unwrap_or("").to_string())
}

/// Replaces the last whitespace-separated token with a completion item (commands keep their `/`).
fn apply_slash(input: &str, item: &str) -> String {
    let (head, tok) = match input.rfind(char::is_whitespace) {
        Some(i) => (&input[..=i], &input[i + 1..]),
        None => ("", input),
    };
    let new = if tok.starts_with('/') {
        format!("/{}", item.trim_start_matches('/'))
    } else {
        item.to_string()
    };
    format!("{head}{new} ")
}

fn parse_slash(v: &Value) -> Vec<Sl> {
    v["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|i| {
            let text = i["text"].as_str()?.to_string();
            Some(Sl {
                display: i["display"].as_str().unwrap_or(&text).to_string(),
                meta: i["meta"].as_str().unwrap_or("").to_string(),
                text,
            })
        })
        .take(30)
        .collect()
}

fn parse_models(v: &Value) -> Models {
    let provs = v["providers"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| Prov {
            slug: text_of(&p["slug"]),
            name: p["name"].as_str().unwrap_or("").to_string(),
            authed: p["authenticated"].as_bool().unwrap_or(true),
            models: p["models"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|m| m.as_str().map(str::to_string))
                .collect(),
            caps: {
                let mut caps: HashMap<String, ModelCaps> = p["capabilities"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(k, c)| (k.clone(), parse_model_caps(c, k)))
                    .collect();
                // Every listed model gets flags, even when the payload omits its entry.
                if let Some(models) = p["models"].as_array() {
                    for m in models.iter().filter_map(Value::as_str) {
                        caps.entry(m.to_string())
                            .or_insert_with(|| ModelCaps::from_name(m));
                    }
                }
                caps
            },
        })
        .collect();
    Models {
        model: text_of(&v["model"]),
        provider: text_of(&v["provider"]),
        provs,
    }
}

impl Models {
    fn caps(&self) -> Option<(bool, bool)> {
        self.provs
            .iter()
            .find(|p| p.slug == self.provider)
            .map(|p| {
                let c = p.caps_for(&self.model);
                (c.reasoning, c.can_disable)
            })
    }

    fn current_caps(&self, p: &Prov, model: &str) -> ModelCaps {
        p.caps_for(model)
    }

    /// Capabilities present on at least one model, in CAP_FILTERS order.
    fn available_caps(&self) -> Vec<&'static str> {
        CAP_FILTERS
            .iter()
            .copied()
            .filter(|c| {
                self.provs
                    .iter()
                    .any(|p| p.models.iter().any(|m| p.has_cap(m, c)))
            })
            .collect()
    }

    /// Models of one provider passing the search text and optional capability filter.
    fn filtered<'a>(&self, p: &'a Prov, q: &str, cap: &str) -> Vec<&'a String> {
        p.models
            .iter()
            .filter(|x| q.is_empty() || x.to_lowercase().contains(q))
            .filter(|x| cap.is_empty() || self.current_caps(p, x).has(cap))
            .collect()
    }
}

/// `config.set` value for a model pick (same string the official app sends: "<model> --provider <slug>").
fn model_value(model: &str, provider: &str) -> String {
    format!("{model} --provider {provider}")
}

fn reasoning_levels(can_disable: bool) -> Vec<&'static str> {
    let mut v = vec!["minimal", "low", "medium", "high", "xhigh"];
    if can_disable {
        v.insert(0, "none");
    }
    v
}

fn level_label(l: &str) -> &'static str {
    match l {
        "none" => "Off",
        "minimal" => "Minimal",
        "low" => "Low",
        "medium" => "Medium",
        "high" => "High",
        "xhigh" => "Extra high",
        _ => "Reasoning",
    }
}

fn approval_label(c: &str) -> String {
    match c {
        "once" => "Allow once".into(),
        "session" => "Allow for session".into(),
        "always" => "Always allow".into(),
        "deny" => "Deny".into(),
        o => o.to_string(),
    }
}

fn parse_clarify(id: &Value, params: &Value) -> Option<Clarify> {
    let qs: Vec<Question> = params["questions"]
        .as_array()?
        .iter()
        .filter_map(|q| {
            let choices: Vec<String> = q["choices"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| c.as_str().map(str::to_string))
                .filter(|c| !c.trim().is_empty())
                .collect();
            Some(Question {
                qid: q["qid"].as_str()?.to_string(),
                text: q["question"].as_str()?.to_string(),
                multi: q["multi_select"].as_bool() == Some(true) && !choices.is_empty(),
                choices,
            })
        })
        .collect();
    if qs.is_empty() {
        return None;
    }
    let request_id = match id {
        Value::String(s) => s.clone(),
        v => v.to_string(),
    };
    Some(Clarify {
        request_id,
        qs,
        cur: 0,
        typed: String::new(),
        picked: vec![],
    })
}

fn short_model(m: &str) -> &str {
    m.rsplit('/').next().unwrap_or(m)
}

// ── drawing ──────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy)]
enum G {
    Plus,
    Mic,
    Send,
    Stop,
    Model,
}

const NAVY: Color32 = Color32::from_rgb(27, 32, 64);
const NAVY_EDGE: Color32 = Color32::from_rgb(52, 60, 112);

fn glyph(p: &egui::Painter, c: egui::Pos2, g: G, col: Color32) {
    let st = Stroke::new(2.2, col);
    let pt = |dx: f32, dy: f32| egui::pos2(c.x + dx, c.y + dy);
    match g {
        G::Plus => {
            p.line_segment([pt(-9.0, 0.0), pt(9.0, 0.0)], st);
            p.line_segment([pt(0.0, -9.0), pt(0.0, 9.0)], st);
        }
        G::Mic => {
            p.rect_filled(
                egui::Rect::from_center_size(pt(0.0, -3.0), egui::vec2(9.0, 15.0)),
                4.5,
                col,
            );
            let arc: Vec<egui::Pos2> = (0..=12)
                .map(|i| {
                    let a = std::f32::consts::PI * i as f32 / 12.0;
                    pt(-8.0 * a.cos(), 1.0 + 8.0 * a.sin())
                })
                .collect();
            p.add(egui::Shape::line(arc, st));
            p.line_segment([pt(0.0, 9.0), pt(0.0, 13.0)], st);
        }
        G::Send => {
            p.line_segment([pt(0.0, 9.0), pt(0.0, -9.0)], st);
            p.add(egui::Shape::line(
                vec![pt(-7.0, -2.0), pt(0.0, -9.0), pt(7.0, -2.0)],
                st,
            ));
        }
        G::Stop => {
            p.rect_filled(
                egui::Rect::from_center_size(c, egui::vec2(13.0, 13.0)),
                3.0,
                col,
            );
        }
        G::Model => {
            // small spark: a ring with a dot, stands in for the provider logo the official app shows
            p.circle_stroke(c, 8.0, st);
            p.circle_filled(c, 3.0, col);
        }
    }
}

fn icon_btn(
    ui: &mut egui::Ui,
    g: G,
    fill: Option<(Color32, Color32)>,
    col: Color32,
    tip: &str,
) -> egui::Response {
    let (r, p) = ui.allocate_painter(egui::vec2(44.0, 44.0), Sense::click());
    if let Some((f, e)) = fill {
        p.circle(r.rect.center(), 21.0, f, Stroke::new(1.0, e));
    } else if r.hovered() || r.is_pointer_button_down_on() {
        p.circle_filled(r.rect.center(), 21.0, Color32::from_white_alpha(14));
    }
    glyph(
        &p,
        r.rect.center(),
        g,
        if ui.is_enabled() {
            col
        } else {
            Color32::from_gray(90)
        },
    );
    r.on_hover_text(tip)
}

/// Agent modes in picker order: pure talk, read-only planning, full agent.
const AGENT_MODES: [&str; 3] = ["chat", "plan", "build"];

/// Normalize a mode word; unknown values fall back to build (backwards compatible).
fn normalize_agent_mode(raw: &str) -> String {
    match raw.trim().to_lowercase().as_str() {
        "chat" => "chat".to_string(),
        "plan" => "plan".to_string(),
        _ => "build".to_string(),
    }
}

fn agent_mode_label(mode: &str) -> &'static str {
    match mode {
        "chat" => "Chat",
        "plan" => "Plan",
        _ => "Build",
    }
}

/// Attach `mode` to a prompt.submit params object (serialized as the wire literal).
fn with_agent_mode(mut params: Value, mode: &str) -> Value {
    if let Some(obj) = params.as_object_mut() {
        obj.insert("mode".into(), json!(normalize_agent_mode(mode)));
    }
    params
}

/// Writing styles in picker order; `custom` takes free text (`custom_style`).
const STYLES: [&str; 9] = [
    "concise",
    "balanced",
    "creative",
    "formal",
    "technical",
    "academic",
    "playful",
    "persuasive",
    "custom",
];

/// Normalize a style word; unknown or empty values fall back to balanced (the gateway default).
fn normalize_style(raw: &str) -> String {
    let s = raw.trim().to_lowercase();
    if STYLES.contains(&s.as_str()) {
        s
    } else {
        "balanced".to_string()
    }
}

fn style_label(style: &str) -> &'static str {
    match normalize_style(style).as_str() {
        "concise" => "Concise",
        "creative" => "Creative",
        "formal" => "Formal",
        "technical" => "Technical",
        "academic" => "Academic",
        "playful" => "Playful",
        "persuasive" => "Persuasive",
        "custom" => "Custom",
        _ => "Balanced",
    }
}

fn style_hint(style: &str) -> &'static str {
    match normalize_style(style).as_str() {
        "concise" => "Short, direct answers",
        "creative" => "More imaginative and expressive",
        "formal" => "Polished, professional prose",
        "technical" => "Precise engineering detail",
        "academic" => "Scholarly, cited, measured",
        "playful" => "Light, witty tone",
        "persuasive" => "Clear argument, strong close",
        "custom" => "Your own description",
        _ => "Natural and balanced",
    }
}

/// `session.style` SET params: session_id + style (+ custom_style for Custom).
fn style_set_params(sid: &str, style: &str, custom: &str) -> Value {
    let st = normalize_style(style);
    let mut params = json!({"session_id": sid, "style": st});
    if st == "custom" {
        let text = custom.trim();
        if !text.is_empty() {
            if let Some(obj) = params.as_object_mut() {
                obj.insert("custom_style".into(), json!(text));
            }
        }
    }
    params
}

/// Attach mode + style (and `custom_style` for Custom) to a prompt.submit params object.
pub(crate) fn with_prompt_style(
    params: Value,
    mode: &str,
    style: &str,
    custom_style: &str,
) -> Value {
    let st = normalize_style(style);
    let mut params = with_agent_mode(params, mode);
    if let Some(obj) = params.as_object_mut() {
        obj.insert("style".into(), json!(st));
        if st == "custom" {
            let text = custom_style.trim();
            if !text.is_empty() {
                obj.insert("custom_style".into(), json!(text));
            }
        }
    }
    params
}

/// Pulls `(style, custom_style)` from a `session.style`, `session.resume` or `session.info`
/// payload. Accepts the fields at top level or nested under `info`; absent style → None.
pub(crate) fn style_from_value(v: &Value) -> Option<(String, Option<String>)> {
    let info = v.get("info").filter(|i| i.is_object()).unwrap_or(v);
    let raw = info
        .get("style")
        .and_then(Value::as_str)
        .or_else(|| v.get("style").and_then(Value::as_str))?;
    let style = normalize_style(raw);
    let custom = info
        .get("custom_style")
        .and_then(Value::as_str)
        .or_else(|| v.get("custom_style").and_then(Value::as_str))
        .map(|s| s.to_string());
    Some((style, custom))
}

/// FNV-1a key for the suggestion request: session + last message + draft (a change refetches).
fn suggest_key(sid: &str, messages: &[Msg], draft: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    let mut mix = |s: &str| {
        for b in s.bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x100000001b3);
        }
    };
    mix(sid);
    mix("\u{0}");
    mix(draft);
    if let Some(last) = messages.last() {
        mix("\u{0}");
        mix(&last.role);
        mix("\u{0}");
        mix(&last.content);
    }
    format!("{sid}:{}:{h:016x}", messages.len())
}

/// True when a gateway error means the RPC/method is absent (older gateway): keep the local pick.
fn rpc_missing(err: &str) -> bool {
    let e = err.to_ascii_lowercase();
    e.contains("method not found")
        || e.contains("-32601")
        || e.contains("unknown method")
        || e.contains("no such method")
        || e.contains("not implemented")
        || e.contains("unsupported method")
}

fn chip(ui: &mut egui::Ui, text: &str, on: bool, wide: bool) -> egui::Response {
    let fill = if on {
        if wide {
            D_BADGE
        } else {
            NAVY
        }
    } else {
        Color32::from_white_alpha(10)
    };
    let h = if wide { 30.0 } else { 44.0 };
    ui.add(
        egui::Button::new(
            RichText::new(text)
                .size(if wide { 13.0 } else { 15.0 })
                .color(if wide { D_FG } else { Color32::WHITE }),
        )
        .fill(fill)
        .corner_radius(h / 2.0)
        .min_size(egui::vec2(0.0, h)),
    )
}

// ── the app side ─────────────────────────────────────────────────────────────────────────────

impl HermesApp {
    fn cx_call(&self, method: &str, params: Value) -> Option<Answer> {
        self.client.as_ref().map(|c| c.call(method, params))
    }

    /// Clarify requests arrive as server->client requests. The shell routes `Incoming::Request` here;
    /// returns true when this composer took it (the shell must then NOT report it as unanswerable).
    #[allow(dead_code)]
    pub(crate) fn composer_request(&mut self, id: &Value, method: &str, params: &Value) -> bool {
        if method != "clarify" {
            return false;
        }
        match parse_clarify(id, params) {
            Some(c) => {
                state().clarify = Some(c);
                self.ctx.request_repaint();
                true
            }
            None => false,
        }
    }

    /// Tells the gateway this connection answers server requests (needed for clarify cards).
    /// Call once after connect, and only if the shell answers every other server request too.
    #[allow(dead_code)]
    pub(crate) fn composer_advertise(&self) {
        if let Some(c) = &self.client {
            let _ = c.call("client.capabilities", json!({"server_requests": true}));
        }
    }

    /// Current chat's agent mode (chat | plan | build), sent with every prompt.submit.
    #[allow(dead_code)]
    pub(crate) fn agent_mode_now(&self) -> String {
        normalize_agent_mode(&state().mode)
    }

    /// Mode + style fields for a prompt.submit, read from composer state (locks once).
    pub(crate) fn composer_prompt_fields(&self) -> (String, String, String) {
        let s = state();
        (
            normalize_agent_mode(&s.mode),
            normalize_style(&s.style),
            s.style_custom.clone(),
        )
    }

    /// Sync the picker from a gateway session.info / session.resume answer.
    #[allow(dead_code)]
    pub(crate) fn set_agent_mode_from_info(&mut self, sid: &str, mode: &str) {
        let m = normalize_agent_mode(mode);
        let mut s = state();
        if !sid.is_empty() {
            s.modes.insert(sid.to_string(), m.clone());
        }
        if sid.is_empty() || s.sid.as_deref() == Some(sid) || s.sid.is_none() {
            s.mode = m;
        }
        drop(s);
        self.ctx.request_repaint();
    }

    /// Sync the style picker from a gateway session.info / session.resume / session.style answer.
    #[allow(dead_code)]
    pub(crate) fn set_style_from_info(&mut self, sid: &str, style: &str, custom: Option<&str>) {
        let st = normalize_style(style);
        let mut s = state();
        if let Some(c) = custom {
            if !sid.is_empty() {
                s.style_customs.insert(sid.to_string(), c.to_string());
            }
            if sid.is_empty() || s.sid.as_deref() == Some(sid) || s.sid.is_none() {
                s.style_custom = c.to_string();
            }
        }
        if !sid.is_empty() {
            s.styles.insert(sid.to_string(), st.clone());
        }
        if sid.is_empty() || s.sid.as_deref() == Some(sid) || s.sid.is_none() {
            s.style = st;
        }
        drop(s);
        self.ctx.request_repaint();
    }

    fn composer_poll(&mut self, s: &mut State) {
        let sid = self.sid.clone();
        if s.sid != sid {
            // attachments and pending queue belong to one gateway session
            s.sid = sid;
            s.mode = s
                .sid
                .as_deref()
                .and_then(|k| s.modes.get(k).cloned())
                .unwrap_or_else(|| "build".to_string());
            s.style = s
                .sid
                .as_deref()
                .and_then(|k| s.styles.get(k).cloned())
                .unwrap_or_else(|| "balanced".to_string());
            s.style_custom = s
                .sid
                .as_deref()
                .and_then(|k| s.style_customs.get(k).cloned())
                .unwrap_or_default();
            s.style_custom_edit.clear();
            s.style_custom_editing = false;
            s.style_synced_for.clear();
            s.spell_prev = None;
            s.spell_after.clear();
            s.sugs.clear();
            s.sugs_rx = None;
            s.sugs_rx_key.clear();
            s.sugs_key.clear();
            s.sugs_at = None;
            s.atts.clear();
            s.queued.clear();
            s.clarify = None;
            s.menu = false;
            s.mode_open = false;
            s.style_open = false;
            s.model_open = false;
            s.cap_filter.clear();
            s.reason.clear();
        }
        // Read the durable style once per session; a missing method keeps the local choice.
        if let Some(sid) = self.sid.clone() {
            if self.conn == Conn::On && s.style_synced_for != sid {
                s.style_synced_for = sid.clone();
                s.style_get_rx = self.cx_call("session.style", json!({"session_id": sid}));
            }
        } else {
            s.style_synced_for.clear();
        }
        let mut fail: Option<String> = None;
        if let Some(rx) = &s.models_rx {
            if let Ok(r) = rx.try_recv() {
                s.models_rx = None;
                match r {
                    Ok(v) => s.models = Some(parse_models(&v)),
                    Err(e) => fail = Some(format!("Failed: models: {e}")),
                }
            }
        }
        if let Some(rx) = &s.set_rx {
            if let Ok(r) = rx.try_recv() {
                s.set_rx = None;
                match r {
                    Ok(v) if v["confirm_required"].as_bool() == Some(true) => {
                        s.confirm = Some((text_of(&v["value"]), text_of(&v["confirm_message"])));
                    }
                    Ok(v) => {
                        s.models_rx = self.cx_call("model.options", json!({}));
                        self.status = match v["warning"].as_str() {
                            Some(w) if !w.is_empty() => w.to_string(),
                            _ => format!("Model: {}", text_of(&v["value"])),
                        };
                    }
                    Err(e) => fail = Some(format!("Failed: model switch: {e}")),
                }
            }
        }
        if let Some(rx) = &s.reason_rx {
            if let Ok(r) = rx.try_recv() {
                s.reason_rx = None;
                if let Err(e) = r {
                    fail = Some(format!("Failed: reasoning: {e}"));
                    s.reason.clear();
                }
            }
        }
        if let Some(rx) = &s.mode_rx {
            if let Ok(r) = rx.try_recv() {
                s.mode_rx = None;
                if let Err(e) = r {
                    fail = Some(format!("Failed: agent mode: {e}"));
                }
            }
        }
        if let Some(rx) = &s.style_get_rx {
            if let Ok(r) = rx.try_recv() {
                s.style_get_rx = None;
                if let Ok(v) = r {
                    if let Some((st, cu)) = style_from_value(&v) {
                        let target = v["session_id"]
                            .as_str()
                            .map(str::to_string)
                            .or_else(|| s.sid.clone());
                        if let Some(c) = &cu {
                            if let Some(id) = &target {
                                s.style_customs.insert(id.clone(), c.clone());
                            }
                        }
                        if let Some(id) = &target {
                            s.styles.insert(id.clone(), st.clone());
                        }
                        let current = target.is_none()
                            || s.sid.is_none()
                            || target.as_deref() == s.sid.as_deref();
                        if current {
                            s.style = st;
                            if let Some(c) = cu {
                                s.style_custom = c;
                            }
                        }
                    }
                }
                // Error (method missing on an older gateway): keep the local choice silently.
            }
        }
        if let Some(rx) = &s.style_rx {
            if let Ok(r) = rx.try_recv() {
                s.style_rx = None;
                match r {
                    Ok(v) => {
                        if let Some((st, cu)) = style_from_value(&v) {
                            if let Some(id) = s.sid.clone() {
                                s.styles.insert(id.clone(), st.clone());
                                if let Some(c) = &cu {
                                    s.style_customs.insert(id, c.clone());
                                }
                            }
                            s.style = st;
                            if let Some(c) = cu {
                                s.style_custom = c;
                            }
                        }
                    }
                    Err(e) if rpc_missing(&e) => {
                        // Older gateway without session.style: keep the local pick.
                        self.status =
                            "Style saved locally (gateway has no session.style yet).".into();
                    }
                    Err(e) => fail = Some(format!("Failed: style: {e}")),
                }
            }
        }
        if let Some(rx) = &s.slash_rx {
            if let Ok(r) = rx.try_recv() {
                s.slash_rx = None;
                if let Ok(v) = r {
                    s.slash = parse_slash(&v);
                    s.slash_sel = 0;
                }
            }
        }
        if let Some(rx) = &s.pick_rx {
            if let Ok(r) = rx.try_recv() {
                s.pick_rx = None;
                match (r, s.sid.clone()) {
                    (Ok((name, kind, body)), Some(sid)) => {
                        let mut body = body;
                        body["session_id"] = json!(sid);
                        let rx = self.cx_call(method_of(kind), body);
                        s.atts.push(Att {
                            name,
                            kind,
                            state: AttState::Uploading,
                            paths: vec![],
                            ref_text: String::new(),
                            rx,
                        });
                    }
                    (Ok(_), None) => {
                        fail = Some("Failed: open a chat before attaching a file.".into())
                    }
                    (Err(e), _) => fail = Some(format!("Failed: attach: {e}")),
                }
            }
        }
        for a in &mut s.atts {
            if let Some(rx) = &a.rx {
                if let Ok(r) = rx.try_recv() {
                    a.rx = None;
                    match r {
                        Ok(v) => {
                            (a.paths, a.ref_text) = parse_attach(a.kind, &v);
                            a.state = AttState::Ready;
                        }
                        Err(e) => a.state = AttState::Failed(e),
                    }
                }
            }
        }
        let mut i = 0;
        while i < s.ops.len() {
            if let Ok(r) = s.ops[i].1.try_recv() {
                let (what, _) = s.ops.remove(i);
                if let Err(e) = r {
                    fail = Some(format!("Failed: {what}: {e}"));
                }
            } else {
                i += 1;
            }
        }
        // queued prompts run when the turn ends: show them in the transcript then
        if s.was_busy && !self.busy {
            for t in s.queued.drain(..) {
                self.messages.push(Msg {
                    role: "user".into(),
                    content: t,
                });
            }
        }
        s.was_busy = self.busy;
        // Drop the spelling undo once the draft changes (typing or a send).
        if s.spell_prev.is_some() && self.input != s.spell_after {
            s.spell_prev = None;
            s.spell_after.clear();
        }

        // Next suggestions: local heuristics immediately; gateway `composer.suggest` after a
        // short idle (draft changes debounce, an empty draft is immediate). Errors/empty keep local.
        if let Some(sid) = self.sid.clone() {
            let draft = self.input.trim().to_string();
            let key = suggest_key(&sid, &self.messages, &draft);
            if key != s.sugs_key {
                s.sugs_key = key.clone();
                s.sugs_rx_key.clear();
                s.sugs = if self.busy {
                    Vec::new()
                } else {
                    composer_assist::local_suggestions(&self.messages)
                };
                s.sugs_at = if self.busy {
                    None
                } else {
                    Some(Instant::now())
                };
            }
            if let Some(rx) = &s.sugs_rx {
                if let Ok(r) = rx.try_recv() {
                    s.sugs_rx = None;
                    let reply_key = std::mem::take(&mut s.sugs_rx_key);
                    if let Ok(v) = r {
                        let list = composer_assist::parse_suggestions(&v);
                        if !list.is_empty() && reply_key == s.sugs_key {
                            s.sugs = list;
                        }
                    }
                }
            }
            if !self.busy && s.sugs_rx.is_none() {
                if let Some(at) = s.sugs_at {
                    let wait = if draft.is_empty() { 0 } else { 550 };
                    if at.elapsed() >= Duration::from_millis(wait) {
                        s.sugs_at = None;
                        if self.conn == Conn::On {
                            if let Some(c) = &self.client {
                                s.sugs_rx_key = s.sugs_key.clone();
                                s.sugs_rx = Some(c.call(
                                    "composer.suggest",
                                    json!({"session_id": sid, "draft": draft}),
                                ));
                            }
                        }
                    } else {
                        self.ctx.request_repaint_after(Duration::from_millis(120));
                    }
                }
            }
        } else {
            s.sugs.clear();
            s.sugs_key.clear();
            s.sugs_at = None;
        }

        if let Some(f) = fail {
            self.status = f;
        }
        let pending = s.models_rx.is_some()
            || s.set_rx.is_some()
            || s.slash_rx.is_some()
            || s.pick_rx.is_some()
            || s.style_get_rx.is_some()
            || s.style_rx.is_some()
            || s.sugs_rx.is_some()
            || s.atts.iter().any(|a| a.rx.is_some())
            || !s.ops.is_empty();
        if pending {
            self.ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    /// Starts the file picker off the UI thread (a native dialog or the Android picker blocks).
    fn composer_pick(&self, s: &mut State) {
        let (tx, rx): (Sender<Picked>, _) = channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            #[cfg(target_os = "android")]
            let got = android::pick_file()
                .ok_or_else(|| "no file chosen".to_string())
                .and_then(|(n, b)| build(n, &b));
            // rfd has no iOS backend yet; the picker stays unavailable there.
            #[cfg(target_os = "ios")]
            let got: Picked = Err("file picker not available on iOS".into());
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            let got = match rfd::FileDialog::new().pick_file() {
                Some(p) => read_path(&p),
                None => Err("no file chosen".into()),
            };
            let _ = tx.send(got);
            ctx.request_repaint();
        });
        s.pick_rx = Some(rx);
        s.menu = false;
    }

    fn composer_pick_path(&self, s: &mut State) {
        let path = std::path::PathBuf::from(s.path.trim().trim_matches('"'));
        let (tx, rx): (Sender<Picked>, _) = channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(read_path(&path));
            ctx.request_repaint();
        });
        s.pick_rx = Some(rx);
        s.menu = false;
        s.path_open = false;
        s.path.clear();
    }

    fn composer_send(&mut self, s: &mut State) {
        let text = self.input.trim().to_string();
        let refs: Vec<String> = s
            .atts
            .iter()
            .filter(|a| matches!(a.state, AttState::Ready) && !a.ref_text.is_empty())
            .map(|a| a.ref_text.clone())
            .collect();
        let has_media = s.atts.iter().any(|a| matches!(a.state, AttState::Ready));
        if text.is_empty() && !has_media {
            return;
        }
        if s.atts
            .iter()
            .any(|a| matches!(a.state, AttState::Uploading))
        {
            self.status = "Wait for the attachment to finish uploading.".into();
            return;
        }
        let body = if refs.is_empty() {
            text.clone()
        } else {
            format!("{}\n{}", refs.join("\n"), text).trim().to_string()
        };
        let body = if body.is_empty() {
            "See attached.".to_string()
        } else {
            body
        };
        if self.busy {
            // mid-turn: queue it (gateway `queued: true` forces queue mode; it never becomes a live correction)
            let Some(sid) = self.sid.clone() else { return };
            let params = with_prompt_style(
                json!({"session_id": sid, "text": body, "queued": true, "submission_id": format!("phone-{}", nanos())}),
                &s.mode,
                &s.style,
                &s.style_custom,
            );
            if let Some(rx) = self.cx_call("prompt.submit", params) {
                s.ops.push(("queue", rx));
                s.queued.push(body);
                self.input.clear();
                s.atts.retain(|a| !matches!(a.state, AttState::Ready));
            }
            return;
        }
        // The composer holds the state lock here, so hand mode/style straight to the shell
        // instead of re-entering composer state from send().
        let (mode, style, custom) = (s.mode.clone(), s.style.clone(), s.style_custom.clone());
        self.input = body.clone();
        self.send_message(body, &mode, &style, &custom);
        s.atts.retain(|a| !matches!(a.state, AttState::Ready));
    }

    fn composer_steer(&mut self, s: &mut State) {
        let text = self.input.trim().to_string();
        let Some(sid) = self.sid.clone() else { return };
        if text.is_empty() {
            return;
        }
        if let Some(rx) = self.cx_call("session.steer", json!({"session_id": sid, "text": text})) {
            // 'queued' = injected after the current tool call; 'rejected' = turn already over, send normally.
            s.ops.push(("steer", rx));
            self.input.clear();
            self.status = "Steering Hermes…".into();
        }
    }

    fn composer_stop(&mut self, s: &mut State) {
        if let (Some(sid), true) = (self.sid.clone(), self.busy) {
            if let Some(rx) = self.cx_call("session.interrupt", json!({"session_id": sid})) {
                s.ops.push(("stop", rx));
                self.status = "Stopping…".into();
            }
        }
    }

    fn composer_slash_refresh(&mut self, s: &mut State) {
        let t = self.input.clone();
        if !t.starts_with('/') || t.contains('\n') {
            s.slash.clear();
            s.slash_for.clear();
            return;
        }
        if s.slash_for == t {
            return;
        }
        s.slash_for = t.clone();
        // instant local answer from the cached catalog while the gateway's richer list loads
        if !t.contains(' ') {
            let q = t.to_lowercase();
            s.slash = self
                .cmds
                .iter()
                .filter(|c| {
                    matches!(c.kind, commands::Kind::Slash | commands::Kind::Skill)
                        && c.name.to_lowercase().starts_with(&q)
                })
                .take(30)
                .map(|c| Sl {
                    text: c.name.clone(),
                    display: c.name.clone(),
                    meta: c.desc.clone(),
                })
                .collect();
            s.slash_sel = 0;
        }
        s.slash_rx = self.cx_call("complete.slash", json!({"text": t, "session_id": self.sid}));
    }

    /// Bottom panel of the chat screen. Must be called BEFORE `transcript_ui` so the transcript takes the remaining height.
    pub(crate) fn composer_ui(&mut self, ui: &mut egui::Ui) {
        let mut guard = state();
        let s: &mut State = &mut guard;
        self.composer_poll(s);
        let wide = self.wide;
        let ready = self.conn == Conn::On && self.sid.is_some();
        if ready && s.models.is_none() && s.models_rx.is_none() {
            s.models_rx = self.cx_call("model.options", json!({}));
        }
        let mut choice = None;
        let (pill_fill, pill_edge, fg, sub) = if wide {
            (D_COMPOSER, D_BORDER, D_FG, D_SUB)
        } else {
            (
                Color32::from_rgb(10, 10, 12),
                Color32::from_gray(52),
                Color32::WHITE,
                MUTED,
            )
        };

        egui::Panel::bottom("composer").show_separator_line(false).show(ui, |ui| {
            // ── approval card ──
            if let Some(a) = &self.approval {
                egui::Frame::new().fill(if wide { D_CARD } else { CARD }).stroke(Stroke::new(1.0, Color32::from_rgb(120, 100, 30))).corner_radius(18).inner_margin(14).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new("Hermes asks permission").strong().color(Color32::YELLOW));
                    egui::Frame::new().fill(Color32::from_black_alpha(90)).corner_radius(10).inner_margin(8).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(egui::Label::new(RichText::new(&a.text).monospace().size(13.5).color(fg)).wrap());
                    });
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        for c in &a.choices {
                            let deny = c == "deny";
                            let fill = if deny { Color32::from_rgb(70, 30, 34) } else if wide { D_PRIMARY } else { NAVY };
                            let b = egui::Button::new(RichText::new(approval_label(c)).color(Color32::WHITE)).fill(fill).corner_radius(18).min_size(egui::vec2(0.0, if wide { 32.0 } else { 44.0 }));
                            if ui.add(b).clicked() {
                                choice = Some(c.clone());
                            }
                        }
                    });
                });
                ui.add_space(6.0);
            }

            // ── clarify card ──
            let mut lock: Option<(String, String, Option<String>)> = None; // (request, qid, answer)
            let mut finished = false;
            if let Some(cl) = &mut s.clarify {
                if cl.picked.is_empty() {
                    cl.picked = vec![false; cl.qs[cl.cur].choices.len()];
                }
                let q = &cl.qs[cl.cur];
                let mut answer: Option<Option<String>> = None;
                egui::Frame::new().fill(if wide { D_CARD } else { CARD }).stroke(Stroke::new(1.0, if wide { D_PRIMARY } else { ACCENT })).corner_radius(18).inner_margin(14).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(format!("Hermes asks ({}/{})", cl.cur + 1, cl.qs.len())).small().color(sub));
                    ui.add(egui::Label::new(RichText::new(&q.text).size(16.0).color(fg)).wrap());
                    ui.add_space(4.0);
                    if q.multi {
                        for (i, c) in q.choices.iter().enumerate() {
                            ui.checkbox(&mut cl.picked[i], c.as_str());
                        }
                        if ui.add(egui::Button::new("Confirm").min_size(egui::vec2(0.0, 40.0))).clicked() {
                            let sel: Vec<&str> = q.choices.iter().zip(&cl.picked).filter(|(_, p)| **p).map(|(c, _)| c.as_str()).collect();
                            answer = Some(Some(json!(sel).to_string()));
                        }
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            for c in &q.choices {
                                if chip(ui, c, false, wide).clicked() {
                                    answer = Some(Some(c.clone()));
                                }
                            }
                        });
                    }
                    ui.horizontal(|ui| {
                        let w = ui.available_width() - 150.0;
                        let r = ui.add(egui::TextEdit::singleline(&mut cl.typed).desired_width(w).hint_text("Type an answer"));
                        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if (ui.add(egui::Button::new("Answer").min_size(egui::vec2(0.0, 40.0))).clicked() || enter) && !cl.typed.trim().is_empty() {
                            let t = cl.typed.trim().to_string();
                            answer = Some(Some(if q.multi { json!([t]).to_string() } else { t }));
                        }
                        if ui.add(egui::Button::new("Skip").min_size(egui::vec2(0.0, 40.0))).clicked() {
                            answer = Some(None);
                        }
                    });
                });
                if let Some(a) = answer {
                    lock = Some((cl.request_id.clone(), q.qid.clone(), a));
                    cl.typed.clear();
                    cl.picked.clear();
                    cl.cur += 1;
                    finished = cl.cur >= cl.qs.len();
                }
                ui.add_space(6.0);
            }
            if let Some((rid, qid, ans)) = lock {
                // locks go out in order on one socket; the last one releases the agent
                if let Some(rx) = self.cx_call("clarify.lock", json!({"request_id": rid, "question_id": qid, "answer": ans})) {
                    s.ops.push(("clarify", rx));
                }
                if finished {
                    s.clarify = None;
                }
            }

            // ── queued prompts ──
            for q in &s.queued {
                let mut t = q.replace('\n', " ");
                if t.chars().count() > 80 {
                    t = t.chars().take(80).collect::<String>() + "…";
                }
                ui.label(RichText::new(format!("Queued: {t}")).small().color(sub));
            }

            // ── slash popup ──
            let mut accept: Option<usize> = None;
            let show_slash = self.input.starts_with('/') && !s.slash.is_empty() && s.slash_dismissed != self.input;
            if show_slash {
                let (up, down, tab, enter, esc) = ui.input_mut(|i| {
                    (i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp), i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown), i.consume_key(egui::Modifiers::NONE, egui::Key::Tab), wide && !i.modifiers.shift && i.consume_key(egui::Modifiers::NONE, egui::Key::Enter), i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
                });
                let n = s.slash.len();
                if up {
                    s.slash_sel = (s.slash_sel + n - 1) % n;
                }
                if down {
                    s.slash_sel = (s.slash_sel + 1) % n;
                }
                if tab || enter {
                    accept = Some(s.slash_sel.min(n - 1));
                }
                if esc {
                    s.slash_dismissed = self.input.clone();
                }
                egui::Frame::new().fill(if wide { D_PANEL } else { CARD }).stroke(Stroke::new(1.0, pill_edge)).corner_radius(16).inner_margin(6).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::vertical().max_height(if wide { 220.0 } else { 260.0 }).show(ui, |ui| {
                        for (i, it) in s.slash.iter().enumerate() {
                            let sel = i == s.slash_sel;
                            let (r, p) = ui.allocate_painter(egui::vec2(ui.available_width(), if wide { 40.0 } else { 52.0 }), Sense::click());
                            if sel || r.hovered() {
                                p.rect_filled(r.rect, 10.0, if wide { D_ACTIVE } else { Color32::from_gray(40) });
                            }
                            p.text(r.rect.left_top() + egui::vec2(10.0, 4.0), Align2::LEFT_TOP, &it.display, FontId::new(15.0, FontFamily::Monospace), fg);
                            let mut meta = it.meta.clone();
                            if meta.chars().count() > 70 {
                                meta = meta.chars().take(70).collect::<String>() + "…";
                            }
                            p.text(r.rect.left_bottom() + egui::vec2(10.0, -4.0), Align2::LEFT_BOTTOM, meta, FontId::new(12.0, FontFamily::Proportional), sub);
                            if r.clicked() {
                                accept = Some(i);
                            }
                        }
                    });
                });
                ui.add_space(4.0);
            }
            if let Some(i) = accept {
                if let Some(it) = s.slash.get(i) {
                    self.input = apply_slash(&self.input, &it.text);
                    s.slash_for.clear();
                    s.slash.clear();
                }
            }

            // ── attach menu ──
            if s.menu {
                egui::Frame::new().fill(if wide { D_PANEL } else { CARD }).stroke(Stroke::new(1.0, pill_edge)).corner_radius(16).inner_margin(8).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let h = if wide { 34.0 } else { 46.0 };
                    if ui.add(egui::Button::new("Attach a file or image…").min_size(egui::vec2(ui.available_width(), h))).clicked() {
                        self.composer_pick(s);
                    }
                    if !cfg!(target_os = "android") && ui.add(egui::Button::new("Attach by file path…").min_size(egui::vec2(ui.available_width(), h))).clicked() {
                        s.path_open = !s.path_open;
                    }
                    if s.path_open {
                        ui.horizontal(|ui| {
                            let w = ui.available_width() - 90.0;
                            ui.add(egui::TextEdit::singleline(&mut s.path).desired_width(w).hint_text("/path/to/file"));
                            if ui.add_enabled(!s.path.trim().is_empty(), egui::Button::new("Attach").min_size(egui::vec2(0.0, 34.0))).clicked() {
                                self.composer_pick_path(s);
                            }
                        });
                    }
                    ui.label(RichText::new("Images, PDFs, audio and video go to the agent as media; other files become @file: references. Up to 20 MB.").small().color(sub));
                });
                ui.add_space(4.0);
            }

            // ── model picker ──
            let mut picked_model: Option<String> = None;
            if s.model_open {
                egui::Frame::new().fill(if wide { D_PANEL } else { CARD }).stroke(Stroke::new(1.0, pill_edge)).corner_radius(16).inner_margin(8).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if let Some((v, msg)) = s.confirm.clone() {
                        ui.add(egui::Label::new(RichText::new(if msg.is_empty() { "This model is expensive. Switch anyway?".into() } else { msg }).color(Color32::YELLOW)).wrap());
                        ui.horizontal(|ui| {
                            if ui.button("Switch anyway").clicked() {
                                if let Some(sid) = self.sid.clone() {
                                    s.set_rx = self.cx_call("config.set", json!({"key": "model", "session_id": sid, "value": v, "confirm_expensive_model": true}));
                                }
                                s.confirm = None;
                                s.model_open = false;
                            }
                            if ui.button("Cancel").clicked() {
                                s.confirm = None;
                            }
                        });
                        return;
                    }
                    ui.add(egui::TextEdit::singleline(&mut s.model_q).hint_text("Search models").desired_width(ui.available_width()));
                    let q = s.model_q.to_lowercase();
                    match &s.models {
                        None => {
                            ui.label(RichText::new(if s.models_rx.is_some() { "Loading models…" } else { "Models unavailable. Connect first." }).color(sub));
                        }
                        Some(m) => {
                            let avail = m.available_caps();
                            if !avail.is_empty() {
                                ui.horizontal_wrapped(|ui| {
                                    if chip(ui, "All", s.cap_filter.is_empty(), wide).clicked() {
                                        s.cap_filter.clear();
                                    }
                                    for c in &avail {
                                        if chip(ui, cap_label(c), s.cap_filter == *c, wide).on_hover_text(cap_hint(c)).clicked() {
                                            s.cap_filter = (*c).to_string();
                                        }
                                    }
                                });
                                ui.add_space(2.0);
                            }
                            let active = if avail.contains(&s.cap_filter.as_str()) {
                                s.cap_filter.as_str()
                            } else {
                                ""
                            };
                            egui::ScrollArea::vertical().max_height(if wide { 300.0 } else { 340.0 }).show(ui, |ui| {
                            for p in &m.provs {
                                let list = m.filtered(p, &q, active);
                                if list.is_empty() {
                                    continue;
                                }
                                ui.label(RichText::new(format!("{}{}", p.name, if p.authed { "" } else { "  (no key)" })).small().color(sub));
                                for name in list {
                                    let cur = *name == m.model && p.slug == m.provider;
                                    let (r, pt) = ui.allocate_painter(egui::vec2(ui.available_width(), if wide { 32.0 } else { 44.0 }), Sense::click());
                                    if cur || r.hovered() {
                                        pt.rect_filled(r.rect, 10.0, if wide { D_ACTIVE } else { Color32::from_gray(40) });
                                    }
                                    pt.text(r.rect.left_center() + egui::vec2(10.0, 0.0), Align2::LEFT_CENTER, if cur { format!("✓ {name}") } else { name.clone() }, FontId::new(14.5, FontFamily::Proportional), if p.authed { fg } else { sub });
                                    if r.clicked() && p.authed {
                                        picked_model = Some(model_value(name, &p.slug));
                                    }
                                }
                            }
                            });
                            if m.provs.iter().all(|p| m.filtered(p, &q, active).is_empty()) {
                                ui.label(RichText::new("No models match this filter.").small().color(sub));
                            }
                        }
                    }
                });
                ui.add_space(4.0);
            }
            if let Some(v) = picked_model {
                match self.sid.clone() {
                    Some(sid) => {
                        s.set_rx = self.cx_call("config.set", json!({"key": "model", "session_id": sid, "value": v}));
                        s.model_open = false;
                    }
                    None => self.status = "Open a chat first; the model is set per chat.".into(),
                }
            }

            // ── reasoning picker ──
            let caps = s.models.as_ref().and_then(Models::caps);
            let mut picked_level: Option<&'static str> = None;
            if s.reason_open {
                ui.horizontal_wrapped(|ui| {
                    for l in reasoning_levels(caps.map(|c| c.1).unwrap_or(false)) {
                        if chip(ui, level_label(l), s.reason == l, wide).clicked() {
                            picked_level = Some(l);
                        }
                    }
                });
                ui.add_space(4.0);
            }
            if let Some(l) = picked_level {
                if let Some(sid) = self.sid.clone() {
                    s.reason_rx = self.cx_call("config.set", json!({"key": "reasoning", "session_id": sid, "value": l, "scope": "session"}));
                    s.reason = l.to_string();
                    s.reason_open = false;
                } else {
                    self.status = "Open a chat first; reasoning is set per chat.".into();
                }
            }

            // ── mode dropdown panel ──
            let mut picked_mode: Option<&'static str> = None;
            let mut picked_style: Option<&'static str> = None;
            if s.mode_open {
                egui::Frame::new().fill(if wide { D_PANEL } else { CARD }).stroke(Stroke::new(1.0, pill_edge)).corner_radius(16).inner_margin(8).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new("Mode").small().color(sub));
                    let h = if wide { 38.0 } else { 52.0 };
                    for m in AGENT_MODES {
                        let on = normalize_agent_mode(&s.mode) == m;
                        let hint = match m {
                            "chat" => "Talk only; no tools run",
                            "plan" => "Read-only research and planning",
                            _ => "Full agent: tools, terminal, edits",
                        };
                        let (r, p) = ui.allocate_painter(egui::vec2(ui.available_width(), h), Sense::click());
                        if on || r.hovered() {
                            p.rect_filled(r.rect, 10.0, if wide { D_ACTIVE } else { Color32::from_gray(40) });
                        }
                        let label = if on { format!("✓ {}", agent_mode_label(m)) } else { agent_mode_label(m).to_string() };
                        p.text(r.rect.left_top() + egui::vec2(10.0, 4.0), Align2::LEFT_TOP, label, FontId::new(14.5, FontFamily::Proportional), fg);
                        p.text(r.rect.left_bottom() + egui::vec2(10.0, -4.0), Align2::LEFT_BOTTOM, hint, FontId::new(12.0, FontFamily::Proportional), sub);
                        if r.clicked() {
                            picked_mode = Some(m);
                        }
                    }
                });
                ui.add_space(4.0);
            }

            // ── style dropdown panel ──
            if s.style_open {
                egui::Frame::new().fill(if wide { D_PANEL } else { CARD }).stroke(Stroke::new(1.0, pill_edge)).corner_radius(16).inner_margin(8).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new("Style").small().color(sub));
                    ui.horizontal_wrapped(|ui| {
                        for st in STYLES {
                            let on = if st == "custom" {
                                s.style_custom_editing || normalize_style(&s.style) == st
                            } else {
                                normalize_style(&s.style) == st
                            };
                            if chip(ui, style_label(st), on, wide).on_hover_text(style_hint(st)).clicked() {
                                if st == "custom" {
                                    s.style_custom_editing = true;
                                    if s.style_custom_edit.is_empty() {
                                        s.style_custom_edit = s.style_custom.clone();
                                    }
                                } else {
                                    picked_style = Some(st);
                                }
                            }
                        }
                    });
                    if s.style_custom_editing {
                        ui.horizontal(|ui| {
                            let w = (ui.available_width() - 96.0).max(80.0);
                            let r = ui.add(egui::TextEdit::singleline(&mut s.style_custom_edit).desired_width(w).hint_text("Describe your style"));
                            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            let can = !s.style_custom_edit.trim().is_empty();
                            let b = ui.add_enabled(can, egui::Button::new("Use").min_size(egui::vec2(0.0, if wide { 30.0 } else { 38.0 })));
                            if can && (b.clicked() || enter) {
                                picked_style = Some("custom");
                            }
                        });
                    }
                });
                ui.add_space(4.0);
            }
            if let Some(st) = picked_style {
                let st = normalize_style(st);
                if st == "custom" {
                    s.style_custom = s.style_custom_edit.trim().to_string();
                }
                s.style = st.clone();
                if let Some(sid) = self.sid.clone() {
                    s.styles.insert(sid.clone(), st.clone());
                    s.style_customs.insert(sid.clone(), s.style_custom.clone());
                    let params = style_set_params(&sid, &st, &s.style_custom);
                    s.style_rx = self.cx_call("session.style", params);
                } else {
                    self.status = "Open a chat first; style is set per chat (saved locally).".into();
                }
                s.style_open = false;
                s.style_custom_editing = false;
            }

            // ── attachment chips + control chips ──
            let mut remove: Option<usize> = None;
            if !s.atts.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    for (i, a) in s.atts.iter().enumerate() {
                        let tag = match &a.state {
                            AttState::Uploading => "uploading…".to_string(),
                            AttState::Ready => String::new(),
                            AttState::Failed(e) => format!("failed: {e}"),
                        };
                        let mut name = a.name.clone();
                        if name.chars().count() > 22 {
                            name = name.chars().take(21).collect::<String>() + "…";
                        }
                        let label = format!("{} {name} {tag}  ✕", match a.kind { Kind::Image => "🖼", Kind::Pdf => "📄", Kind::Media => "🎞", Kind::File => "📎" });
                        if chip(ui, label.trim_end(), matches!(a.state, AttState::Ready), wide).clicked() {
                            remove = Some(i);
                        }
                    }
                });
            }
            if let Some(i) = remove {
                let a = s.atts.remove(i);
                if a.kind != Kind::File {
                    for p in a.paths {
                        if let Some(sid) = self.sid.clone() {
                            if let Some(rx) = self.cx_call("image.detach", json!({"session_id": sid, "path": p})) {
                                s.ops.push(("detach", rx));
                            }
                        }
                    }
                }
            }
            let has_text = !self.input.trim().is_empty();
            let mut do_spell = false;
            let mut do_undo_spell = false;
            ui.horizontal_wrapped(|ui| {
                let cur_mode = normalize_agent_mode(&s.mode);
                let mode_tip = match cur_mode.as_str() {
                    "chat" => "Mode: Chat — talk to the agent; no tools run",
                    "plan" => "Mode: Plan — read-only research and planning",
                    _ => "Mode: Build — full agent with tools, terminal and edits",
                };
                if chip(ui, &format!("{} ▾", agent_mode_label(&cur_mode)), s.mode_open, wide)
                    .on_hover_text(mode_tip)
                    .clicked()
                {
                    s.mode_open = !s.mode_open;
                    s.style_open = false;
                    s.model_open = false;
                    s.reason_open = false;
                    s.menu = false;
                }
                let cur_style = normalize_style(&s.style);
                let style_tip = if cur_style == "custom" && !s.style_custom.trim().is_empty() {
                    format!("Style: Custom — {}", s.style_custom.trim())
                } else {
                    format!("Style: {} — {}", style_label(&cur_style), style_hint(&cur_style))
                };
                if chip(ui, &format!("{} ▾", style_label(&cur_style)), s.style_open, wide)
                    .on_hover_text(style_tip)
                    .clicked()
                {
                    s.style_open = !s.style_open;
                    s.style_custom_editing = s.style_open && cur_style == "custom";
                    if s.style_custom_editing {
                        s.style_custom_edit = s.style_custom.clone();
                    }
                    s.mode_open = false;
                    s.model_open = false;
                    s.reason_open = false;
                    s.menu = false;
                }
                let mlabel = s.models.as_ref().filter(|m| !m.model.is_empty()).map(|m| short_model(&m.model).to_string()).unwrap_or_else(|| if self.model_line.is_empty() { "Model".into() } else { self.model_line.clone() });
                if chip(ui, &format!("{mlabel} ▾"), s.model_open, wide).clicked() {
                    s.model_open = !s.model_open;
                    s.mode_open = false;
                    s.style_open = false;
                    s.reason_open = false;
                    s.menu = false;
                    if s.model_open && s.models_rx.is_none() && s.models.is_none() {
                        s.models_rx = self.cx_call("model.options", json!({}));
                    }
                }
                if caps.map(|c| c.0).unwrap_or(true) {
                    let rl = if s.reason.is_empty() { "Reasoning".to_string() } else { level_label(&s.reason).to_string() };
                    if chip(ui, &format!("{rl} ▾"), s.reason_open, wide).clicked() {
                        s.reason_open = !s.reason_open;
                        s.mode_open = false;
                        s.style_open = false;
                        s.model_open = false;
                        s.menu = false;
                    }
                }
                ui.add_enabled_ui(has_text, |ui| {
                    if chip(ui, "Fix spelling", false, wide)
                        .on_hover_text("Correct obvious typos in the draft (local dictionary, undoable)")
                        .clicked()
                    {
                        do_spell = true;
                    }
                });
                if s.spell_prev.is_some()
                    && chip(ui, "Undo fix", true, wide)
                        .on_hover_text("Restore the draft before the spelling fix")
                        .clicked()
                {
                    do_undo_spell = true;
                }
                if self.busy {
                    if chip(ui, "■ Stop", true, wide).clicked() {
                        self.composer_stop(s);
                    }
                    ui.add_enabled_ui(has_text, |ui| {
                        if chip(ui, "Steer", false, wide).on_hover_text("Inject this into the running turn after its current step").clicked() {
                            self.composer_steer(s);
                        }
                        if chip(ui, "Queue", false, wide).on_hover_text("Run this after the current turn").clicked() {
                            self.composer_send(s);
                        }
                    });
                }
            });
            if let Some(m) = picked_mode {
                s.mode = normalize_agent_mode(m);
                s.mode_open = false;
                if let Some(sid) = self.sid.clone() {
                    s.modes.insert(sid.clone(), s.mode.clone());
                    s.mode_rx = self.cx_call(
                        "session.mode",
                        json!({"session_id": sid, "mode": s.mode}),
                    );
                }
            }
            if do_spell {
                let (fixed, n) = composer_assist::spell_fix(&self.input);
                if n > 0 {
                    s.spell_prev = Some(self.input.clone());
                    self.input = fixed.clone();
                    s.spell_after = fixed;
                    s.sugs_key.clear();
                    self.status = format!(
                        "Fixed {n} spelling issue{}.",
                        if n == 1 { "" } else { "s" }
                    );
                } else {
                    self.status = "No obvious typos found.".into();
                }
            }
            if do_undo_spell {
                if let Some(prev) = s.spell_prev.take() {
                    self.input = prev;
                    s.spell_after.clear();
                    s.sugs_key.clear();
                    self.status = "Spelling fix undone.".into();
                }
            }
            ui.add_space(4.0);

            // ── the pill ──
            let mut do_send = false;
            let mut do_mic = false;
            let mut do_stop = false;
            egui::Frame::new().fill(pill_fill).stroke(Stroke::new(1.0, pill_edge)).corner_radius(if wide { 22 } else { 32 }).inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    if icon_btn(ui, G::Plus, None, fg, "Attach").clicked() {
                        s.menu = !s.menu;
                        s.mode_open = false;
                        s.style_open = false;
                        s.model_open = false;
                        s.reason_open = false;
                    }
                    let w = (ui.available_width() - 44.0 - 52.0 - 16.0).max(60.0);
                    let hint = format!("Message {}…", self.profile.as_deref().unwrap_or("Hermes"));
                    // Desktop: Enter sends, Shift+Enter is a newline. Phone: Enter is a newline, the button sends.
                    // Ctrl/Cmd+Enter sends on both. Consumed before the field turns them into text.
                    let (enter, cmd_enter) = ui.input_mut(|i| {
                        let cmd = i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter);
                        let plain = wide && !i.modifiers.shift && i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                        (plain, cmd)
                    });
                    egui::ScrollArea::vertical().max_height(140.0).id_salt("composer-scroll").show(ui, |ui| {
                        ui.add(egui::TextEdit::multiline(&mut self.input).desired_rows(1).desired_width(w).frame(egui::Frame::NONE).hint_text(RichText::new(hint).color(sub)).text_color(fg));
                    });
                    if (enter || cmd_enter) && ready {
                        do_send = true;
                    }
                    if icon_btn(ui, G::Model, None, if wide { D_PRIMARY } else { ACCENT }, "Model").clicked() {
                        s.model_open = !s.model_open;
                        s.mode_open = false;
                        s.style_open = false;
                        s.reason_open = false;
                        s.menu = false;
                    }
                    let attach_ready = !s.atts.is_empty();
                    let (g, tip) = if has_text || attach_ready {
                        (G::Send, if self.busy { "Queue" } else { "Send" })
                    } else if self.busy {
                        (G::Stop, "Stop")
                    } else {
                        (G::Mic, if self.voice.listening { "Stop dictation" } else { "Dictate" })
                    };
                    let listening = self.voice.listening && g as u8 == G::Mic as u8;
                    let fill = if listening { (Color32::from_rgb(120, 30, 40), Color32::from_rgb(200, 70, 80)) } else { (NAVY, NAVY_EDGE) };
                    let r = ui.add_enabled_ui(ready || matches!(g, G::Mic), |ui| icon_btn(ui, g, Some(fill), Color32::WHITE, tip)).inner;
                    if r.clicked() {
                        match g {
                            G::Send => do_send = true,
                            G::Stop => do_stop = true,
                            _ => do_mic = true,
                        }
                    }
                });
            });
            ui.add_space(4.0);
            let mut fill_sug: Option<String> = None;
            if ready && !s.sugs.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Next:").small().color(sub));
                    for sug in &s.sugs {
                        let mut label = sug.clone();
                        if label.chars().count() > 42 {
                            label = label.chars().take(41).collect::<String>() + "…";
                        }
                        if chip(ui, &label, false, wide)
                            .on_hover_text(format!("Use suggestion: {sug}"))
                            .clicked()
                        {
                            fill_sug = Some(sug.clone());
                        }
                    }
                });
            }
            if let Some(t) = fill_sug {
                self.input = t;
                s.sugs.clear();
                s.sugs_key.clear();
                s.sugs_at = None;
                s.spell_prev = None;
                s.spell_after.clear();
                self.status = "Suggestion added to the draft.".into();
            }
            ui.add_space(2.0);
            if do_send && ready {
                self.composer_send(s);
            }
            if do_stop {
                self.composer_stop(s);
            }
            if do_mic {
                self.voice_toggle();
            }
            if !wide {
                // Phone: lift the composer above the gesture bar / nav bar.
                ui.add_space(android::safe_inset(ui.ctx().pixels_per_point()).bottom);
            }
        });

        // typing a "/" opens the popup; refresh after the field handled this frame's keys
        self.composer_slash_refresh(s);
        drop(guard);
        if let Some(c) = choice {
            self.answer_approval(&c);
        }
    }
}

// ── file reading (worker thread) ─────────────────────────────────────────────────────────────

fn build(name: String, bytes: &[u8]) -> Picked {
    let kind = kind_of(&name);
    let (_, body) = attach_request(&name, kind, bytes)?;
    Ok((name, kind, body))
}

#[cfg(not(target_os = "android"))]
fn read_path(p: &std::path::Path) -> Picked {
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| format!("not a file: {}", p.display()))?;
    let len = std::fs::metadata(p)
        .map_err(|e| format!("{}: {e}", p.display()))?
        .len() as usize;
    if len > MAX_BYTES {
        return Err(format!(
            "{name} is {} MB; the app sends up to {} MB",
            len / 1_048_576,
            MAX_BYTES / 1_048_576
        ));
    }
    let bytes = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    build(name, &bytes)
}

#[cfg(target_os = "android")]
fn read_path(_p: &std::path::Path) -> Picked {
    Err("path attach is desktop only".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc4648() {
        assert_eq!(b64(b""), "");
        assert_eq!(b64(b"f"), "Zg==");
        assert_eq!(b64(b"fo"), "Zm8=");
        assert_eq!(b64(b"foo"), "Zm9v");
        assert_eq!(b64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn kinds_by_extension() {
        assert_eq!(kind_of("a.PNG"), Kind::Image);
        assert_eq!(kind_of("x.pdf"), Kind::Pdf);
        assert_eq!(kind_of("clip.mp4"), Kind::Media);
        assert_eq!(kind_of("note.txt"), Kind::File);
        assert_eq!(kind_of("noext"), Kind::File);
    }

    #[test]
    fn attach_request_shapes() {
        let (m, b) = attach_request("a.png", Kind::Image, b"abc").unwrap();
        assert_eq!(m, "image.attach_bytes");
        assert_eq!(b["content_base64"], "YWJj");
        assert_eq!(b["filename"], "a.png");
        let (m, b) = attach_request("n.txt", Kind::File, b"abc").unwrap();
        assert_eq!(m, "file.attach");
        assert_eq!(b["data_url"], "data:application/octet-stream;base64,YWJj");
        assert!(attach_request("e.png", Kind::Image, b"").is_err());
        assert!(attach_request("big.png", Kind::Image, &vec![0; MAX_BYTES + 1]).is_err());
    }

    #[test]
    fn attach_replies() {
        let (p, r) = parse_attach(
            Kind::File,
            &json!({"path": "/w/n.txt", "ref_text": "@file:n.txt"}),
        );
        assert_eq!(
            (p, r),
            (vec!["/w/n.txt".to_string()], "@file:n.txt".to_string())
        );
        let (p, _) = parse_attach(
            Kind::Pdf,
            &json!({"pages": [{"path": "/a/1.png"}, {"path": "/a/2.png"}]}),
        );
        assert_eq!(p.len(), 2);
    }

    #[test]
    fn slash_apply_and_parse() {
        assert_eq!(apply_slash("/mo", "model"), "/model ");
        assert_eq!(apply_slash("/model hi", "high"), "/model high ");
        assert_eq!(apply_slash("/reasoning ", "high"), "/reasoning high ");
        let v = json!({"items": [{"display": "/model", "kind": "command", "meta": "Switch model", "text": "model"}]});
        let it = parse_slash(&v);
        assert_eq!(
            (it[0].text.as_str(), it[0].display.as_str()),
            ("model", "/model")
        );
    }

    #[test]
    fn model_options_shape() {
        let v = json!({"model": "m1", "provider": "or", "providers": [{"slug": "or", "name": "OpenRouter", "authenticated": true, "models": ["m1", "m2"], "capabilities": {"m1": {"reasoning": true, "can_disable_reasoning": true}, "m2": {"reasoning": false, "can_disable_reasoning": false}}}]});
        let m = parse_models(&v);
        assert_eq!(m.provs[0].models.len(), 2);
        assert_eq!(m.caps(), Some((true, true)));
        assert_eq!(model_value("m1", "or"), "m1 --provider or");
        assert_eq!(reasoning_levels(true)[0], "none");
        assert!(!reasoning_levels(false).contains(&"none"));
    }

    #[test]
    fn clarify_parse() {
        let p = json!({"questions": [{"qid": "q1", "question": "Which?", "choices": ["a", "b"], "multi_select": true}, {"qid": "q2", "question": "Why?", "choices": null, "multi_select": false}]});
        let c = parse_clarify(&json!(7), &p).unwrap();
        assert_eq!(c.request_id, "7");
        assert_eq!(c.qs.len(), 2);
        assert!(c.qs[0].multi && !c.qs[1].multi);
        assert!(parse_clarify(&json!("x"), &json!({"questions": []})).is_none());
    }

    #[test]
    fn labels() {
        assert_eq!(approval_label("once"), "Allow once");
        assert_eq!(approval_label("weird"), "weird");
        assert_eq!(short_model("deepseek/deepseek-v4.1"), "deepseek-v4.1");
    }

    #[test]
    fn agent_mode_state_and_wire() {
        assert_eq!(normalize_agent_mode("chat"), "chat");
        assert_eq!(normalize_agent_mode(" PLAN "), "plan");
        assert_eq!(normalize_agent_mode("build"), "build");
        assert_eq!(normalize_agent_mode("nonsense"), "build");
        assert_eq!(agent_mode_label("chat"), "Chat");
        let p = with_agent_mode(
            json!({"session_id": "s1", "text": "hi", "submission_id": "phone-1"}),
            "plan",
        );
        assert_eq!(p["mode"], "plan");
        assert_eq!(p["session_id"], "s1");
        assert_eq!(
            with_agent_mode(json!({"session_id": "s1"}), "CHA.T")["mode"],
            "build"
        );
    }

    #[test]
    fn style_state_and_wire() {
        assert_eq!(STYLES.len(), 9);
        assert_eq!(normalize_style(" CONCISE "), "concise");
        assert_eq!(normalize_style("academic"), "academic");
        assert_eq!(normalize_style("nonsense"), "balanced");
        assert_eq!(normalize_style(""), "balanced");
        assert_eq!(style_label("persuasive"), "Persuasive");
        assert_eq!(style_label("custom"), "Custom");
        assert_eq!(style_label("weird"), "Balanced");
        assert_eq!(style_label("technical"), "Technical");

        // session.style SET params
        let p = style_set_params("s1", "custom", "  pirate slang ");
        assert_eq!(p["session_id"], "s1");
        assert_eq!(p["style"], "custom");
        assert_eq!(p["custom_style"], "pirate slang");
        let p = style_set_params("s1", "formal", "ignored");
        assert_eq!(p["style"], "formal");
        assert!(p.get("custom_style").is_none());
        assert_eq!(style_set_params("s1", "bogus", "")["style"], "balanced");

        // prompt.submit carries mode + style (+ custom_style only for custom)
        let p = with_prompt_style(
            json!({"session_id": "s1", "text": "hi", "submission_id": "phone-1"}),
            "plan",
            "concise",
            "ignored",
        );
        assert_eq!(p["mode"], "plan");
        assert_eq!(p["style"], "concise");
        assert!(p.get("custom_style").is_none());
        let p = with_prompt_style(json!({"session_id": "s1"}), "chat", "custom", " terse ");
        assert_eq!(p["mode"], "chat");
        assert_eq!(p["style"], "custom");
        assert_eq!(p["custom_style"], "terse");

        // style_from_value: session.style answer, session.resume/info nested info, absent
        let (st, cu) = style_from_value(&json!({"session_id": "s1", "style": "creative"})).unwrap();
        assert_eq!((st.as_str(), cu), ("creative", None));
        let (st, cu) =
            style_from_value(&json!({"info": {"style": "custom", "custom_style": "dry"}})).unwrap();
        assert_eq!((st.as_str(), cu.as_deref()), ("custom", Some("dry")));
        let (st, _) = style_from_value(&json!({"info": null, "style": "ACADEMIC"})).unwrap();
        assert_eq!(st, "academic");
        assert!(style_from_value(&json!({"info": {"agent_mode": "plan"}})).is_none());
        assert!(style_from_value(&json!({"style": 3})).is_none());

        // old gateways without session.style: keep the local choice
        assert!(rpc_missing("method not found: session.style"));
        assert!(rpc_missing(
            "{\"code\": -32601, \"message\": \"Method not found\"}"
        ));
        assert!(!rpc_missing("4 unauthorized"));
    }

    #[test]
    fn suggest_key_tracks_session_message_and_draft() {
        let m = vec![Msg {
            role: "assistant".into(),
            content: "Done.".into(),
        }];
        let k = suggest_key("s1", &m, "");
        assert_eq!(k, suggest_key("s1", &m, ""));
        assert_ne!(k, suggest_key("s2", &m, ""));
        assert_ne!(k, suggest_key("s1", &m, "next"));
        let mut m2 = m.clone();
        m2.push(Msg {
            role: "assistant".into(),
            content: "More.".into(),
        });
        assert_ne!(k, suggest_key("s1", &m2, ""));
        assert_eq!(suggest_key("s1", &[], ""), suggest_key("s1", &[], ""));
    }

    #[test]
    fn style_hints_cover_every_style() {
        for s in STYLES {
            assert_ne!(style_hint(s), "");
            assert_ne!(style_label(s), "");
            assert_eq!(normalize_style(s), s);
        }
    }

    #[test]
    fn model_capability_filter() {
        let v = json!({
            "model": "gemini-2.5-pro",
            "provider": "gemini-cli",
            "providers": [
                {
                    "slug": "gemini-cli",
                    "name": "Gemini CLI",
                    "authenticated": true,
                    "models": ["gemini-2.5-pro", "gemini-2.5-flash-image", "imagen-4", "veo-3"],
                    "capabilities": {
                        "gemini-2.5-pro": {"reasoning": true, "can_disable_reasoning": true, "vision": true},
                        "gemini-2.5-flash-image": {"reasoning": false, "image_generation": true},
                        "imagen-4": {"image": true},
                        "veo-3": {"video": true}
                    }
                },
                {
                    "slug": "openai",
                    "name": "OpenAI",
                    "authenticated": true,
                    "models": ["gpt-4o", "text-embedding-3-large", "gpt-4o-mini-tts", "codex-mini"],
                    "capabilities": {}
                }
            ]
        });
        let m = parse_models(&v);
        let gem = &m.provs[0];
        let oa = &m.provs[1];

        let caps = m.available_caps();
        for c in [
            "chat",
            "vision",
            "image",
            "video",
            "audio",
            "embeddings",
            "code",
        ] {
            assert!(caps.contains(&c), "missing capability {c}: {caps:?}");
        }

        // Capability flags from JSON and from model-family names.
        assert!(gem.has_cap("gemini-2.5-pro", "chat"));
        assert!(gem.has_cap("gemini-2.5-pro", "vision"));
        assert!(!gem.has_cap("gemini-2.5-pro", "image"));
        assert!(gem.has_cap("gemini-2.5-flash-image", "image"));
        assert!(gem.has_cap("gemini-2.5-flash-image", "chat"));
        assert!(!gem.has_cap("imagen-4", "chat"));
        assert!(gem.has_cap("imagen-4", "image"));
        assert!(gem.has_cap("veo-3", "video"));
        assert!(!gem.has_cap("veo-3", "chat"));
        assert!(oa.has_cap("gpt-4o", "vision"));
        assert!(oa.has_cap("text-embedding-3-large", "embeddings"));
        assert!(!oa.has_cap("text-embedding-3-large", "chat"));
        assert!(oa.has_cap("gpt-4o-mini-tts", "audio"));
        assert!(oa.has_cap("codex-mini", "code"));

        // Filtering: Image shows only image models, Video only Veo, Chat hides media-only.
        let img = m.filtered(gem, "", "image");
        assert_eq!(img.len(), 2);
        assert!(img.iter().any(|x| x.as_str() == "gemini-2.5-flash-image"));
        assert!(img.iter().any(|x| x.as_str() == "imagen-4"));
        let vid = m.filtered(gem, "", "video");
        assert_eq!(vid.len(), 1);
        assert_eq!(vid[0].as_str(), "veo-3");
        let chat = m.filtered(gem, "", "chat");
        assert_eq!(chat.len(), 2);
        assert!(!chat
            .iter()
            .any(|x| x.as_str() == "imagen-4" || x.as_str() == "veo-3"));
        // Search text + capability combine.
        let none = m.filtered(gem, "imagen", "video");
        assert!(none.is_empty());

        // A catalog with only chat models exposes only the Chat chip.
        let only_chat = parse_models(&json!({
            "providers": [{"slug": "x", "name": "X", "models": ["tiny-model"], "capabilities": {}}]
        }));
        assert_eq!(only_chat.available_caps(), vec!["chat"]);
        assert_eq!(only_chat.provs[0].models.len(), 1);
        assert!(only_chat.provs[0].caps_for("tiny-model").reasoning);

        // Explicit false beats the name heuristic (a "vision" model marked non-vision).
        let mc = parse_model_caps(&json!({"vision": false}), "qwen3-vl");
        assert!(!mc.vision);
        assert!(mc.chat);
        // Modality arrays also map to capabilities.
        let mc = parse_model_caps(
            &json!({"output_modalities": ["image", "text"]}),
            "foo-image-model",
        );
        assert!(mc.image && mc.chat);
        assert!(parse_model_caps(&json!({"input_modalities": ["image"]}), "plain").vision);
        assert!(parse_model_caps(&json!({"transcription": true}), "plain").audio);
    }
}
