//! Secure storage for the gateway token and provider (council) keys.
//!
//! Desktop: values live in the OS keychain through the `keyring` crate (service
//! `Hermes-Agent-Rs`, account `gateway-token` or `council:<NAME>`). If the keychain is
//! unavailable (headless Linux, no secret-service daemon, locked session bus) the value
//! falls back to a 0600 file under `<config>/hermes-mobile/secrets/<account>.secret`.
//! Android: app-private files dir with 0600 permissions; moving this to the Android Keystore
//! (EncryptedSharedPreferences) is the next step.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[cfg(not(target_os = "android"))]
use crate::home_dir;

#[cfg_attr(target_os = "android", allow(dead_code))]
const SERVICE: &str = "Hermes-Agent-Rs";
pub(crate) const GATEWAY_ACCOUNT: &str = "gateway-token";

pub(crate) fn council_account(name: &str) -> String {
    format!("council:{name}")
}

#[derive(Clone)]
pub(crate) struct Store {
    kind: Kind,
}

#[derive(Clone)]
enum Kind {
    /// OS keychain on desktop, with 0600 file fallback under `config_dir()/secrets`.
    #[cfg_attr(target_os = "android", allow(dead_code))]
    Os,
    /// Explicit 0600 file directory (Android app-private dir, tests).
    File(PathBuf),
    /// In-memory store for tests.
    #[allow(dead_code)]
    Memory(Arc<Mutex<HashMap<String, String>>>),
}

impl Store {
    /// Production store: OS keychain on desktop, 0600 app-private file on Android.
    pub(crate) fn open() -> Self {
        #[cfg(target_os = "android")]
        {
            let dir = config_dir()
                .map(|d| d.join("secrets"))
                .unwrap_or_else(|| PathBuf::from("/data/data/ai.hermes.mobile/files/secrets"));
            Self {
                kind: Kind::File(dir),
            }
        }
        #[cfg(not(target_os = "android"))]
        {
            Self { kind: Kind::Os }
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn file(dir: PathBuf) -> Self {
        Self {
            kind: Kind::File(dir),
        }
    }

    #[cfg(test)]
    pub(crate) fn memory() -> Self {
        Self {
            kind: Kind::Memory(Arc::new(Mutex::new(HashMap::new()))),
        }
    }

    pub(crate) fn get(&self, account: &str) -> Option<String> {
        match &self.kind {
            Kind::Memory(map) => map
                .lock()
                .ok()?
                .get(account)
                .cloned()
                .filter(|v| !v.is_empty()),
            Kind::File(dir) => read_private(dir, account),
            Kind::Os => {
                #[cfg(not(target_os = "android"))]
                {
                    match keyring::Entry::new(SERVICE, account).and_then(|e| e.get_password()) {
                        Ok(v) if !v.is_empty() => return Some(v),
                        Ok(_) => {}
                        Err(keyring::Error::NoEntry) => {}
                        Err(e) => log::warn!("keyring read {account} failed: {e}"),
                    }
                    // Keychain unavailable or entry missing: use the 0600 fallback if present.
                    config_dir().and_then(|d| read_private(&d.join("secrets"), account))
                }
                #[cfg(target_os = "android")]
                {
                    None
                }
            }
        }
    }

    pub(crate) fn set(&self, account: &str, value: &str) -> Result<(), String> {
        match &self.kind {
            Kind::Memory(map) => {
                map.lock()
                    .map_err(|_| "secret store lock poisoned".to_string())?
                    .insert(account.to_string(), value.to_string());
                Ok(())
            }
            Kind::File(dir) => write_private(dir, account, value).map_err(|e| e.to_string()),
            Kind::Os => {
                #[cfg(not(target_os = "android"))]
                {
                    let dir = config_dir().map(|d| d.join("secrets"));
                    match keyring::Entry::new(SERVICE, account).and_then(|e| e.set_password(value))
                    {
                        Ok(()) => {
                            // Drop any stale fallback copy so there is only one copy of the secret.
                            if let Some(dir) = &dir {
                                let _ = remove_private(dir, account);
                            }
                            Ok(())
                        }
                        Err(e) => {
                            log::warn!(
                                "keyring write {account} failed ({e}); using 0600 file fallback"
                            );
                            let dir = dir.ok_or_else(|| {
                                format!("keychain failed ({e}) and no config dir")
                            })?;
                            write_private(&dir, account, value).map_err(|io| {
                                format!("keychain failed ({e}); file fallback failed: {io}")
                            })
                        }
                    }
                }
                #[cfg(target_os = "android")]
                {
                    let _ = value;
                    Err("unsupported store".into())
                }
            }
        }
    }

    pub(crate) fn delete(&self, account: &str) -> Result<(), String> {
        match &self.kind {
            Kind::Memory(map) => {
                if let Ok(mut map) = map.lock() {
                    map.remove(account);
                }
                Ok(())
            }
            Kind::File(dir) => remove_private(dir, account).map_err(|e| e.to_string()),
            Kind::Os => {
                #[cfg(not(target_os = "android"))]
                {
                    let kr = match keyring::Entry::new(SERVICE, account)
                        .and_then(|e| e.delete_credential())
                    {
                        Ok(()) => Ok(()),
                        Err(keyring::Error::NoEntry) => Ok(()),
                        Err(e) => Err(e),
                    };
                    let fl = config_dir().map(|d| remove_private(&d.join("secrets"), account));
                    match (kr, fl) {
                        (Ok(()), Some(Err(e))) => Err(e.to_string()),
                        (Ok(()), _) => Ok(()),
                        (Err(_), Some(Ok(()))) => Ok(()),
                        (Err(e), _) => Err(e.to_string()),
                    }
                }
                #[cfg(target_os = "android")]
                {
                    Ok(())
                }
            }
        }
    }
}

/// App config dir: Android files dir (`getFilesDir()`), Windows `%APPDATA%/hermes-mobile`,
/// macOS `~/Library/Application Support/hermes-mobile`, Linux `$XDG_CONFIG_HOME` or `~/.config`.
pub(crate) fn config_dir() -> Option<PathBuf> {
    #[cfg(target_os = "android")]
    {
        android_files_dir()
    }
    #[cfg(windows)]
    {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .or_else(|| home_dir().map(|h| h.join("AppData").join("Roaming")))
            .map(|p| p.join("hermes-mobile"))
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        home_dir().map(|h| {
            h.join("Library")
                .join("Application Support")
                .join("hermes-mobile")
        })
    }
    #[cfg(all(
        unix,
        not(target_os = "macos"),
        not(target_os = "ios"),
        not(target_os = "android")
    ))]
    {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| home_dir().map(|h| h.join(".config")))?;
        Some(base.join("hermes-mobile"))
    }
}

