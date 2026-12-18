//! Library = generated artifacts (official `app/artifacts` + `app/library`) plus the existing
//! Files browser as a second tab.
//!
//! The official desktop has no `artifacts.*` gateway method: the Artifacts/Library page is built
//! client-side from the session transcripts. Ported from
//! `re/nous-src/.../apps/desktop/src/app/artifacts/artifact-utils.ts`:
//!   GET /api/profiles/sessions?limit=30&offset=0&min_messages=1&archived=exclude&order=recent&profile=all
//!   GET /api/sessions/{id}/messages?profile={p}&limit=100&offset={n}&order=oldest&include_compacted=true
//! and every image/file/link found in assistant text and tool results is listed. Preview/open/save
//! use the gateway file routes the official media ladder uses:
//!   GET /api/fs/read-data-url?path=&profile=&session_id=   (image as data URL)
//!   GET /api/media/proxy?url=                               (remote image as data URL)
//!   GET /api/fs/read-text?path=&profile=&session_id=        (text/html source preview)
//!   GET /api/fs/download?path=&profile=&session_id=         (real bytes for Save on desktop)
//! Delete has no artifact API either: a `file` artifact is removed with the real managed-file
//! route DELETE /api/files {"path"} (the gateway answers 403/404 when the path is not deletable;
//! that error is shown verbatim).
use super::*;

use std::collections::{HashSet, VecDeque};

/// One profile group in the library sidebar: (profile name, chats as (id, title, item indexes)).
type ChatGroup = (String, Vec<(String, String, Vec<usize>)>);

/// Official ARTIFACT_MESSAGE_PAGE_SIZE.
const PAGE: usize = 100;
/// Official loadArtifactsForSessions stops only on a short page / 32 MB JSON cap; 20 pages (2000
/// messages) bounds a phone's memory per chat.
const MAX_PAGES: usize = 20;
/// Official listAllProfileSessions(30, 1): 30 most recent non-empty chats across all profiles.
const MAX_CHATS: usize = 30;

const RED: Color32 = Color32::from_rgb(0xf8, 0x51, 0x49);
const WARN: Color32 = Color32::from_rgb(0xd2, 0x99, 0x22);

// ── artifact model ───────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Image,
    File,
    Link,
}

impl Kind {
    fn tag(self) -> &'static str {
        match self {
            Kind::Image => "image",
            Kind::File => "file",
            Kind::Link => "link",
        }
    }
}

#[derive(Clone)]
struct Item {
    kind: Kind,
    /// Normalized path or URL, as the official ArtifactRecord.value.
    value: String,
    label: String,
    session_id: String,
    profile: String,
    session_title: String,
    /// Unix seconds (0 = unknown).
    ts: f64,
}

