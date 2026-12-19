//! Platform helpers: JNI on Android, harmless no-ops on desktop. WORKER-OWNED FILE (see WORKERS.md).
//!
//! Why a DEX: NativeActivity never forwards activity results (file picker, camera, speech) to
//! native code, and Rust cannot subclass a Java Fragment. `tools/android-helper/ai/hermes/platform/Bridge.java`
//! (compiled by `build-dex.sh`) is embedded below as base64, loaded with InMemoryDexClassLoader
//! (API 26 = our min sdk), and parks results in static fields that Rust polls over JNI.
//! If the DEX cannot load, every helper that needs it fails with a real message in `last_error()`.
//!
//! Blocking helpers (`pick_file`, `scan_qr`, `voice::dictate`) wait for the user: call them on a
//! worker thread, or use the `*_async` wrappers that return a channel. Never call them from the UI thread.
use std::sync::mpsc::Receiver;
use std::sync::Mutex;

static LAST_ERROR: Mutex<String> = Mutex::new(String::new());

fn set_error(e: impl Into<String>) {
    if let Ok(mut g) = LAST_ERROR.lock() {
        *g = e.into();
    }
}

/// Why the last helper returned nothing/false (for the status line). Empty if it was a plain cancel.
pub(crate) fn last_error() -> String {
    LAST_ERROR.lock().map(|g| g.clone()).unwrap_or_default()
}

/// Window insets in egui points: system bars (status bar, gesture/nav bar) plus the display
/// cutout, per side. The phone UI pads the bottom nav, the composer and the header with these so
/// nothing sits under the gesture pill or the camera cutout. Desktop: all zero.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(crate) struct Insets {
    pub(crate) top: f32,
    pub(crate) bottom: f32,
    pub(crate) left: f32,
    pub(crate) right: f32,
}

#[cfg(target_os = "android")]
#[derive(Clone, Copy, Debug)]
pub(crate) struct PxInsets {
    pub(crate) top: f32,
    pub(crate) bottom: f32,
    pub(crate) left: f32,
    pub(crate) right: f32,
}

/// Conservative fallback when the window does not report insets (status bar + 24dp gesture bar).
#[cfg(target_os = "android")]
const FALLBACK_INSET_POINTS: f32 = 24.0;

/// The Java NativeActivity jobject. On Android this is our own leaked JNI global ref, valid for
/// the process lifetime (never the raw ref owned by android-activity, which dies on recreate).
#[cfg(any(target_os = "android", test))]
static ACTIVITY: std::sync::atomic::AtomicPtr<std::ffi::c_void> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

/// Stores the activity pointer only when `keepalive` returns an owned reference for it. Null
/// pointers and failed keepalives leave the previous pointer untouched.
#[cfg(any(target_os = "android", test))]
fn publish_activity(
    ptr: *mut std::ffi::c_void,
    keepalive: impl FnOnce(*mut std::ffi::c_void) -> Option<*mut std::ffi::c_void>,
) -> bool {
    if ptr.is_null() {
        return false;
    }
    match keepalive(ptr) {
        Some(owned) if !owned.is_null() => {
            ACTIVITY.store(owned, std::sync::atomic::Ordering::Release);
            true
        }
        _ => false,
    }
}

#[cfg(target_os = "android")]
pub(crate) fn set_activity(ptr: *mut std::ffi::c_void) {
    use jni::objects::JObject;
    use jni::JavaVM;
    // Own a JNI global ref of the current activity. android-activity's ref is dropped with its
    // AndroidApp (activity recreate); a cached raw jobject then goes stale (serial number reused)
    // and `window_insets` aborts the app in GetObjectClass. Leaking one ref per activity start
    // keeps the cached pointer valid for the process lifetime.
    publish_activity(ptr, |ptr| {
        let ctx = ndk_context::android_context();
        let vm = unsafe { JavaVM::from_raw(ctx.vm().cast()) }.ok()?;
        let env = vm.attach_current_thread().ok()?;
        let activity = unsafe { JObject::from_raw(ptr as jni::sys::jobject) };
        let gref = env.new_global_ref(activity).ok()?;
        let raw = gref.as_obj().as_raw();
        std::mem::forget(gref); // our ref: never DeleteGlobalRef; the ptr stays valid
        Some(raw as *mut std::ffi::c_void)
    });
}

#[cfg(target_os = "android")]
fn cached_insets_px() -> Option<PxInsets> {
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};
    // (last query attempt, last good value). Throttles both successes and failures to 1 Hz.
    static CACHE: OnceLock<Mutex<(Option<Instant>, Option<PxInsets>)>> = OnceLock::new();
    let lock = CACHE.get_or_init(|| Mutex::new((None, None)));
    let mut g = match lock.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    if let Some(at) = g.0 {
        if at.elapsed() < Duration::from_secs(1) {
            return g.1;
        }
    }
    // Keep the last known value when a single query fails (activity recreating, rotation).
    if let Some(v) = jni_impl::window_insets() {
        g.1 = Some(v);
    }
    g.0 = Some(Instant::now());
    g.1
}

/// System-bar / cutout insets in egui points for the current frame. `ppp` is
/// `ctx.pixels_per_point()` (Android reports pixels, egui lays out in points). Cached once a
/// second so rotation (cutout on a side, nav bar at the bottom) is picked up. Desktop: zero.
pub(crate) fn safe_inset(ppp: f32) -> Insets {
    #[cfg(target_os = "android")]
    {
        let ppp = if ppp.is_finite() && ppp > 0.0 {
            ppp
        } else {
            1.0
        };
        return match cached_insets_px() {
            Some(i) => Insets {
                top: i.top / ppp,
                bottom: i.bottom / ppp,
                left: i.left / ppp,
                right: i.right / ppp,
            },
            None => Insets {
                top: FALLBACK_INSET_POINTS,
                bottom: FALLBACK_INSET_POINTS,
                ..Default::default()
            },
        };
    }
    #[cfg(target_os = "ios")]
    {
        // eframe/egui gets no safe-area insets on iOS; reserve the notch/Dynamic Island status
        // bar and home indicator so the header title never sits under the clock.
        let _ = ppp;
        return Insets {
            top: 54.0,
            bottom: 34.0,
            ..Default::default()
        };
    }
    #[allow(unreachable_code)]
    {
        let _ = ppp;
        Insets::default()
    }
}

