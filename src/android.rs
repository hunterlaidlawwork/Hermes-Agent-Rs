//! Platform helpers (JNI on Android, no-ops on desktop). WORKER-OWNED FILE: edit only this file (see WORKERS.md). Everything in the parent module is reachable via `super::*`.
//! Every function must compile and be a harmless no-op off Android.
//!
//! Android glue uses the Java helper `tools/android-helper/ai/hermes/platform/Bridge.java`:
//! a plain NativeActivity never forwards activity results to native code, so a headless
//! `Fragment` (`Bridge.Host`) hosts the file-picker / camera / speech / permission intents and
//! parks their results in static fields that we poll over JNI. `Bridge.java` is compiled to
//! DEX (`tools/android-helper/build-dex.sh`) and embedded below as base64; the class loads at
//! runtime through `InMemoryDexClassLoader` (API 26+), so this crate needs no Gradle step and
//! no extra Java source in the APK (see NOTES.md for the rebuild command).

// These are the API the composer / prefs / inbox workers call; most are not called yet.
#![allow(dead_code)]

use std::time::{Duration, Instant};

/// Longest wait for the user to pick a file; the picker itself stays open.
const PICK_TIMEOUT: Duration = Duration::from_secs(180);
/// Longest wait for the camera app to return a photo.
const QR_TIMEOUT: Duration = Duration::from_secs(120);
const POLL_EVERY: Duration = Duration::from_millis(50);

/// Non-blocking state of the system file picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Picked {
    Idle,
    Pending,
    Done { name: String, data: Vec<u8> },
    Failed(String),
}

/// Non-blocking state of the QR scan (camera photo + decode).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Qr {
    Idle,
    Pending,
    Done(String),
    Failed(String),
}

/// Non-blocking state of the system speech recogniser (dictation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Stt {
    Idle,
    Pending,
    Done(String),
    Failed(String),
}

/// Posts a system notification. Returns true if shown.
/// First call on Android 13+ without the POST_NOTIFICATIONS grant returns false and raises the
/// permission prompt once (Bridge.notifyUser); later calls show the notification when granted.
pub(crate) fn notify(title: &str, body: &str) -> bool {
    imp::notify(title, body)
}

/// Opens the system file picker (ACTION_OPEN_DOCUMENT); returns (file name, bytes).
///
/// Blocks the calling thread until the user picks, cancels or `PICK_TIMEOUT` passes. egui stops
/// repainting meanwhile but the Java UI thread keeps running, so the picker works; a caller that
/// wants to keep animating should use `pick_start` + `pick_poll` instead.
pub(crate) fn pick_file() -> Option<(String, Vec<u8>)> {
    if !imp::pick_start() {
        return None;
    }
    let deadline = Instant::now() + PICK_TIMEOUT;
    loop {
        match imp::pick_poll() {
            Picked::Done { name, data } => return Some((name, data)),
            Picked::Pending => {}
            Picked::Idle | Picked::Failed(_) => return None,
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(POLL_EVERY);
    }
}

/// Starts the file picker without waiting. False when the picker could not be launched.
pub(crate) fn pick_start() -> bool {
    imp::pick_start()
}

/// Current picker state; poll it each frame after `pick_start`.
pub(crate) fn pick_poll() -> Picked {
    imp::pick_poll()
}

/// Opens a URL in the system browser (ACTION_VIEW, NEW_TASK from the app context).
pub(crate) fn open_url(url: &str) -> bool {
    imp::open_url(url)
}

/// Scans a QR code with the camera; returns its text.
///
/// Camera route: the system camera app takes one photo, we read it back as greyscale and decode
/// it with `rqrr` (`decode_qr_luma`). Fallback: when no camera app is available, or the photo
/// held no readable code, the trimmed clipboard text is returned — a pairing string pasted by
/// hand. A cancelled camera returns None and does not read the clipboard.
pub(crate) fn scan_qr() -> Option<String> {
    if imp::qr_start() {
        let deadline = Instant::now() + QR_TIMEOUT;
        loop {
            match imp::qr_poll() {
                Qr::Done(text) => return Some(text),
                Qr::Pending => {}
                Qr::Failed(e) if e == "cancelled" => return None,
                Qr::Failed(_) | Qr::Idle => break,
            }
            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(POLL_EVERY);
        }
    }
    // camera missing or unreadable photo: the user can paste the same pairing text instead
    imp::clipboard().and_then(|t| qr_from_clipboard(&t))
}

/// Starts the camera QR scan without waiting. False when the camera app could not be launched.
pub(crate) fn qr_start() -> bool {
    imp::qr_start()
}

/// Current scan state (runs the QR decode when the photo is ready); poll each frame.
pub(crate) fn qr_poll() -> Qr {
    imp::qr_poll()
}

/// Text on the Android clipboard. This is the same JNI path as `android_clipboard` in lib.rs;
/// the integrator can delete that private copy and call this one. Desktop: None (egui owns the
/// desktop clipboard).
pub(crate) fn clipboard() -> Option<String> {
    imp::clipboard()
}

/// Starts the system speech-recogniser dialog (`RecognizerIntent.ACTION_RECOGNIZE_SPEECH`).
/// Needs no RECORD_AUDIO permission of our own: the recogniser app records and we get the text.
pub(crate) fn stt_start(lang: &str) -> bool {
    imp::stt_start(lang)
}

/// Current dictation state; poll each frame while listening.
pub(crate) fn stt_poll() -> Stt {
    imp::stt_poll()
}

/// Speaks text through Android `TextToSpeech`. False when the helper could not be reached.
pub(crate) fn speak(text: &str) -> bool {
    imp::speak(text)
}

/// Stops speech output (TextToSpeech.stop).
pub(crate) fn stop_speak() {
    imp::stop_speak()
}

/// True while TextToSpeech is speaking.
pub(crate) fn speaking() -> bool {
    imp::speaking()
}

/// Decodes a QR code from 8-bit greyscale pixels (row-major, `w * h`, 0 = black).
/// Pure Rust, so the desktop build unit-tests it without a camera.
pub(crate) fn decode_qr_luma(luma: &[u8], w: usize, h: usize) -> Option<String> {
    let Some(pixels) = w.checked_mul(h) else {
        return None;
    };
    if w == 0 || h == 0 || luma.len() < pixels {
        return None;
    }
    let mut img = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| luma[y * w + x]);
    for grid in img.detect_grids() {
        if let Ok((_, text)) = grid.decode() {
            return Some(text);
        }
    }
    None
}