#[derive(Clone)]
struct Chat {
    id: String,
    title: String,
    profile: String,
    last_active: f64,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Tab {
    #[default]
    Artifacts,
    Files,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Filter {
    #[default]
    All,
    Image,
    File,
    Link,
}

impl Filter {
    fn matches(self, k: Kind) -> bool {
        match self {
            Filter::All => true,
            Filter::Image => k == Kind::Image,
            Filter::File => k == Kind::File,
            Filter::Link => k == Kind::Link,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum PvMode {
    #[default]
    Image,
    Text,
    Link,
}

struct Preview {
    item: Option<Item>,
    mode: PvMode,
    tex: Option<egui::TextureHandle>,
    zoom: f32,
    /// Data URL handed straight to the decoder (inline `data:image/...` artifacts).
    data_url: Option<String>,
    text: Option<String>,
    truncated: bool,
    binary: bool,
    loading: bool,
    err: String,
    confirm_delete: bool,
}

impl Default for Preview {
    fn default() -> Self {
        Preview {
            item: None,
            mode: PvMode::Image,
            tex: None,
            zoom: 1.0,
            data_url: None,
            text: None,
            truncated: false,
            binary: false,
            loading: false,
            err: String::new(),
            confirm_delete: false,
        }
    }
}

#[derive(Default)]
pub(crate) struct State {
    tab: Tab,
    filter: Filter,
    query: String,
    items: Vec<Item>,
    seen: HashSet<String>,
    queue: VecDeque<Chat>,
    current: Option<Chat>,
    offset: usize,
    pages: usize,
    chats_total: usize,
    chats_done: usize,
    list_rx: Option<Answer>,
    msg_rx: Option<Answer>,
    loading: bool,
    error: Option<String>,
    failures: usize,
    pv: Preview,
    pv_rx: Option<Answer>,
    act_rx: Option<Answer>,
    action: Option<String>,
    save_rx: Option<Receiver<Result<String, String>>>,
    note: String,
}

// ── REST helpers (rest_call in lib.rs handles GET/POST/PATCH only) ───────────────────────────

fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn rest_delete(base: &str, token: &str, path: &str, body: &Value) -> Result<Value, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .http_status_as_error(false)
        .build()
        .into();
    let url = format!("{}{path}", base.trim().trim_end_matches('/'));
    let mut resp = agent
        .delete(&url)
        .header("X-Hermes-Session-Token", token)
        .force_send_body()
        .send_json(body)
        .map_err(|e| format!("network: {e}"))?;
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

#[cfg(not(target_os = "android"))]
fn get_bytes(base: &str, token: &str, path: &str) -> Result<Vec<u8>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .http_status_as_error(false)
        .build()
        .into();
    let url = format!("{}{path}", base.trim().trim_end_matches('/'));
    read_bytes(
        agent
            .get(&url)
            .header("X-Hermes-Session-Token", token)
            .call(),
    )
}

#[cfg(not(target_os = "android"))]
fn get_abs_bytes(url: &str) -> Result<Vec<u8>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .http_status_as_error(false)
        .build()
        .into();
    read_bytes(agent.get(url).call())
}

/// Only Save on desktop needs raw bytes; the phone hands the download URL to the browser.
#[cfg(not(target_os = "android"))]
fn read_bytes(r: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Vec<u8>, String> {
    let mut resp = r.map_err(|e| format!("network: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.body_mut().read_to_string().unwrap_or_default();
        return Err(format!(
            "HTTP {status}: {}",
            body.trim().chars().take(200).collect::<String>()
        ));
    }
    resp.body_mut()
        .read_to_vec()
        .map_err(|e| format!("unreadable body ({e})"))
}

// ── artifact extraction: Rust port of artifact-utils.ts ─────────────────────────────────────

const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp"];
const FILE_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "pdf", "txt", "json", "md", "csv", "xls",
    "xlsx", "doc", "docx", "ppt", "pptx", "html", "zip", "tar", "gz", "avi", "flac", "m4a", "mkv",
    "mp3", "ogg", "opus", "wav", "webm", "mp4", "mov",
];
/// MEDIA_DELIVERY_EXTS from lib/chat-messages/parts.ts (anchors an unquoted path with spaces).
const MEDIA_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "tiff", "svg", "mp4", "mov", "avi", "mkv", "webm",
    "3gp", "mp3", "m2a", "wav", "ogg", "opus", "m4a", "flac", "pdf", "docx", "doc", "odt", "rtf",
    "txt", "md", "epub", "xlsx", "xls", "ods", "csv", "tsv", "json", "xml", "yaml", "yml", "kmz",
    "kml", "geojson", "gpx", "pptx", "ppt", "odp", "key", "zip", "tar", "gz", "tgz", "bz2", "xz",
    "7z", "rar", "apk", "ipa", "html", "htm",
];

fn has_ext(value: &str, exts: &[&str]) -> bool {
    let v = value.split(['?', '#']).next().unwrap_or(value);
    let name = v.rsplit(['/', '\\']).next().unwrap_or(v);
    match name.rsplit_once('.') {
        Some((_, e)) => {
            let e = e.to_ascii_lowercase();
            exts.contains(&e.as_str())
        }
        None => false,
    }
}

fn is_image_value(value: &str) -> bool {
    value.starts_with("data:image/") || has_ext(value, IMAGE_EXTS)
}

fn is_html_path(value: &str) -> bool {
    has_ext(value, &["html", "htm"])
}

/// `isArtifactFilePath` in lib/media.ts.
fn is_artifact_file_path(p: &str) -> bool {
    if p.starts_with("file:") || p.starts_with('/') || p.starts_with("~/") || p.starts_with("~\\") {
        return true;
    }
    if p.starts_with("./")
        || p.starts_with(".\\")
        || p.starts_with("../")
        || p.starts_with("..\\")
        || p.starts_with("\\\\")
    {
        return true;
    }
    let b = p.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'/' || b[2] == b'\\')
}

fn is_windows_path(p: &str) -> bool {
    p.starts_with("\\\\") || {
        let b = p.as_bytes();
        b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && (b[2] == b'/' || b[2] == b'\\')
    }
}

fn is_drive_abs(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'/' || b[2] == b'\\')
}

fn looks_like_path_or_url(value: &str) -> bool {
    value.starts_with("http://")
        || value.starts_with("https://")
        || value.starts_with("data:image/")
        || is_artifact_file_path(value)
}

fn artifact_path_for_filtering(value: &str) -> String {
    let lower = value.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("file://")
    {
        if let Some((_, rest)) = lower.split_once("://") {
            if let Some((_, path)) = rest.split_once('/') {
                return format!("/{}", percent_decode(path)).to_ascii_lowercase();
            }
            return "/".to_string();
        }
    }
    lower.replace('\\', "/")
}

/// pip's own traffic is not an artifact the agent produced for the user (#52972).
fn is_python_package_download(value: &str) -> bool {
    let path = artifact_path_for_filtering(value);
    let pip_cache = path.contains("/.cache/pip/")
        || path.contains("/library/caches/pip/")
        || path.contains("/appdata/local/pip/cache/");
    let wheel = path.ends_with(".whl") || path.ends_with(".whl.metadata");
    let http = value.starts_with("http://") || value.starts_with("https://");
    let index_dist = http && {
        let tail = path.split("/packages/").nth(1).unwrap_or("");
        (tail.ends_with(".tar.gz")
            || tail.ends_with(".tar.bz2")
            || tail.ends_with(".zip")
            || tail.ends_with(".egg"))
            && !tail.contains('/')
    };
    pip_cache || wheel || index_dist
}

fn looks_like_artifact(value: &str, explicit: bool) -> bool {
    if !explicit && is_python_package_download(value) {
        return false;
    }
    if value.starts_with("http://")
        || value.starts_with("https://")
        || value.starts_with("data:image/")
    {
        return true;
    }
    if !looks_like_path_or_url(value) {
        return false;
    }
    // An explicitly delivered file (MEDIA: tag) is an artifact even with an unknown extension.
    if explicit {
        return true;
    }
    is_image_value(value) || has_ext(value, FILE_EXTS)
}

fn artifact_kind(value: &str) -> Kind {
    if value.starts_with("data:image/") || is_image_value(value) {
        Kind::Image
    } else if is_artifact_file_path(value) {
        Kind::File
    } else {
        Kind::Link
    }
}

fn artifact_label(value: &str) -> String {
    if value.starts_with("data:") {
        return "inline image".to_string();
    }
    if value.starts_with("http://") || value.starts_with("https://") {
        let after = value.split_once("://").map(|(_, r)| r).unwrap_or(value);
        let path = after.split(['?', '#']).next().unwrap_or(after);
        let path = path.find('/').map(|i| &path[i..]).unwrap_or("");
        if let Some(last) = path.split('/').rfind(|s| !s.is_empty()) {
            return percent_decode(last);
        }
        return after.to_string();
    }
    percent_decode(
        value
            .split(['/', '\\'])
            .rfind(|s| !s.is_empty())
            .unwrap_or(value),
    )
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hi = (b[i + 1] as char).to_digit(16);
            let lo = (b[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn decode_media_href(value: &str) -> String {
    match value.strip_prefix("#media:") {
        Some(rest) => percent_decode(rest),
        None => value.to_string(),
    }
}

fn normalize_value(value: &str) -> String {
    let mut t = value.trim().to_string();
    for _ in 0..3 {
        let mut it = t.chars();
        let (Some(first), Some(last)) = (it.next(), t.chars().next_back()) else {
            break;
        };
        if t.len() >= 2 && first == last && matches!(first, '"' | '\'' | '`') {
            t = t[first.len_utf8()..t.len() - last.len_utf8()]
                .trim()
                .to_string();
            continue;
        }
        break;
    }
    t.trim_end_matches(['`', '*'])
        .trim_end_matches([')', ',', '.', ';'])
        .to_string()
}

/// `file://` URLs, `.`/`..` segments and doubled slashes collapse so one file lists once.
fn artifact_identity(value: &str) -> String {
    let path = if let Some(rest) = value.strip_prefix("file://") {
        if let Some(r) = rest.strip_prefix('/') {
            format!("/{}", r.trim_start_matches('/'))
        } else {
            format!("//{rest}")
        }
    } else {
        value.to_string()
    };
    let windows = is_windows_path(&path);
    if !windows && !path.starts_with('/') {
        return path;
    }
    let norm = if windows {
        path.replace('\\', "/")
    } else {
        path.clone()
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in norm.split('/') {
        if part == ".." {
            parts.pop();
        } else if !part.is_empty() && part != "." {
            parts.push(part);
        }
    }
    let out = format!("/{}", parts.join("/"));
    if windows {
        out.to_ascii_lowercase()
    } else {
        out
    }
}

fn is_plausible_media_path(value: &str) -> bool {
    value.contains('/')
        || value.contains('\\')
        || value
            .char_indices()
            .any(|(i, c)| c == '.' && value[i + 1..].chars().next().is_some_and(|n| n != '.'))
}

fn split_trailing_punctuation(value: &str) -> (String, String) {
    let mut end = value.len();
    while end > 0 {
        let Some(ch) = value[..end].chars().next_back() else {
            break;
        };
        if !".,;:!?".contains(ch) {
            break;
        }
        let prev = &value[..end - ch.len_utf8()];
        if !is_plausible_media_path(prev) {
            break;
        }
        end -= ch.len_utf8();
    }
    (value[..end].to_string(), value[end..].to_string())
}

fn unquote_media_path(value: &str) -> String {
    let t = value.trim();
    if let Some(q) = t.chars().next() {
        if t.len() >= 2 && t.ends_with(q) && matches!(q, '"' | '\'' | '`') {
            return t[1..t.len() - 1].to_string();
        }
    }
    match t.chars().next_back() {
        Some('`') | Some('"') => t[..t.len() - 1].to_string(),
        _ => t.to_string(),
    }
}

fn media_capture(line: &str) -> String {
    let bare: String = line
        .chars()
        .take_while(|c| !c.is_whitespace() && *c != '`' && *c != '"')
        .collect();
    if line.starts_with("~/") || line.starts_with('/') || is_drive_abs(line) {
        let lower = line.to_ascii_lowercase();
        let mut best: Option<String> = None;
        for (i, ch) in lower.char_indices() {
            if ch != '.' {
                continue;
            }
            let after = &lower[i + 1..];
            for ext in MEDIA_EXTS {
                if let Some(rest) = after.strip_prefix(ext) {
                    let ok = rest.is_empty()
                        || rest
                            .chars()
                            .next()
                            .is_some_and(|c| " \t`\"'*_,;:)]}|".contains(c));
                    if ok {
                        best = Some(line[..i + 1 + ext.len()].to_string());
                    }
                }
            }
        }
        if best.is_some() {
            return best.unwrap_or(bare);
        }
    }
    bare
}

/// Raw `MEDIA:` values, quotes intact, punctuation shed — port of `mediaTagValues`.
fn media_tag_values(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut from = 0usize;
    while let Some(pos) = text[from..].find("MEDIA:") {
        let at = from + pos;
        from = at + 6;
        let rest = text[at + 6..].trim_start_matches([' ', '\t']);
        let Some(first) = rest.chars().next() else {
            break;
        };
        let value = if matches!(first, '`' | '"' | '\'') {
            let line = rest.split(['\n', '\r']).next().unwrap_or(rest);
            match line[1..].find(first) {
                Some(e) => line[1..1 + e].to_string(),
                None => continue,
            }
        } else {
            let line = rest.split(['\n', '\r']).next().unwrap_or(rest);
            let raw = media_capture(line);
            let unq = unquote_media_path(&raw);
            split_trailing_punctuation(&unq).0
        };
        if is_plausible_media_path(&value) {
            out.push(value);
        }
    }
    out
}

/// Markdown images and links: (is_image, label, href, start byte).
fn md_refs(text: &str) -> Vec<(bool, String, String, usize)> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i + 1 < bytes.len() {
        let is_img = bytes[i] == b'!' && bytes[i + 1] == b'[';
        let is_link = bytes[i] == b'[' && (i == 0 || bytes[i - 1] != b'!');
        if is_img || is_link {
            let open = if is_img { i + 2 } else { i + 1 };
            if let Some(close_rel) = text[open..].find(']') {
                let close = open + close_rel;
                if text[close + 1..].starts_with('(') {
                    let hstart = close + 2;
                    if let Some(hend_rel) = text[hstart..].find(')') {
                        let hend = hstart + hend_rel;
                        let href = &text[hstart..hend];
                        if !href.is_empty() && !href.chars().any(char::is_whitespace) {
                            out.push((is_img, text[open..close].to_string(), href.to_string(), i));
                            i = hend + 1;
                            continue;
                        }
                    }
                }
            }
        }
        i += 1;
    }
    out
}

fn url_refs(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut from = 0usize;
    while let Some(pos) = text[from..].find("http") {
        let at = from + pos;
        let rest = &text[at..];
        let scheme = if rest.starts_with("https://") {
            8
        } else if rest.starts_with("http://") {
            7
        } else {
            from = at + 4;
            continue;
        };
        let end = rest[scheme..]
            .find(|c: char| c.is_whitespace() || "<>\"')`".contains(c))
            .map(|k| k + scheme)
            .unwrap_or(rest.len());
        if end > scheme {
            out.push(rest[..end].to_string());
        }
        from = at + end.max(1);
    }
    out
}

/// Bare absolute paths (unix/home/windows/UNC) with their byte offset.
fn bare_path_refs(text: &str) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let boundary = i == 0
            || matches!(
                bytes[i - 1],
                b' ' | b'\t' | b'\n' | b'\r' | b'(' | b'"' | b'\'' | b'`'
            );
        if boundary {
            let rest = &text[i..];
            let start_ok = rest.starts_with('/')
                || rest.starts_with("~/")
                || rest.starts_with("~\\")
                || rest.starts_with("./")
                || rest.starts_with(".\\")
                || rest.starts_with("../")
                || rest.starts_with("..\\")
                || rest.starts_with("\\\\")
                || is_drive_abs(rest);
            if start_ok {
                let end = rest
                    .find(|c: char| c.is_whitespace() || "\"'`<>".contains(c))
                    .unwrap_or(rest.len());
                if end > 0 {
                    out.push((rest[..end].to_string(), i));
                    i += end;
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

/// A bare path counts only when its line says it was made ("Saved to /x", "wrote: /x").
fn created_at(text: &str, index: usize) -> bool {
    let idx = index.min(text.len());
    let line_start = text[..idx].rfind('\n').map(|p| p + 1).unwrap_or(0);
    let line = &text[line_start..idx];
    line.split(|c: char| !c.is_alphanumeric()).any(|w| {
        matches!(
            w.to_ascii_lowercase().as_str(),
            "create"
                | "created"
                | "creates"
                | "creating"
                | "wrote"
                | "written"
                | "save"
                | "saved"
                | "saves"
                | "saving"
                | "generate"
                | "generated"
                | "generates"
                | "generating"
                | "export"
                | "exported"
                | "exports"
                | "exporting"
                | "render"
                | "rendered"
                | "renders"
                | "rendering"
                | "produce"
                | "produced"
                | "produces"
                | "producing"
        )
    })
}

fn collect_from_text(text: &str, produced: bool, push: &mut impl FnMut(String, bool)) {
    for v in media_tag_values(text) {
        push(unquote_media_value(&v), true);
    }
    let refs = md_refs(text);
    for (is_img, _, href, _) in &refs {
        if *is_img {
            push(href.clone(), false);
        }
    }
    for (is_img, _, href, start) in &refs {
        if *is_img {
            continue;
        }
        let value = decode_media_href(href);
        let delivered =
            value != *href || value.starts_with("http://") || value.starts_with("https://");
        if looks_like_artifact(&value, false) && (delivered || produced || created_at(text, *start))
        {
            push(value, false);
        }
    }
    for u in url_refs(text) {
        if looks_like_artifact(&u, false) {
            push(u, false);
        }
    }
    for (path, start) in bare_path_refs(text) {
        if produced || created_at(text, start) {
            push(path, false);
        }
    }
}

/// `unquoteMediaValue` in artifact-utils.ts.
fn unquote_media_value(value: &str) -> String {
    let trimmed = value.trim();
    if let Some(q) = trimmed.chars().next() {
        if trimmed.len() >= 2 && trimmed.ends_with(q) && matches!(q, '"' | '\'' | '`') {
            return trimmed[1..trimmed.len() - 1].to_string();
        }
    }
    let mut s = trimmed.to_string();
    for _ in 0..3 {
        if s.chars().next_back().is_some_and(|c| "`\"'*_".contains(c)) {
            s.pop();
        }
    }
    s
}

fn message_text(msg: &Value) -> String {
    for k in ["content", "text", "context"] {
        if let Some(s) = msg.get(k).and_then(Value::as_str) {
            if !s.trim().is_empty() {
                return s.to_string();
            }
        }
    }
    String::new()
}

fn tool_name(msg: &Value) -> String {
    let a = msg.get("tool_name").and_then(Value::as_str).unwrap_or("");
    let b = msg.get("name").and_then(Value::as_str).unwrap_or("");
    let raw = if !a.trim().is_empty() { a } else { b };
    raw.trim().to_ascii_lowercase()
}

/// `ARTIFACT_PRODUCER_TOOL_RE`: create/download/export/generate/render/save/tts/write as a word.
fn is_producer_tool(name: &str) -> bool {
    if name.starts_with("bfl_flux3_") {
        return true;
    }
    name.split('_').any(|seg| {
        matches!(
            seg,
            "create"
                | "creation"
                | "download"
                | "export"
                | "generate"
                | "generation"
                | "render"
                | "save"
                | "speech"
                | "tts"
                | "write"
        )
    })
}

fn strong_tool_artifact_key(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    matches!(
        k.as_str(),
        "artifact_file"
            | "artifact_image"
            | "artifact_path"
            | "artifact_url"
            | "file_created"
            | "files_created"
            | "file_modified"
            | "files_modified"
            | "file_written"
            | "files_written"
            | "generated_file"
            | "generated_image"
            | "generated_path"
            | "generated_url"
            | "media_tag"
            | "output_file"
            | "output_path"
            | "output_url"
            | "result_file"
            | "result_path"
            | "result_url"
            | "saved_to"
            | "screenshot_path"
    )
}

fn producer_tool_artifact_key(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    matches!(
        k.as_str(),
        "artifact"
            | "artifacts"
            | "artifact_file"
            | "artifact_image"
            | "artifact_path"
            | "artifact_url"
            | "attachment"
            | "attachments"
            | "attachment_file"
            | "attachment_image"
            | "attachment_path"
            | "attachment_url"
            | "download"
            | "downloads"
            | "download_file"
            | "download_path"
            | "download_url"
            | "audio"
            | "audio_file"
            | "audio_path"
            | "audio_url"
            | "image"
            | "image_file"
            | "image_path"
            | "image_url"
            | "video"
            | "video_file"
            | "video_path"
            | "video_url"
            | "file_path"
            | "local_path"
            | "media"
            | "media_file"
            | "media_path"
            | "media_url"
            | "path"
    )
}

fn untrusted_tool_payload(text: &str) -> Option<String> {
    let t = text.trim();
    let rest = t.strip_prefix("<untrusted_tool_result")?;
    if !(rest.is_empty() || rest.starts_with([' ', '>', '/', '\t', '\n'])) {
        return None;
    }
    let open_end = t.find('>')?;
    let close = t.rfind("</untrusted_tool_result>")?;
    if close <= open_end {
        return None;
    }
    let wrapped = t[open_end + 1..close].trim();
    if wrapped.is_empty() {
        return None;
    }
    Some(match wrapped.find("\n\n") {
        Some(p) => wrapped[p + 2..].trim().to_string(),
        None => wrapped.to_string(),
    })
}

fn parse_tool_payloads(text: &str) -> Vec<Value> {
    let mut out = Vec::new();
    if !text.trim().is_empty() {
        if let Ok(v) = serde_json::from_str::<Value>(text) {
            out.push(v);
        }
    }
    if let Some(un) = untrusted_tool_payload(text) {
        if let Ok(v) = serde_json::from_str::<Value>(&un) {
            out.push(v);
        }
    }
    out
}

fn walk_strings(value: &Value, path: &str, out: &mut Vec<(String, String)>) {
    match value {
        Value::String(s) => out.push((path.to_string(), s.clone())),
        Value::Array(items) => {
            for (i, v) in items.iter().enumerate() {
                walk_strings(v, &format!("{path}.{i}"), out);
            }
        }
        Value::Object(map) => {
            for (k, v) in map {
                let p = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                walk_strings(v, &p, out);
            }
        }
        _ => {}
    }
}

fn collect_tool_message(msg: &Value, push: &mut impl FnMut(String, bool)) {
    let name = tool_name(msg);
    let producer = is_producer_tool(&name);
    let terminal = name == "terminal";
    let text = message_text(msg);
    let mut payloads = parse_tool_payloads(&text);

    if !text.is_empty() && (producer || (terminal && payloads.is_empty())) {
        collect_from_text(&text, producer, push);
    }
    if name == "browser_vision" && !text.is_empty() {
        let lower = text.to_ascii_lowercase();
        let needle = "screenshot path:";
        let mut from = 0usize;
        while let Some(pos) = lower[from..].find(needle) {
            let at = from + pos + needle.len();
            let val: String = text[at..]
                .trim_start()
                .chars()
                .take_while(|c| !matches!(c, '\r' | '\n' | '<' | '>'))
                .collect();
            if !val.trim().is_empty() {
                push(val.trim().to_string(), false);
            }
            from = at;
        }
    }

    if let Some(content) = msg.get("content") {
        if content.is_object() || content.is_array() {
            let structured =
                if !content.is_array() && content["_multimodal"].as_bool() == Some(true) {
                    content.get("meta").cloned()
                } else {
                    Some(content.clone())
                };
            if let Some(s) = structured {
                payloads.push(s);
            }
        }
    }

    for parsed in &payloads {
        let mut strings = Vec::new();
        walk_strings(parsed, "tool_result", &mut strings);
        for (key_path, value) in strings {
            let segments: Vec<&str> = key_path
                .split('.')
                .filter(|s| !s.is_empty() && !s.chars().all(|c| c.is_ascii_digit()))
                .collect();
            let shell_output = terminal
                && segments.iter().any(|s| {
                    matches!(
                        s.to_ascii_lowercase().as_str(),
                        "output" | "stdout" | "path"
                    )
                });
            let explicit_key = segments.iter().any(|s| strong_tool_artifact_key(s))
                || (producer && segments.iter().any(|s| producer_tool_artifact_key(s)));
            if !shell_output && !explicit_key {
                continue;
            }
            if shell_output {
                let single = normalize_value(&value);
                let last = segments
                    .last()
                    .map(|s| s.to_ascii_lowercase())
                    .unwrap_or_default();
                if last == "path" && is_artifact_file_path(&single) {
                    push(single, false);
                } else if !value.is_empty() {
                    collect_from_text(&value, false, push);
                }
                continue;
            }
            for v in media_tag_values(&value) {
                push(unquote_media_value(&v), true);
            }
            let normalized = normalize_value(&decode_media_href(&value));
            if !normalized.is_empty() && looks_like_artifact(&normalized, false) {
                push(normalized, false);
            }
        }
    }
}

fn normalize_ts(v: Option<f64>) -> Option<f64> {
    let v = v?;
    if !v.is_finite() || v <= 0.0 {
        return None;
    }
    // Persisted timestamps are unix seconds; anything above the seconds range is milliseconds.
    Some(if v < 10_000_000_000.0 { v } else { v / 1000.0 })
}

fn message_ts(msg: &Value, chat: &Chat) -> f64 {
    let raw = msg.get("timestamp").and_then(|v| {
        v.as_f64()
            .or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
    });
    normalize_ts(raw)
        .or_else(|| normalize_ts(Some(chat.last_active)))
        .unwrap_or(0.0)
}

/// Collect every artifact of one chat from its transcript rows (official `collectArtifactsForSession`).
fn collect_for_session(chat: &Chat, messages: &[Value]) -> Vec<Item> {
    let mut found: Vec<Item> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for m in messages {
        let role = m.get("role").and_then(Value::as_str).unwrap_or("");
        if role != "assistant" && role != "tool" {
            continue;
        }
        let mut candidates: Vec<(String, bool)> = Vec::new();
        if role == "assistant" {
            let text = message_text(m);
            if !text.is_empty() {
                collect_from_text(&text, false, &mut |v, ex| candidates.push((v, ex)));
            }
        } else {
            collect_tool_message(m, &mut |v, ex| candidates.push((v, ex)));
        }
        let ts = message_ts(m, chat);
        for (cand, explicit) in candidates {
            let value = normalize_value(&decode_media_href(&cand));
            if value.is_empty() || !looks_like_artifact(&value, explicit) {
                continue;
            }
            let key = format!("{}:{}", chat.id, artifact_identity(&value));
            if !seen.insert(key) {
                continue;
            }
            found.push(Item {
                kind: artifact_kind(&value),
                label: artifact_label(&value),
                session_id: chat.id.clone(),
                profile: chat.profile.clone(),
                session_title: chat.title.clone(),
                ts,
                value,
            });
        }
    }
    found
}

/// `GET /api/profiles/sessions` -> Chat rows (all profiles, newest first).
fn parse_sessions(v: &Value) -> Vec<Chat> {
    v["sessions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let id = text_of(&s["id"]);
            if id.is_empty() {
                return None;
            }
            let title = {
                let t = text_of(&s["title"]).trim().to_string();
                if !t.is_empty() {
                    t
                } else {
                    let p = text_of(&s["preview"]).trim().to_string();
                    if !p.is_empty() {
                        p
                    } else {
                        "Untitled session".to_string()
                    }
                }
            };
            let profile = {
                let p = text_of(&s["profile"]).trim().to_string();
                if p.is_empty() {
                    "default".to_string()
                } else {
                    p
                }
            };
            let last_active = s["last_active"]
                .as_f64()
                .or_else(|| s["started_at"].as_f64())
                .unwrap_or(0.0);
            Some(Chat {
                id,
                title,
                profile,
                last_active,
            })
        })
        .collect()
}

/// Rows of a `GET /api/sessions/{id}/messages` answer. The webapp answers `messages`; the
/// OpenAI-compatible API server answers `data` — accept both.
fn parse_messages(v: &Value) -> (Vec<Value>, usize, bool) {
    let rows: Vec<Value> = v["messages"]
        .as_array()
        .or_else(|| v["data"].as_array())
        .cloned()
        .unwrap_or_default();
    let limit = v["pagination"]["limit"]
        .as_u64()
        .map(|n| n as usize)
        .unwrap_or(PAGE);
    let has_more = v["pagination"]["has_more"].as_bool();
    (rows, limit, has_more == Some(true))
}

// ── small UI pieces ──────────────────────────────────────────────────────────────────────────

fn unix_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn fmt_ago(ts: f64, now: f64) -> String {
    if ts <= 0.0 {
        return String::new();
    }
    let s = (now - ts).max(0.0);
    if s < 60.0 {
        "just now".into()
    } else if s < 3600.0 {
        format!("{}m ago", (s / 60.0) as i64)
    } else if s < 86_400.0 {
        format!("{}h ago", (s / 3600.0) as i64)
    } else {
        format!("{}d ago", (s / 86_400.0) as i64)
    }
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn fmt_time(ts: f64) -> String {
    let secs = ts.floor() as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02} UTC",
        rem / 3600,
        (rem % 3600) / 60
    )
}

fn lib_tab(ui: &mut egui::Ui, label: &str, active: bool, wide: bool) -> egui::Response {
    let text = RichText::new(label).size(if wide { 15.0 } else { 17.0 });
    let text = if active {
        text.color(if wide { D_HEAD } else { Color32::WHITE })
            .strong()
    } else {
        text.color(if wide { D_SUB } else { MUTED })
    };
    let b = egui::Button::new(text)
        .fill(if active {
            if wide {
                D_ACTIVE
            } else {
                BUBBLE
            }
        } else {
            Color32::TRANSPARENT
        })
        .stroke(if active {
            Stroke::new(
                1.0,
                if wide {
                    D_PRIMARY
                } else {
                    ACCENT.gamma_multiply(0.6)
                },
            )
        } else {
            Stroke::NONE
        })
        .corner_radius(10)
        .min_size(egui::vec2(
            if wide { 110.0 } else { 0.0 },
            if wide { 34.0 } else { 44.0 },
        ));
    ui.add(b)
}

fn lib_btn(ui: &mut egui::Ui, label: &str, wide: bool) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(if wide { 14.0 } else { 17.0 })).min_size(
            egui::vec2(
                if wide { 0.0 } else { 76.0 },
                if wide { 28.0 } else { 44.0 },
            ),
        ),
    )
}

fn lib_chip(ui: &mut egui::Ui, label: &str, active: bool, wide: bool) -> egui::Response {
    let text = RichText::new(label).size(if wide { 13.0 } else { 15.0 });
    let text = if active {
        text.color(Color32::WHITE)
    } else {
        text.color(if wide { D_SUB } else { MUTED })
    };
    let b = egui::Button::new(text)
        .fill(if active {
            ACCENT.gamma_multiply(0.35)
        } else {
            Color32::TRANSPARENT
        })
        .stroke(if active {
            Stroke::new(1.0, ACCENT)
        } else {
            Stroke::new(1.0, Color32::from_gray(60))
        })
        .corner_radius(16)
        .min_size(egui::vec2(0.0, if wide { 26.0 } else { 44.0 }));
    ui.add(b)
}

/// One artifact row: kind tag, label, path/URL, relative time. Touch height on phone.
fn lib_item_row(ui: &mut egui::Ui, it: &Item, wide: bool, now: f64) -> egui::Response {
    let h = if wide { 52.0 } else { 68.0 };
    let (r, p) = ui.allocate_painter(egui::vec2(ui.available_width(), h), Sense::click());
    let (fg, sub, fill) = if wide {
        (D_FG, D_SUB, D_CARD)
    } else {
        (Color32::WHITE, MUTED, CARD)
    };
    if r.is_pointer_button_down_on() || r.hovered() {
        p.rect_filled(
            r.rect,
            10.0,
            if wide {
                D_ACTIVE
            } else {
                Color32::from_gray(24)
            },
        );
    }
    let tag = it.kind.tag();
    let tag_col = match it.kind {
        Kind::Image => {
            if wide {
                D_PRIMARY
            } else {
                ACCENT
            }
        }
        Kind::File => Color32::from_rgb(90, 150, 190),
        Kind::Link => Color32::from_rgb(120, 170, 120),
    };
    let tag_rect = egui::Rect::from_min_size(
        egui::pos2(r.rect.left() + 8.0, r.rect.center().y - 11.0),
        egui::vec2(48.0, 22.0),
    );
    p.rect_filled(tag_rect, 6.0, fill);
    p.text(
        tag_rect.center(),
        Align2::CENTER_CENTER,
        tag,
        FontId::new(11.0, FontFamily::Proportional),
        tag_col,
    );
    let x = r.rect.left() + 66.0;
    let right_w = 72.0;
    let width = (r.rect.right() - x - right_w).max(40.0);
    let one = |text: &str, font: FontId, color: Color32, y: f32| {
        let mut job = egui::text::LayoutJob::simple(text.to_string(), font, color, width);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let g = p.layout_job(job);
        p.galley(egui::pos2(x, y), g, color);
    };
    if wide {
        one(&it.label, FontId::new(15.0, bold()), fg, r.rect.top() + 6.0);
        one(
            &it.value,
            FontId::new(12.0, FontFamily::Proportional),
            sub,
            r.rect.top() + 27.0,
        );
    } else {
        one(
            &it.label,
            FontId::new(18.0, bold()),
            fg,
            r.rect.top() + 10.0,
        );
        one(
            &it.value,
            FontId::new(14.0, FontFamily::Proportional),
            sub,
            r.rect.top() + 36.0,
        );
    }
    let ago = fmt_ago(it.ts, now);
    if !ago.is_empty() {
        p.text(
            egui::pos2(r.rect.right() - 8.0, r.rect.center().y),
            Align2::RIGHT_CENTER,
            ago,
            FontId::new(12.0, FontFamily::Proportional),
            sub,
        );
    }
    r
}

// ── preview data helpers ─────────────────────────────────────────────────────────────────────

fn file_path_of(value: &str) -> String {
    match value.strip_prefix("file://") {
        Some(r) => match r.strip_prefix('/') {
            Some(s) => format!("/{s}"),
            None => r.to_string(),
        },
        None => value.to_string(),
    }
}

/// `resolveMediaDisplaySrc`: data URLs stay; http(s) goes through the gateway proxy (works when
/// the client cannot reach the CDN); local paths through the authenticated fs bridge.
fn decode_data_url(url: &str) -> Result<Vec<u8>, String> {
    let (head, b64) = url
        .split_once(',')
        .ok_or_else(|| "not a data URL".to_string())?;
    if !head.contains(";base64") {
        return Err("data URL is not base64".into());
    }
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD
        .decode(b64.split_whitespace().collect::<String>())
        .map_err(|e| format!("base64: {e}"))
}

fn make_texture(
    ctx: &egui::Context,
    bytes: &[u8],
    name: &str,
) -> Result<egui::TextureHandle, String> {
    let img = image::load_from_memory(bytes).map_err(|e| format!("image: {e}"))?;
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
    Ok(ctx.load_texture(name.to_string(), color, egui::TextureOptions::LINEAR))
}

fn open_external(url: &str) -> bool {
    #[cfg(target_os = "android")]
    {
        android::open_url(url)
    }
    #[cfg(not(target_os = "android"))]
    {
        let mut cmd = if cfg!(target_os = "windows") {
            let mut c = std::process::Command::new("cmd");
            c.args(["/C", "start", "", url]);
            c
        } else if cfg!(target_os = "macos") {
            let mut c = std::process::Command::new("open");
            c.arg(url);
            c
        } else {
            let mut c = std::process::Command::new("xdg-open");
            c.arg(url);
            c
        };
        cmd.stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .is_ok()
    }
}

/// Android ACTION_SEND chooser (the phone's share sheet). Desktop has no share target —
/// the caller copies to the clipboard instead.
#[cfg(target_os = "android")]
fn share_text(text: &str) -> bool {
    use jni::objects::{JObject, JValue};
    let ctx = ndk_context::android_context();
    let Ok(vm) = (unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }) else {
        return false;
    };
    let Ok(mut env) = vm.attach_current_thread() else {
        return false;
    };
    let activity = unsafe { JObject::from_raw(ctx.context().cast()) };
    let run = (|| -> jni::errors::Result<()> {
        let intent_cls = env.find_class("android/content/Intent")?;
        let action = env.new_string("android.intent.action.SEND")?;
        let intent = env.new_object(
            &intent_cls,
            "(Ljava/lang/String;)V",
            &[JValue::Object(&action)],
        )?;
        let typ = env.new_string("text/plain")?;
        env.call_method(
            &intent,
            "setType",
            "(Ljava/lang/String;)Landroid/content/Intent;",
            &[JValue::Object(&typ)],
        )?;
        let key = env.new_string("android.intent.extra.TEXT")?;
        let val = env.new_string(text)?;
        env.call_method(
            &intent,
            "putExtra",
            "(Ljava/lang/String;Ljava/lang/String;)Landroid/content/Intent;",
            &[JValue::Object(&key), JValue::Object(&val)],
        )?;
        let title = env.new_string("Share via")?;
        let chooser = env.call_static_method(
            &intent_cls,
            "createChooser",
            "(Landroid/content/Intent;Ljava/lang/CharSequence;)Landroid/content/Intent;",
            &[JValue::Object(&intent), JValue::Object(&title)],
        )?;
        let chooser_obj = chooser.l()?;
        env.call_method(
            &activity,
            "startActivity",
            "(Landroid/content/Intent;)V",
            &[JValue::Object(&chooser_obj)],
        )?;
        Ok(())
    })();
    run.is_ok()
}

#[cfg(not(target_os = "android"))]
fn share_text(_text: &str) -> bool {
    false
}

#[cfg(not(target_os = "android"))]
fn downloads_dir() -> std::path::PathBuf {
    let home = home_dir().unwrap_or_else(|| std::path::PathBuf::from("."));
    let dl = home.join("Downloads");
    if dl.is_dir() {
        dl
    } else {
        home
    }
}

#[cfg(not(target_os = "android"))]
fn save_name(label: &str) -> String {
    let cleaned: String = label
        .chars()
        .filter(|c| !c.is_control() && *c != '/' && *c != '\\')
        .take(120)
        .collect();
    if cleaned.trim().is_empty() {
        "artifact".to_string()
    } else {
        cleaned
    }
}

/// Never overwrite an earlier save: `name.ext`, `name-1.ext`, ...
#[cfg(not(target_os = "android"))]
fn unique_path(path: &std::path::Path) -> std::path::PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("artifact")
        .to_string();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    let dir = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    for n in 1..1000 {
        let cand = dir.join(format!("{stem}-{n}{ext}"));
        if !cand.exists() {
            return cand;
        }
    }
    path.to_path_buf()
}