/// Posts a system notification. Returns true if shown. On Android 13+ the first call raises the
/// POST_NOTIFICATIONS prompt and returns false; later calls show once the user allowed it.
pub(crate) fn notify(title: &str, body: &str) -> bool {
    #[cfg(target_os = "android")]
    {
        return jni_impl::notify(title, body);
    }
    #[allow(unreachable_code)]
    {
        let _ = (title, body);
        false
    }
}

/// Opens the system file picker; returns (file name, bytes) of the chosen file (max 25 MB).
/// Blocking: run on a worker thread. None = cancelled or failed (see `last_error`).
#[allow(dead_code)] // called from composer.rs under cfg(android)
pub(crate) fn pick_file() -> Option<(String, Vec<u8>)> {
    #[cfg(target_os = "android")]
    {
        return jni_impl::pick_file();
    }
    #[allow(unreachable_code)]
    None
}

/// Non-blocking `pick_file`: poll the receiver with `try_recv()` each frame.
#[allow(dead_code)]
pub(crate) fn pick_file_async() -> Receiver<Option<(String, Vec<u8>)>> {
    spawn(pick_file)
}

/// Opens a URL in the system browser. Only http, https and mailto are allowed.
pub(crate) fn open_url(url: &str) -> bool {
    if !url_allowed(url) {
        set_error("only http, https and mailto links can be opened");
        return false;
    }
    #[cfg(target_os = "android")]
    {
        return jni_impl::open_url(url);
    }
    #[allow(unreachable_code)]
    false
}

fn url_allowed(url: &str) -> bool {
    let u = url.trim().to_ascii_lowercase();
    u.starts_with("http://") || u.starts_with("https://") || u.starts_with("mailto:")
}

/// Text on the clipboard (egui has none on Android). Desktop: None, egui handles paste there.
#[allow(dead_code)]
pub(crate) fn clipboard() -> Option<String> {
    #[cfg(target_os = "android")]
    {
        return jni_impl::clipboard();
    }
    #[allow(unreachable_code)]
    None
}

/// Scans a QR code: opens the system camera app, the user takes one photo of the code, we decode
/// it with `rqrr` and delete the photo again (it holds the pairing token). Blocking: worker thread.
/// There is no live preview: that needs Camera2 callbacks, which need more Java than this glue has.
/// Fallback for a failed scan: the caller can offer `clipboard()`.
pub(crate) fn scan_qr() -> Option<String> {
    #[cfg(target_os = "android")]
    {
        return jni_impl::scan_qr();
    }
    #[allow(unreachable_code)]
    None
}

/// Non-blocking `scan_qr`.
#[allow(dead_code)]
pub(crate) fn scan_qr_async() -> Receiver<Option<String>> {
    spawn(scan_qr)
}

/// Decodes the first QR code in an 8-bit grayscale image. Pure Rust, runs everywhere.
#[allow(dead_code)] // scan_qr (android) + tests
pub(crate) fn decode_qr(width: usize, height: usize, luma: &[u8]) -> Result<String, String> {
    if luma.len() != width * height || width == 0 {
        return Err("bad image size".into());
    }
    let mut img =
        rqrr::PreparedImage::prepare_from_greyscale(width, height, |x, y| luma[y * width + x]);
    let grids = img.detect_grids();
    if grids.is_empty() {
        return Err("no QR code found in the photo".into());
    }
    let mut last = String::new();
    for g in grids {
        match g.decode() {
            Ok((_meta, text)) => return Ok(text),
            Err(e) => last = format!("{e:?}"),
        }
    }
    Err(format!("QR code found but unreadable: {last}"))
}

#[allow(dead_code)] // used by the *_async helpers
fn spawn<T: Send + 'static>(f: fn() -> T) -> Receiver<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx
}

// ── voice plumbing used by voice.rs ───────────────────────────────────────────────────────
/// Starts Google's recogniser dialog and waits for its text. Blocking: worker thread.
pub(crate) fn dictate() -> Option<String> {
    #[cfg(target_os = "android")]
    {
        return jni_impl::dictate();
    }
    #[allow(unreachable_code)]
    {
        set_error("dictation needs the Android app");
        None
    }
}

/// Speaks text with Android TextToSpeech. False off Android or if the engine is missing.
pub(crate) fn speak(text: &str) -> bool {
    #[cfg(target_os = "android")]
    {
        return jni_impl::speak(text);
    }
    #[allow(unreachable_code)]
    {
        let _ = text;
        false
    }
}

/// Stops speech output.
#[allow(dead_code)]
pub(crate) fn stop_speaking() {
    #[cfg(target_os = "android")]
    jni_impl::stop_speaking();
}

