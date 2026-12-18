//! Council screen: ask the same question to every free-tier LLM provider you have a key for,
//! show each model's own answer and a synthesis. WORKER-OWNED FILE (see WORKERS.md).
//!
//! Ported from ~/Projects/free-council-rs (bin-only crate, ureq 2, reads ~/.hermes/.env, so it cannot be a
//! path dependency): the provider catalog (catalog.rs), seat readiness (seats.rs::resolve), the
//! OpenAI-compatible request/answer extraction and model fallback (council.rs::ask_once/ask/retryable),
//! the deterministic synthesis (council.rs::synthesis), non-overwriting receipts (council.rs::save_receipt),
//! the OpenRouter free-model filter (model.rs::parse_free_models) and UTC dates (date.rs).
//! Not ported: `sync` (needs the hermes CLI), the until-done multi-round loop, the daily today.md.
//! Keys are pasted here and kept in the OS keychain (0600 file fallback; see `secrets.rs`).
//! They are never logged, never put in receipts, and scrubbed from every error text before it
//! is shown or saved.
use super::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Token cap per seat answer (free-council-rs: MAX_TOKENS).
const MAX_TOKENS: u32 = 400;
/// Free model ids one seat may try before giving up.
const MAX_ATTEMPTS: usize = 3;
const MAX_ANSWER_CHARS: usize = 8_000;
const SEAT_TIMEOUT_SECS: u64 = 60;
const CHAIR_ANSWER_CAP: usize = 4_000;
const CHAIR_TOTAL_CAP: usize = 12_000;
const OPENROUTER_MODELS_URL: &str = "https://openrouter.ai/api/v1/models";
const REFRESH_AFTER_SECS: u64 = 24 * 3600;

// ── catalog (from free-council-rs catalog.rs, verified there on 2026-12-18) ───────────────────
struct Def {
    id: &'static str,
    name: &'static str,
    keys_url: &'static str,
    base_url: &'static str,
    env_var: &'static str,
    extra_env: &'static str,
    needs_key: bool,
    notes: &'static str,
    models: &'static [&'static str],
}

const DEFS: &[Def] = &[
    Def { id: "openrouter", name: "OpenRouter", keys_url: "https://openrouter.ai/settings/keys", base_url: "https://openrouter.ai/api/v1", env_var: "OPENROUTER_API_KEY", extra_env: "", needs_key: true,
        notes: "Free models carry the ':free' suffix. 20 requests/min; 50/day under $10 in credits, 1000/day with $10+. The model list below is fetched live.", models: &[] },
    Def { id: "google-ai-studio", name: "Google AI Studio (Gemini API)", keys_url: "https://aistudio.google.com/apikey", base_url: "https://generativelanguage.googleapis.com/v1beta/openai/", env_var: "GOOGLE_API_KEY", extra_env: "", needs_key: true,
        notes: "Free tier key from AI Studio; per-model rate limits; free-tier prompts may be used to improve Google products. A key with depleted prepayment credits returns HTTP 402.",
        models: &["gemini-4-hydrogen", "gemini-3.8-flash", "gemini-3.6-flash", "gemini-3.5-flash-lite", "gemma-4-31b-it", "gemma-4-26b-a4b-it"] },
    Def { id: "groq", name: "Groq", keys_url: "https://console.groq.com/keys", base_url: "https://api.groq.com/openai/v1", env_var: "GROQ_API_KEY", extra_env: "", needs_key: true,
        notes: "Free tier: 10 requests/min, 100 requests/day.", models: &["openai/gpt-oss-120b", "openai/gpt-oss-20b", "qwen/qwen3.8-27b"] },
    Def { id: "nvidia-nim", name: "NVIDIA NIM (build.nvidia.com)", keys_url: "https://build.nvidia.com/settings/api-keys", base_url: "https://integrate.api.nvidia.com/v1", env_var: "NVIDIA_API_KEY", extra_env: "", needs_key: true,
        notes: "Free prototyping; about 40 requests/min reported; no card.",
        models: &["moonshotai/kimi-k3.1-pro", "nvidia/nemotron-3-ultra-550b-a55b", "qwen/qwen4-35b-a3b", "z-ai/glm-5.3-flash"] },
    Def { id: "cloudflare-workers-ai", name: "Cloudflare Workers AI", keys_url: "https://dash.cloudflare.com/profile/api-tokens", base_url: "https://api.cloudflare.com/client/v4/accounts/{account_id}/ai/v1", env_var: "CLOUDFLARE_API_TOKEN", extra_env: "CLOUDFLARE_ACCOUNT_ID", needs_key: true,
        notes: "Free plan: 10,000 Neurons/day. Needs the account id as well as an API token with Workers AI access.", models: &["@cf/openai/gpt-oss-120b", "@cf/qwen/qwen3.8-27b"] },
    Def { id: "sambanova", name: "SambaNova Cloud", keys_url: "https://cloud.sambanova.ai/apis", base_url: "https://api.sambanova.ai/v1", env_var: "SAMBANOVA_API_KEY", extra_env: "", needs_key: true,
        notes: "Free tier: 20 requests/min, 20 requests/day.", models: &["gpt-oss-120b", "gemma-4-31B-it"] },
    Def { id: "zai", name: "Z.ai (GLM)", keys_url: "https://z.ai/manage-apikey/apikey-list", base_url: "https://api.z.ai/api/paas/v4", env_var: "GLM_API_KEY", extra_env: "", needs_key: true,
        notes: "Free GLM flash models; rate limited.", models: &["glm-4.7-flash", "glm-4.5-flash", "glm-4.6v-flash"] },
    Def { id: "requesty", name: "Requesty Router", keys_url: "https://app.requesty.ai/", base_url: "https://router.requesty.ai/v1", env_var: "REQUESTY_API_KEY", extra_env: "", needs_key: true,
        notes: "Free tier: 200 requests/day. Keys are in the dashboard.", models: &["google/gemma-4-31b-it", "nvidia/nemotron-3-ultra-550b-a55b"] },
    Def { id: "vercel-ai-gateway", name: "Vercel AI Gateway", keys_url: "https://vercel.com/dashboard/ai-gateway", base_url: "https://ai-gateway.vercel.sh/v1", env_var: "AI_GATEWAY_API_KEY", extra_env: "", needs_key: true,
        notes: "$5/month credit on the free plan, card required. Add the id of a $0 model from the dashboard.", models: &[] },
    Def { id: "ovhcloud-ai-endpoints", name: "OVHcloud AI Endpoints (keyless)", keys_url: "https://www.ovhcloud.com/en/public-cloud/ai-endpoints/", base_url: "https://oai.endpoints.kepler.ai.cloud.ovh.net/v1", env_var: "OVHCLOUD_API_KEY", extra_env: "", needs_key: false,
        notes: "Public keyless endpoint, about 2 requests/min. No account or key needed.",
        models: &["DeepSeek-V4.1-Flash-1017", "Qwen3.5-397B-A17B", "Qwen3.8-27B", "gpt-oss-120b", "Meta-Llama-3_3-70B-Instruct", "Qwen3.6-27B", "gemma-4-26b-a4b", "Qwen3.5-9B", "gpt-oss-20b"] },
    Def { id: "cohere", name: "Cohere", keys_url: "https://dashboard.cohere.com/api-keys", base_url: "https://api.cohere.ai/compatibility/v1", env_var: "COHERE_API_KEY", extra_env: "", needs_key: true,
        notes: "Trial key: 1,000 calls/month, 20 requests/min. Add a model id from GET /v1/models.", models: &[] },
    Def { id: "scaleway", name: "Scaleway Generative APIs", keys_url: "https://console.scaleway.com/iam/api-keys", base_url: "https://api.scaleway.ai/v1", env_var: "SCALEWAY_API_KEY", extra_env: "", needs_key: true,
        notes: "One-time 1M free tokens on signup, not recurring. Add a model id from the console.", models: &[] },
    Def { id: "cerebras", name: "Cerebras", keys_url: "https://cloud.cerebras.ai/", base_url: "https://api.cerebras.ai/v1", env_var: "CEREBRAS_API_KEY", extra_env: "", needs_key: true,
        notes: "One-time $5 trial credit, not recurring. Add a model id from the console.", models: &[] },
];