// ── HermesApp integration ────────────────────────────────────────────────────────────────────

impl HermesApp {
    /// Called each time the user navigates to this screen: index once, keep results on revisit.
    pub(crate) fn library_open(&mut self) {
        if self.library.items.is_empty()
            && !self.library.loading
            && self.library.list_rx.is_none()
            && self.library.chats_total == 0
        {
            self.lib_refresh();
        }
    }

    pub(crate) fn library_ui(&mut self, ui: &mut egui::Ui) {
        self.lib_poll();
        let wide = self.wide;
        let mut tab = self.library.tab;
        ui.horizontal(|ui| {
            if lib_tab(ui, "Artifacts", tab == Tab::Artifacts, wide).clicked() {
                tab = Tab::Artifacts;
            }
            if lib_tab(ui, "Files", tab == Tab::Files, wide).clicked() {
                tab = Tab::Files;
            }
        });
        if tab != self.library.tab {
            self.library.tab = tab;
            if tab == Tab::Files && self.path.is_empty() && self.want_dir.is_none() {
                self.want_dir = Some("~".into());
            }
        }
        if self.library.tab == Tab::Files {
            // The existing Files browser, unchanged: Library owns both entry points.
            self.files_ui(ui);
            return;
        }
        if self.header(ui, "Library") {
            return;
        }
        self.status_line(ui);
        if self.library.pv.item.is_some() {
            self.lib_preview_ui(ui);
            return;
        }
        self.lib_list_ui(ui);
    }