/// Clipboard fallback for `scan_qr`: any non-empty text is taken as the scanned content.
fn qr_from_clipboard(text: &str) -> Option<String> {
    let t = text.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

/// base64 decoder for the embedded DEX (no base64 crate in the dependency list).
/// Skips ASCII whitespace so the constant below can be wrapped across lines.
fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for b in s.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' | b'\t' => continue,
            _ => return None,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

#[cfg(target_os = "android")]
mod imp {
    use super::{decode_qr_luma, Picked, Qr, Stt};
    use jni::objects::{GlobalRef, JByteArray, JClass, JObject, JString, JValue};
    use jni::{JNIEnv, JavaVM};
    use std::sync::OnceLock;

    /// `ai.hermes.platform.Bridge` loaded from the embedded DEX; `None` cached after a failure.
    static BRIDGE: OnceLock<Option<GlobalRef>> = OnceLock::new();
    /// Decoded DEX bytes; InMemoryDexClassLoader needs them as a ByteBuffer.
    static DEX: OnceLock<Vec<u8>> = OnceLock::new();

    /// JNI error or our own message; `From<jni::errors::Error>` is what `with_local_frame` wants.
    #[derive(Debug)]
    enum Fail {
        Jni(jni::errors::Error),
        Msg(String),
    }
    impl From<jni::errors::Error> for Fail {
        fn from(e: jni::errors::Error) -> Self {
            Fail::Jni(e)
        }
    }
    impl From<String> for Fail {
        fn from(s: String) -> Self {
            Fail::Msg(s)
        }
    }

    fn vm() -> Option<JavaVM> {
        let ctx = ndk_context::android_context();
        // SAFETY: android-activity registered this JVM pointer before android_main ran.
        unsafe { JavaVM::from_raw(ctx.vm().cast()) }.ok()
    }

    fn dex() -> &'static [u8] {
        DEX.get_or_init(|| super::b64_decode(super::BRIDGE_DEX_B64).unwrap_or_default())
    }

    /// The Activity jobject android-activity owns. Unowned global ref: never wrap it in a
    /// GlobalRef (that would delete the app's reference on drop).
    fn activity() -> Option<JObject<'static>> {
        let app = crate::ANDROID_APP.get()?;
        let raw = app.activity_as_ptr() as jni::sys::jobject;
        if raw.is_null() {
            return None;
        }
        Some(unsafe { JObject::from_raw(raw) })
    }

    fn load_bridge(env: &mut JNIEnv) -> Result<GlobalRef, Fail> {
        let act =
            activity().ok_or_else(|| Fail::Msg("the Android activity is not ready".into()))?;
        let bytes = dex();
        if bytes.is_empty() {
            return Err(Fail::Msg(
                "the embedded Bridge dex is missing or corrupt".into(),
            ));
        }
        let arr = env.new_byte_array(bytes.len() as i32)?;
        let signed: Vec<i8> = bytes.iter().map(|&b| b as i8).collect();
        env.set_byte_array_region(&arr, 0, &signed)?;
        let buf = env
            .call_static_method(
                "java/nio/ByteBuffer",
                "wrap",
                "([B)Ljava/nio/ByteBuffer;",
                &[(&arr).into()],
            )?
            .l()?;
        let parent = env
            .call_method(&act, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])?
            .l()?;
        let loader = env.new_object(
            "dalvik/system/InMemoryDexClassLoader",
            "(Ljava/nio/ByteBuffer;Ljava/lang/ClassLoader;)V",
            &[(&buf).into(), (&parent).into()],
        )?;
        let cname = env.new_string("ai.hermes.platform.Bridge")?;
        let raw_cls = env
            .call_method(
                &loader,
                "loadClass",
                "(Ljava/lang/String;)Ljava/lang/Class;",
                &[(&cname).into()],
            )?
            .l()?;
        let cls = JClass::from(raw_cls);
        // keeps the Activity for every later Bridge call (activity results need it)
        env.call_static_method(&cls, "init", "(Landroid/app/Activity;)V", &[(&act).into()])?;
        Ok(env.new_global_ref(&cls)?)
    }

    /// Cached class ref; the DEX load runs once and a failure is remembered (None).
    fn bridge(env: &mut JNIEnv) -> Result<GlobalRef, Fail> {
        let cached = BRIDGE.get_or_init(|| match load_bridge(env) {
            Ok(g) => Some(g),
            Err(e) => {
                log::warn!("android bridge unavailable: {e:?}");
                None
            }
        });
        cached
            .clone()
            .ok_or_else(|| Fail::Msg("the Android bridge class failed to load".into()))
    }

    /// Runs `f` on the calling thread inside a local-reference frame, so polling every frame
    /// cannot overflow the JNI local reference table.
    fn call<T>(f: impl FnOnce(&mut JNIEnv, &GlobalRef) -> Result<T, Fail>) -> Option<T> {
        let vm = vm()?;
        let mut guard = vm.attach_current_thread().ok()?;
        let env = &mut *guard;
        env.with_local_frame(24, |env| {
            let b = bridge(env)?;
            f(env, &b)
        })
        .ok()
    }

    fn state(env: &mut JNIEnv, b: &GlobalRef, field: &str) -> i32 {
        env.get_static_field(b, field, "I")
            .and_then(|v| v.i())
            .unwrap_or(0)
    }

    fn text(env: &mut JNIEnv, b: &GlobalRef, field: &str) -> Option<String> {
        let v = env
            .get_static_field(b, field, "Ljava/lang/String;")
            .ok()?
            .l()
            .ok()?;
        if v.is_null() {
            return None;
        }
        let s: String = env.get_string(&JString::from(v)).ok()?.into();
        Some(s)
    }

    fn bytes(env: &mut JNIEnv, b: &GlobalRef, field: &str) -> Option<Vec<u8>> {
        let v = env.get_static_field(b, field, "[B").ok()?.l().ok()?;
        if v.is_null() {
            return None;
        }
        env.convert_byte_array(&JByteArray::from(v)).ok()
    }

    pub(super) fn notify(title: &str, body: &str) -> bool {
        call(|env, b| {
            let t = env.new_string(title)?;
            let body = env.new_string(body)?;
            // 1 shown, 0 needs the POST_NOTIFICATIONS grant (Bridge raises the prompt once), -1 error
            let r = env
                .call_static_method(
                    b,
                    "notifyUser",
                    "(Ljava/lang/String;Ljava/lang/String;)I",
                    &[(&t).into(), (&body).into()],
                )?
                .i()?;
            Ok(r == 1)
        })
        .unwrap_or(false)
    }

    pub(super) fn pick_start() -> bool {
        call(|env, b| {
            env.call_static_method(b, "pickStart", "()V", &[])?;
            Ok(true)
        })
        .unwrap_or(false)
    }

    pub(super) fn pick_poll() -> Picked {
        call(|env, b| match state(env, b, "pickState") {
            2 => {
                let name = text(env, b, "pickName").unwrap_or_else(|| "file".into());
                let data = bytes(env, b, "pickData").unwrap_or_default();
                Ok(Picked::Done { name, data })
            }
            3 => Ok(Picked::Failed(
                text(env, b, "pickErr").unwrap_or_else(|| "the picker failed".into()),
            )),
            1 => Ok(Picked::Pending),
            _ => Ok(Picked::Idle),
        })
        .unwrap_or(Picked::Idle)
    }

    pub(super) fn open_url(url: &str) -> bool {
        let Some(vm) = vm() else { return false };
        let Ok(mut guard) = vm.attach_current_thread() else {
            return false;
        };
        let env = &mut *guard;
        env.with_local_frame(16, |env| -> Result<(), Fail> {
            let s = env.new_string(url)?;
            let action = env.new_string("android.intent.action.VIEW")?;
            let intent = env.new_object(
                "android/content/Intent",
                "(Ljava/lang/String;)V",
                &[(&action).into()],
            )?;
            let uri = env
                .call_static_method(
                    "android/net/Uri",
                    "parse",
                    "(Ljava/lang/String;)Landroid/net/Uri;",
                    &[(&s).into()],
                )?
                .l()?;
            env.call_method(
                &intent,
                "setData",
                "(Landroid/net/Uri;)Landroid/content/Intent;",
                &[(&uri).into()],
            )?;
            // the Application context (ndk_context) may only start activities with NEW_TASK
            env.call_method(
                &intent,
                "addFlags",
                "(I)Landroid/content/Intent;",
                &[JValue::Int(0x1000_0000)],
            )?;
            let ctx = ndk_context::android_context();
            // SAFETY: ndk-context holds a global ref to the Application for the process lifetime.
            let context = unsafe { JObject::from_raw(ctx.context().cast()) };
            env.call_method(
                &context,
                "startActivity",
                "(Landroid/content/Intent;)V",
                &[(&intent).into()],
            )?;
            Ok(())
        })
        .is_ok()
    }

    pub(super) fn qr_start() -> bool {
        call(|env, b| {
            env.call_static_method(b, "camStart", "()V", &[])?;
            Ok(true)
        })
        .unwrap_or(false)
    }

    pub(super) fn qr_poll() -> Qr {
        call(|env, b| match state(env, b, "camState") {
            2 => {
                let w = state(env, b, "camW").max(0) as usize;
                let h = state(env, b, "camH").max(0) as usize;
                let luma = bytes(env, b, "camLuma").unwrap_or_default();
                Ok(match decode_qr_luma(&luma, w, h) {
                    Some(text) => Qr::Done(text),
                    None => Qr::Failed("no QR code found in the photo".into()),
                })
            }
            3 => Ok(Qr::Failed(
                text(env, b, "camErr").unwrap_or_else(|| "the camera failed".into()),
            )),
            1 => Ok(Qr::Pending),
            _ => Ok(Qr::Idle),
        })
        .unwrap_or(Qr::Idle)
    }

    pub(super) fn clipboard() -> Option<String> {
        let vm = vm()?;
        let mut guard = vm.attach_current_thread().ok()?;
        let env = &mut *guard;
        env.with_local_frame(16, |env| -> Result<Option<String>, Fail> {
            let ctx = ndk_context::android_context();
            // SAFETY: ndk-context holds a global ref to the Application for the process lifetime.
            let context = unsafe { JObject::from_raw(ctx.context().cast()) };
            let name = env.new_string("clipboard")?;
            let cm = env
                .call_method(
                    &context,
                    "getSystemService",
                    "(Ljava/lang/String;)Ljava/lang/Object;",
                    &[(&name).into()],
                )?
                .l()?;
            if cm.is_null() {
                return Ok(None);
            }
            let clip = env
                .call_method(&cm, "getPrimaryClip", "()Landroid/content/ClipData;", &[])?
                .l()?;
            if clip.is_null() {
                return Ok(None);
            }
            let item = env
                .call_method(
                    &clip,
                    "getItemAt",
                    "(I)Landroid/content/ClipData$Item;",
                    &[JValue::Int(0)],
                )?
                .l()?;
            if item.is_null() {
                return Ok(None);
            }
            let text = env
                .call_method(&item, "getText", "()Ljava/lang/CharSequence;", &[])?
                .l()?;
            if text.is_null() {
                return Ok(None);
            }
            let s = env
                .call_method(&text, "toString", "()Ljava/lang/String;", &[])?
                .l()?;
            Ok(Some(env.get_string(&JString::from(s))?.into()))
        })
        .ok()
        .flatten()
    }

    pub(super) fn stt_start(lang: &str) -> bool {
        call(|env, b| {
            let l = env.new_string(lang)?;
            env.call_static_method(b, "sttStart", "(Ljava/lang/String;)V", &[(&l).into()])?;
            Ok(true)
        })
        .unwrap_or(false)
    }

    pub(super) fn stt_poll() -> Stt {
        call(|env, b| match state(env, b, "sttState") {
            2 => Ok(Stt::Done(text(env, b, "sttText").unwrap_or_default())),
            3 => Ok(Stt::Failed(
                text(env, b, "sttErr").unwrap_or_else(|| "dictation failed".into()),
            )),
            1 => Ok(Stt::Pending),
            _ => Ok(Stt::Idle),
        })
        .unwrap_or(Stt::Idle)
    }

    pub(super) fn speak(text: &str) -> bool {
        call(|env, b| {
            let t = env.new_string(text)?;
            env.call_static_method(b, "speak", "(Ljava/lang/String;)V", &[(&t).into()])?;
            Ok(true)
        })
        .unwrap_or(false)
    }

    pub(super) fn stop_speak() {
        let _ = call(|env, b| {
            env.call_static_method(b, "stopSpeak", "()V", &[])?;
            Ok(())
        });
    }

    pub(super) fn speaking() -> bool {
        call(|env, b| {
            let r = env.call_static_method(b, "speaking", "()I", &[])?.i()?;
            Ok(r == 1)
        })
        .unwrap_or(false)
    }
}