// ── storage ───────────────────────────────────────────────────────────────────────────────────
/// App-private folder. Android: the package's private files dir (package from Cargo.toml). Desktop: XDG data dir.
/// Deliberately not ~/.hermes, so this screen never touches the real agent config.
fn data_dir() -> PathBuf {
    #[cfg(target_os = "android")]
    {
        // The package's private files dir from the platform (JNI getFilesDir); fallback to the
        // conventional path if the context is not ready yet.
        fn files_dir() -> Option<PathBuf> {
            use jni::objects::{JObject, JString};
            let ctx = ndk_context::android_context();
            let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }.ok()?;
            let mut env = vm.attach_current_thread().ok()?;
            let activity = unsafe { JObject::from_raw(ctx.context().cast()) };
            let dir = env
                .call_method(&activity, "getFilesDir", "()Ljava/io/File;", &[])
                .ok()?
                .l()
                .ok()?;
            if dir.is_null() {
                return None;
            }
            let s = env
                .call_method(&dir, "getAbsolutePath", "()Ljava/lang/String;", &[])
                .ok()?
                .l()
                .ok()?;
            let js = JString::from(s);
            let out: String = env.get_string(&js).ok()?.into();
            Some(PathBuf::from(out).join("council"))
        }
        files_dir().unwrap_or_else(|| PathBuf::from("/data/data/ai.hermes.mobile/files/council"))
    }
    #[cfg(not(target_os = "android"))]
    {
        let base = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| home_dir().map(|h| h.join(".local/share")))
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("hermes-mobile").join("council")
    }
}

fn receipts_dir() -> PathBuf {
    data_dir().join("receipts")
}

/// Write via temp file + rename; secrets files get mode 0600.
fn write_private(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    // Drop any stale temp file first so the 0600 mode is applied to a fresh file.
    let _ = std::fs::remove_file(&tmp);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all().ok();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600)).ok();
    }
    std::fs::rename(&tmp, path)
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Prefs {
    /// Provider id -> model id the user picked (tried first).
    chosen: BTreeMap<String, String>,
    /// Provider id -> model id typed by hand, for providers with no listed free model.
    custom_model: BTreeMap<String, String>,
    /// Provider ids the user switched off for council runs.
    off: BTreeSet<String>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct FreeModel {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    context_length: u64,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct ModelCache {
    fetched_unix: u64,
    models: Vec<FreeModel>,
}

fn load_json<T: for<'a> Deserialize<'a> + Default>(name: &str) -> T {
    std::fs::read_to_string(data_dir().join(name))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Loads council keys from the secure store. A legacy plaintext `keys.json` is migrated into
/// the store on startup and then removed. Store values win over the legacy file.
fn load_keys(store: &secrets::Store, legacy_path: &std::path::Path) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = std::fs::read_to_string(legacy_path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    if !out.is_empty() {
        let mut all_moved = true;
        for (name, value) in &out {
            let v = value.trim();
            if v.is_empty() {
                continue;
            }
            if store.set(&secrets::council_account(name), v).is_err() {
                all_moved = false;
            }
        }
        if all_moved {
            let _ = std::fs::remove_file(legacy_path);
        }
    }
    for d in DEFS {
        for var in [d.env_var, d.extra_env] {
            if var.is_empty() {
                continue;
            }
            if let Some(v) = store
                .get(&secrets::council_account(var))
                .filter(|v| !v.trim().is_empty())
            {
                out.insert(var.to_string(), v);
            }
        }
    }
    out
}

/// Saves provider keys and extra values (account ids) to the secure store, deletes cleared
/// entries, and removes any legacy plaintext `keys.json`.
fn save_keys(
    store: &secrets::Store,
    keys: &BTreeMap<String, String>,
    legacy_path: &std::path::Path,
) -> Result<(), String> {
    let mut first_err: Option<String> = None;
    for d in DEFS {
        for var in [d.env_var, d.extra_env] {
            if var.is_empty() {
                continue;
            }
            let account = secrets::council_account(var);
            let val = keys.get(var).map(|v| v.trim()).unwrap_or("");
            let r = if val.is_empty() {
                store.delete(&account)
            } else {
                store.set(&account, val)
            };
            if let Err(e) = r {
                if first_err.is_none() {
                    first_err = Some(format!("{var}: {e}"));
                }
            }
        }
    }
    let _ = std::fs::remove_file(legacy_path);
    match first_err {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Howard Hinnant's civil_from_days (from free-council-rs date.rs).
fn utc_stamp(unix: u64) -> String {
    let z = (unix / 86_400) as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = if m <= 2 { y + 1 } else { y };
    let s = unix % 86_400;
    format!(
        "{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z",
        s / 3600,
        (s % 3600) / 60,
        s % 60
    )
}

// ── seats ─────────────────────────────────────────────────────────────────────────────────────
/// A provider that can (or cannot yet) be called. `reason` says why not. Never holds the key.
#[derive(Clone)]
struct Seat {
    def: &'static Def,
    ready: bool,
    reason: String,
    base_url: String,
    models: Vec<String>,
}

/// Port of seats.rs::resolve, with keys from the app store instead of ~/.hermes/.env.
fn resolve(keys: &BTreeMap<String, String>, prefs: &Prefs, or_models: &[FreeModel]) -> Vec<Seat> {
    let has = |k: &str| keys.get(k).map(|v| !v.trim().is_empty()).unwrap_or(false);
    DEFS.iter()
        .map(|d| {
            let mut models: Vec<String> = if d.id == "openrouter" {
                or_models.iter().map(|m| m.id.clone()).collect()
            } else {
                d.models.iter().map(|m| m.to_string()).collect()
            };
            if let Some(c) = prefs
                .custom_model
                .get(d.id)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                if !models.iter().any(|m| m == c) {
                    models.insert(0, c.to_string());
                }
            }
            let mut base_url = d.base_url.to_string();
            if base_url.contains("{account_id}") {
                if let Some(a) = keys
                    .get(d.extra_env)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                {
                    base_url = base_url.replace("{account_id}", a);
                }
            }
            let (ready, reason) = if d.needs_key && !has(d.env_var) {
                (false, "no key yet".to_string())
            } else if !d.extra_env.is_empty() && !has(d.extra_env) {
                (false, format!("key present, missing {}", d.extra_env))
            } else if base_url.contains("{account_id}") {
                (false, "account id is empty in base URL".to_string())
            } else if models.is_empty() {
                (
                    false,
                    if d.id == "openrouter" {
                        "no free model list yet, refresh it".to_string()
                    } else {
                        "add a model id".to_string()
                    },
                )
            } else if !d.needs_key {
                (
                    true,
                    "keyless, not probed (a failure shows in the answer)".to_string(),
                )
            } else {
                (true, "key saved".to_string())
            };
            Seat {
                def: d,
                ready,
                reason,
                base_url,
                models,
            }
        })
        .collect()
}

/// Model ids to try for a seat: the user's pick first, then the list order (MAX_ATTEMPTS total).
fn try_order(seat: &Seat, prefs: &Prefs) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(c) = prefs
        .chosen
        .get(seat.def.id)
        .or_else(|| prefs.custom_model.get(seat.def.id))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        out.push(c);
    }
    for m in &seat.models {
        if !out.contains(m) {
            out.push(m.clone());
        }
    }
    out.truncate(MAX_ATTEMPTS);
    out
}

// ── one seat's answer (port of council.rs) ────────────────────────────────────────────────────
#[derive(Clone, Serialize, Deserialize)]
struct ReceiptItem {
    seat: String,
    provider: String,
    model: String,
    ok: bool,
    status: Option<u16>,
    ms: u64,
    answer: Option<String>,
    error: Option<String>,
    /// Model ids tried, in order.
    tried: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Receipt {
    schema: u32,
    timestamp_utc: String,
    unix: u64,
    question: String,
    seats_total: usize,
    answered: usize,
    results: Vec<ReceiptItem>,
    /// Chair synthesis if one was run before the receipt was written; deterministic lines otherwise.
    synthesis: Vec<String>,
}

fn clip_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max).collect::<String>())
    }
}