    fn lib_refresh(&mut self) {
        self.library.loading = true;
        self.library.error = None;
        self.library.failures = 0;
        self.library.items.clear();
        self.library.seen.clear();
        self.library.queue.clear();
        self.library.current = None;
        self.library.offset = 0;
        self.library.pages = 0;
        self.library.chats_total = 0;
        self.library.chats_done = 0;
        self.library.pv = Preview::default();
        self.library.pv_rx = None;
        self.library.note.clear();
        let path = format!("/api/profiles/sessions?limit={MAX_CHATS}&offset=0&min_messages=1&archived=exclude&order=recent&profile=all");
        let rx = self.rest("GET", path, None);
        self.library.list_rx = Some(rx);
    }

    fn lib_poll(&mut self) {
        if let Some(rx) = &self.library.list_rx {
            if let Ok(r) = rx.try_recv() {
                self.library.list_rx = None;
                match r {
                    Ok(v) => {
                        let chats = parse_sessions(&v);
                        self.library.chats_total = chats.len();
                        self.library.queue = chats.into_iter().collect();
                        if self.library.queue.is_empty() {
                            self.library.loading = false;
                        } else {
                            self.lib_next();
                        }
                    }
                    Err(e) => {
                        self.library.loading = false;
                        self.library.error = Some(e);
                    }
                }
            }
        }
        if let Some(rx) = &self.library.msg_rx {
            if let Ok(r) = rx.try_recv() {
                self.library.msg_rx = None;
                let chat = self.library.current.clone();
                match (r, chat) {
                    (Ok(v), Some(chat)) => self.lib_apply_msgs(&chat, &v),
                    (Err(_), Some(_)) => {
                        // One unreadable chat does not stop the index, as on the desktop.
                        self.library.failures += 1;
                        self.library.chats_done += 1;
                        self.library.current = None;
                        self.lib_next();
                    }
                    _ => {}
                }
            }
        }
        if let Some(rx) = &self.library.pv_rx {
            if let Ok(r) = rx.try_recv() {
                self.library.pv_rx = None;
                self.library.pv.loading = false;
                match r {
                    Ok(v) => self.lib_apply_preview(&v),
                    Err(e) => self.library.pv.err = e,
                }
            }
        }
        if self.library.pv.tex.is_none() {
            if let Some(d) = self.library.pv.data_url.take() {
                match decode_data_url(&d).and_then(|b| make_texture(&self.ctx, &b, "lib-preview")) {
                    Ok(t) => self.library.pv.tex = Some(t),
                    Err(e) => self.library.pv.err = e,
                }
            }
        }
        if let Some(rx) = &self.library.act_rx {
            if let Ok(r) = rx.try_recv() {
                self.library.act_rx = None;
                let action = self.library.action.take();
                match r {
                    Ok(_) if action.as_deref() == Some("delete") => {
                        if let Some(it) = self.library.pv.item.clone() {
                            let id = artifact_identity(&it.value);
                            self.library
                                .seen
                                .remove(&format!("{}:{}", it.session_id, id));
                            self.library.items.retain(|x| {
                                !(x.session_id == it.session_id
                                    && artifact_identity(&x.value) == id)
                            });
                            self.library.note = format!("Deleted {}", it.label);
                        }
                        self.library.pv = Preview::default();
                    }
                    Ok(_) => {}
                    Err(e) => {
                        self.library.note = format!("Failed: {e}");
                        self.library.pv.confirm_delete = false;
                    }
                }
            }
        }
        if let Some(rx) = &self.library.save_rx {
            if let Ok(r) = rx.try_recv() {
                self.library.save_rx = None;
                self.library.note = match r {
                    Ok(m) => m,
                    Err(e) => format!("Failed: {e}"),
                };
            }
        }
    }