#[cfg(target_os = "android")]
mod jni_impl {
    use super::set_error;
    use jni::objects::{GlobalRef, JByteArray, JClass, JObject, JString, JValue};
    use jni::{JNIEnv, JavaVM};
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};

    static BRIDGE: OnceLock<Result<GlobalRef, String>> = OnceLock::new();

    /// Runs `f` on an attached thread with the activity. JNI exceptions are cleared and reported.
    fn with_env<T>(f: impl FnOnce(&mut JNIEnv, &JObject) -> Result<T, String>) -> Option<T> {
        let ctx = ndk_context::android_context();
        let vm = match unsafe { JavaVM::from_raw(ctx.vm().cast()) } {
            Ok(v) => v,
            Err(e) => return fail(format!("no JVM: {e}")),
        };
        let mut env = match vm.attach_current_thread() {
            Ok(e) => e,
            Err(e) => return fail(format!("cannot attach to the JVM: {e}")),
        };
        // The pointer is the Activity (the same assumption the old clipboard helper made).
        let activity = unsafe { JObject::from_raw(ctx.context().cast()) };
        let r = f(&mut env, &activity);
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_describe();
            let _ = env.exception_clear();
        }
        match r {
            Ok(v) => Some(v),
            Err(e) => fail(e),
        }
    }

    fn fail<T>(e: String) -> Option<T> {
        log::warn!("android helper: {e}");
        set_error(e);
        None
    }

    fn je<E: std::fmt::Display>(e: E) -> String {
        e.to_string()
    }

    fn b64(s: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(s.len() * 3 / 4);
        let (mut acc, mut bits) = (0u32, 0);
        for c in s.bytes() {
            let v = match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => continue,
            };
            acc = (acc << 6) | v as u32;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((acc >> bits) as u8);
                acc &= (1 << bits) - 1;
            }
        }
        out
    }

    /// Loads Bridge from the embedded DEX once and calls Bridge.init(activity).
    fn bridge(env: &mut JNIEnv, activity: &JObject) -> Result<JClass<'static>, String> {
        let g = BRIDGE.get_or_init(|| {
            let mut load = || -> Result<GlobalRef, String> {
                let dex = b64(super::DEX_B64);
                let arr = env.byte_array_from_slice(&dex).map_err(je)?;
                let buf = env
                    .call_static_method(
                        "java/nio/ByteBuffer",
                        "wrap",
                        "([B)Ljava/nio/ByteBuffer;",
                        &[JValue::Object(&arr)],
                    )
                    .map_err(je)?
                    .l()
                    .map_err(je)?;
                let parent = env
                    .call_method(activity, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])
                    .map_err(je)?
                    .l()
                    .map_err(je)?;
                let loader = env
                    .new_object(
                        "dalvik/system/InMemoryDexClassLoader",
                        "(Ljava/nio/ByteBuffer;Ljava/lang/ClassLoader;)V",
                        &[JValue::Object(&buf), JValue::Object(&parent)],
                    )
                    .map_err(je)?;
                let name = env.new_string("ai.hermes.platform.Bridge").map_err(je)?;
                let cls = env
                    .call_method(
                        &loader,
                        "loadClass",
                        "(Ljava/lang/String;)Ljava/lang/Class;",
                        &[JValue::Object(&name)],
                    )
                    .map_err(je)?
                    .l()
                    .map_err(je)?;
                env.call_static_method(
                    JClass::from(env.new_local_ref(&cls).map_err(je)?),
                    "init",
                    "(Landroid/app/Activity;)V",
                    &[JValue::Object(activity)],
                )
                .map_err(je)?;
                env.new_global_ref(cls).map_err(je)
            };
            load().map_err(|e| format!("helper DEX did not load: {e}"))
        });
        match g {
            Ok(g) => {
                let local = env.new_local_ref(g.as_obj()).map_err(je)?;
                // SAFETY: the object is a java.lang.Class; the lifetime is tied to this attach scope only.
                Ok(unsafe {
                    std::mem::transmute::<JClass<'_>, JClass<'static>>(JClass::from(local))
                })
            }
            Err(e) => Err(e.clone()),
        }
    }

    fn call(
        env: &mut JNIEnv,
        cls: &JClass,
        name: &str,
        sig: &str,
        args: &[JValue],
    ) -> Result<(), String> {
        env.call_static_method(cls, name, sig, args)
            .map(|_| ())
            .map_err(|e| format!("{name}: {e}"))
    }
    fn int_field(env: &mut JNIEnv, cls: &JClass, name: &str) -> Result<i32, String> {
        env.get_static_field(cls, name, "I")
            .and_then(|v| v.i())
            .map_err(je)
    }
    fn str_field(env: &mut JNIEnv, cls: &JClass, name: &str) -> Result<Option<String>, String> {
        let o = env
            .get_static_field(cls, name, "Ljava/lang/String;")
            .and_then(|v| v.l())
            .map_err(je)?;
        if o.is_null() {
            return Ok(None);
        }
        let s: String = env.get_string(&JString::from(o)).map_err(je)?.into();
        Ok(Some(s))
    }
    fn bytes_field(env: &mut JNIEnv, cls: &JClass, name: &str) -> Result<Option<Vec<u8>>, String> {
        let o = env
            .get_static_field(cls, name, "[B")
            .and_then(|v| v.l())
            .map_err(je)?;
        if o.is_null() {
            return Ok(None);
        }
        Ok(Some(
            env.convert_byte_array(JByteArray::from(o)).map_err(je)?,
        ))
    }

    /// Polls `<state>` until it leaves 1 (pending) or the timeout hits. Returns the final state.
    fn wait_state(state: &str, timeout: Duration) -> Option<i32> {
        let end = Instant::now() + timeout;
        loop {
            let s = with_env(|env, a| {
                let c = bridge(env, a)?;
                int_field(env, &c, state)
            })?;
            if s != 1 {
                return Some(s);
            }
            if Instant::now() > end {
                return fail("timed out waiting for the system dialog".into());
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }

    pub fn pick_file() -> Option<(String, Vec<u8>)> {
        super::set_error("");
        with_env(|env, a| {
            let c = bridge(env, a)?;
            call(env, &c, "pickStart", "()V", &[])
        })?;
        if wait_state("pickState", Duration::from_secs(600))? != 2 {
            let e = with_env(|env, a| {
                let c = bridge(env, a)?;
                str_field(env, &c, "pickErr")
            })
            .flatten()
            .unwrap_or_default();
            if e != "cancelled" {
                set_error(format!("file picker failed: {e}"));
            }
            return None;
        }
        with_env(|env, a| {
            let c = bridge(env, a)?;
            let name = str_field(env, &c, "pickName")?.unwrap_or_else(|| "file".into());
            let data = bytes_field(env, &c, "pickData")?.ok_or("picker returned no data")?;
            Ok((name, data))
        })
    }

    pub fn scan_qr() -> Option<String> {
        super::set_error("");
        with_env(|env, a| {
            let c = bridge(env, a)?;
            call(env, &c, "camStart", "()V", &[])
        })?;
        if wait_state("camState", Duration::from_secs(300))? != 2 {
            let e = with_env(|env, a| {
                let c = bridge(env, a)?;
                str_field(env, &c, "camErr")
            })
            .flatten()
            .unwrap_or_default();
            if e != "cancelled" {
                set_error(format!("camera scan failed: {e}"));
            }
            return None;
        }
        let (w, h, luma) = with_env(|env, a| {
            let c = bridge(env, a)?;
            let w = int_field(env, &c, "camW")? as usize;
            let h = int_field(env, &c, "camH")? as usize;
            let l = bytes_field(env, &c, "camLuma")?.ok_or("camera returned no pixels")?;
            Ok((w, h, l))
        })?;
        match super::decode_qr(w, h, &luma) {
            Ok(t) => Some(t),
            Err(e) => fail(e),
        }
    }

    pub fn dictate() -> Option<String> {
        super::set_error("");
        with_env(|env, a| {
            let c = bridge(env, a)?;
            let lang = env.new_string("").map_err(je)?;
            call(
                env,
                &c,
                "sttStart",
                "(Ljava/lang/String;)V",
                &[JValue::Object(&lang)],
            )
        })?;
        if wait_state("sttState", Duration::from_secs(120))? != 2 {
            let e = with_env(|env, a| {
                let c = bridge(env, a)?;
                str_field(env, &c, "sttErr")
            })
            .flatten()
            .unwrap_or_default();
            if e != "cancelled" {
                set_error(format!("dictation failed: {e}"));
            }
            return None;
        }
        with_env(|env, a| {
            let c = bridge(env, a)?;
            str_field(env, &c, "sttText")?.ok_or_else(|| "no text".to_string())
        })
    }

    pub fn speak(text: &str) -> bool {
        with_env(|env, a| {
            let c = bridge(env, a)?;
            let s = env.new_string(text).map_err(je)?;
            call(
                env,
                &c,
                "speak",
                "(Ljava/lang/String;)V",
                &[JValue::Object(&s)],
            )
        })
        .is_some()
    }

    pub fn stop_speaking() {
        let _ = with_env(|env, a| {
            let c = bridge(env, a)?;
            call(env, &c, "stopSpeak", "()V", &[])
        });
    }

    pub fn notify(title: &str, body: &str) -> bool {
        with_env(|env, a| {
            let c = bridge(env, a)?;
            let (t, b) = (
                env.new_string(title).map_err(je)?,
                env.new_string(body).map_err(je)?,
            );
            let r = env
                .call_static_method(
                    &c,
                    "notifyUser",
                    "(Ljava/lang/String;Ljava/lang/String;)I",
                    &[JValue::Object(&t), JValue::Object(&b)],
                )
                .and_then(|v| v.i())
                .map_err(je)?;
            match r {
                1 => Ok(true),
                0 => Err(
                    "notifications are not allowed yet (permission prompt raised once)".to_string(),
                ),
                _ => Err("the notification could not be posted".to_string()),
            }
        })
        .unwrap_or(false)
    }

    pub fn open_url(url: &str) -> bool {
        with_env(|env, activity| {
            let s = env.new_string(url.trim()).map_err(je)?;
            let uri = env
                .call_static_method(
                    "android/net/Uri",
                    "parse",
                    "(Ljava/lang/String;)Landroid/net/Uri;",
                    &[JValue::Object(&s)],
                )
                .map_err(je)?
                .l()
                .map_err(je)?;
            let action = env.new_string("android.intent.action.VIEW").map_err(je)?;
            let intent = env
                .new_object(
                    "android/content/Intent",
                    "(Ljava/lang/String;Landroid/net/Uri;)V",
                    &[JValue::Object(&action), JValue::Object(&uri)],
                )
                .map_err(je)?;
            env.call_method(
                &intent,
                "addFlags",
                "(I)Landroid/content/Intent;",
                &[JValue::Int(0x1000_0000)],
            )
            .map_err(je)?; // NEW_TASK
            env.call_method(
                activity,
                "startActivity",
                "(Landroid/content/Intent;)V",
                &[JValue::Object(&intent)],
            )
            .map_err(|e| format!("no app can open this link: {e}"))?;
            Ok(())
        })
        .is_some()
    }

    /// Moved from lib.rs `android_clipboard`: same JNI calls.
    #[allow(dead_code)]
    pub fn clipboard() -> Option<String> {
        with_env(|env, activity| {
            let name = env.new_string("clipboard").map_err(je)?;
            let cm = env
                .call_method(
                    activity,
                    "getSystemService",
                    "(Ljava/lang/String;)Ljava/lang/Object;",
                    &[JValue::Object(&name)],
                )
                .map_err(je)?
                .l()
                .map_err(je)?;
            let clip = env
                .call_method(&cm, "getPrimaryClip", "()Landroid/content/ClipData;", &[])
                .map_err(je)?
                .l()
                .map_err(je)?;
            if clip.is_null() {
                return Err("the clipboard is empty".to_string());
            }
            let item = env
                .call_method(
                    &clip,
                    "getItemAt",
                    "(I)Landroid/content/ClipData$Item;",
                    &[JValue::Int(0)],
                )
                .map_err(je)?
                .l()
                .map_err(je)?;
            let text = env
                .call_method(&item, "getText", "()Ljava/lang/CharSequence;", &[])
                .map_err(je)?
                .l()
                .map_err(je)?;
            if text.is_null() {
                return Err("the clipboard holds no text".to_string());
            }
            let s = env
                .call_method(&text, "toString", "()Ljava/lang/String;", &[])
                .map_err(je)?
                .l()
                .map_err(je)?;
            Ok(String::from(env.get_string(&JString::from(s)).map_err(je)?))
        })
    }

    /// System-bar (status bar, gesture/nav bar) plus display-cutout insets in pixels.
    /// API 30+: `decorView.getRootWindowInsets().getInsets(systemBars() | displayCutout())`;
    /// API 26-29: the deprecated `getSystemWindowInset*` getters on the same object.
    pub fn window_insets() -> Option<super::PxInsets> {
        let ptr = super::ACTIVITY.load(std::sync::atomic::Ordering::Acquire);
        if ptr.is_null() {
            return fail("activity pointer not set yet".to_string());
        }
        // Non-owning local ref to the NativeActivity global ref; valid for the process lifetime.
        let act = unsafe { JObject::from_raw(ptr as jni::sys::jobject) };
        with_env(|env, _| {
            let window = env
                .call_method(&act, "getWindow", "()Landroid/view/Window;", &[])
                .map_err(je)?
                .l()
                .map_err(je)?;
            if window.is_null() {
                return Err("activity has no window".to_string());
            }
            let decor = env
                .call_method(&window, "getDecorView", "()Landroid/view/View;", &[])
                .map_err(je)?
                .l()
                .map_err(je)?;
            let insets = env
                .call_method(
                    &decor,
                    "getRootWindowInsets",
                    "()Landroid/view/WindowInsets;",
                    &[],
                )
                .map_err(je)?
                .l()
                .map_err(je)?;
            if insets.is_null() {
                return Err("window insets are not available yet".to_string());
            }
            let sdk = env
                .get_static_field("android/os/Build$VERSION", "SDK_INT", "I")
                .map_err(je)?
                .i()
                .map_err(je)?;
            if sdk >= 30 {
                let ty = env
                    .find_class("android/view/WindowInsets$Type")
                    .map_err(je)?;
                let bars = env
                    .call_static_method(&ty, "systemBars", "()I", &[])
                    .map_err(je)?
                    .i()
                    .map_err(je)?;
                let cutout = env
                    .call_static_method(&ty, "displayCutout", "()I", &[])
                    .map_err(je)?
                    .i()
                    .map_err(je)?;
                let r = env
                    .call_method(
                        &insets,
                        "getInsets",
                        "(I)Landroid/graphics/Insets;",
                        &[JValue::Int(bars | cutout)],
                    )
                    .map_err(je)?
                    .l()
                    .map_err(je)?;
                Ok(super::PxInsets {
                    top: int_getter(env, &r, "top")?,
                    bottom: int_getter(env, &r, "bottom")?,
                    left: int_getter(env, &r, "left")?,
                    right: int_getter(env, &r, "right")?,
                })
            } else {
                let mut read =
                    |name: &str| -> Result<f32, String> { int_getter(env, &insets, name) };
                Ok(super::PxInsets {
                    top: read("getSystemWindowInsetTop")?,
                    bottom: read("getSystemWindowInsetBottom")?,
                    left: read("getSystemWindowInsetLeft")?,
                    right: read("getSystemWindowInsetRight")?,
                })
            }
        })
    }

    /// `android.graphics.Insets` (API 30+) exposes public int fields; the legacy
    /// `WindowInsets` getters are methods. Try the field first, clear the NoSuchField exception,
    /// then fall back to the method.
    fn int_getter(env: &mut JNIEnv, obj: &JObject, name: &str) -> Result<f32, String> {
        if let Ok(f) = env.get_field(obj, name, "I") {
            if let Ok(v) = f.i() {
                return Ok(v.max(0) as f32);
            }
        }
        let _ = env.exception_clear();
        env.call_method(obj, name, "()I", &[])
            .map_err(je)?
            .i()
            .map(|v| v.max(0) as f32)
            .map_err(je)
    }
}

/// Bridge.dex, generated by tools/android-helper/build-dex.sh (javac + d8). Regenerate when Bridge.java changes.
#[allow(dead_code)]
const DEX_B64: &str = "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OwAbTGFpL2hlcm1lcy9wbGF0Zm9ybS9CcmlkZ2U7ABZMYW5kcm9pZC9hcHAvQWN0aXZpdHk7ABZMYW5kcm9pZC9hcHAvRnJhZ21lbnQ7AB1MYW5kcm9pZC9hcHAvRnJhZ21lbnRNYW5hZ2VyOwAhTGFuZHJvaWQvYXBwL0ZyYWdtZW50VHJhbnNhY3Rpb247ACdMYW5kcm9pZC9hcHAvTm90aWZpY2F0aW9uJEJpZ1RleHRTdHlsZTsAIkxhbmRyb2lkL2FwcC9Ob3RpZmljYXRpb24kQnVpbGRlcjsAIExhbmRyb2lkL2FwcC9Ob3RpZmljYXRpb24kU3R5bGU7ABpMYW5kcm9pZC9hcHAvTm90aWZpY2F0aW9uOwAhTGFuZHJvaWQvYXBwL05vdGlmaWNhdGlvbkNoYW5uZWw7ACFMYW5kcm9pZC9hcHAvTm90aWZpY2F0aW9uTWFuYWdlcjsAG0xhbmRyb2lkL2FwcC9QZW5kaW5nSW50ZW50OwAhTGFuZHJvaWQvY29udGVudC9Db250ZW50UmVzb2x2ZXI7AB9MYW5kcm9pZC9jb250ZW50L0NvbnRlbnRWYWx1ZXM7ABlMYW5kcm9pZC9jb250ZW50L0NvbnRleHQ7ABhMYW5kcm9pZC9jb250ZW50L0ludGVudDsAJExhbmRyb2lkL2NvbnRlbnQvcG0vQXBwbGljYXRpb25JbmZvOwAjTGFuZHJvaWQvY29udGVudC9wbS9QYWNrYWdlTWFuYWdlcjsAGUxhbmRyb2lkL2RhdGFiYXNlL0N1cnNvcjsAGUxhbmRyb2lkL2dyYXBoaWNzL0JpdG1hcDsAKExhbmRyb2lkL2dyYXBoaWNzL0JpdG1hcEZhY3RvcnkkT3B0aW9uczsAIExhbmRyb2lkL2dyYXBoaWNzL0JpdG1hcEZhY3Rvcnk7ABdMYW5kcm9pZC9ncmFwaGljcy9SZWN0OwARTGFuZHJvaWQvbmV0L1VyaTsAGkxhbmRyb2lkL29zL0J1aWxkJFZFUlNJT047ABNMYW5kcm9pZC9vcy9CdW5kbGU7ABdMYW5kcm9pZC9vcy9QYXJjZWxhYmxlOwAqTGFuZHJvaWQvcHJvdmlkZXIvTWVkaWFTdG9yZSRJbWFnZXMkTWVkaWE7ADBMYW5kcm9pZC9zcGVlY2gvdHRzL1RleHRUb1NwZWVjaCRPbkluaXRMaXN0ZW5lcjsAIUxhbmRyb2lkL3NwZWVjaC90dHMvVGV4dFRvU3BlZWNoOwAiTGRhbHZpay9hbm5vdGF0aW9uL0VuY2xvc2luZ0NsYXNzOwAjTGRhbHZpay9hbm5vdGF0aW9uL0VuY2xvc2luZ01ldGhvZDsAHkxkYWx2aWsvYW5ub3RhdGlvbi9Jbm5lckNsYXNzOwAhTGRhbHZpay9hbm5vdGF0aW9uL01lbWJlckNsYXNzZXM7ACRMZGFsdmlrL2Fubm90YXRpb24vTWV0aG9kUGFyYW1ldGVyczsAHUxkYWx2aWsvYW5ub3RhdGlvbi9TaWduYXR1cmU7ABpMZGFsdmlrL2Fubm90YXRpb24vVGhyb3dzOwAfTGphdmEvaW8vQnl0ZUFycmF5T3V0cHV0U3RyZWFtOwAVTGphdmEvaW8vSW5wdXRTdHJlYW07ABhMamF2YS9sYW5nL0NoYXJTZXF1ZW5jZTsAFUxqYXZhL2xhbmcvRXhjZXB0aW9uOwAQTGphdmEvbGFuZy9NYXRoOwASTGphdmEvbGFuZy9PYmplY3Q7ABRMamF2YS9sYW5nL1J1bm5hYmxlOwASTGphdmEvbGFuZy9TdHJpbmc7ABlMamF2YS9sYW5nL1N0cmluZ0J1aWxkZXI7ABJMamF2YS9sYW5nL1N5c3RlbTsAFUxqYXZhL3V0aWwvQXJyYXlMaXN0OwASTGphdmEvdXRpbC9Mb2NhbGU7AAlNQVhfQllURVMAB1JFUV9DQU0ACVJFUV9OT1RJRgAIUkVRX1BJQ0sAB1JFUV9TVFQAB1NES19JTlQAAVYAAlZJAARWSUlMAANWSUwABFZJTEwAAlZMAANWTEkABFZMSUkACFZMSUlJSUlJAANWTEwABFZMTEkAAVoAAlpaAAJbQgACW0kAE1tMamF2YS9sYW5nL1N0cmluZzsADV9kaXNwbGF5X25hbWUACmFjY2VzcyQwMDAACmFjY2VzcyQwMDIACmFjY2VzcyQxMDAACmFjY2VzcyQxMDIACmFjY2VzcyQyMDAACmFjY2VzcyQzMDAACmFjY2VzcyQ0MDAACmFjY2VzcyQ1MDAACmFjY2VzcyQ2MDAACmFjY2VzcyQ3MDAACmFjY2VzcyQ3MDIACmFjY2VzcyQ4MDAACmFjY2VzcyQ4MDIACmFjY2VzcyQ5MDAACmFjY2VzcyQ5MDIAC2FjY2Vzc0ZsYWdzAANhY3QAA2FkZAALYWRkQ2F0ZWdvcnkAI2FuZHJvaWQuaW50ZW50LmFjdGlvbi5PUEVOX0RPQ1VNRU5UACBhbmRyb2lkLmludGVudC5jYXRlZ29yeS5PUEVOQUJMRQAiYW5kcm9pZC5tZWRpYS5hY3Rpb24uSU1BR0VfQ0FQVFVSRQAlYW5kcm9pZC5wZXJtaXNzaW9uLlBPU1RfTk9USUZJQ0FUSU9OUwAmYW5kcm9pZC5zcGVlY2guYWN0aW9uLlJFQ09HTklaRV9TUEVFQ0gAHWFuZHJvaWQuc3BlZWNoLmV4dHJhLkxBTkdVQUdFACNhbmRyb2lkLnNwZWVjaC5leHRyYS5MQU5HVUFHRV9NT0RFTAAgYW5kcm9pZC5zcGVlY2guZXh0cmEuTUFYX1JFU1VMVFMAHGFuZHJvaWQuc3BlZWNoLmV4dHJhLlJFU1VMVFMABmFwcGVuZAAQYmVnaW5UcmFuc2FjdGlvbgAHYmlnVGV4dAAFYnVpbGQABmNhbUVycgAEY2FtSAAHY2FtTHVtYQAIY2FtU3RhcnQACGNhbVN0YXRlAAdjYW1UZXh0AAZjYW1VcmkABGNhbVcACWNhbmNlbGxlZAAaY2Fubm90IGNyZWF0ZSBhIHBob3RvIHNsb3QAFGNhbm5vdCBvcGVuIHRoZSBmaWxlABNjaGVja1NlbGZQZXJtaXNzaW9uAAVjbG9zZQAXY29tbWl0QWxsb3dpbmdTdGF0ZUxvc3MAGWNyZWF0ZU5vdGlmaWNhdGlvbkNoYW5uZWwAEWN1cnJlbnRUaW1lTWlsbGlzAAxkZWNvZGVTdHJlYW0ABmRlbGV0ZQAHZG9uZUNhbQAIZG9uZVBpY2sAB2RvbmVTdHQABGZhaWwABGZpbGUAGWZpbGUgaXMgbGFyZ2VyIHRoYW4gMjUgTUIABmZpbmlzaAAJZnJlZV9mb3JtAANnZXQAC2dldEFjdGl2aXR5ABVnZXRBcHBsaWNhdGlvbkNvbnRleHQAEmdldEFwcGxpY2F0aW9uSW5mbwAOZ2V0Q29sdW1uSW5kZXgAEmdldENvbnRlbnRSZXNvbHZlcgAHZ2V0RGF0YQAKZ2V0RGVmYXVsdAASZ2V0RnJhZ21lbnRNYW5hZ2VyAAlnZXRIZWlnaHQAGWdldExhdW5jaEludGVudEZvclBhY2thZ2UAEWdldFBhY2thZ2VNYW5hZ2VyAA5nZXRQYWNrYWdlTmFtZQAJZ2V0UGl4ZWxzAAlnZXRTdHJpbmcAF2dldFN0cmluZ0FycmF5TGlzdEV4dHJhABBnZXRTeXN0ZW1TZXJ2aWNlAAhnZXRXaWR0aAAGaGVybWVzAAxoZXJtZXMtaG9zdC0AEmhlcm1lcy1xci1zY2FuLmpwZwAEaWNvbgAKaW1hZ2UvanBlZwASaW5KdXN0RGVjb2RlQm91bmRzAAxpblNhbXBsZVNpemUABGluaXQABmluc2VydAAHaXNFbXB0eQAKaXNTcGVha2luZwAGbGF1bmNoAAZsZW5ndGgAA21heAAJbWltZV90eXBlAAttb3ZlVG9GaXJzdAAEbmFtZQAFbmFtZXMAEm5vdGhpbmcgcmVjb2duaXNlZAAKbm90aWZBc2tlZAAMbm90aWZpY2F0aW9uAAZub3RpZnkACm5vdGlmeVVzZXIAEG9uQWN0aXZpdHlSZXN1bHQACG9uQ3JlYXRlAAZvbkluaXQAGm9uUmVxdWVzdFBlcm1pc3Npb25zUmVzdWx0AA9vcGVuSW5wdXRTdHJlYW0ACW91dEhlaWdodAAIb3V0V2lkdGgABm91dHB1dAANcGVuZGluZ0ludGVudAAKcGVuZGluZ1JlcQAIcGlja0RhdGEAB3BpY2tFcnIACHBpY2tOYW1lAAlwaWNrU3RhcnQACXBpY2tTdGF0ZQADcHV0AAhwdXRFeHRyYQAFcXVlcnkABHJlYWQABnJlbW92ZQAScmVxdWVzdFBlcm1pc3Npb25zAANydW4ADXJ1bk9uVWlUaHJlYWQADXNldEF1dG9DYW5jZWwAEHNldENvbnRlbnRJbnRlbnQADnNldENvbnRlbnRUZXh0AA9zZXRDb250ZW50VGl0bGUAC3NldExhbmd1YWdlAAxzZXRTbWFsbEljb24ACHNldFN0eWxlAAdzZXRUeXBlAARzaXplAAVzcGVhawAIc3BlYWtpbmcAFnN0YXJ0QWN0aXZpdHlGb3JSZXN1bHQABHN0b3AACXN0b3BTcGVhawAGc3R0RXJyAAhzdHRTdGFydAAIc3R0U3RhdGUAB3N0dFRleHQAG3RoZSBwaG90byBjb3VsZCBub3QgYmUgcmVhZAAGdGhpcyQwAAt0b0J5dGVBcnJheQAIdG9TdHJpbmcAA3R0cwAJdHRzUXVldWVkAAh0dHNSZWFkeQAFdmFsJGkAB3ZhbCRyZXEACHZhbCR0ZXh0AAV2YWx1ZQAHdmFsdWVPZgAFd3JpdGUAnAF+fkQ4eyJiYWNrZW5kIjoiZGV4IiwiY29tcGlsYXRpb24tbW9kZSI6ImRlYnVnIiwiaGFzLWNoZWNrc3VtcyI6ZmFsc2UsIm1pbi1hcGkiOjI2LCJzaGEtMSI6Ijc1MGEyMWI0ZjQyODFiMWY0NTNiNjQ5ZTBiODRmMWJhOWMwNGY0ZmMiLCJ2ZXJzaW9uIjoiOS4wLjMtZGV2In0AAioB+wEcARcAAiYB+wEaJgInAnQEAMEBHgIpAnQcAUQQgADCARwBHgImAfsBGgUCJgH7ARopAiYB+wEaKwInAnQEGcEBFwYCJQH7ARgHAisB+wEcARgvAigB+wEcARgGAAIBAQCQIAGQIACAgASIHQEBqB0AAQEBApAgAoCABMweAwHoHgABAQEDkCAEgIAE6B8FAYQgAAABAQaAgAScIQcBtCEAAAEECIGABPAhCQCIIgIByCIBAbQjAQG4JBoAHQAEGAEYARgBGAEYAQoBSQFJAUkBSQFJAQoBSQFJAQoBCgFJAUkBSQFJAUkBSQFJAQoBCgEKEIKABPQpAYgg6CQBiCCAJQGIIPglAYggkCYBiCCMKgGIIKQqAYggvCoBiCDUKgGIINAkAYggmCUBiCCwJQGIIMQpAYgg3CkBiCDIJQGIIOAlAQnsKgEKsCwBCqwwAQqIMwEK/DMBCcQ0AQrcNAEJqCYBCYQ1AQncNQEJ/CgBCYQ2AQmsNgVmAACQASS+GyTAGyS9GyS/GwABAAAAti4AAAIAAAC/LgAAxi4AAAEAAADPLgAAAgAAAN4uAADGLgAAAgAAAOUuAADGLgAAAgAAAOwuAADGLgAAAgAAAP0uAADzLgAAAQAAAAQvAAABAAAADS8AAEwwAAAAAAAAAQAAAAAAAAAAAAAARDAAAGAwAAAAAAAAAQAAAAAAAAACAAAAWDAAAGwwAAAAAAAAAQAAAAAAAAAEAAAARDAAAHgwAAAAAAAAAAAAAAAAAACEMAAAAAAAAAAAAAAAAAAAmDAAAAAAAAAEAAAAAAAAABYAAACQMAAAFwAAAJAwAAAhAAAAkDAAACIAAACQMAAAEQAAAAAAAAABAAAAAAAAAAEAAAD/AAAAcAAAAAIAAAA9AAAAbAQAAAMAAABKAAAAYAUAAAQAAAAlAAAA2AgAAAUAAAB5AAAAAAoAAAYAAAAGAAAAyA0AAAEgAAAqAAAAiA4AAAMgAAAdAAAAnBsAAAEQAAAqAAAA7BwAAAIgAAD/AAAAcB4AAAQgAAALAAAAti4AAAAgAAAGAAAAFi8AAAUgAAABAAAAMTAAAAMQAAAJAAAARDAAAAYgAAAGAAAAoDAAAAAQAAABAAAAODEAAA==";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_allowlist() {
        assert!(url_allowed("https://example.com"));
        assert!(url_allowed(" MAILTO:a@b.c"));
        assert!(!url_allowed("intent://x#Intent;end"));
        assert!(!url_allowed("file:///etc/passwd"));
        assert!(!open_url("javascript:alert(1)"));
    }

    #[test]
    fn qr_roundtrip() {
        let text = "hermes://pair?token=abc123";
        let code = qrcode::QrCode::new(text.as_bytes()).unwrap();
        let n = code.width();
        let (scale, quiet) = (6, 4);
        let side = (n + 2 * quiet) * scale;
        let mut img = vec![255u8; side * side];
        for (i, c) in code.to_colors().iter().enumerate() {
            if *c == qrcode::Color::Dark {
                let (mx, my) = ((i % n + quiet) * scale, (i / n + quiet) * scale);
                for y in my..my + scale {
                    for x in mx..mx + scale {
                        img[y * side + x] = 0;
                    }
                }
            }
        }
        let (w, h) = (side, side);
        assert_eq!(decode_qr(w, h, &img).unwrap(), text);
    }

    #[test]
    fn qr_blank_is_an_honest_error() {
        let e = decode_qr(64, 64, &[255u8; 64 * 64]).unwrap_err();
        assert!(e.contains("no QR code"), "{e}");
        assert!(decode_qr(10, 10, &[0u8; 5]).is_err());
    }

    #[test]
    fn dex_is_a_dex() {
        let d = dex_bytes();
        assert_eq!(&d[..4], b"dex\n");
    }

    fn dex_bytes() -> Vec<u8> {
        // same decoder as the Android path, kept independent so the test checks the embedded data
        let mut out = Vec::new();
        let (mut acc, mut bits) = (0u32, 0);
        for c in DEX_B64.bytes() {
            let v = match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => continue,
            };
            acc = (acc << 6) | v as u32;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((acc >> bits) as u8);
                acc &= (1 << bits) - 1;
            }
        }
        out
    }
}

#[cfg(test)]
mod activity_ref_tests {
    use super::*;
    use std::sync::atomic::Ordering;

    #[test]
    fn publish_activity_keeps_previous_ref_on_null_or_failure() {
        let a = 0x1111usize as *mut std::ffi::c_void;
        let b = 0x2222usize as *mut std::ffi::c_void;
        assert!(publish_activity(a, Some));
        assert_eq!(ACTIVITY.load(Ordering::Acquire), a);
        // Null activity (destroyed) must not clear or replace the cached ref.
        assert!(!publish_activity(std::ptr::null_mut(), Some));
        assert_eq!(ACTIVITY.load(Ordering::Acquire), a);
        // Failed global-ref creation must not install a dangling pointer.
        assert!(!publish_activity(b, |_| None));
        assert_eq!(ACTIVITY.load(Ordering::Acquire), a);
        // A fresh owned ref replaces the old one (activity recreate).
        assert!(publish_activity(b, Some));
        assert_eq!(ACTIVITY.load(Ordering::Acquire), b);
    }
}