fn redact(text: &str, key: Option<&str>) -> String {
    match key {
        Some(k) if !k.trim().is_empty() => text.replace(k.trim(), "[redacted]"),
        _ => text.to_string(),
    }
}

fn content_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
        Value::Array(parts) => {
            let joined: String = parts
                .iter()
                .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
                .collect::<Vec<_>>()
                .join("");
            (!joined.trim().is_empty()).then_some(joined)
        }
        _ => None,
    }
}

/// Answer text from an OpenAI-compatible chat completion. Labels a reasoning trace as such when the
/// model spent the whole budget thinking.
fn extract_answer(body: &str) -> Result<String, String> {
    let root: Value =
        serde_json::from_str(body).map_err(|_| "response was not JSON".to_string())?;
    if let Some(err) = root
        .get("error")
        .and_then(|e| e.get("message"))
        .and_then(|m| m.as_str())
    {
        return Err(format!("provider error: {}", clip_chars(err, 300)));
    }
    let msg = root
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .ok_or_else(|| "response has no choices[0].message".to_string())?;
    if let Some(text) = msg.get("content").and_then(content_text) {
        return Ok(clip_chars(&text, MAX_ANSWER_CHARS));
    }
    let reasoning = msg
        .get("reasoning_content")
        .and_then(|v| v.as_str())
        .or_else(|| msg.get("reasoning").and_then(|v| v.as_str()))
        .filter(|s| !s.trim().is_empty());
    match reasoning {
        Some(r) => Ok(format!(
            "[reasoning trace: no final content within max_tokens {MAX_TOKENS}] {}",
            clip_chars(r, MAX_ANSWER_CHARS)
        )),
        None => Err("empty response (no content)".to_string()),
    }
}

fn error_excerpt(body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        for s in [v.pointer("/error/message"), v.get("message")]
            .into_iter()
            .flatten()
        {
            if let Some(s) = s.as_str() {
                return clip_chars(s, 300);
            }
        }
    }
    let flat: String = body
        .split_whitespace()
        .take(40)
        .collect::<Vec<_>>()
        .join(" ");
    if flat.is_empty() {
        "empty error body".to_string()
    } else {
        clip_chars(&flat, 300)
    }
}

fn failed(seat: &Seat, model: &str, ms: u64, status: Option<u16>, error: String) -> ReceiptItem {
    ReceiptItem {
        seat: seat.def.id.into(),
        provider: seat.def.name.into(),
        model: model.into(),
        ok: false,
        status,
        ms,
        answer: None,
        error: Some(error),
        tried: Vec::new(),
    }
}

/// One HTTP attempt against one model.
fn ask_once(
    seat: &Seat,
    model: &str,
    prompt: &str,
    key: Option<&str>,
    timeout: Duration,
) -> ReceiptItem {
    let start = Instant::now();
    let url = format!("{}/chat/completions", seat.base_url.trim_end_matches('/'));
    let body = json!({"model": model, "messages": [{"role": "user", "content": prompt}], "max_tokens": MAX_TOKENS});
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .build()
        .into();
    let mut req = agent
        .post(&url)
        .header("User-Agent", "hermes-mobile-council");
    if let Some(k) = key {
        req = req.header("Authorization", &format!("Bearer {}", k.trim()));
    }
    let result = req.send_json(&body);
    let ms = start.elapsed().as_millis() as u64;
    match result {
        Ok(mut resp) => {
            let status = resp.status().as_u16();
            let text = match resp.body_mut().read_to_string() {
                Ok(t) => t,
                Err(e) => {
                    return failed(
                        seat,
                        model,
                        ms,
                        Some(status),
                        redact(&format!("reading response: {e}"), key),
                    )
                }
            };
            if !(200..300).contains(&status) {
                return failed(
                    seat,
                    model,
                    ms,
                    Some(status),
                    redact(&format!("HTTP {status}: {}", error_excerpt(&text)), key),
                );
            }
            match extract_answer(&text) {
                Ok(answer) => ReceiptItem {
                    seat: seat.def.id.into(),
                    provider: seat.def.name.into(),
                    model: model.into(),
                    ok: true,
                    status: Some(status),
                    ms,
                    answer: Some(redact(&answer, key)),
                    error: None,
                    tried: Vec::new(),
                },
                Err(e) => failed(seat, model, ms, Some(status), redact(&e, key)),
            }
        }
        Err(e) => failed(
            seat,
            model,
            ms,
            None,
            redact(&format!("request failed: {e}"), key),
        ),
    }
}

/// Auth/billing failures (401/402/403) are final; rate limits, missing models, server and transport
/// errors, and empty answers move on to the next model.
fn retryable(item: &ReceiptItem) -> bool {
    if item.ok {
        return false;
    }
    match item.status {
        Some(401) | Some(402) | Some(403) => false,
        Some(c) if c >= 500 => true,
        Some(200) | Some(400) | Some(404) | Some(408) | Some(429) => true,
        None => true,
        Some(_) => false,
    }
}

/// Ask one seat, falling back to the next model id on retryable failures; bounded by `timeout_secs`.
fn ask(
    seat: &Seat,
    models: &[String],
    prompt: &str,
    key: Option<&str>,
    timeout_secs: u64,
) -> ReceiptItem {
    let start = Instant::now();
    let deadline = start + Duration::from_secs(timeout_secs.max(1));
    let mut tried: Vec<String> = Vec::new();
    let mut last: Option<ReceiptItem> = None;
    for model in models.iter().take(MAX_ATTEMPTS) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if last.is_some() && remaining < Duration::from_millis(250) {
            break;
        }
        tried.push(model.clone());
        let item = ask_once(
            seat,
            model,
            prompt,
            key,
            remaining.max(Duration::from_millis(500)),
        );
        let stop = !retryable(&item);
        last = Some(item);
        if stop {
            break;
        }
    }
    let mut item = last.unwrap_or_else(|| failed(seat, "", 0, None, "no model id to try".into()));
    item.ms = start.elapsed().as_millis() as u64;
    item.tried = tried;
    item
}

fn opening_sentence(answer: &str) -> String {
    let trimmed = answer.trim().trim_start_matches('[');
    let cut = trimmed.find(['\n', '.', '!', '?']).unwrap_or(trimmed.len());
    let s = trimmed[..cut].trim().to_string();
    clip_chars(if s.is_empty() { trimmed } else { &s }, 160)
}

/// Deterministic synthesis: no model call, no invented agreement.
fn synthesis(results: &[ReceiptItem]) -> Vec<String> {
    let answered: Vec<&ReceiptItem> = results.iter().filter(|r| r.ok).collect();
    let mut lines = vec![format!("Deterministic summary (opening sentence of each answer, not a model's judgement): {} of {} seats answered.", answered.len(), results.len())];
    let mut openings: Vec<(String, String)> = Vec::new();
    for r in &answered {
        let op = opening_sentence(r.answer.as_deref().unwrap_or(""));
        lines.push(format!("{} ({}): \"{}\"", r.provider, r.model, op));
        openings.push((r.provider.clone(), op.to_lowercase()));
    }
    let mut dup = 0;
    for i in 0..openings.len() {
        for j in (i + 1)..openings.len() {
            if !openings[i].1.is_empty() && openings[i].1 == openings[j].1 {
                dup += 1;
                lines.push(format!(
                    "Literal match: {} and {} opened with the same sentence.",
                    openings[i].0, openings[j].0
                ));
            }
        }
    }
    if dup == 0 && answered.len() > 1 {
        lines.push("No two seats opened with the same sentence. Agreement is not asserted; read the answers.".into());
    }
    lines
}