    fn lib_next(&mut self) {
        if self.library.msg_rx.is_some() {
            return;
        }
        match self.library.queue.pop_front() {
            Some(chat) => {
                self.library.offset = 0;
                self.library.pages = 0;
                self.library.current = Some(chat.clone());
                self.lib_fetch_chat(chat);
            }
            None => {
                self.library.loading = false;
                self.library.current = None;
            }
        }
    }

    fn lib_fetch_chat(&mut self, chat: Chat) {
        let path = format!(
            "/api/sessions/{}/messages?profile={}&limit={PAGE}&offset={}&order=oldest&include_compacted=true",
            enc(&chat.id),
            enc(&chat.profile),
            self.library.offset
        );
        let rx = self.rest("GET", path, None);
        self.library.msg_rx = Some(rx);
    }

    fn lib_apply_msgs(&mut self, chat: &Chat, v: &Value) {
        let (rows, limit, has_more) = parse_messages(v);
        for it in collect_for_session(chat, &rows) {
            let key = format!("{}:{}", it.session_id, artifact_identity(&it.value));
            if self.library.seen.insert(key) {
                self.library.items.push(it);
            }
        }
        // `order=oldest` pages carry no has_more on the webapp; a full page means there may be more.
        let more = !rows.is_empty()
            && rows.len() >= limit
            && (has_more || v["pagination"]["has_more"].is_null());
        if more && self.library.pages + 1 < MAX_PAGES {
            self.library.offset += rows.len();
            self.library.pages += 1;
            self.lib_fetch_chat(chat.clone());
        } else {
            self.library.chats_done += 1;
            self.library.current = None;
            self.lib_next();
        }
    }

    fn lib_apply_preview(&mut self, v: &Value) {
        match self.library.pv.mode {
            PvMode::Image => {
                let url = v["dataUrl"]
                    .as_str()
                    .or_else(|| v["data_url"].as_str())
                    .or_else(|| v.as_str());
                match url {
                    Some(u) if !u.is_empty() => match decode_data_url(u)
                        .and_then(|b| make_texture(&self.ctx, &b, "lib-preview"))
                    {
                        Ok(t) => self.library.pv.tex = Some(t),
                        Err(e) => self.library.pv.err = e,
                    },
                    _ => {
                        let detail = text_of(&v["detail"]);
                        self.library.pv.err = if detail.is_empty() {
                            "no image data in the reply".into()
                        } else {
                            detail
                        };
                    }
                }
            }
            PvMode::Text => {
                if v["binary"].as_bool() == Some(true) {
                    self.library.pv.binary = true;
                    self.library.pv.text = None;
                } else {
                    self.library.pv.text = v["text"].as_str().map(str::to_string);
                    self.library.pv.truncated = v["truncated"].as_bool().unwrap_or(false);
                    if self.library.pv.text.is_none() {
                        let detail = text_of(&v["detail"]);
                        self.library.pv.err = if detail.is_empty() {
                            "no text in the reply".into()
                        } else {
                            detail
                        };
                    }
                }
            }
            PvMode::Link => {}
        }
    }