#[cfg(not(target_os = "android"))]
mod imp {
    use super::{Picked, Qr, Stt};

    pub(super) fn notify(_title: &str, _body: &str) -> bool {
        false
    }
    pub(super) fn pick_start() -> bool {
        false
    }
    pub(super) fn pick_poll() -> Picked {
        Picked::Idle
    }
    pub(super) fn open_url(_url: &str) -> bool {
        false
    }
    pub(super) fn qr_start() -> bool {
        false
    }
    pub(super) fn qr_poll() -> Qr {
        Qr::Idle
    }
    pub(super) fn clipboard() -> Option<String> {
        None
    }
    pub(super) fn stt_start(_lang: &str) -> bool {
        false
    }
    pub(super) fn stt_poll() -> Stt {
        Stt::Idle
    }
    pub(super) fn speak(_text: &str) -> bool {
        false
    }
    pub(super) fn stop_speak() {}
    pub(super) fn speaking() -> bool {
        false
    }
}

/// `tools/android-helper/ai/hermes/platform/Bridge.java` compiled to DEX and base64-encoded
/// (javac -source 8 -target 8, d8 from Android build-tools 36.1.0, --min-api 26).
/// Rebuild command in NOTES.md; tests assert this decodes to a real dex holding the class.
const BRIDGE_DEX_B64: &str = "\
ZGV4CjAzOABUHgaMPQDrNc0sQnRVmeMtk+BR6o1YKDEIMgAAcAAAAHhWNBIAAAAAAAAAADgxAAD/AAAAcAAAAD0AAABsBAAASgAAAGAFAAAlAAAA2AgAAHkA\
AAAACgAABgAAAMgNAACAIwAAiA4AAHAeAAB1HgAAeh4AAIIeAACPHgAApR4AAK0eAACzHgAAth4AALoeAAC/HgAAwx4AAMoeAADPHgAA1R4AANgeAADbHgAA\
3x4AAOMeAADoHgAA7x4AAPQeAAD6HgAAAh8AAAYfAAAlHwAARh8AAGUfAACEHwAAph8AAMMfAADbHwAA8x8AABIgAAA1IAAAXiAAAIIgAACkIAAAwCAAAOMg\
AAAGIQAAIyEAAEYhAABnIQAAgiEAAJwhAADCIQAA5yEAAAIiAAAdIgAARyIAAGkiAACCIgAAlSIAALEiAADGIgAA3yIAAAsjAAA9IwAAYCMAAIQjAACpIwAA\
ySMAAOwjAAASJAAAMSQAAE0kAABuJAAAhSQAAJ8kAAC2JAAAyCQAANwkAADyJAAABiUAACElAAA1JQAATCUAAGAlAABrJQAAdCUAAH8lAACJJQAAkiUAAJsl\
AACeJQAAoiUAAKglAACtJQAAsyUAALclAAC8JQAAwiUAAMwlAADRJQAA1yUAANolAADeJQAA4iUAAOYlAAD7JQAACiYAABYmAAAiJgAALiYAADomAABGJgAA\
UiYAAF4mAABqJgAAdiYAAIImAACOJgAAmiYAAKYmAACyJgAAviYAAMsmAADQJgAA1SYAAOImAAAHJwAAKScAAE0nAAB0JwAAnCcAALsnAADgJwAAAigAACAo\
AAAoKAAAOigAAEMoAABKKAAAUigAAFgoAABhKAAAaygAAHUoAAB+KAAAhigAAIwoAACXKAAAsygAAMkoAADeKAAA5SgAAP4oAAAZKQAALCkAADopAABCKQAA\
SykAAFUpAABeKQAAZCkAAGopAACFKQAAjSkAAJgpAACdKQAAqikAAMEpAADVKQAA5SkAAPkpAAACKgAADioAACIqAAAtKgAASCoAAFsqAABrKgAAdioAAIEq\
AACaKgAArCoAALYqAAC+KgAAzCoAAOAqAADmKgAA8ioAAAYrAAAUKwAAGisAACIrAAArKwAANysAAD8rAABHKwAATCsAAFcrAABkKwAAaisAAHErAACFKwAA\
kSsAAJ8rAACnKwAAsysAAMUrAADPKwAA1ysAAPMrAAAELAAADywAABksAAAhLAAAMCwAADwsAABGLAAATywAAFksAABkLAAAbywAAHQsAAB+LAAAhSwAAIss\
AACTLAAApywAAKwsAAC7LAAAyiwAANwsAADsLAAA/SwAAAotAAAYLQAAIi0AACstAAAxLQAAOC0AAEItAABaLQAAYC0AAGstAABzLQAAfS0AAIctAACQLQAA\
rS0AALUtAADCLQAAzC0AANEtAADcLQAA5i0AAO0tAAD2LQAAAC4AAAcuAAAQLgAAFy4AAAcAAAAOAAAAGAAAABkAAAAaAAAAGwAAABwAAAAdAAAAHgAAAB8A\
AAAgAAAAIQAAACIAAAAjAAAAJAAAACUAAAAmAAAAJwAAACgAAAApAAAAKgAAACsAAAAsAAAALQAAAC4AAAAvAAAAMAAAADEAAAAyAAAAMwAAADQAAAA1AAAA\
NgAAADcAAAA4AAAAOQAAADoAAAA7AAAAPAAAAD0AAAA+AAAAPwAAAEAAAABBAAAAQgAAAEMAAABEAAAARQAAAEYAAABHAAAASAAAAEkAAABKAAAASwAAAEwA\
AABNAAAAVAAAAF8AAABhAAAAYgAAAGMAAAAHAAAAAAAAAAAAAAAIAAAAAAAAAPwcAAAJAAAAAAAAAAQdAAANAAAAAAAAAAwdAAALAAAAAAAAABgdAAAKAAAA\
AAAAACQdAAAMAAAAAAAAACwdAAAKAAAAAAAAADQdAAAKAAAAAAAAADwdAAAOAAAAAQAAAAAAAAAPAAAACAAAAAAAAAAPAAAACgAAAAAAAAAPAAAACwAAAAAA\
AAARAAAACwAAAEQdAAAUAAAACwAAAEwdAAARAAAADAAAAFQdAAAQAAAADQAAAPwcAAARAAAADQAAAFwdAAARAAAADQAAAGQdAAARAAAADQAAAFQdAAAXAAAA\
DQAAAGwdAAAPAAAADwAAAAAAAAATAAAAEgAAAHQdAAAPAAAAEwAAAAAAAAAPAAAAFQAAAAAAAAAPAAAAFgAAAAAAAAARAAAAFgAAAIAdAAARAAAAFgAAACQd\
AAASAAAAFgAAAIgdAAAUAAAAFgAAAJAdAAAUAAAAFgAAACwdAAAPAAAAFwAAAAAAAAAPAAAAGAAAAAAAAAAWAAAAGQAAAJgdAAAVAAAAGgAAAKgdAAAPAAAA\
HgAAAAAAAAAUAAAAHgAAALQdAAAPAAAAJAAAAAAAAAARAAAAJAAAALwdAAARAAAALQAAAMQdAAAQAAAAMQAAAPwcAAARAAAAMQAAACQdAAAPAAAAMwAAAAAA\
AAAQAAAAMwAAAPwcAAARAAAAMwAAAMwdAAARAAAAMwAAACQdAAAQAAAANAAAAPwcAAARAAAANAAAACQdAAARAAAANgAAACQdAAAPAAAANwAAAAAAAABUAAAA\
OAAAAAAAAABVAAAAOAAAAPwcAABWAAAAOAAAANQdAABXAAAAOAAAAOAdAABXAAAAOAAAAOgdAABXAAAAOAAAAPAdAABYAAAAOAAAAPgdAABZAAAAOAAAAAQe\
AABZAAAAOAAAAAweAABZAAAAOAAAABQeAABdAAAAOAAAABweAABdAAAAOAAAACQeAABaAAAAOAAAACweAABZAAAAOAAAADQeAABZAAAAOAAAAOwcAABZAAAA\
OAAAACQdAABeAAAAOAAAADweAABdAAAAOAAAACwdAABbAAAAOAAAAEgeAABcAAAAOAAAAFQeAABaAAAAOAAAAGgeAABfAAAAOQAAAAAAAABgAAAAOQAAAGwd\
AAAPAAAAOgAAAAAAAAACABYA+AAAAAIAAAD5AAAAAwAEAPIAAAAEADMA+gAAAAcAAQBOAAAABwAAAE8AAAAHAAAAUAAAAAcAAABRAAAABwAAAFIAAAAHAAgA\
dQAAAAcAMwCFAAAABwAAAIYAAAAHADoAhwAAAAcAAACJAAAABwAzAIoAAAAHAB4AiwAAAAcAAACMAAAABwAAAMQAAAAHABYA0AAAAAcAAADRAAAABwA6ANIA\
AAAHADMA0wAAAAcAMwDUAAAABwAAANYAAAAHADMA7QAAAAcAAADvAAAABwAzAPAAAAAHACQA9QAAAAcAMwD2AAAABwA5APcAAAAXAAAAtAAAABsAOQC2AAAA\
GwAAALcAAAAbAAAAzQAAABsAAADOAAAAHwAAAFMAAAAiAB4ABAAAAAIAPgACAAAAAgAyAN0AAAADADkAAgAAAAMAMwDKAAAABABBAAIAAAAEADIA3QAAAAUA\
MgACAAAABQAyAN0AAAAGADIAAgAAAAYAMgCdAAAABgALAKcAAAAGADQAyAAAAAYAPwDJAAAABgA4AMsAAAAGAEYA3AAAAAYAPgDqAAAABwAyAAIAAAAHABkA\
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\
tP/Dh1p4AREPw1r/HgDnAQAOACAADgAfAgAADgCMAQAOiHh4eOHD8DyWAJkBAQAOLT2HaVo8SzxaHv9aLUtLWgIMhgJ00R6HS3gtPC0BFww/mNMCZB0CGmgC\
ZtECGh3wAHECAAAO4UtpHodMaQESD6ZLllpNaUsBEhA5Hzy0GwJraADFAQIAAA54aZbDG3UAWgIAAA6llocAMwEADgBgAgAADqsAawAOpQETD1oAzQEBAA4C\
E6QA4wEADqUAvAEBAA6HeIdp0loAAAAAAQAAADIAAAABAAAAIwAAAAEAAAAAAAAAAgAAAAAAAAADAAAAHgAzADwAAAAEAAAALgAAACAAMwABAAAAMwAAAAIA\
AAAzADMAAQAAADcAAAABAAAAOgAAAAEAAAAJAAAAAgAAAAkAMwABAAAALgAAAAEAAAAOAAAAAQAAABIAAAABAAAAOQAAAAQAAAAVAAAAFgAAAAEAAAAWAAAA\
AgAAADMAAAACAAAAMwAhAAUAAAAeADwAMwA8ADMAAAADAAAALQAdABsAAAACAAAAHgAUAAEAAAAkAAAAAQAAAB4AAAABAAAAMQAAAAMAAAAAAAAAFgAAAAIA\
AAAAAA8AAgAAAAAAFgACAAAAAAAzAAMAAAAAADwAOwAAAAEAAAAEAAAAAQAAAAgAAAABAAAAEAAAAAIAAAAVACMAAgAAABUAMwACAAAAFgAAAAEAAAAgAAAA\
AwAAADMALgAAAAAAAwAAADoAAAAAAAAABwAAADsAAAAAAAAAAAAAAAAAAAACAAAAPAAAAAMoKVYAAyovKgAGPGluaXQ+AAtCcmlkZ2UuamF2YQAURVhURVJO\
QUxfQ09OVEVOVF9VUkkABkhlcm1lcwAESG9zdAABSQACSUkAA0lJSQACSUwABUlMSUxMAANJTEwABElMTEwAAUoAAUwAAkxJAAJMTAADTExJAAVMTElMSQAD\
TExMAARMTExMAAZMTExMTEwAAkxaAB1MYWkvaGVybWVzL3BsYXRmb3JtL0JyaWRnZSQxOwAfTGFpL2hlcm1lcy9wbGF0Zm9ybS9CcmlkZ2UkMiQxOwAdTGFp\
L2hlcm1lcy9wbGF0Zm9ybS9CcmlkZ2UkMjsAHUxhaS9oZXJtZXMvcGxhdGZvcm0vQnJpZGdlJDM7ACBMYWkvaGVybWVzL3BsYXRmb3JtL0JyaWRnZSRIb3N0\
OwAbTGFpL2hlcm1lcy9wbGF0Zm9ybS9CcmlkZ2U7ABZMYW5kcm9pZC9hcHAvQWN0aXZpdHk7ABZMYW5kcm9pZC9hcHAvRnJhZ21lbnQ7AB1MYW5kcm9pZC9h\
cHAvRnJhZ21lbnRNYW5hZ2VyOwAhTGFuZHJvaWQvYXBwL0ZyYWdtZW50VHJhbnNhY3Rpb247ACdMYW5kcm9pZC9hcHAvTm90aWZpY2F0aW9uJEJpZ1RleHRT\
dHlsZTsAIkxhbmRyb2lkL2FwcC9Ob3RpZmljYXRpb24kQnVpbGRlcjsAIExhbmRyb2lkL2FwcC9Ob3RpZmljYXRpb24kU3R5bGU7ABpMYW5kcm9pZC9hcHAv\
Tm90aWZpY2F0aW9uOwAhTGFuZHJvaWQvYXBwL05vdGlmaWNhdGlvbkNoYW5uZWw7ACFMYW5kcm9pZC9hcHAvTm90aWZpY2F0aW9uTWFuYWdlcjsAG0xhbmRy\
b2lkL2FwcC9QZW5kaW5nSW50ZW50OwAhTGFuZHJvaWQvY29udGVudC9Db250ZW50UmVzb2x2ZXI7AB9MYW5kcm9pZC9jb250ZW50L0NvbnRlbnRWYWx1ZXM7\
ABlMYW5kcm9pZC9jb250ZW50L0NvbnRleHQ7ABhMYW5kcm9pZC9jb250ZW50L0ludGVudDsAJExhbmRyb2lkL2NvbnRlbnQvcG0vQXBwbGljYXRpb25JbmZv\
OwAjTGFuZHJvaWQvY29udGVudC9wbS9QYWNrYWdlTWFuYWdlcjsAGUxhbmRyb2lkL2RhdGFiYXNlL0N1cnNvcjsAGUxhbmRyb2lkL2dyYXBoaWNzL0JpdG1h\
cDsAKExhbmRyb2lkL2dyYXBoaWNzL0JpdG1hcEZhY3RvcnkkT3B0aW9uczsAIExhbmRyb2lkL2dyYXBoaWNzL0JpdG1hcEZhY3Rvcnk7ABdMYW5kcm9pZC9n\
cmFwaGljcy9SZWN0OwARTGFuZHJvaWQvbmV0L1VyaTsAGkxhbmRyb2lkL29zL0J1aWxkJFZFUlNJT047ABNMYW5kcm9pZC9vcy9CdW5kbGU7ABdMYW5kcm9p\
ZC9vcy9QYXJjZWxhYmxlOwAqTGFuZHJvaWQvcHJvdmlkZXIvTWVkaWFTdG9yZSRJbWFnZXMkTWVkaWE7ADBMYW5kcm9pZC9zcGVlY2gvdHRzL1RleHRUb1Nw\
ZWVjaCRPbkluaXRMaXN0ZW5lcjsAIUxhbmRyb2lkL3NwZWVjaC90dHMvVGV4dFRvU3BlZWNoOwAiTGRhbHZpay9hbm5vdGF0aW9uL0VuY2xvc2luZ0NsYXNz\
OwAjTGRhbHZpay9hbm5vdGF0aW9uL0VuY2xvc2luZ01ldGhvZDsAHkxkYWx2aWsvYW5ub3RhdGlvbi9Jbm5lckNsYXNzOwAhTGRhbHZpay9hbm5vdGF0aW9u\
L01lbWJlckNsYXNzZXM7ACRMZGFsdmlrL2Fubm90YXRpb24vTWV0aG9kUGFyYW1ldGVyczsAHUxkYWx2aWsvYW5ub3RhdGlvbi9TaWduYXR1cmU7ABpMZGFs\
dmlrL2Fubm90YXRpb24vVGhyb3dzOwAfTGphdmEvaW8vQnl0ZUFycmF5T3V0cHV0U3RyZWFtOwAVTGphdmEvaW8vSW5wdXRTdHJlYW07ABhMamF2YS9sYW5n\
L0NoYXJTZXF1ZW5jZTsAFUxqYXZhL2xhbmcvRXhjZXB0aW9uOwAQTGphdmEvbGFuZy9NYXRoOwASTGphdmEvbGFuZy9PYmplY3Q7ABRMamF2YS9sYW5nL1J1\
bm5hYmxlOwASTGphdmEvbGFuZy9TdHJpbmc7ABlMamF2YS9sYW5nL1N0cmluZ0J1aWxkZXI7ABJMamF2YS9sYW5nL1N5c3RlbTsAFUxqYXZhL3V0aWwvQXJy\
YXlMaXN0OwASTGphdmEvdXRpbC9Mb2NhbGU7AAlNQVhfQllURVMAB1JFUV9DQU0ACVJFUV9OT1RJRgAIUkVRX1BJQ0sAB1JFUV9TVFQAB1NES19JTlQAAVYA\
AlZJAARWSUlMAANWSUwABFZJTEwAAlZMAANWTEkABFZMSUkACFZMSUlJSUlJAANWTEwABFZMTEkAAVoAAlpaAAJbQgACW0kAE1tMamF2YS9sYW5nL1N0cmlu\
ZzsADV9kaXNwbGF5X25hbWUACmFjY2VzcyQwMDAACmFjY2VzcyQwMDIACmFjY2VzcyQxMDAACmFjY2VzcyQxMDIACmFjY2VzcyQyMDAACmFjY2VzcyQzMDAA\
CmFjY2VzcyQ0MDAACmFjY2VzcyQ1MDAACmFjY2VzcyQ2MDAACmFjY2VzcyQ3MDAACmFjY2VzcyQ3MDIACmFjY2VzcyQ4MDAACmFjY2VzcyQ4MDIACmFjY2Vz\
cyQ5MDAACmFjY2VzcyQ5MDIAC2FjY2Vzc0ZsYWdzAANhY3QAA2FkZAALYWRkQ2F0ZWdvcnkAI2FuZHJvaWQuaW50ZW50LmFjdGlvbi5PUEVOX0RPQ1VNRU5U\
ACBhbmRyb2lkLmludGVudC5jYXRlZ29yeS5PUEVOQUJMRQAiYW5kcm9pZC5tZWRpYS5hY3Rpb24uSU1BR0VfQ0FQVFVSRQAlYW5kcm9pZC5wZXJtaXNzaW9u\
LlBPU1RfTk9USUZJQ0FUSU9OUwAmYW5kcm9pZC5zcGVlY2guYWN0aW9uLlJFQ09HTklaRV9TUEVFQ0gAHWFuZHJvaWQuc3BlZWNoLmV4dHJhLkxBTkdVQUdF\
ACNhbmRyb2lkLnNwZWVjaC5leHRyYS5MQU5HVUFHRV9NT0RFTAAgYW5kcm9pZC5zcGVlY2guZXh0cmEuTUFYX1JFU1VMVFMAHGFuZHJvaWQuc3BlZWNoLmV4\
dHJhLlJFU1VMVFMABmFwcGVuZAAQYmVnaW5UcmFuc2FjdGlvbgAHYmlnVGV4dAAFYnVpbGQABmNhbUVycgAEY2FtSAAHY2FtTHVtYQAIY2FtU3RhcnQACGNh\
bVN0YXRlAAdjYW1UZXh0AAZjYW1VcmkABGNhbVcACWNhbmNlbGxlZAAaY2Fubm90IGNyZWF0ZSBhIHBob3RvIHNsb3QAFGNhbm5vdCBvcGVuIHRoZSBmaWxl\
ABNjaGVja1NlbGZQZXJtaXNzaW9uAAVjbG9zZQAXY29tbWl0QWxsb3dpbmdTdGF0ZUxvc3MAGWNyZWF0ZU5vdGlmaWNhdGlvbkNoYW5uZWwAEWN1cnJlbnRU\
aW1lTWlsbGlzAAxkZWNvZGVTdHJlYW0ABmRlbGV0ZQAHZG9uZUNhbQAIZG9uZVBpY2sAB2RvbmVTdHQABGZhaWwABGZpbGUAGWZpbGUgaXMgbGFyZ2VyIHRo\
YW4gMjUgTUIABmZpbmlzaAAJZnJlZV9mb3JtAANnZXQAC2dldEFjdGl2aXR5ABVnZXRBcHBsaWNhdGlvbkNvbnRleHQAEmdldEFwcGxpY2F0aW9uSW5mbwAO\
Z2V0Q29sdW1uSW5kZXgAEmdldENvbnRlbnRSZXNvbHZlcgAHZ2V0RGF0YQAKZ2V0RGVmYXVsdAASZ2V0RnJhZ21lbnRNYW5hZ2VyAAlnZXRIZWlnaHQAGWdl\
dExhdW5jaEludGVudEZvclBhY2thZ2UAEWdldFBhY2thZ2VNYW5hZ2VyAA5nZXRQYWNrYWdlTmFtZQAJZ2V0UGl4ZWxzAAlnZXRTdHJpbmcAF2dldFN0cmlu\
Z0FycmF5TGlzdEV4dHJhABBnZXRTeXN0ZW1TZXJ2aWNlAAhnZXRXaWR0aAAGaGVybWVzAAxoZXJtZXMtaG9zdC0AEmhlcm1lcy1xci1zY2FuLmpwZwAEaWNv\
bgAKaW1hZ2UvanBlZwASaW5KdXN0RGVjb2RlQm91bmRzAAxpblNhbXBsZVNpemUABGluaXQABmluc2VydAAHaXNFbXB0eQAKaXNTcGVha2luZwAGbGF1bmNo\
AAZsZW5ndGgAA21heAAJbWltZV90eXBlAAttb3ZlVG9GaXJzdAAEbmFtZQAFbmFtZXMAEm5vdGhpbmcgcmVjb2duaXNlZAAKbm90aWZBc2tlZAAMbm90aWZp\
Y2F0aW9uAAZub3RpZnkACm5vdGlmeVVzZXIAEG9uQWN0aXZpdHlSZXN1bHQACG9uQ3JlYXRlAAZvbkluaXQAGm9uUmVxdWVzdFBlcm1pc3Npb25zUmVzdWx0\
AA9vcGVuSW5wdXRTdHJlYW0ACW91dEhlaWdodAAIb3V0V2lkdGgABm91dHB1dAANcGVuZGluZ0ludGVudAAKcGVuZGluZ1JlcQAIcGlja0RhdGEAB3BpY2tF\
cnIACHBpY2tOYW1lAAlwaWNrU3RhcnQACXBpY2tTdGF0ZQADcHV0AAhwdXRFeHRyYQAFcXVlcnkABHJlYWQABnJlbW92ZQAScmVxdWVzdFBlcm1pc3Npb25z\
AANydW4ADXJ1bk9uVWlUaHJlYWQADXNldEF1dG9DYW5jZWwAEHNldENvbnRlbnRJbnRlbnQADnNldENvbnRlbnRUZXh0AA9zZXRDb250ZW50VGl0bGUAC3Nl\
dExhbmd1YWdlAAxzZXRTbWFsbEljb24ACHNldFN0eWxlAAdzZXRUeXBlAARzaXplAAVzcGVhawAIc3BlYWtpbmcAFnN0YXJ0QWN0aXZpdHlGb3JSZXN1bHQA\
BHN0b3AACXN0b3BTcGVhawAGc3R0RXJyAAhzdHRTdGFydAAIc3R0U3RhdGUAB3N0dFRleHQAG3RoZSBwaG90byBjb3VsZCBub3QgYmUgcmVhZAAGdGhpcyQw\
AAt0b0J5dGVBcnJheQAIdG9TdHJpbmcAA3R0cwAJdHRzUXVldWVkAAh0dHNSZWFkeQAFdmFsJGkAB3ZhbCRyZXEACHZhbCR0ZXh0AAV2YWx1ZQAHdmFsdWVP\
ZgAFd3JpdGUAnAF+fkQ4eyJiYWNrZW5kIjoiZGV4IiwiY29tcGlsYXRpb24tbW9kZSI6ImRlYnVnIiwiaGFzLWNoZWNrc3VtcyI6ZmFsc2UsIm1pbi1hcGki\
OjI2LCJzaGEtMSI6Ijc1MGEyMWI0ZjQyODFiMWY0NTNiNjQ5ZTBiODRmMWJhOWMwNGY0ZmMiLCJ2ZXJzaW9uIjoiOS4wLjMtZGV2In0AAioB+wEcARcAAiYB\
+wEaJgInAnQEAMEBHgIpAnQcAUQQgADCARwBHgImAfsBGgUCJgH7ARopAiYB+wEaKwInAnQEGcEBFwYCJQH7ARgHAisB+wEcARgvAigB+wEcARgGAAIBAQCQ\
IAGQIACAgASIHQEBqB0AAQEBApAgAoCABMweAwHoHgABAQEDkCAEgIAE6B8FAYQgAAABAQaAgAScIQcBtCEAAAEECIGABPAhCQCIIgIByCIBAbQjAQG4JBoA\
HQAEGAEYARgBGAEYAQoBSQFJAUkBSQFJAQoBSQFJAQoBCgFJAUkBSQFJAUkBSQFJAQoBCgEKEIKABPQpAYgg6CQBiCCAJQGIIPglAYggkCYBiCCMKgGIIKQq\
AYggvCoBiCDUKgGIINAkAYggmCUBiCCwJQGIIMQpAYgg3CkBiCDIJQGIIOAlAQnsKgEKsCwBCqwwAQqIMwEK/DMBCcQ0AQrcNAEJqCYBCYQ1AQncNQEJ/CgB\
CYQ2AQmsNgVmAACQASS+GyTAGyS9GyS/GwABAAAAti4AAAIAAAC/LgAAxi4AAAEAAADPLgAAAgAAAN4uAADGLgAAAgAAAOUuAADGLgAAAgAAAOwuAADGLgAA\
AgAAAP0uAADzLgAAAQAAAAQvAAABAAAADS8AAEwwAAAAAAAAAQAAAAAAAAAAAAAARDAAAGAwAAAAAAAAAQAAAAAAAAACAAAAWDAAAGwwAAAAAAAAAQAAAAAA\
AAAEAAAARDAAAHgwAAAAAAAAAAAAAAAAAACEMAAAAAAAAAAAAAAAAAAAmDAAAAAAAAAEAAAAAAAAABYAAACQMAAAFwAAAJAwAAAhAAAAkDAAACIAAACQMAAA\
EQAAAAAAAAABAAAAAAAAAAEAAAD/AAAAcAAAAAIAAAA9AAAAbAQAAAMAAABKAAAAYAUAAAQAAAAlAAAA2AgAAAUAAAB5AAAAAAoAAAYAAAAGAAAAyA0AAAEg\
AAAqAAAAiA4AAAMgAAAdAAAAnBsAAAEQAAAqAAAA7BwAAAIgAAD/AAAAcB4AAAQgAAALAAAAti4AAAAgAAAGAAAAFi8AAAUgAAABAAAAMTAAAAMQAAAJAAAA\
RDAAAAYgAAAGAAAAoDAAAAAQAAABAAAAODEAAA==";