/// Prompt for the optional chair: one answering model reads the others' answers (capped) and synthesises.
fn chair_prompt(question: &str, answered: &[&ReceiptItem]) -> String {
    let mut p =
        format!("You are the chair of a council of free LLMs. Question:\n{question}\n\nAnswers:\n");
    let mut total = 0usize;
    for r in answered {
        let a = clip_chars(r.answer.as_deref().unwrap_or(""), CHAIR_ANSWER_CAP);
        if total + a.len() > CHAIR_TOTAL_CAP {
            p.push_str("\n(further answers omitted: size cap)\n");
            break;
        }
        total += a.len();
        p.push_str(&format!("\n--- {} ({}) ---\n{a}\n", r.provider, r.model));
    }
    p.push_str("\nWrite a short synthesis: where the answers agree, where they disagree, and the best answer. Do not invent facts that no answer contains.");
    p
}

fn save_receipt(r: &Receipt) -> std::io::Result<PathBuf> {
    use std::io::Write;
    let dir = receipts_dir();
    std::fs::create_dir_all(&dir)?;
    let base = utc_stamp(r.unix);
    let json = serde_json::to_string_pretty(r).map_err(std::io::Error::other)?;
    for attempt in 0..1000u32 {
        let name = if attempt == 0 {
            format!("{base}.json")
        } else {
            format!("{base}-{attempt}.json")
        };
        let path = dir.join(name);
        // create_new: a receipt is never overwritten.
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut f) => {
                f.write_all(format!("{json}\n").as_bytes())?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other(
        "could not find a free receipt file name",
    ))
}

/// OpenRouter free text models: prompt/completion/request price all zero and text output
/// (model.rs::parse_free_models).
fn parse_free_models(body: &str) -> Result<Vec<FreeModel>, String> {
    let root: Value = serde_json::from_str(body)
        .map_err(|e| format!("invalid JSON from models endpoint: {e}"))?;
    let data = root
        .get("data")
        .and_then(|d| d.as_array())
        .ok_or("models response has no data array")?;
    let zero = |v: Option<&Value>, missing: bool| match v {
        None | Some(Value::Null) => missing,
        Some(Value::Number(n)) => n.as_f64() == Some(0.0),
        Some(Value::String(s)) => s.trim().parse::<f64>().map(|f| f == 0.0).unwrap_or(false),
        _ => false,
    };
    let mut out: Vec<FreeModel> = Vec::new();
    for m in data {
        let Some(id) = m.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        let p = m.get("pricing");
        let text = match m
            .pointer("/architecture/output_modalities")
            .and_then(|o| o.as_array())
        {
            Some(mods) => mods.iter().any(|v| v.as_str() == Some("text")),
            None => true,
        };
        if zero(p.and_then(|p| p.get("prompt")), false)
            && zero(p.and_then(|p| p.get("completion")), false)
            && zero(p.and_then(|p| p.get("request")), true)
            && text
        {
            out.push(FreeModel {
                id: id.into(),
                name: m.get("name").and_then(|v| v.as_str()).unwrap_or(id).into(),
                context_length: m
                    .get("context_length")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0),
            });
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out.dedup_by(|a, b| a.id == b.id);
    Ok(out)
}

fn fetch_openrouter_free() -> Result<Vec<FreeModel>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .http_status_as_error(false)
        .build()
        .into();
    let mut resp = agent
        .get(OPENROUTER_MODELS_URL)
        .header("User-Agent", "hermes-mobile-council")
        .header("Accept", "application/json")
        .call()
        .map_err(|e| format!("GET {OPENROUTER_MODELS_URL}: {e}"))?;
    let status = resp.status().as_u16();
    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("reading models: {e}"))?;
    if status != 200 {
        return Err(format!("HTTP {status} from {OPENROUTER_MODELS_URL}"));
    }
    parse_free_models(&body)
}

// ── screen state ──────────────────────────────────────────────────────────────────────────────
enum Ev {
    Seat(u64, ReceiptItem),
    Chair(u64, ReceiptItem),
    Models(Result<Vec<FreeModel>, String>),
}

pub(crate) struct State {
    loaded: bool,
    keys: BTreeMap<String, String>,
    prefs: Prefs,
    or_models: Vec<FreeModel>,
    or_fetched: u64,
    fetching: bool,
    tx: Sender<Ev>,
    rx: Receiver<Ev>,
    question: String,
    run_id: u64,
    running: bool,
    pending: usize,
    seats_total: usize,
    run_unix: u64,
    run_question: String,
    results: Vec<ReceiptItem>,
    chair: Option<ReceiptItem>,
    chair_running: bool,
    chair_pick: usize,
    saved: Option<Result<String, String>>,
    /// Synthesis lines of a loaded receipt (keeps the chair's text that was saved with it).
    loaded_synthesis: Option<Vec<String>>,
    msg: String,
    key_buf: HashMap<String, String>,
    model_filter: String,
    history: Vec<PathBuf>,
}

impl Default for State {
    fn default() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        Self {
            loaded: false,
            keys: BTreeMap::new(),
            prefs: Prefs::default(),
            or_models: Vec::new(),
            or_fetched: 0,
            fetching: false,
            tx,
            rx,
            question: String::new(),
            run_id: 0,
            running: false,
            pending: 0,
            seats_total: 0,
            run_unix: 0,
            run_question: String::new(),
            results: Vec::new(),
            chair: None,
            chair_running: false,
            chair_pick: 0,
            saved: None,
            loaded_synthesis: None,
            msg: String::new(),
            key_buf: HashMap::new(),
            model_filter: String::new(),
            history: Vec::new(),
        }
    }
}

fn big_btn(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).size(16.0)).min_size(egui::vec2(88.0, 44.0)))
}

fn sub_color(wide: bool) -> Color32 {
    if wide {
        D_SUB
    } else {
        MUTED
    }
}

fn accent_color(wide: bool) -> Color32 {
    if wide {
        D_PRIMARY
    } else {
        ACCENT
    }
}

fn ok_color(wide: bool) -> Color32 {
    if wide {
        Color32::from_rgb(140, 220, 165)
    } else {
        Color32::from_rgb(120, 200, 140)
    }
}

fn muted(ui: &mut egui::Ui, wide: bool, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).color(sub_color(wide)).size(14.0)).wrap());
}

fn open_link(ui: &mut egui::Ui, label: &str, url: &str) {
    #[cfg(target_os = "android")]
    {
        if big_btn(ui, label).clicked() {
            android::open_url(url);
        }
    }
    #[cfg(not(target_os = "android"))]
    ui.hyperlink_to(label, url);
}

impl HermesApp {
    /// Called each time the user navigates here: load keys, prefs, the cached model list and past runs.
    pub(crate) fn council_open(&mut self) {
        let store = self.secrets.clone();
        let c = &mut self.council;
        c.keys = load_keys(&store, &data_dir().join("keys.json"));
        c.prefs = load_json("prefs.json");
        let cache: ModelCache = load_json("openrouter-free.json");
        c.or_models = cache.models;
        c.or_fetched = cache.fetched_unix;
        c.history = list_receipts();
        c.loaded = true;
        // The public model list needs no key; fetch it when missing or a day old.
        if c.or_models.is_empty() || now_unix().saturating_sub(c.or_fetched) > REFRESH_AFTER_SECS {
            self.council_fetch_models();
        }
    }