    fn lib_open_preview(&mut self, idx: usize) {
        let Some(item) = self.library.items.get(idx).cloned() else {
            return;
        };
        let mode = match item.kind {
            Kind::Image => PvMode::Image,
            Kind::File => PvMode::Text,
            Kind::Link => PvMode::Link,
        };
        let mut pv = Preview {
            item: Some(item.clone()),
            mode,
            loading: true,
            ..Default::default()
        };
        self.library.note.clear();
        let rx = match pv.mode {
            PvMode::Image if item.value.starts_with("data:image/") => {
                pv.data_url = Some(item.value.clone());
                pv.loading = false;
                None
            }
            PvMode::Image
                if item.value.starts_with("http://") || item.value.starts_with("https://") =>
            {
                let rx = self.rest(
                    "GET",
                    format!("/api/media/proxy?url={}", enc(&item.value)),
                    None,
                );
                Some(rx)
            }
            PvMode::Image => {
                let path = format!(
                    "/api/fs/read-data-url?path={}&profile={}&session_id={}",
                    enc(&file_path_of(&item.value)),
                    enc(&item.profile),
                    enc(&item.session_id)
                );
                let rx = self.rest("GET", path, None);
                Some(rx)
            }
            PvMode::Text => {
                let mut path = format!(
                    "/api/fs/read-text?path={}&profile={}&session_id={}",
                    enc(&file_path_of(&item.value)),
                    enc(&item.profile),
                    enc(&item.session_id)
                );
                if is_html_path(&item.value) {
                    path.push_str("&full_html=true");
                }
                let rx = self.rest("GET", path, None);
                Some(rx)
            }
            PvMode::Link => {
                pv.loading = false;
                None
            }
        };
        self.library.pv = pv;
        self.library.pv_rx = rx;
    }

    fn lib_open_target(&self, item: &Item) -> String {
        if item.value.starts_with("http://")
            || item.value.starts_with("https://")
            || item.value.starts_with("data:")
        {
            item.value.clone()
        } else if cfg!(target_os = "android") {
            // The file lives on the gateway machine; the browser can fetch it with the token
            // (the download route accepts ?token=), the same URL the official remote app builds.
            format!(
                "{}/api/files/download?path={}&token={}",
                self.settings.base_url.trim().trim_end_matches('/'),
                enc(&file_path_of(&item.value)),
                enc(self.settings.token.trim())
            )
        } else {
            item.value.clone()
        }
    }

    fn lib_open(&mut self, item: &Item) {
        let target = self.lib_open_target(item);
        if open_external(&target) {
            self.library.note = format!("Opened {}", item.label);
        } else {
            self.library.note = format!("Failed: could not open {target}");
        }
    }

    fn lib_delete(&mut self, item: &Item) {
        if !is_artifact_file_path(&item.value) {
            self.library.note = "Failed: only files on the gateway can be deleted".into();
            return;
        }
        let body = json!({"path": file_path_of(&item.value), "recursive": false});
        let (base, token, ctx) = (
            self.settings.base_url.clone(),
            self.settings.token.trim().to_string(),
            self.ctx.clone(),
        );
        let (tx, rx) = channel::<Result<Value, String>>();
        std::thread::spawn(move || {
            let _ = tx.send(rest_delete(&base, &token, "/api/files", &body));
            ctx.request_repaint();
        });
        self.library.act_rx = Some(rx);
        self.library.action = Some("delete".into());
        self.library.note = "Deleting…".into();
    }

    #[cfg(not(target_os = "android"))]
    fn lib_save(&mut self, item: &Item) {
        let item = item.clone();
        let (base, token, ctx) = (
            self.settings.base_url.clone(),
            self.settings.token.trim().to_string(),
            self.ctx.clone(),
        );
        let (tx, rx) = channel::<Result<String, String>>();
        std::thread::spawn(move || {
            let r = (|| -> Result<String, String> {
                let bytes = if item.value.starts_with("data:image/") {
                    decode_data_url(&item.value)?
                } else if item.value.starts_with("http://") || item.value.starts_with("https://") {
                    get_abs_bytes(&item.value)?
                } else {
                    let path = format!(
                        "/api/fs/download?path={}&profile={}&session_id={}",
                        enc(&file_path_of(&item.value)),
                        enc(&item.profile),
                        enc(&item.session_id)
                    );
                    get_bytes(&base, &token, &path)?
                };
                let dir = downloads_dir();
                std::fs::create_dir_all(&dir)
                    .map_err(|e| format!("create {}: {e}", dir.display()))?;
                let path = unique_path(&dir.join(save_name(&item.label)));
                std::fs::write(&path, &bytes)
                    .map_err(|e| format!("write {}: {e}", path.display()))?;
                Ok(format!("Saved to {}", path.display()))
            })();
            let _ = tx.send(r);
            ctx.request_repaint();
        });
        self.library.save_rx = Some(rx);
        self.library.note = "Saving…".into();
    }

    #[cfg(target_os = "android")]
    fn lib_save(&mut self, item: &Item) {
        // The phone cannot write the user's Downloads folder: hand the authenticated gateway
        // download URL to the system browser, which downloads it.
        let target = if item.value.starts_with("http://")
            || item.value.starts_with("https://")
            || item.value.starts_with("data:")
        {
            item.value.clone()
        } else {
            format!(
                "{}/api/files/download?path={}&token={}",
                self.settings.base_url.trim().trim_end_matches('/'),
                enc(&file_path_of(&item.value)),
                enc(self.settings.token.trim())
            )
        };
        if open_external(&target) {
            self.library.note = "Download opened in the browser.".into();
        } else {
            self.library.note = "Failed: no browser to download with".into();
        }
    }