#[cfg(test)]
mod tests {
    use super::*;

    // 25x25 QR for "hermes://pair?t=abc123" (error correction M).
    const QR: [&str; 25] = [
        "#######....#....#.#######",
        "#.....#..###.#.##.#.....#",
        "#.###.#.#.#.#..#..#.###.#",
        "#.###.#.##.#####..#.###.#",
        "#.###.#.##.##...#.#.###.#",
        "#.....#.###..#.##.#.....#",
        "#######.#.#.#.#.#.#######",
        "........###...###........",
        "#.#####..#...#..#.#####..",
        "#####..###....#..#.#.#.#.",
        "##.#####.#.#...#..#######",
        "###.##....#...###.###..##",
        "##....###.##.#.####.#####",
        "##..#....#..#.#.#.....#..",
        "#.###.#.##...#.##.###..##",
        "#..#.#....#.#...#####...#",
        "#..##.#..##.##..#######..",
        "........#.#...#.#...#....",
        "#######...####..#.#.#..##",
        "#.....#.####..###...#....",
        "#.###.#.#.##...######.###",
        "#.###.#.#...##.####.##.##",
        "#.###.#.##...###......#.#",
        "#.....#..#..##..#...##..#",
        "#######.#...#.#..##.#.###",
    ];

    fn qr_luma(scale: usize, quiet: usize) -> (Vec<u8>, usize) {
        let n = QR.len();
        let side = (n + quiet * 2) * scale;
        let mut luma = vec![255u8; side * side];
        for (y, row) in QR.iter().enumerate() {
            for (x, ch) in row.bytes().enumerate() {
                if ch == b'#' {
                    for dy in 0..scale {
                        for dx in 0..scale {
                            let px = (x + quiet) * scale + dx;
                            let py = (y + quiet) * scale + dy;
                            luma[py * side + px] = 0;
                        }
                    }
                }
            }
        }
        (luma, side)
    }