    fn council_fetch_models(&mut self) {
        let c = &mut self.council;
        if c.fetching {
            return;
        }
        c.fetching = true;
        let (tx, ctx) = (c.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Ev::Models(fetch_openrouter_free()));
            ctx.request_repaint();
        });
    }

    fn council_save_keys(&mut self) {
        if let Err(e) = save_keys(
            &self.secrets,
            &self.council.keys,
            &data_dir().join("keys.json"),
        ) {
            self.council.msg = format!("Failed: could not save keys: {e}");
        }
    }

    fn council_save_prefs(&mut self) {
        let text = serde_json::to_string_pretty(&self.council.prefs).unwrap_or_default();
        if let Err(e) = write_private(&data_dir().join("prefs.json"), &text) {
            self.council.msg = format!("Failed: could not save settings: {e}");
        }
    }

    fn council_poll(&mut self) {
        while let Ok(ev) = self.council.rx.try_recv() {
            let c = &mut self.council;
            match ev {
                Ev::Models(Ok(list)) => {
                    c.fetching = false;
                    c.or_fetched = now_unix();
                    let cache = ModelCache {
                        fetched_unix: c.or_fetched,
                        models: list.clone(),
                    };
                    c.msg = format!("OpenRouter lists {} free text models.", list.len());
                    c.or_models = list;
                    if let Err(e) = write_private(
                        &data_dir().join("openrouter-free.json"),
                        &serde_json::to_string(&cache).unwrap_or_default(),
                    ) {
                        c.msg = format!("Failed: could not cache model list: {e}");
                    }
                }
                Ev::Models(Err(e)) => {
                    c.fetching = false;
                    c.msg = format!(
                        "Failed: {e} (showing the last cached list, {} models)",
                        c.or_models.len()
                    );
                }
                Ev::Seat(id, item) if id == c.run_id => {
                    c.results.push(item);
                    c.pending = c.pending.saturating_sub(1);
                    if c.pending == 0 {
                        c.running = false;
                        self.council_finish_run();
                    }
                }
                Ev::Chair(id, item) if id == c.run_id => {
                    c.chair_running = false;
                    c.chair = Some(item);
                    // Re-save so the receipt carries the chair's text; a new file, never an overwrite.
                    self.council_finish_run();
                }
                _ => {}
            }
        }
    }

    /// All seats are back: put them in seat order and write the receipt.
    fn council_finish_run(&mut self) {
        let c = &mut self.council;
        let order = |id: &str| DEFS.iter().position(|d| d.id == id).unwrap_or(usize::MAX);
        c.results.sort_by_key(|r| order(&r.seat));
        let mut lines = synthesis(&c.results);
        if let Some(ch) = &c.chair {
            lines.push(match (&ch.answer, &ch.error) {
                (Some(a), _) => format!("Chair {} ({}): {a}", ch.provider, ch.model),
                (_, Some(e)) => format!("Chair {} failed: {e}", ch.provider),
                _ => String::new(),
            });
        }
        let r = Receipt {
            schema: 1,
            timestamp_utc: utc_stamp(c.run_unix),
            unix: c.run_unix,
            question: c.run_question.clone(),
            seats_total: c.seats_total,
            answered: c.results.iter().filter(|r| r.ok).count(),
            results: c.results.clone(),
            synthesis: lines,
        };
        c.saved = Some(
            save_receipt(&r)
                .map(|p| p.display().to_string())
                .map_err(|e| format!("Failed: could not save receipt: {e}")),
        );
        c.history = list_receipts();
    }

    fn council_run(&mut self) {
        let seats = resolve(
            &self.council.keys,
            &self.council.prefs,
            &self.council.or_models,
        );
        let picked: Vec<Seat> = seats
            .into_iter()
            .filter(|s| s.ready && !self.council.prefs.off.contains(s.def.id))
            .collect();
        let c = &mut self.council;
        if picked.is_empty() {
            c.msg =
                "Failed: no ready seat. Paste at least one key below, or switch a seat on.".into();
            return;
        }
        c.run_id += 1;
        let id = c.run_id;
        c.running = true;
        c.pending = picked.len();
        c.seats_total = picked.len();
        c.run_unix = now_unix();
        c.run_question = c.question.trim().to_string();
        c.results.clear();
        c.chair = None;
        c.chair_running = false;
        c.loaded_synthesis = None;
        c.saved = None;
        c.chair_pick = 0;
        c.msg = format!("Asking {} seats in parallel…", picked.len());
        for seat in picked {
            let key = if seat.def.needs_key {
                c.keys.get(seat.def.env_var).cloned()
            } else {
                None
            };
            let order = try_order(&seat, &c.prefs);
            let (tx, ctx, q) = (c.tx.clone(), self.ctx.clone(), c.run_question.clone());
            std::thread::spawn(move || {
                let item = ask(&seat, &order, &q, key.as_deref(), SEAT_TIMEOUT_SECS);
                let _ = tx.send(Ev::Seat(id, item));
                ctx.request_repaint();
            });
        }
    }

    fn council_chair(&mut self, answered_idx: usize) {
        let c = &mut self.council;
        let answered: Vec<ReceiptItem> = c.results.iter().filter(|r| r.ok).cloned().collect();
        let Some(pick) = answered.get(answered_idx).cloned() else {
            return;
        };
        let Some(def) = DEFS.iter().find(|d| d.id == pick.seat) else {
            return;
        };
        let seats = resolve(&c.keys, &c.prefs, &c.or_models);
        let Some(seat) = seats.into_iter().find(|s| s.def.id == def.id) else {
            return;
        };
        // Chair reuses the model that already answered, so it is a model that is known to work.
        let refs: Vec<&ReceiptItem> = answered.iter().collect();
        let prompt = chair_prompt(&c.run_question, &refs);
        let key = if def.needs_key {
            c.keys.get(def.env_var).cloned()
        } else {
            None
        };
        let (tx, ctx, id) = (c.tx.clone(), self.ctx.clone(), c.run_id);
        c.chair_running = true;
        std::thread::spawn(move || {
            let item = ask(
                &seat,
                std::slice::from_ref(&pick.model),
                &prompt,
                key.as_deref(),
                SEAT_TIMEOUT_SECS,
            );
            let _ = tx.send(Ev::Chair(id, item));
            ctx.request_repaint();
        });
    }

    pub(crate) fn council_ui(&mut self, ui: &mut egui::Ui) {
        if self.header(ui, "Council") {
            return;
        }
        if !self.council.loaded {
            self.council_open();
        }
        self.council_poll();
        if self.council.running || self.council.chair_running || self.council.fetching {
            ui.ctx().request_repaint_after(Duration::from_millis(300));
        }
        let wide = self.wide;
        let msg = self.council.msg.clone();
        let card = move || {
            if wide {
                egui::Frame::new()
                    .fill(D_CARD)
                    .stroke(Stroke::new(1.0, D_BORDER))
                    .corner_radius(10)
                    .inner_margin(12)
            } else {
                egui::Frame::new()
                    .fill(CARD)
                    .corner_radius(16)
                    .inner_margin(14)
            }
        };
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            // Phone: every interactive row gets a 44px-tall touch target.
            if !wide {
                ui.spacing_mut().interact_size.y = 44.0;
            }
            // ── ask ──
            let seats = resolve(&self.council.keys, &self.council.prefs, &self.council.or_models);
            let ready = seats.iter().filter(|s| s.ready && !self.council.prefs.off.contains(s.def.id)).count();
            card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Ask the council").font(FontId::new(20.0, bold())));
                muted(ui, wide, "One question goes to every ready free provider. Each answer is labelled with the model that gave it.");
                ui.add(egui::TextEdit::multiline(&mut self.council.question).hint_text("Your question").desired_rows(4).desired_width(f32::INFINITY));
                ui.horizontal_wrapped(|ui| {
                    let can = !self.council.running && !self.council.question.trim().is_empty() && ready > 0;
                    if ui.add_enabled(can, egui::Button::new(RichText::new(format!("Ask {ready} seats")).size(16.0)).min_size(egui::vec2(120.0, 44.0))).clicked() {
                        self.council_run();
                    }
                    if self.council.running {
                        ui.spinner();
                        ui.label(format!("{} of {} still answering", self.council.pending, self.council.seats_total));
                    }
                });
                if ready == 0 {
                    muted(ui, wide, "No ready seat yet. Open a provider under Seats and keys, paste its key, or use the keyless OVHcloud seat.");
                }
            });
            if !msg.is_empty() {
                let color = if msg.starts_with("Failed") { Color32::LIGHT_RED } else { sub_color(wide) };
                ui.add(egui::Label::new(RichText::new(&msg).color(color).size(14.0)).wrap());
            }
            ui.add_space(8.0);
            self.council_results_ui(ui, &card);
            ui.add_space(8.0);
            self.council_seats_ui(ui, &card, &seats);
            ui.add_space(8.0);
            self.council_history_ui(ui);
            ui.add_space(24.0);
        });
    }

    fn council_results_ui(&mut self, ui: &mut egui::Ui, card: &dyn Fn() -> egui::Frame) {
        if self.council.results.is_empty() && !self.council.running {
            return;
        }
        let wide = self.wide;
        let answered = self.council.results.iter().filter(|r| r.ok).count();
        ui.label(RichText::new("Answers").font(FontId::new(20.0, bold())));
        let total = if self.council.seats_total > 0 {
            self.council.seats_total
        } else {
            self.council.results.len()
        };
        let answered_names: Vec<String> = self
            .council
            .results
            .iter()
            .filter(|r| r.ok)
            .map(|r| {
                format!(
                    "{} ({})",
                    r.provider,
                    if r.model.is_empty() { "-" } else { &r.model }
                )
            })
            .collect();
        let failed_names: Vec<String> = self
            .council
            .results
            .iter()
            .filter(|r| !r.ok)
            .map(|r| {
                format!(
                    "{} ({})",
                    r.provider,
                    if r.model.is_empty() { "-" } else { &r.model }
                )
            })
            .collect();
        ui.add(
            egui::Label::new(
                RichText::new(format!("Answered: {answered} of {total} seats asked.")).strong(),
            )
            .wrap(),
        );
        if !answered_names.is_empty() {
            muted(
                ui,
                wide,
                &format!("Models that answered: {}", answered_names.join("; ")),
            );
        }
        if !failed_names.is_empty() {
            muted(
                ui,
                wide,
                &format!("Models that did not answer: {}", failed_names.join("; ")),
            );
        }
        if !self.council.running && answered == 1 {
            ui.colored_label(
                Color32::from_rgb(230, 180, 80),
                "Only one model answered. That is one model's opinion, not a council.",
            );
        }
        if !self.council.running && answered == 0 {
            ui.colored_label(
                Color32::LIGHT_RED,
                "Failed: no seat answered. Errors are listed below, nothing is made up.",
            );
        }
        let mut copy: Option<String> = None;
        for r in &self.council.results {
            card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&r.provider).strong());
                    ui.label(
                        RichText::new(if r.model.is_empty() { "-" } else { &r.model })
                            .color(accent_color(wide))
                            .size(14.0),
                    );
                    ui.label(
                        RichText::new(format!("{:.1}s", r.ms as f64 / 1000.0))
                            .color(sub_color(wide))
                            .size(13.0),
                    );
                });
                if r.ok {
                    let a = r.answer.clone().unwrap_or_default();
                    ui.add(
                        egui::Label::new(RichText::new(&a).size(16.0))
                            .wrap()
                            .selectable(true),
                    );
                    if big_btn(ui, "Copy").clicked() {
                        copy = Some(a);
                    }
                } else {
                    let status = r.status.map(|s| format!("HTTP {s}: ")).unwrap_or_default();
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!(
                                "Failed: {status}{}",
                                r.error.clone().unwrap_or_default()
                            ))
                            .color(Color32::LIGHT_RED)
                            .size(15.0),
                        )
                        .wrap()
                        .selectable(true),
                    );
                }
                if r.tried.len() > 1 {
                    muted(ui, wide, &format!("Tried in order: {}", r.tried.join(", ")));
                }
            });
            ui.add_space(6.0);
        }
        if let Some(t) = copy {
            ui.ctx().copy_text(t);
        }
        if self.council.running {
            return;
        }
        ui.label(RichText::new("Synthesis").font(FontId::new(20.0, bold())));
        let lines = self
            .council
            .loaded_synthesis
            .clone()
            .unwrap_or_else(|| synthesis(&self.council.results));
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            for l in lines {
                ui.add(
                    egui::Label::new(RichText::new(l).size(15.0))
                        .wrap()
                        .selectable(true),
                );
            }
        });
        let names: Vec<String> = self
            .council
            .results
            .iter()
            .filter(|r| r.ok)
            .map(|r| format!("{} / {}", r.provider, r.model))
            .collect();
        if !names.is_empty() {
            ui.add_space(6.0);
            card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Model synthesis (optional)").strong());
                muted(ui, wide, "One answering model reads all answers and writes a synthesis. This is that model's judgement, not a vote. One more call on that seat's free quota.");
                self.council.chair_pick = self.council.chair_pick.min(names.len() - 1);
                egui::ComboBox::from_id_salt("council_chair").width(ui.available_width() - 8.0).selected_text(&names[self.council.chair_pick]).show_ui(ui, |ui| {
                    for (i, n) in names.iter().enumerate() {
                        ui.selectable_value(&mut self.council.chair_pick, i, n);
                    }
                });
                ui.horizontal(|ui| {
                    if ui.add_enabled(!self.council.chair_running, egui::Button::new(RichText::new("Synthesize").size(16.0)).min_size(egui::vec2(120.0, 44.0))).clicked() {
                        let i = self.council.chair_pick;
                        self.council_chair(i);
                    }
                    if self.council.chair_running {
                        ui.spinner();
                    }
                });
                if let Some(ch) = &self.council.chair {
                    match (&ch.answer, &ch.error) {
                        (Some(a), _) => {
                            ui.label(RichText::new(format!("By {} ({})", ch.provider, ch.model)).color(accent_color(wide)).size(14.0));
                            ui.add(egui::Label::new(RichText::new(a).size(16.0)).wrap().selectable(true));
                        }
                        (_, Some(e)) => {
                            ui.colored_label(Color32::LIGHT_RED, format!("Failed: {} could not synthesize: {e}", ch.provider));
                        }
                        _ => {}
                    }
                }
            });
        }
        match &self.council.saved {
            Some(Ok(p)) => muted(ui, wide, &format!("Receipt saved: {p}")),
            Some(Err(e)) => {
                ui.colored_label(Color32::LIGHT_RED, e);
            }
            None => {}
        }
    }

    fn council_seats_ui(
        &mut self,
        ui: &mut egui::Ui,
        card: &dyn Fn() -> egui::Frame,
        seats: &[Seat],
    ) {
        let wide = self.wide;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Seats and keys").font(FontId::new(20.0, bold())));
            if ui
                .add_enabled(
                    !self.council.fetching,
                    egui::Button::new(RichText::new("Refresh free models").size(15.0))
                        .min_size(egui::vec2(88.0, if wide { 36.0 } else { 44.0 })),
                )
                .clicked()
            {
                self.council_fetch_models();
            }
            if self.council.fetching {
                ui.spinner();
            }
        });
        muted(ui, wide, &format!("Keys stay on this device in the system keychain (0600 file fallback). They are only sent to their own provider and are never logged or saved in receipts. OpenRouter free list: {} models{}.", self.council.or_models.len(), if self.council.or_fetched == 0 { ", never fetched".to_string() } else { format!(", fetched {}", utc_stamp(self.council.or_fetched)) }));
        for seat in seats {
            let d = seat.def;
            let head = format!(
                "{}  -  {}",
                d.name,
                if seat.ready {
                    "ready"
                } else {
                    seat.reason.as_str()
                }
            );
            egui::CollapsingHeader::new(RichText::new(head).color(if seat.ready {
                ok_color(wide)
            } else {
                sub_color(wide)
            }))
            .id_salt(("council_seat", d.id))
            .default_open(false)
            .show(ui, |ui| {
                card().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    muted(ui, wide, d.notes);
                    let mut on = !self.council.prefs.off.contains(d.id);
                    if ui.checkbox(&mut on, "Include in council runs").changed() {
                        if on {
                            self.council.prefs.off.remove(d.id);
                        } else {
                            self.council.prefs.off.insert(d.id.to_string());
                        }
                        self.council_save_prefs();
                    }
                    if d.needs_key || !d.extra_env.is_empty() {
                        open_link(
                            ui,
                            if d.needs_key {
                                "Get a key"
                            } else {
                                "Provider page"
                            },
                            d.keys_url,
                        );
                    } else {
                        open_link(ui, "Provider page", d.keys_url);
                    }
                    let mut fields: Vec<(&str, bool)> = Vec::new();
                    if d.needs_key {
                        fields.push((d.env_var, true));
                    }
                    if !d.extra_env.is_empty() {
                        fields.push((d.extra_env, false));
                    }
                    for (var, secret) in fields {
                        let saved = self
                            .council
                            .keys
                            .get(var)
                            .map(|v| !v.trim().is_empty())
                            .unwrap_or(false);
                        ui.label(
                            RichText::new(format!(
                                "{var}: {}",
                                if saved { "saved" } else { "not set" }
                            ))
                            .size(14.0),
                        );
                        let buf = self.council.key_buf.entry(var.to_string()).or_default();
                        ui.add(
                            egui::TextEdit::singleline(buf)
                                .password(secret)
                                .hint_text(if secret { "Paste key" } else { "Paste value" })
                                .desired_width(f32::INFINITY),
                        );
                        let mut commit = false;
                        let mut clear = false;
                        ui.horizontal_wrapped(|ui| {
                            #[cfg(target_os = "android")]
                            if big_btn(ui, "Paste").clicked() {
                                if let Some(t) = super::android_clipboard() {
                                    *buf = t.trim().to_string();
                                }
                            }
                            commit = ui
                                .add_enabled(
                                    !buf.trim().is_empty(),
                                    egui::Button::new(RichText::new("Save").size(16.0))
                                        .min_size(egui::vec2(88.0, 44.0)),
                                )
                                .clicked();
                            clear = ui
                                .add_enabled(
                                    saved,
                                    egui::Button::new(RichText::new("Remove").size(16.0))
                                        .min_size(egui::vec2(88.0, 44.0)),
                                )
                                .clicked();
                        });
                        if commit {
                            let v = self.council.key_buf.remove(var).unwrap_or_default();
                            self.council
                                .keys
                                .insert(var.to_string(), v.trim().to_string());
                            self.council_save_keys();
                            self.council.msg = format!("Saved {var}.");
                        }
                        if clear {
                            self.council.keys.remove(var);
                            self.council_save_keys();
                            self.council.msg = format!("Removed {var}.");
                        }
                    }
                    // model choice
                    let custom = self
                        .council
                        .prefs
                        .custom_model
                        .entry(d.id.to_string())
                        .or_default();
                    ui.label(RichText::new("Model id typed by hand (tried first)").size(14.0));
                    let resp = ui.add(
                        egui::TextEdit::singleline(custom)
                            .hint_text("e.g. a $0 model id from the provider's console")
                            .desired_width(f32::INFINITY),
                    );
                    if resp.lost_focus() {
                        let v = custom.trim().to_string();
                        if v.is_empty() {
                            self.council.prefs.custom_model.remove(d.id);
                        } else {
                            *self.council.prefs.custom_model.get_mut(d.id).unwrap() = v;
                        }
                        self.council_save_prefs();
                    }
                    if !seat.models.is_empty() {
                        let cur = self
                            .council
                            .prefs
                            .chosen
                            .get(d.id)
                            .cloned()
                            .unwrap_or_else(|| seat.models[0].clone());
                        ui.label(
                            RichText::new(format!(
                                "Listed free models: {} (tries up to {MAX_ATTEMPTS} in order)",
                                seat.models.len()
                            ))
                            .size(14.0),
                        );
                        let mut pick: Option<String> = None;
                        egui::ComboBox::from_id_salt(("council_model", d.id))
                            .width(ui.available_width() - 8.0)
                            .selected_text(cur.clone())
                            .show_ui(ui, |ui| {
                                if d.id == "openrouter" {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.council.model_filter)
                                            .hint_text("Filter"),
                                    );
                                }
                                let f = self.council.model_filter.to_lowercase();
                                egui::ScrollArea::vertical()
                                    .max_height(260.0)
                                    .show(ui, |ui| {
                                        for m in seat.models.iter().filter(|m| {
                                            d.id != "openrouter"
                                                || f.is_empty()
                                                || m.to_lowercase().contains(&f)
                                        }) {
                                            if ui.selectable_label(*m == cur, m).clicked() {
                                                pick = Some(m.clone());
                                            }
                                        }
                                    });
                            });
                        if let Some(m) = pick {
                            self.council.prefs.chosen.insert(d.id.to_string(), m);
                            self.council_save_prefs();
                        }
                    }
                });
            });
        }
    }

    fn council_history_ui(&mut self, ui: &mut egui::Ui) {
        if self.council.history.is_empty() {
            return;
        }
        let wide = self.wide;
        let row_h = if wide { 36.0 } else { 44.0 };
        let title = if self.council.history.len() > 30 {
            format!(
                "Past runs ({}, newest 30 shown)",
                self.council.history.len()
            )
        } else {
            format!("Past runs ({})", self.council.history.len())
        };
        egui::CollapsingHeader::new(RichText::new(title).font(FontId::new(18.0, bold())))
            .id_salt("council_history")
            .default_open(false)
            .show(ui, |ui| {
                let mut open: Option<PathBuf> = None;
                for p in self.council.history.iter().take(30) {
                    let name = p
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    if ui
                        .add(
                            egui::Button::new(RichText::new(name).size(15.0))
                                .min_size(egui::vec2(ui.available_width(), row_h)),
                        )
                        .clicked()
                    {
                        open = Some(p.clone());
                    }
                }
                if let Some(p) = open {
                    match std::fs::read_to_string(&p)
                        .map_err(|e| e.to_string())
                        .and_then(|t| {
                            serde_json::from_str::<Receipt>(&t).map_err(|e| e.to_string())
                        }) {
                        Ok(r) => {
                            let c = &mut self.council;
                            c.run_id += 1;
                            c.running = false;
                            c.chair_running = false;
                            c.pending = 0;
                            c.question = r.question.clone();
                            c.run_question = r.question;
                            c.run_unix = r.unix;
                            c.seats_total = r.seats_total;
                            c.results = r.results;
                            c.chair = None;
                            c.loaded_synthesis = Some(r.synthesis);
                            c.saved = Some(Ok(p.display().to_string()));
                            c.msg = "Loaded a saved run.".into();
                        }
                        Err(e) => {
                            self.council.msg =
                                format!("Failed: could not read {}: {e}", p.display())
                        }
                    }
                }
            });
    }
}