    fn lib_list_ui(&mut self, ui: &mut egui::Ui) {
        let wide = self.wide;
        let loading = self.library.loading;
        let mut refresh = false;
        ui.horizontal(|ui| {
            if lib_btn(ui, if loading { "Refreshing…" } else { "Refresh" }, wide).clicked()
                && !loading
            {
                refresh = true;
            }
            if loading {
                ui.add(egui::Spinner::new());
                let (done, total) = (self.library.chats_done, self.library.chats_total);
                let msg = if total == 0 {
                    "Indexing recent session artifacts…".to_string()
                } else {
                    format!("Indexing recent session artifacts — {done} of {total} chats")
                };
                ui.label(
                    RichText::new(msg)
                        .color(MUTED)
                        .size(if wide { 14.0 } else { 15.0 }),
                );
            }
        });
        if refresh {
            self.lib_refresh();
            return;
        }
        ui.add(
            egui::TextEdit::singleline(&mut self.library.query)
                .hint_text("Search artifacts...")
                .desired_width(f32::INFINITY),
        );

        let (mut all_n, mut img_n, mut file_n, mut link_n) = (0, 0, 0, 0);
        for it in &self.library.items {
            all_n += 1;
            match it.kind {
                Kind::Image => img_n += 1,
                Kind::File => file_n += 1,
                Kind::Link => link_n += 1,
            }
        }
        let mut filter = self.library.filter;
        ui.horizontal_wrapped(|ui| {
            if lib_chip(ui, &format!("All ({all_n})"), filter == Filter::All, wide).clicked() {
                filter = Filter::All;
            }
            if lib_chip(
                ui,
                &format!("Images ({img_n})"),
                filter == Filter::Image,
                wide,
            )
            .clicked()
            {
                filter = Filter::Image;
            }
            if lib_chip(
                ui,
                &format!("Files ({file_n})"),
                filter == Filter::File,
                wide,
            )
            .clicked()
            {
                filter = Filter::File;
            }
            if lib_chip(
                ui,
                &format!("Links ({link_n})"),
                filter == Filter::Link,
                wide,
            )
            .clicked()
            {
                filter = Filter::Link;
            }
        });
        self.library.filter = filter;

        let sub = if wide { D_SUB } else { MUTED };
        ui.label(
            RichText::new(format!("{all_n} items"))
                .color(sub)
                .size(13.0),
        );
        if self.library.failures > 0 {
            ui.label(
                RichText::new(format!(
                    "Skipped {} chats that could not be read.",
                    self.library.failures
                ))
                .color(sub)
                .size(13.0),
            );
        }
        if !self.library.note.is_empty() {
            ui.label(RichText::new(&self.library.note).color(sub).size(14.0));
        }

        if let Some(e) = self.library.error.clone() {
            ui.label(RichText::new(format!("Failed: {e}")).color(RED).size(15.0));
            if lib_btn(ui, "Try again", wide).clicked() {
                self.lib_refresh();
            }
            return;
        }

        let q = self.library.query.trim().to_lowercase();
        if self.library.items.is_empty() {
            if loading {
                ui.add(egui::Label::new(
                    RichText::new("Loading the library…").color(sub).size(15.0),
                ));
            } else if !q.is_empty() {
                ui.label(
                    RichText::new("No matches")
                        .font(FontId::new(20.0, bold()))
                        .color(if wide { D_HEAD } else { Color32::WHITE }),
                );
                ui.label(
                    RichText::new(format!("Nothing here matches “{q}”."))
                        .color(sub)
                        .size(15.0),
                );
                if lib_btn(ui, "Clear search", wide).clicked() {
                    self.library.query.clear();
                }
            } else {
                ui.label(
                    RichText::new("No artifacts found")
                        .font(FontId::new(20.0, bold()))
                        .color(if wide { D_HEAD } else { Color32::WHITE }),
                );
                ui.label(RichText::new("Generated images and file outputs will appear here as sessions produce them.").color(sub).size(15.0));
                if self.library.chats_total > 0 {
                    ui.label(
                        RichText::new(format!(
                            "Checked {} recent chats.",
                            self.library.chats_total
                        ))
                        .color(sub)
                        .size(13.0),
                    );
                }
            }
            return;
        }

        // Agent (profile) -> chat groups, newest artifact first inside each chat.
        let f = self.library.filter;
        let mut idx: Vec<usize> = (0..self.library.items.len())
            .filter(|&i| {
                let it = &self.library.items[i];
                if !f.matches(it.kind) {
                    return false;
                }
                q.is_empty()
                    || it.label.to_lowercase().contains(&q)
                    || it.value.to_lowercase().contains(&q)
                    || it.session_title.to_lowercase().contains(&q)
            })
            .collect();
        idx.sort_by(|&a, &b| {
            self.library.items[b]
                .ts
                .partial_cmp(&self.library.items[a].ts)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let total_n = idx.len();

        let mut groups: Vec<ChatGroup> = Vec::new();
        for i in idx {
            let it = &self.library.items[i];
            let profile = if it.profile.is_empty() {
                "default".to_string()
            } else {
                it.profile.clone()
            };
            let g = match groups.iter_mut().find(|(name, _)| *name == profile) {
                Some(g) => g,
                None => {
                    groups.push((profile, Vec::new()));
                    groups.last_mut().expect("just pushed")
                }
            };
            match g.1.iter_mut().find(|(sid, _, _)| *sid == it.session_id) {
                Some(c) => c.2.push(i),
                None => {
                    g.1.push((it.session_id.clone(), it.session_title.clone(), vec![i]))
                }
            }
        }

        if total_n == 0 {
            ui.label(
                RichText::new("No matches")
                    .font(FontId::new(20.0, bold()))
                    .color(if wide { D_HEAD } else { Color32::WHITE }),
            );
            ui.label(
                RichText::new(format!("Nothing here matches “{q}”."))
                    .color(sub)
                    .size(15.0),
            );
            if lib_btn(ui, "Clear search", wide).clicked() {
                self.library.query.clear();
            }
            return;
        }

        let now = unix_now();
        let mut open: Option<usize> = None;
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                for (profile, chats) in &groups {
                    let agent_n: usize = chats.iter().map(|(_, _, v)| v.len()).sum();
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!(
                            "{profile} · {agent_n} items · {} chats",
                            chats.len()
                        ))
                        .font(FontId::new(if wide { 15.0 } else { 17.0 }, bold()))
                        .color(if wide { D_HEAD } else { Color32::WHITE }),
                    );
                    for (_, title, rows) in chats {
                        let newest = rows
                            .iter()
                            .map(|&i| self.library.items[i].ts)
                            .fold(0.0f64, f64::max);
                        let ago = fmt_ago(newest, now);
                        ui.horizontal(|ui| {
                            let tw = (ui.available_width() - 110.0).max(60.0);
                            let mut job = egui::text::LayoutJob::simple(
                                title.clone(),
                                FontId::new(if wide { 14.0 } else { 16.0 }, bold()),
                                sub,
                                tw,
                            );
                            job.wrap.max_rows = 1;
                            job.wrap.break_anywhere = true;
                            ui.add(egui::Label::new(job));
                            if !ago.is_empty() {
                                ui.label(RichText::new(ago).color(sub).size(12.0));
                            }
                        });
                        for &i in rows {
                            let it = &self.library.items[i];
                            if lib_item_row(ui, it, wide, now).clicked() {
                                open = Some(i);
                            }
                        }
                    }
                }
            });
        if let Some(i) = open {
            self.lib_open_preview(i);
        }
    }

    fn lib_preview_ui(&mut self, ui: &mut egui::Ui) {
        let wide = self.wide;
        let Some(item) = self.library.pv.item.clone() else {
            return;
        };
        let sub = if wide { D_SUB } else { MUTED };
        let mut close = false;
        let mut act: Option<&'static str> = None;
        ui.horizontal_wrapped(|ui| {
            if lib_btn(ui, "Close", wide).clicked() {
                close = true;
            }
            ui.label(
                RichText::new(format!("{} · {}", item.kind.tag(), item.label))
                    .font(FontId::new(if wide { 18.0 } else { 20.0 }, bold()))
                    .color(if wide { D_HEAD } else { Color32::WHITE }),
            );
        });
        let profile = if item.profile.is_empty() {
            "default"
        } else {
            &item.profile
        };
        ui.label(
            RichText::new(format!("Chat: {} · Agent: {profile}", item.session_title))
                .color(sub)
                .size(if wide { 13.0 } else { 14.0 }),
        );
        if item.ts > 0.0 {
            ui.label(
                RichText::new(format!("Created: {}", fmt_time(item.ts)))
                    .color(sub)
                    .size(if wide { 13.0 } else { 14.0 }),
            );
        }
        ui.add(
            egui::Label::new(
                RichText::new(&item.value)
                    .monospace()
                    .color(sub)
                    .size(if wide { 12.0 } else { 14.0 }),
            )
            .wrap()
            .selectable(true),
        );
        ui.horizontal_wrapped(|ui| {
            if !item.value.starts_with("data:") && lib_btn(ui, "Open", wide).clicked() {
                act = Some("open");
            }
            if lib_btn(
                ui,
                if item.kind == Kind::Link {
                    "Copy URL"
                } else {
                    "Copy path"
                },
                wide,
            )
            .clicked()
            {
                act = Some("copy");
            }
            if !item.value.starts_with("data:") && lib_btn(ui, "Save", wide).clicked() {
                act = Some("save");
            }
            if !item.value.starts_with("data:") && lib_btn(ui, "Share", wide).clicked() {
                act = Some("share");
            }
            if item.kind == Kind::File {
                let label = if self.library.pv.confirm_delete {
                    "Confirm delete"
                } else {
                    "Delete"
                };
                if lib_btn(ui, label, wide).clicked() {
                    act = Some("delete");
                }
            }
        });
        if self.library.pv.confirm_delete {
            ui.label(
                RichText::new("Delete removes this file from the gateway machine. Press Confirm delete to remove it.")
                    .color(WARN)
                    .size(13.0),
            );
        }
        if !self.library.note.is_empty() {
            ui.label(RichText::new(&self.library.note).color(sub).size(14.0));
        }
        if close {
            self.library.pv = Preview::default();
            self.library.pv_rx = None;
            return;
        }
        match act {
            Some("open") => self.lib_open(&item),
            Some("copy") => {
                self.ctx.copy_text(item.value.clone());
                self.library.note = if item.kind == Kind::Link {
                    "Copied URL.".into()
                } else {
                    "Copied path.".into()
                };
            }
            Some("save") => self.lib_save(&item),
            Some("share") => {
                if share_text(&item.value) {
                    self.library.note = "Shared.".into();
                } else if cfg!(target_os = "android") {
                    self.library.note = "Failed: no share target".into();
                } else {
                    self.ctx.copy_text(item.value.clone());
                    self.library.note = "Copied to clipboard.".into();
                }
            }
            Some("delete") => {
                if self.library.pv.confirm_delete {
                    self.lib_delete(&item);
                } else {
                    self.library.pv.confirm_delete = true;
                }
            }
            _ => {}
        }

        match self.library.pv.mode {
            PvMode::Image => {
                if self.library.pv.loading {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new());
                        ui.label(RichText::new("Loading preview…").color(sub).size(15.0));
                    });
                } else if !self.library.pv.err.is_empty() {
                    ui.label(
                        RichText::new(format!("Image unavailable: {}", self.library.pv.err))
                            .color(RED)
                            .size(15.0),
                    );
                } else if let Some(tex) = self.library.pv.tex.clone() {
                    ui.horizontal_wrapped(|ui| {
                        if lib_btn(ui, "−", wide).clicked() {
                            self.library.pv.zoom = (self.library.pv.zoom * 0.8).max(0.1);
                        }
                        if lib_btn(ui, "+", wide).clicked() {
                            self.library.pv.zoom = (self.library.pv.zoom * 1.25).min(8.0);
                        }
                        if lib_btn(ui, "Fit", wide).clicked() {
                            self.library.pv.zoom = 1.0;
                        }
                        ui.label(
                            RichText::new(format!("{:.0}%", self.library.pv.zoom * 100.0))
                                .color(sub)
                                .size(13.0),
                        );
                    });
                    let zoom = self.library.pv.zoom;
                    egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
                        let avail = ui.available_size();
                        let sz = tex.resolution_vec2();
                        let fit = (avail.x / sz.x.max(1.0))
                            .min(avail.y / sz.y.max(1.0))
                            .min(1.0);
                        let scale = (fit * zoom).max(0.05);
                        let draw = egui::vec2((sz.x * scale).max(1.0), (sz.y * scale).max(1.0));
                        ui.add(
                            egui::Image::new(egui::load::SizedTexture::new(tex.id(), draw))
                                .fit_to_exact_size(draw),
                        );
                    });
                } else {
                    ui.label(RichText::new("No image data.").color(sub).size(15.0));
                }
            }
            PvMode::Text => {
                if self.library.pv.loading {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new());
                        ui.label(RichText::new("Loading preview…").color(sub).size(15.0));
                    });
                } else if self.library.pv.err.is_empty() && self.library.pv.binary {
                    ui.label(
                        RichText::new("Binary file — no text preview. Use Open or Save.")
                            .color(sub)
                            .size(15.0),
                    );
                } else if !self.library.pv.err.is_empty() && self.library.pv.text.is_none() {
                    ui.label(
                        RichText::new(format!("Failed: {}", self.library.pv.err))
                            .color(RED)
                            .size(15.0),
                    );
                } else if let Some(text) = self.library.pv.text.clone() {
                    if is_html_path(&item.value) {
                        ui.label(
                            RichText::new("HTML source. Open it to see the rendered page.")
                                .color(sub)
                                .size(13.0),
                        );
                    }
                    if self.library.pv.truncated {
                        ui.label(
                            RichText::new("Preview truncated by the gateway; the file is larger.")
                                .color(sub)
                                .size(13.0),
                        );
                    }
                    egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(text).monospace().size(13.0))
                                .wrap()
                                .selectable(true),
                        );
                    });
                } else {
                    ui.label(RichText::new("No preview.").color(sub).size(15.0));
                }
            }
            PvMode::Link => {
                ui.label(
                    RichText::new("Link artifact. Use Open to view it in the browser.")
                        .color(sub)
                        .size(15.0),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat() -> Chat {
        Chat {
            id: "s1".into(),
            title: "Test chat".into(),
            profile: "default".into(),
            last_active: 1_700_000_000.0,
        }
    }

    fn values(items: &[Item]) -> Vec<String> {
        items.iter().map(|i| i.value.clone()).collect()
    }

    #[test]
    fn assistant_text_finds_media_images_links_and_paths() {
        let msg = json!({
            "role": "assistant",
            "content": "Saved the chart to /tmp/chart.png\nMEDIA:/tmp/report.pdf\n![pic](https://cdn.test/a.jpg)\nSee https://example.com/x.pdf and [guide](https://example.com/guide)",
            "timestamp": 1_700_000_100
        });
        let items = collect_for_session(&chat(), &[msg]);
        let v = values(&items);
        assert!(v.contains(&"/tmp/chart.png".to_string()), "{v:?}");
        assert!(v.contains(&"/tmp/report.pdf".to_string()), "{v:?}");
        assert!(v.contains(&"https://cdn.test/a.jpg".to_string()), "{v:?}");
        assert!(
            v.contains(&"https://example.com/x.pdf".to_string()),
            "{v:?}"
        );
        assert!(
            v.contains(&"https://example.com/guide".to_string()),
            "{v:?}"
        );
        let chart = items.iter().find(|i| i.value == "/tmp/chart.png").unwrap();
        assert_eq!(chart.kind, Kind::Image);
        assert_eq!(chart.label, "chart.png");
        assert_eq!(chart.session_title, "Test chat");
        assert_eq!(chart.ts, 1_700_000_100.0);
        let pic = items
            .iter()
            .find(|i| i.value == "https://cdn.test/a.jpg")
            .unwrap();
        assert_eq!(pic.kind, Kind::Image);
        assert_eq!(pic.label, "a.jpg");
        let guide = items
            .iter()
            .find(|i| i.value == "https://example.com/guide")
            .unwrap();
        assert_eq!(guide.kind, Kind::Link);
    }

    #[test]
    fn bare_path_without_creation_cue_is_not_an_artifact() {
        let msg = json!({"role": "assistant", "content": "I read /tmp/notes.txt and /home/a/spec.md for context."});
        let items = collect_for_session(&chat(), &[msg]);
        assert!(values(&items).is_empty(), "{:?}", values(&items));
    }

    #[test]
    fn media_tag_with_quotes_and_spaces() {
        let msg = json!({"role": "assistant", "content": "Done.\nMEDIA:'/tmp/my report final.pdf'\nMEDIA:\"/home/a/b c.png\"."});
        let items = collect_for_session(&chat(), &[msg]);
        let v = values(&items);
        assert!(v.contains(&"/tmp/my report final.pdf".to_string()), "{v:?}");
        assert!(v.contains(&"/home/a/b c.png".to_string()), "{v:?}");
    }

    #[test]
    fn media_tag_trailing_punctuation_and_degenerate_dropped() {
        let msg = json!({"role": "assistant", "content": "open MEDIA:/tmp/a.pdf. and MEDIA:..."});
        let items = collect_for_session(&chat(), &[msg]);
        assert_eq!(values(&items), vec!["/tmp/a.pdf".to_string()]);
    }

    #[test]
    fn pip_downloads_are_not_artifacts() {
        let msg = json!({"role": "assistant", "content": "Downloading https://files.pythonhosted.org/packages/ab/cd/pkg-1.0-py3-none-any.whl and /home/u/.cache/pip/http/saved.bin"});
        let items = collect_for_session(&chat(), &[msg]);
        assert!(values(&items).is_empty(), "{:?}", values(&items));
    }

    #[test]
    fn tool_payload_artifact_keys() {
        let msg = json!({
            "role": "tool",
            "tool_name": "image_generate",
            "content": "{\"artifact_file\": \"/tmp/gen.png\", \"prompt\": \"a cat\"}"
        });
        let items = collect_for_session(&chat(), &[msg]);
        assert_eq!(values(&items), vec!["/tmp/gen.png".to_string()]);
        assert_eq!(items[0].kind, Kind::Image);
    }

    #[test]
    fn terminal_output_path_needs_creation_cue() {
        let written = json!({"role": "tool", "tool_name": "terminal", "content": "{\"output\": \"wrote /tmp/out.txt\"}"});
        let items = collect_for_session(&chat(), &[written]);
        assert_eq!(values(&items), vec!["/tmp/out.txt".to_string()]);

        let read = json!({"role": "tool", "tool_name": "terminal", "content": "{\"output\": \"cat /etc/hosts.txt\"}"});
        let none = collect_for_session(&chat(), &[read]);
        assert!(none.is_empty(), "{:?}", values(&none));
    }

    #[test]
    fn terminal_path_field_is_its_own_report() {
        let msg = json!({"role": "tool", "tool_name": "terminal", "content": "{\"path\": \"/tmp/plot.svg\"}"});
        let items = collect_for_session(&chat(), &[msg]);
        assert_eq!(values(&items), vec!["/tmp/plot.svg".to_string()]);
    }

    #[test]
    fn untrusted_wrapper_payload_is_parsed() {
        let wrapped = "<untrusted_tool_result source=\"tool\">\nnoise\n\n{\"saved_to\": \"/tmp/wrapped.html\"}\n</untrusted_tool_result>";
        let msg = json!({"role": "tool", "tool_name": "browser_export", "content": wrapped});
        let items = collect_for_session(&chat(), &[msg]);
        assert_eq!(values(&items), vec!["/tmp/wrapped.html".to_string()]);
    }

    #[test]
    fn browser_vision_screenshot_path() {
        let msg = json!({"role": "tool", "tool_name": "browser_vision", "content": "Screenshot path: /tmp/shot.png\nfile size 12kb"});
        let items = collect_for_session(&chat(), &[msg]);
        assert_eq!(values(&items), vec!["/tmp/shot.png".to_string()]);
    }

    #[test]
    fn media_href_is_decoded_and_deduplicated() {
        let msg = json!({
            "role": "assistant",
            "content": "[a](#media:%2Ftmp%2Fout.png) and /tmp/out.png and [b](#media:/tmp/./out.png)\nwrote /tmp/out.png"
        });
        let items = collect_for_session(&chat(), &[msg]);
        assert_eq!(values(&items), vec!["/tmp/out.png".to_string()]);
    }

    #[test]
    fn kinds_labels_and_identity() {
        assert_eq!(artifact_kind("/a/b/pic.PNG"), Kind::Image);
        assert_eq!(artifact_kind("/a/b/report.pdf"), Kind::File);
        assert_eq!(artifact_kind("https://example.com/pdf"), Kind::Link);
        assert_eq!(artifact_label("/a/b/report.pdf"), "report.pdf");
        assert_eq!(
            artifact_label("https://example.com/docs/guide?v=1"),
            "guide"
        );
        assert_eq!(artifact_identity("/a/b/../c/./d.png"), "/a/c/d.png");
        assert_eq!(artifact_identity("file:///home/u/x.png"), "/home/u/x.png");
        assert_eq!(
            artifact_identity("https://example.com/x"),
            "https://example.com/x"
        );
    }

    #[test]
    fn parse_sessions_falls_back_to_preview_then_untitled() {
        let v = json!({"sessions": [
            {"id": "a", "title": "  ", "preview": "first message", "profile": "work", "last_active": 1700000100.0},
            {"id": "b", "title": "Named", "profile": "", "started_at": 1700000000.0},
            {"id": "", "title": "gone"}
        ]});
        let chats = parse_sessions(&v);
        assert_eq!(chats.len(), 2);
        assert_eq!(chats[0].title, "first message");
        assert_eq!(chats[0].profile, "work");
        assert_eq!(chats[1].title, "Named");
        assert_eq!(chats[1].profile, "default");
        assert_eq!(chats[1].last_active, 1700000000.0);
    }

    #[test]
    fn parse_messages_accepts_both_shapes() {
        let web = json!({"messages": [{"role": "assistant", "content": "x"}], "pagination": {"limit": 100, "returned": 1}});
        let (rows, limit, has_more) = parse_messages(&web);
        assert_eq!(rows.len(), 1);
        assert_eq!(limit, 100);
        assert!(!has_more);
        let api =
            json!({"data": [{"role": "user"}], "pagination": {"limit": 50, "has_more": true}});
        let (rows, limit, has_more) = parse_messages(&api);
        assert_eq!(rows.len(), 1);
        assert_eq!(limit, 50);
        assert!(has_more);
    }

    #[test]
    fn data_url_and_time_formatting() {
        let bytes = decode_data_url("data:image/png;base64,aGVsbG8=").unwrap();
        assert_eq!(bytes, b"hello");
        assert!(decode_data_url("not a url").is_err());
        assert_eq!(fmt_time(0.0), "1970-01-01 00:00 UTC");
        // 2026-12-18 00:00:00 UTC
        assert_eq!(fmt_time(1_797_552_000.0), "2026-12-18 00:00 UTC");
        assert_eq!(fmt_ago(1_000.0, 1_010.0), "just now");
        assert_eq!(fmt_ago(1_000.0, 1_000.0 + 7200.0), "2h ago");
    }

    #[test]
    fn html_and_extension_checks() {
        assert!(is_html_path("/tmp/page.HTML?v=1"));
        assert!(!is_html_path("/tmp/page.pdf"));
        assert!(is_artifact_file_path("~/x.txt"));
        assert!(is_artifact_file_path("C:\\Users\\a\\x.png"));
        assert!(!is_artifact_file_path("relative/x.png"));
    }

    #[test]
    fn audio_and_video_media_previews_are_files() {
        let msg =
            json!({"role": "assistant", "content": "Saved to /tmp/voice.ogg\nMEDIA:/tmp/clip.mp4"});
        let items = collect_for_session(&chat(), &[msg]);
        let v = values(&items);
        assert!(
            v.contains(&"/tmp/voice.ogg".to_string()) || v.contains(&"/tmp/clip.mp4".to_string()),
            "{v:?}"
        );
        assert!(items.iter().all(|i| i.kind != Kind::Image));
    }
}