    #[test]
    fn decodes_a_qr_from_greyscale_luma() {
        let (luma, side) = qr_luma(4, 4);
        assert_eq!(
            decode_qr_luma(&luma, side, side).as_deref(),
            Some("hermes://pair?t=abc123")
        );
        // the same code at a photo-like size still decodes
        let (big, big_side) = qr_luma(12, 4);
        assert_eq!(
            decode_qr_luma(&big, big_side, big_side).as_deref(),
            Some("hermes://pair?t=abc123")
        );
    }

    #[test]
    fn rejects_blank_and_bad_input() {
        assert_eq!(decode_qr_luma(&vec![255u8; 64 * 64], 64, 64), None);
        assert_eq!(decode_qr_luma(&[], 0, 0), None);
        assert_eq!(decode_qr_luma(&[0u8; 4], 4, 4), None);
        assert_eq!(decode_qr_luma(&[0u8; 3], 2, 2), None);
        assert_eq!(decode_qr_luma(&[0u8; 4], 0, 4), None);
    }

    #[test]
    fn embedded_dex_is_a_real_dex_with_the_bridge_class() {
        let dex = b64_decode(BRIDGE_DEX_B64).expect("base64");
        assert!(dex.starts_with(b"dex\n03"), "not a dex: {:?}", dex.get(..8));
        assert!(dex
            .windows(b"Lai/hermes/platform/Bridge;".len())
            .any(|w| w == b"Lai/hermes/platform/Bridge;"));
        assert_eq!(dex.len(), 12808);
    }