/// App-private files dir on Android (`getFilesDir()`), where the app may write without permissions.
#[cfg(target_os = "android")]
fn android_files_dir() -> Option<PathBuf> {
    use jni::objects::{JObject, JString};
    let ctx = ndk_context::android_context();
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }.ok()?;
    let mut env = vm.attach_current_thread().ok()?;
    let activity = unsafe { JObject::from_raw(ctx.context().cast()) };
    let f = env
        .call_method(&activity, "getFilesDir", "()Ljava/io/File;", &[])
        .ok()?
        .l()
        .ok()?;
    if f.is_null() {
        return None;
    }
    let path = env
        .call_method(&f, "getAbsolutePath", "()Ljava/lang/String;", &[])
        .ok()?
        .l()
        .ok()?;
    let s = env
        .call_method(&path, "toString", "()Ljava/lang/String;", &[])
        .ok()?
        .l()
        .ok()?;
    let js = JString::from(s);
    let out: String = env.get_string(&js).ok()?.into();
    Some(PathBuf::from(out))
}

fn sanitize(account: &str) -> String {
    account
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn secret_path(dir: &Path, account: &str) -> PathBuf {
    dir.join(format!("{}.secret", sanitize(account)))
}

fn read_private(dir: &Path, account: &str) -> Option<String> {
    std::fs::read_to_string(secret_path(dir, account))
        .ok()
        .filter(|v| !v.is_empty())
}

fn write_private(dir: &Path, account: &str, value: &str) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    let path = secret_path(dir, account);
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&tmp)?;
    f.write_all(value.as_bytes())?;
    f.sync_all().ok();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    // Windows rename does not replace an existing destination.
    let _ = std::fs::remove_file(&path);
    std::fs::rename(&tmp, path)
}