/// Saved receipts, newest first.
fn list_receipts() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(receipts_dir())
        .map(|d| {
            d.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().map(|x| x == "json").unwrap_or(false))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v.reverse();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(seat: &str, ok: bool, answer: &str) -> ReceiptItem {
        ReceiptItem {
            seat: seat.into(),
            provider: seat.into(),
            model: "m".into(),
            ok,
            status: Some(if ok { 200 } else { 429 }),
            ms: 1,
            answer: ok.then(|| answer.to_string()),
            error: (!ok).then(|| "rate".to_string()),
            tried: vec![],
        }
    }

    #[test]
    fn extracts_content_and_errors() {
        assert_eq!(
            extract_answer(r#"{"choices":[{"message":{"content":"hi"}}]}"#).unwrap(),
            "hi"
        );
        assert!(extract_answer(r#"{"error":{"message":"nope"}}"#)
            .unwrap_err()
            .contains("nope"));
        assert!(
            extract_answer(r#"{"choices":[{"message":{"content":"  "}}]}"#)
                .unwrap_err()
                .contains("empty")
        );
        let r =
            extract_answer(r#"{"choices":[{"message":{"content":null,"reasoning":"thinking"}}]}"#)
                .unwrap();
        assert!(r.starts_with("[reasoning trace"));
        let parts =
            extract_answer(r#"{"choices":[{"message":{"content":[{"text":"a"},{"text":"b"}]}}]}"#)
                .unwrap();
        assert_eq!(parts, "ab");
    }

    #[test]
    fn redact_hides_key() {
        assert_eq!(
            redact("bad key sk-123 here", Some("sk-123")),
            "bad key [redacted] here"
        );
        assert_eq!(redact("text", Some("")), "text");
    }

    #[test]
    fn retry_rules() {
        assert!(!retryable(&item("a", true, "x")));
        let mut f = item("a", false, "");
        assert!(retryable(&f));
        f.status = Some(401);
        assert!(!retryable(&f));
        f.status = Some(503);
        assert!(retryable(&f));
        f.status = None;
        assert!(retryable(&f));
    }

    #[test]
    fn synthesis_does_not_invent_agreement() {
        let r = vec![
            item("a", true, "Yes. Because."),
            item("b", true, "No. Because."),
            item("c", false, ""),
        ];
        let s = synthesis(&r).join("\n");
        assert!(s.contains("2 of 3 seats answered"));
        assert!(s.contains("Agreement is not asserted"));
        let same = vec![item("a", true, "Yes. x"), item("b", true, "yes. y")];
        assert!(synthesis(&same).join("\n").contains("Literal match"));
    }

    #[test]
    fn free_models_filter() {
        let body = r#"{"data":[
          {"id":"b/free:free","name":"B","context_length":8000,"pricing":{"prompt":"0","completion":"0"},"architecture":{"output_modalities":["text"]}},
          {"id":"a/paid","pricing":{"prompt":"0.001","completion":"0"}},
          {"id":"c/music","pricing":{"prompt":"0","completion":"0","request":"0.05"},"architecture":{"output_modalities":["audio"]}},
          {"id":"d/noprice"}]}"#;
        let m = parse_free_models(body).unwrap();
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].id, "b/free:free");
        assert!(parse_free_models("{}").is_err());
    }

    #[test]
    fn seats_need_keys_and_models() {
        let mut keys = BTreeMap::new();
        let prefs = Prefs::default();
        let s = resolve(&keys, &prefs, &[]);
        assert!(s
            .iter()
            .find(|s| s.def.id == "groq")
            .map(|s| !s.ready)
            .unwrap());
        assert!(s
            .iter()
            .find(|s| s.def.id == "ovhcloud-ai-endpoints")
            .map(|s| s.ready)
            .unwrap());
        keys.insert("GROQ_API_KEY".into(), "k".into());
        keys.insert("CLOUDFLARE_API_TOKEN".into(), "k".into());
        keys.insert("COHERE_API_KEY".into(), "k".into());
        let s = resolve(&keys, &prefs, &[]);
        assert!(s.iter().find(|s| s.def.id == "groq").unwrap().ready);
        assert!(s
            .iter()
            .find(|s| s.def.id == "cloudflare-workers-ai")
            .unwrap()
            .reason
            .contains("CLOUDFLARE_ACCOUNT_ID"));
        assert!(s
            .iter()
            .find(|s| s.def.id == "cohere")
            .unwrap()
            .reason
            .contains("model id"));
        keys.insert("CLOUDFLARE_ACCOUNT_ID".into(), "acc1".into());
        let mut p = Prefs::default();
        p.custom_model.insert("cohere".into(), "command-x".into());
        let s = resolve(&keys, &p, &[]);
        let cf = s
            .iter()
            .find(|s| s.def.id == "cloudflare-workers-ai")
            .unwrap();
        assert!(cf.ready && cf.base_url.contains("/accounts/acc1/"));
        let co = s.iter().find(|s| s.def.id == "cohere").unwrap();
        assert!(co.ready);
        assert_eq!(try_order(co, &p), vec!["command-x".to_string()]);
    }

    #[test]
    fn try_order_puts_pick_first_and_caps() {
        let seat = Seat {
            def: &DEFS[1],
            ready: true,
            reason: String::new(),
            base_url: String::new(),
            models: (0..6).map(|i| format!("m{i}")).collect(),
        };
        let mut p = Prefs::default();
        p.chosen.insert("google-ai-studio".into(), "m4".into());
        assert_eq!(try_order(&seat, &p), vec!["m4", "m0", "m1"]);
    }

    #[test]
    fn stamp_matches_known_date() {
        assert_eq!(utc_stamp(0), "19700101T000000Z");
        assert_eq!(utc_stamp(1_700_000_000), "20231114T221320Z");
    }

    #[cfg(unix)]
    #[test]
    fn private_files_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("council-test-{}", std::process::id()));
        let path = dir.join("keys.json");
        write_private(&path, "{\"k\":\"v\"}").unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        write_private(&path, "second").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "second");
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn council_keys_migrate_to_secure_store_and_clear_plaintext() {
        let dir = std::env::temp_dir().join(format!("council-secrets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let legacy = dir.join("keys.json");
        std::fs::write(
            &legacy,
            r#"{"GROQ_API_KEY":"gsk-old","CLOUDFLARE_ACCOUNT_ID":"acc1"}"#,
        )
        .unwrap();
        let store = secrets::Store::memory();
        let keys = load_keys(&store, &legacy);
        assert_eq!(
            keys.get("GROQ_API_KEY").map(String::as_str),
            Some("gsk-old")
        );
        assert_eq!(
            keys.get("CLOUDFLARE_ACCOUNT_ID").map(String::as_str),
            Some("acc1")
        );
        assert_eq!(
            store
                .get(&secrets::council_account("GROQ_API_KEY"))
                .as_deref(),
            Some("gsk-old")
        );
        assert!(
            !legacy.exists(),
            "legacy plaintext keys.json must be removed after migration"
        );

        let mut next = keys.clone();
        next.remove("GROQ_API_KEY");
        next.insert("COHERE_API_KEY".into(), "co-new".into());
        save_keys(&store, &next, &legacy).unwrap();
        assert_eq!(store.get(&secrets::council_account("GROQ_API_KEY")), None);
        assert_eq!(
            store
                .get(&secrets::council_account("CLOUDFLARE_ACCOUNT_ID"))
                .as_deref(),
            Some("acc1")
        );
        assert_eq!(
            store
                .get(&secrets::council_account("COHERE_API_KEY"))
                .as_deref(),
            Some("co-new")
        );
        assert!(
            !legacy.exists(),
            "saving keys must not recreate plaintext keys.json"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn catalog_ids_unique_and_https() {
        let mut ids: Vec<&str> = DEFS.iter().map(|d| d.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), DEFS.len());
        assert!(DEFS
            .iter()
            .all(|d| d.base_url.starts_with("https://") && d.keys_url.starts_with("https://")));
    }

    #[test]
    fn chair_prompt_is_capped() {
        let big = "x".repeat(CHAIR_ANSWER_CAP * 2);
        let items: Vec<ReceiptItem> = (0..6).map(|i| item(&format!("s{i}"), true, &big)).collect();
        let refs: Vec<&ReceiptItem> = items.iter().collect();
        let p = chair_prompt("q?", &refs);
        assert!(p.contains("size cap"));
        assert!(p.len() < CHAIR_TOTAL_CAP + 2_000);
    }
}