    #[test]
    fn base64_decoder_handles_padding_and_whitespace() {
        assert_eq!(b64_decode("AQID"), Some(vec![1, 2, 3]));
        assert_eq!(b64_decode("AQ ID\n"), Some(vec![1, 2, 3]));
        assert_eq!(b64_decode("AQ=="), Some(vec![1]));
        assert_eq!(b64_decode("!!!!"), None);
        assert_eq!(b64_decode(""), Some(vec![]));
    }

    #[test]
    fn clipboard_fallback_takes_trimmed_text_only() {
        assert_eq!(
            qr_from_clipboard("  hermes://pair?t=abc123\n").as_deref(),
            Some("hermes://pair?t=abc123")
        );
        assert_eq!(qr_from_clipboard("   "), None);
        assert_eq!(qr_from_clipboard(""), None);
    }

    #[test]
    fn desktop_is_a_harmless_noop() {
        assert!(!notify("Hermes", "done"));
        assert!(!open_url("https://example.com"));
        assert_eq!(clipboard(), None);
        assert_eq!(pick_file(), None);
        assert_eq!(scan_qr(), None);
        assert_eq!(pick_poll(), Picked::Idle);
        assert_eq!(qr_poll(), Qr::Idle);
        assert_eq!(stt_poll(), Stt::Idle);
        assert!(!speak("hello"));
        assert!(!speaking());
        stop_speak();
    }
}