fn remove_private(dir: &Path, account: &str) -> std::io::Result<()> {
    match std::fs::remove_file(secret_path(dir, account)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Non-secret user settings next to the secret store: `config_dir()/prefs.json`. Written on
/// Connect and field edits because eframe's storage has no path on Android and never saves there.
pub(crate) fn prefs_path() -> Option<PathBuf> {
    config_dir().map(|d| d.join("prefs.json"))
}

fn read_prefs(path: &Path) -> serde_json::Map<String, serde_json::Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn load_pref_in(path: &Path, key: &str) -> Option<String> {
    read_prefs(path)
        .get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn store_pref_in(path: &Path, key: &str, value: &str) -> Result<(), String> {
    let dir = path.parent().ok_or_else(|| "bad prefs path".to_string())?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    let mut map = read_prefs(path);
    map.insert(
        key.to_string(),
        serde_json::Value::String(value.to_string()),
    );
    let out = serde_json::to_string_pretty(&serde_json::Value::Object(map))
        .map_err(|e| format!("prefs.json: {e}"))?;
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    {
        use std::io::Write;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(&tmp)
            .map_err(|e| format!("{}: {e}", tmp.display()))?;
        f.write_all(out.as_bytes())
            .map_err(|e| format!("{}: {e}", tmp.display()))?;
        f.sync_all().ok();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    let _ = std::fs::remove_file(path);
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Reads a string setting from `config_dir()/prefs.json`; None when missing or empty.
pub(crate) fn load_pref(key: &str) -> Option<String> {
    prefs_path().and_then(|p| load_pref_in(&p, key))
}

/// Merges `key = value` into `config_dir()/prefs.json`, keeping every other key.
pub(crate) fn store_pref(key: &str, value: &str) -> Result<(), String> {
    let path = prefs_path().ok_or_else(|| "no config dir".to_string())?;
    store_pref_in(&path, key, value)
}

/// Resolve the gateway token on startup: migrate a legacy plaintext token into the secure
/// store when present, otherwise read the stored token. A legacy value wins over an older
/// stored value because the user last typed it into the old plaintext settings.
pub(crate) fn adopt_gateway_token(store: &Store, legacy: &str) -> String {
    let legacy = legacy.trim();
    let existing = store.get(GATEWAY_ACCOUNT).unwrap_or_default();
    if !legacy.is_empty() {
        if legacy != existing {
            if let Err(e) = store.set(GATEWAY_ACCOUNT, legacy) {
                log::warn!("could not move legacy token into secure store: {e}");
            }
        }
        if let Some(v) = store.get(GATEWAY_ACCOUNT).filter(|v| !v.is_empty()) {
            return v;
        }
        return legacy.to_string();
    }
    existing
}

/// Defensive migration for a JSON settings file that still contains a plaintext `token`
/// field (prefs.json never stored one in the released builds, but older builds might have).
/// Moves the token into `store` and rewrites the file without it. Returns true when the file
/// was migrated and rewritten clean.
pub(crate) fn migrate_token_from_json(path: &Path, store: &Store) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    let Some(obj) = v.as_object_mut() else {
        return false;
    };
    if !obj.contains_key("token") {
        return false;
    }
    let tok = obj
        .remove("token")
        .and_then(|t| t.as_str().map(|s| s.trim().to_string()))
        .unwrap_or_default();
    if !tok.is_empty() {
        if let Err(e) = store.set(GATEWAY_ACCOUNT, &tok) {
            // Keep the file untouched so the token is not lost if the store fails.
            log::warn!("could not migrate token from {}: {e}", path.display());
            return false;
        }
    }
    let out = serde_json::to_string_pretty(&v).unwrap_or_default();
    match std::fs::write(path, out) {
        Ok(()) => true,
        Err(e) => {
            log::warn!("could not rewrite {} without token: {e}", path.display());
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hermes-secrets-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn store_round_trip_and_missing_key() {
        for store in [Store::memory(), Store::file(temp_dir("rt"))] {
            assert_eq!(store.get("gateway-token"), None, "missing key must be None");
            store.set("gateway-token", "tok-123").unwrap();
            assert_eq!(store.get("gateway-token").as_deref(), Some("tok-123"));
            store.set("gateway-token", "tok-456").unwrap();
            assert_eq!(store.get("gateway-token").as_deref(), Some("tok-456"));
            store.set("council:GROQ_API_KEY", "gsk").unwrap();
            assert_eq!(store.get("council:GROQ_API_KEY").as_deref(), Some("gsk"));
            store.delete("gateway-token").unwrap();
            assert_eq!(store.get("gateway-token"), None);
            assert_eq!(store.get("council:GROQ_API_KEY").as_deref(), Some("gsk"));
            store.delete("council:GROQ_API_KEY").unwrap();
            assert_eq!(store.get("council:GROQ_API_KEY"), None);
        }
    }

    #[cfg(unix)]
    #[test]
    fn file_store_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("perm").join("secrets");
        let store = Store::file(dir.clone());
        store.set("gateway-token", "secret").unwrap();
        let path = dir.join("gateway-token.secret");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "secret");
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }

    #[test]
    #[ignore = "touches the real OS keychain"]
    fn os_keyring_round_trip() {
        let store = Store::open();
        let account = format!("selftest-{}", std::process::id());
        store.set(&account, "tok-selftest").unwrap();
        assert_eq!(store.get(&account).as_deref(), Some("tok-selftest"));
        store.delete(&account).unwrap();
        assert_eq!(store.get(&account), None);
        let _ = remove_private(&config_dir().unwrap().join("secrets"), &account);
    }

    #[test]
    fn legacy_gateway_token_moves_into_store() {
        let store = Store::memory();
        assert_eq!(adopt_gateway_token(&store, " old-token "), "old-token");
        assert_eq!(store.get(GATEWAY_ACCOUNT).as_deref(), Some("old-token"));
        // Next startup: no legacy token, it comes from the store.
        assert_eq!(adopt_gateway_token(&store, ""), "old-token");
        // A newer plaintext value overrides the stored one.
        assert_eq!(adopt_gateway_token(&store, "new-token"), "new-token");
        assert_eq!(store.get(GATEWAY_ACCOUNT).as_deref(), Some("new-token"));
    }

    #[test]
    fn json_migration_clears_plaintext_token() {
        let dir = temp_dir("json");
        let path = dir.join("prefs.json");
        std::fs::write(
            &path,
            r#"{"preset":"noir","token":"sekrit-token","font_scale":1.0}"#,
        )
        .unwrap();
        let store = Store::memory();
        assert!(migrate_token_from_json(&path, &store));
        assert_eq!(store.get(GATEWAY_ACCOUNT).as_deref(), Some("sekrit-token"));
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(
            !after.contains("sekrit-token"),
            "plaintext token must be gone: {after}"
        );
        let v: serde_json::Value = serde_json::from_str(&after).unwrap();
        assert!(v.get("token").is_none());
        assert_eq!(v["preset"], "noir");
        assert_eq!(v["font_scale"], 1.0);
        // Second pass is a no-op.
        assert!(!migrate_token_from_json(&path, &store));
    }

    #[test]
    fn prefs_json_round_trip_keeps_other_keys() {
        let dir = temp_dir("prefs");
        let path = dir.join("prefs.json");
        assert_eq!(load_pref_in(&path, "base_url"), None);
        store_pref_in(&path, "base_url", "https://your-pc.your-tailnet.ts.net").unwrap();
        store_pref_in(&path, "other", "keep").unwrap();
        assert_eq!(
            load_pref_in(&path, "base_url").as_deref(),
            Some("https://your-pc.your-tailnet.ts.net")
        );
        assert_eq!(load_pref_in(&path, "other").as_deref(), Some("keep"));
        store_pref_in(&path, "base_url", "http://100.1.2.3:9120").unwrap();
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["base_url"], "http://100.1.2.3:9120");
        assert_eq!(v["other"], "keep");
        assert_eq!(load_pref_in(&path, "missing"), None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
}
