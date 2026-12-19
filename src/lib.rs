//! Hermes for phone and desktop, in Rust + egui. Talks the gateway's native session protocol
//! (JSON-RPC over `/api/ws`, auth = deployment session token), the transport the official apps use.
//! Chat history lives on the gateway; this app keeps only the connection settings.

pub mod agents;
pub mod android;
pub mod audit;
pub mod auto_route;
pub mod autoroute;
pub mod avatars;
pub mod center;
pub mod chatlist;
pub mod claude_ref;
pub mod commands;
pub mod composer;
pub mod composer_assist;
pub mod council;
pub mod craft;
pub mod errfix;
pub mod host_exec;
pub mod inbox;
pub mod jarvis;
pub mod library;
pub mod littlebit;
pub mod lobby;
pub mod markdown;
pub mod market;
pub mod messaging;
pub mod onestack;
pub mod phone;
pub mod platform_dev;
pub mod port;
pub mod powerkit;
pub mod prefs;
pub mod privacy;
pub mod research;
pub mod routines;
pub mod rpc;
pub mod secrets;
pub mod shell;
pub mod spend;
pub mod stackhub;
pub mod terminal;
pub mod toolcards;
pub mod transcript;
pub mod voice;

use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{
    Align, Align2, Color32, FontFamily, FontId, Layout, RichText, Sense, Stroke, TextStyle,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use rpc::{Client, Incoming};

/// Selects ring as the one rustls CryptoProvider for the whole process. Call before any TLS use:
/// first line of `main()` on desktop and of `android_main()` on Android. Without it rustls
/// panics in its worker thread ("Could not automatically determine the process-level
/// CryptoProvider") when more than one provider feature is in the build graph: ureq and
/// tungstenite both bring rustls, and an extra provider feature from any dependency leaves the
/// auto-detection ambiguous. Idempotent: a second call is a no-op.
pub fn install_crypto_provider() {
    // ring's provider is deprecated upstream for lacking post-quantum key exchange, but aws-lc-rs
    // is deliberately not in our build graph (Cargo.toml: ureq uses rustls-no-provider and
    // rustls enables only `ring`), so ring is the one provider we can install.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let _ = provider.install_default();
}

#[cfg(target_os = "android")]
static ANDROID_APP: std::sync::OnceLock<winit::platform::android::activity::AndroidApp> =
    std::sync::OnceLock::new();

/// Text on the Android clipboard, read through JNI (egui has no clipboard on Android).
#[cfg(target_os = "android")]
fn android_clipboard() -> Option<String> {
    use jni::objects::{JObject, JString};
    let ctx = ndk_context::android_context();
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }.ok()?;
    let mut env = vm.attach_current_thread().ok()?;
    let activity = unsafe { JObject::from_raw(ctx.context().cast()) };
    let name = env.new_string("clipboard").ok()?;
    let cm = env
        .call_method(
            &activity,
            "getSystemService",
            "(Ljava/lang/String;)Ljava/lang/Object;",
            &[(&name).into()],
        )
        .ok()?
        .l()
        .ok()?;
    let clip = env
        .call_method(&cm, "getPrimaryClip", "()Landroid/content/ClipData;", &[])
        .ok()?
        .l()
        .ok()?;
    if clip.is_null() {
        return None;
    }
    let item = env
        .call_method(
            &clip,
            "getItemAt",
            "(I)Landroid/content/ClipData$Item;",
            &[0.into()],
        )
        .ok()?
        .l()
        .ok()?;
    let text = env
        .call_method(&item, "getText", "()Ljava/lang/CharSequence;", &[])
        .ok()?
        .l()
        .ok()?;
    if text.is_null() {
        return None;
    }
    let s = env
        .call_method(&text, "toString", "()Ljava/lang/String;", &[])
        .ok()?
        .l()
        .ok()?;
    let js = JString::from(s);
    let out: String = env.get_string(&js).ok()?.into();
    Some(out)
}

// ── look: black canvas, Lora serif, round icon buttons (matches the official app) ─────────────
const LORA: &[u8] = include_bytes!("../assets/fonts/lora_regular.ttf");
const LORA_BOLD: &[u8] = include_bytes!("../assets/fonts/lora_bold.ttf");
const CARD: Color32 = Color32::from_rgb(28, 28, 30);
const BUBBLE: Color32 = Color32::from_rgb(42, 42, 44);
const MUTED: Color32 = Color32::from_rgb(140, 140, 146);
const ACCENT: Color32 = Color32::from_rgb(122, 122, 255);
const AVATARS: [Color32; 8] = [
    Color32::from_rgb(168, 60, 60),
    Color32::from_rgb(60, 120, 168),
    Color32::from_rgb(70, 140, 90),
    Color32::from_rgb(150, 110, 50),
    Color32::from_rgb(120, 80, 160),
    Color32::from_rgb(60, 140, 140),
    Color32::from_rgb(160, 80, 120),
    Color32::from_rgb(100, 100, 110),
];

/// User home directory: HOME on Unix/Android, USERPROFILE on Windows.
/// Path of eframe's `app.ron` inside our own config dir. eframe's default `storage_dir()` is
/// None on Android and iOS (`Saving disabled: Failed to find path to data_dir`), so both
/// entry points pass this to `NativeOptions::persistence_path`.
pub fn storage_path() -> Option<std::path::PathBuf> {
    let dir = secrets::config_dir()?;
    let _ = std::fs::create_dir_all(&dir);
    Some(dir.join("app.ron"))
}

/// Exponential backoff for automatic reconnects: 2s, 4s, 8s, 16s, then 30s cap.
fn reconnect_delay(attempt: u32) -> Duration {
    let secs = 2u64.saturating_mul(1u64 << attempt.min(4)).min(30);
    Duration::from_secs(secs)
}

pub(crate) fn home_dir() -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(std::path::PathBuf::from)
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME").map(std::path::PathBuf::from)
    }
}

fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}

const fn hex(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}
// Official desktop v1.0.7 palette, sampled from the running app (see OFFICIAL.md).
const D_BG: Color32 = hex(0x0d, 0x07, 0x18);
const D_RAIL: Color32 = hex(0x0d, 0x08, 0x15);
const D_PANEL: Color32 = hex(0x12, 0x0c, 0x1d);
const D_CARD: Color32 = hex(0x16, 0x10, 0x21);
const D_ACTIVE: Color32 = hex(0x24, 0x1e, 0x2d);
const D_COMPOSER: Color32 = hex(0x1a, 0x17, 0x20);
const D_BORDER: Color32 = hex(0x24, 0x1e, 0x2d);
const D_PRIMARY: Color32 = hex(0x6d, 0x28, 0xd9);
const D_BADGE: Color32 = hex(0x28, 0x13, 0x52);
const D_FG: Color32 = hex(0xea, 0xe4, 0xf2);
const D_HEAD: Color32 = hex(0xf3, 0xe8, 0xff);
const D_SUB: Color32 = hex(0x9a, 0x92, 0xa8);

fn desktop_visuals() -> egui::Visuals {
    let mut v = egui::Visuals::dark();
    v.override_text_color = Some(D_FG);
    v.panel_fill = D_BG;
    v.window_fill = D_PANEL;
    v.extreme_bg_color = D_BG;
    v.window_stroke = Stroke::new(1.0, D_BORDER);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, D_BORDER);
    v.widgets.inactive.bg_fill = D_CARD;
    v.widgets.inactive.weak_bg_fill = D_CARD;
    v.widgets.hovered.weak_bg_fill = D_ACTIVE;
    v.selection.bg_fill = D_PRIMARY.gamma_multiply(0.5);
    v
}

fn phone_visuals() -> egui::Visuals {
    let mut v = egui::Visuals::dark();
    v.override_text_color = Some(Color32::from_rgb(236, 236, 238));
    v.panel_fill = Color32::BLACK;
    v.window_fill = Color32::BLACK;
    v.extreme_bg_color = Color32::from_rgb(12, 12, 14);
    v.widgets.inactive.bg_fill = CARD;
    v.widgets.inactive.weak_bg_fill = CARD;
    v.selection.bg_fill = ACCENT.gamma_multiply(0.5);
    v
}

const MONA: &[u8] = include_bytes!("../assets/fonts/desktop/MonaSans.ttf");
const OSWALD: &[u8] = include_bytes!("../assets/fonts/desktop/Oswald.ttf");

/// Phone look = Lora serif; desktop look = Mona Sans body + Oswald display, as in the official desktop app.
fn install_fonts(ctx: &egui::Context, wide: bool) {
    let mut fonts = egui::FontDefinitions::default();
    fonts
        .font_data
        .insert("lora".into(), Arc::new(egui::FontData::from_static(LORA)));
    fonts.font_data.insert(
        "lora-bold".into(),
        Arc::new(egui::FontData::from_static(LORA_BOLD)),
    );
    fonts
        .font_data
        .insert("mona".into(), Arc::new(egui::FontData::from_static(MONA)));
    fonts.font_data.insert(
        "oswald".into(),
        Arc::new(egui::FontData::from_static(OSWALD)),
    );
    let fallback = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let (body, head) = if wide {
        ("mona", "oswald")
    } else {
        ("lora", "lora-bold")
    };
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, body.into());
    let mut b = vec![head.to_string()];
    b.extend(fallback);
    fonts.families.insert(bold(), b);
    ctx.set_fonts(fonts);
}

fn install_theme(ctx: &egui::Context) {
    install_fonts(ctx, false);

    ctx.set_visuals(phone_visuals());
    ctx.global_style_mut(|s| {
        s.text_styles
            .insert(TextStyle::Body, FontId::new(18.0, FontFamily::Proportional));
        s.text_styles.insert(
            TextStyle::Button,
            FontId::new(18.0, FontFamily::Proportional),
        );
        s.text_styles
            .insert(TextStyle::Heading, FontId::new(26.0, bold()));
        s.text_styles.insert(
            TextStyle::Small,
            FontId::new(14.0, FontFamily::Proportional),
        );
        s.text_styles.insert(
            TextStyle::Monospace,
            FontId::new(15.0, FontFamily::Monospace),
        );
        s.spacing.item_spacing = egui::vec2(10.0, 10.0);
    });
}

#[derive(Clone, Copy, PartialEq)]
#[allow(dead_code)] // Pencil/Trash stay for other screens that reuse these glyphs
enum Icon {
    Back,
    Gear,
    Pencil,
    Refresh,
    Send,
    Search,
    Chat,
    Agent,
    Link,
    Market,
    Library,
    Clock,
    Tray,
    Gauge,
    Prompt,
    Columns,
    Folder,
    Layers,
    Users,
    Shield,
    Chip,
    Bolt,
    Bell,
    Plus,
    Close,
    Trash,
    Menu,
    Filter,
    Dots,
    Play,
}

/// Icons are drawn as vector strokes: no icon font to ship, and they stay sharp at any DPI.
fn paint_icon(p: &egui::Painter, c: egui::Pos2, icon: Icon, color: Color32) {
    paint_icon_sized(p, c, icon, color, 1.0);
}

/// `s` scales the 24px glyph: 1.0 for the 44px round buttons, 0.72 for nav rows.
fn paint_icon_sized(p: &egui::Painter, c: egui::Pos2, icon: Icon, color: Color32, s: f32) {
    let st = Stroke::new(2.2 * s, color);
    let pt = |dx: f32, dy: f32| egui::pos2(c.x + dx * s, c.y + dy * s);
    let line = |pts: Vec<egui::Pos2>, st: Stroke| p.add(egui::Shape::line(pts, st));
    match icon {
        Icon::Back => {
            p.line_segment([pt(-8.0, 0.0), pt(8.0, 0.0)], st);
            line(vec![pt(-1.0, -8.0), pt(-8.0, 0.0), pt(-1.0, 8.0)], st);
        }
        Icon::Send => {
            p.line_segment([pt(0.0, 9.0), pt(0.0, -9.0)], st);
            line(vec![pt(-7.0, -2.0), pt(0.0, -9.0), pt(7.0, -2.0)], st);
        }
        Icon::Pencil => {
            p.line_segment([pt(-6.0, 6.0), pt(7.0, -7.0)], Stroke::new(5.0 * s, color));
            p.add(egui::Shape::convex_polygon(
                vec![pt(-9.0, 9.0), pt(-8.0, 3.0), pt(-3.0, 8.0)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Gear => {
            p.circle_stroke(c, 6.5 * s, st);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::FRAC_PI_4;
                let (s_, co) = a.sin_cos();
                p.line_segment(
                    [pt(co * 9.0, s_ * 9.0), pt(co * 12.0, s_ * 12.0)],
                    Stroke::new(3.0 * s, color),
                );
            }
        }
        Icon::Refresh => {
            let pts: Vec<egui::Pos2> = (0..=22)
                .map(|i| {
                    let a = (50.0 + i as f32 * 12.5).to_radians();
                    pt(a.cos() * 8.5, a.sin() * 8.5)
                })
                .collect();
            let end = *pts.last().unwrap();
            line(pts, st);
            line(
                vec![
                    egui::pos2(end.x - 1.0 * s, end.y - 6.0 * s),
                    end,
                    egui::pos2(end.x + 6.0 * s, end.y - 1.0 * s),
                ],
                st,
            );
        }
        Icon::Search => {
            p.circle_stroke(pt(-1.5, -1.5), 6.0 * s, st);
            p.line_segment([pt(3.5, 3.5), pt(8.5, 8.5)], st);
        }
        Icon::Chat => {
            // speech bubble: box with a tail at the bottom-left
            line(
                vec![
                    pt(-8.0, -7.0),
                    pt(8.0, -7.0),
                    pt(8.0, 4.0),
                    pt(-2.0, 4.0),
                    pt(-6.0, 8.0),
                    pt(-6.0, 4.0),
                    pt(-8.0, 4.0),
                    pt(-8.0, -7.0),
                ],
                st,
            );
        }
        Icon::Agent => {
            // robot head + antenna
            p.rect_stroke(
                egui::Rect::from_center_size(pt(0.0, 2.0), egui::vec2(15.0 * s, 12.0 * s)),
                3.0 * s,
                st,
                egui::StrokeKind::Inside,
            );
            p.line_segment([pt(0.0, -4.0), pt(0.0, -8.0)], st);
            p.circle_filled(pt(0.0, -9.0), 1.6 * s, color);
            p.circle_filled(pt(-3.5, 1.0), 1.5 * s, color);
            p.circle_filled(pt(3.5, 1.0), 1.5 * s, color);
        }
        Icon::Link => {
            // two connected plugs
            p.circle_stroke(pt(-5.0, 5.0), 4.0 * s, st);
            p.circle_stroke(pt(5.0, -5.0), 4.0 * s, st);
            p.line_segment([pt(-2.5, 2.5), pt(2.5, -2.5)], st);
        }
        Icon::Market => {
            // 2x2 grid
            for (dx, dy) in [(-5.0, -5.0), (5.0, -5.0), (-5.0, 5.0), (5.0, 5.0)] {
                p.rect_stroke(
                    egui::Rect::from_center_size(pt(dx, dy), egui::vec2(7.0 * s, 7.0 * s)),
                    1.5 * s,
                    st,
                    egui::StrokeKind::Inside,
                );
            }
        }
        Icon::Library => {
            // shelf of books
            p.line_segment([pt(-8.0, 8.0), pt(8.0, 8.0)], st);
            p.line_segment([pt(-5.0, 8.0), pt(-5.0, -7.0)], st);
            p.line_segment([pt(0.0, 8.0), pt(0.0, -9.0)], st);
            p.line_segment([pt(5.0, 8.0), pt(5.0, -5.0)], st);
        }
        Icon::Clock => {
            p.circle_stroke(c, 8.5 * s, st);
            line(vec![pt(0.0, -5.0), pt(0.0, 0.0), pt(4.0, 2.5)], st);
        }
        Icon::Tray => {
            // inbox tray
            line(
                vec![pt(-8.0, -8.0), pt(-8.0, 8.0), pt(8.0, 8.0), pt(8.0, -8.0)],
                st,
            );
            line(
                vec![
                    pt(-8.0, 2.0),
                    pt(-3.0, 2.0),
                    pt(-1.5, 4.5),
                    pt(1.5, 4.5),
                    pt(3.0, 2.0),
                    pt(8.0, 2.0),
                ],
                st,
            );
        }
        Icon::Gauge => {
            let pts: Vec<egui::Pos2> = (0..=16)
                .map(|i| {
                    let a = (200.0 - i as f32 * 14.0).to_radians();
                    pt(a.cos() * 8.5, a.sin() * 8.5 + 2.0)
                })
                .collect();
            line(pts, st);
            line(vec![pt(0.0, 3.0), pt(5.0, -3.0)], st);
        }
        Icon::Prompt => {
            line(vec![pt(-7.0, -5.0), pt(-2.0, 0.0), pt(-7.0, 5.0)], st);
            p.line_segment([pt(1.0, 6.0), pt(7.0, 6.0)], st);
        }
        Icon::Columns => {
            p.line_segment([pt(-5.0, -8.0), pt(-5.0, 8.0)], st);
            p.line_segment([pt(0.0, -8.0), pt(0.0, 3.0)], st);
            p.line_segment([pt(5.0, -8.0), pt(5.0, 6.0)], st);
        }
        Icon::Folder => {
            line(
                vec![
                    pt(-8.0, -6.0),
                    pt(-2.0, -6.0),
                    pt(0.5, -3.5),
                    pt(8.0, -3.5),
                    pt(8.0, 7.0),
                    pt(-8.0, 7.0),
                    pt(-8.0, -6.0),
                ],
                st,
            );
        }
        Icon::Layers => {
            for dy in [-5.0, 0.0, 5.0] {
                line(vec![pt(-8.0, dy), pt(0.0, dy - 4.0), pt(8.0, dy)], st);
            }
        }
        Icon::Users => {
            p.circle_stroke(pt(-3.5, -4.0), 3.2 * s, st);
            p.circle_stroke(pt(4.5, -3.0), 2.6 * s, st);
            line(
                vec![
                    pt(-9.0, 7.0),
                    pt(-9.0, 4.0),
                    pt(-3.5, 1.5),
                    pt(2.0, 4.0),
                    pt(2.0, 7.0),
                ],
                st,
            );
            line(vec![pt(4.5, 1.0), pt(8.5, 2.5), pt(8.5, 7.0)], st);
        }
        Icon::Shield => {
            line(
                vec![
                    pt(0.0, -9.0),
                    pt(7.0, -6.0),
                    pt(7.0, 1.0),
                    pt(0.0, 9.0),
                    pt(-7.0, 1.0),
                    pt(-7.0, -6.0),
                    pt(0.0, -9.0),
                ],
                st,
            );
        }
        Icon::Chip => {
            p.rect_stroke(
                egui::Rect::from_center_size(c, egui::vec2(11.0 * s, 11.0 * s)),
                2.0 * s,
                st,
                egui::StrokeKind::Inside,
            );
            for d in [-4.0, 0.0, 4.0] {
                p.line_segment([pt(d, -8.0), pt(d, -5.5)], st);
                p.line_segment([pt(d, 5.5), pt(d, 8.0)], st);
                p.line_segment([pt(-8.0, d), pt(-5.5, d)], st);
                p.line_segment([pt(5.5, d), pt(8.0, d)], st);
            }
        }
        Icon::Bolt => {
            line(
                vec![
                    pt(2.0, -9.0),
                    pt(-5.0, 1.0),
                    pt(0.0, 1.0),
                    pt(-2.0, 9.0),
                    pt(5.0, -1.0),
                    pt(0.0, -1.0),
                    pt(2.0, -9.0),
                ],
                st,
            );
        }
        Icon::Bell => {
            line(
                vec![
                    pt(-7.0, 5.0),
                    pt(-6.0, 3.0),
                    pt(-6.0, -1.0),
                    pt(-3.0, -5.5),
                    pt(0.0, -7.0),
                    pt(3.0, -5.5),
                    pt(6.0, -1.0),
                    pt(6.0, 3.0),
                    pt(7.0, 5.0),
                    pt(-7.0, 5.0),
                ],
                st,
            );
            p.line_segment([pt(-2.0, 7.5), pt(2.0, 7.5)], st);
        }
        Icon::Plus => {
            p.line_segment([pt(-7.0, 0.0), pt(7.0, 0.0)], st);
            p.line_segment([pt(0.0, -7.0), pt(0.0, 7.0)], st);
        }
        Icon::Close => {
            p.line_segment([pt(-6.0, -6.0), pt(6.0, 6.0)], st);
            p.line_segment([pt(6.0, -6.0), pt(-6.0, 6.0)], st);
        }
        Icon::Trash => {
            p.line_segment([pt(-8.0, -5.0), pt(8.0, -5.0)], st);
            line(
                vec![pt(-4.5, -5.0), pt(-4.0, -8.0), pt(4.0, -8.0), pt(4.5, -5.0)],
                st,
            );
            line(
                vec![pt(-6.0, -5.0), pt(-5.0, 8.0), pt(5.0, 8.0), pt(6.0, -5.0)],
                st,
            );
        }
        Icon::Menu => {
            for dy in [-5.0, 0.0, 5.0] {
                p.line_segment([pt(-7.0, dy), pt(7.0, dy)], st);
            }
        }
        // Official phone's filter glyph: three shrinking bars.
        Icon::Filter => {
            p.line_segment([pt(-9.0, -5.0), pt(9.0, -5.0)], st);
            p.line_segment([pt(-6.0, 0.0), pt(6.0, 0.0)], st);
            p.line_segment([pt(-3.0, 5.0), pt(3.0, 5.0)], st);
        }
        Icon::Dots => {
            for dx in [-7.0, 0.0, 7.0] {
                p.circle_filled(pt(dx, 0.0), 2.2 * s, color);
            }
        }
        // Jarvis Game: play triangle inside a ring.
        Icon::Play => {
            p.circle_stroke(c, 8.5 * s, st);
            p.add(egui::Shape::convex_polygon(
                vec![pt(-2.5, -4.5), pt(4.5, 0.0), pt(-2.5, 4.5)],
                color,
                Stroke::NONE,
            ));
        }
    }
}

fn round_btn(ui: &mut egui::Ui, icon: Icon) -> egui::Response {
    let (r, p) = ui.allocate_painter(egui::vec2(44.0, 44.0), Sense::click());
    let fill = if r.is_pointer_button_down_on() {
        Color32::from_gray(44)
    } else {
        Color32::from_gray(10)
    };
    p.circle(
        r.rect.center(),
        21.0,
        fill,
        Stroke::new(1.0, Color32::from_gray(52)),
    );
    let color = if ui.is_enabled() {
        Color32::WHITE
    } else {
        Color32::from_gray(90)
    };
    paint_icon(&p, r.rect.center(), icon, color);
    r
}

fn avatar_color(name: &str) -> Color32 {
    AVATARS[name
        .bytes()
        .fold(0usize, |a, b| a.wrapping_mul(31).wrapping_add(b as usize))
        % AVATARS.len()]
}

fn paint_avatar(p: &egui::Painter, center: egui::Pos2, radius: f32, name: &str) {
    p.circle_filled(center, radius, avatar_color(name));
    let initial = name
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "H".into());
    p.text(
        center,
        Align2::CENTER_CENTER,
        initial,
        FontId::new(radius * 0.95, bold()),
        Color32::WHITE,
    );
}

/// One list row: optional avatar, a serif title, a muted second line, right-aligned note.
/// Kept for the other screen modules (see WORKERS.md); the shell now draws its own rows.
#[allow(dead_code)]
fn list_row(
    ui: &mut egui::Ui,
    title: &str,
    sub: &str,
    right: &str,
    avatar: Option<&str>,
    indent: f32,
) -> egui::Response {
    let h = if sub.is_empty() { 58.0 } else { 70.0 };
    let (r, p) = ui.allocate_painter(egui::vec2(ui.available_width(), h), Sense::click());
    if r.is_pointer_button_down_on() {
        p.rect_filled(r.rect, 14.0, Color32::from_gray(18));
    }
    let mut x = r.rect.left() + indent;
    let cy = r.rect.center().y;
    if let Some(name) = avatar {
        paint_avatar(&p, egui::pos2(x + 24.0, cy), 24.0, name);
        x += 62.0;
    } else {
        // tree stub, as the official app nests sessions under an agent
        let s = Stroke::new(1.0, Color32::from_gray(60));
        p.line_segment(
            [egui::pos2(x + 6.0, r.rect.top()), egui::pos2(x + 6.0, cy)],
            s,
        );
        p.line_segment([egui::pos2(x + 6.0, cy), egui::pos2(x + 24.0, cy)], s);
        x += 36.0;
    }
    let width = (r.rect.right() - x - if right.is_empty() { 8.0 } else { 70.0 }).max(40.0);
    let galley = |text: &str, font: FontId, color: Color32| {
        let mut job = egui::text::LayoutJob::simple(text.to_string(), font, color, width);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        p.layout_job(job)
    };
    let title_g = galley(
        title,
        FontId::new(22.0, FontFamily::Proportional),
        Color32::WHITE,
    );
    if sub.is_empty() {
        p.galley(
            egui::pos2(x, cy - title_g.size().y / 2.0),
            title_g,
            Color32::WHITE,
        );
    } else {
        let sub_g = galley(sub, FontId::new(15.0, FontFamily::Proportional), MUTED);
        let total = title_g.size().y + 2.0 + sub_g.size().y;
        p.galley(
            egui::pos2(x, cy - total / 2.0),
            title_g.clone(),
            Color32::WHITE,
        );
        p.galley(
            egui::pos2(x, cy - total / 2.0 + title_g.size().y + 2.0),
            sub_g,
            MUTED,
        );
    }
    if !right.is_empty() {
        p.text(
            egui::pos2(r.rect.right() - 6.0, cy),
            Align2::RIGHT_CENTER,
            right,
            FontId::new(16.0, FontFamily::Proportional),
            MUTED,
        );
    }
    r
}

/// One row of the command list: name, one-line description, kind tag on the right.
fn cmd_row(ui: &mut egui::Ui, name: &str, desc: &str, tag: &str, selected: bool) -> egui::Response {
    let (r, p) = ui.allocate_painter(egui::vec2(ui.available_width(), 50.0), Sense::click());
    if selected {
        p.rect_filled(r.rect, 10.0, Color32::from_white_alpha(22));
    } else if r.hovered() {
        p.rect_filled(r.rect, 10.0, Color32::from_white_alpha(10));
    }
    let tag_w = 64.0;
    p.text(
        egui::pos2(r.rect.right() - 8.0, r.rect.center().y),
        Align2::RIGHT_CENTER,
        tag,
        FontId::new(12.0, FontFamily::Proportional),
        MUTED,
    );
    let w = r.rect.width() - tag_w - 16.0;
    let one = |text: &str, size: f32, color: Color32, fam: FontFamily, y: f32| {
        let mut job =
            egui::text::LayoutJob::simple(text.to_string(), FontId::new(size, fam), color, w);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let g = p.layout_job(job);
        p.galley(egui::pos2(r.rect.left() + 10.0, r.rect.top() + y), g, color);
    };
    one(name, 17.0, Color32::WHITE, bold(), 5.0);
    one(desc, 13.0, MUTED, FontFamily::Proportional, 28.0);
    r
}

/// One sidebar entry: highlighted pill when active. Kept for other screen modules.
#[allow(dead_code)]
fn nav_row(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    let (r, p) = ui.allocate_painter(egui::vec2(ui.available_width(), 38.0), Sense::click());
    if active {
        p.rect_filled(r.rect, 8.0, D_ACTIVE);
    } else if r.hovered() {
        p.rect_filled(r.rect, 8.0, D_CARD);
    }
    let mut job = egui::text::LayoutJob::simple(
        label.to_string(),
        FontId::new(18.0, FontFamily::Proportional),
        Color32::WHITE,
        r.rect.width() - 24.0,
    );
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let g = p.layout_job(job);
    p.galley(
        egui::pos2(r.rect.left() + 12.0, r.rect.center().y - g.size().y / 2.0),
        g,
        Color32::WHITE,
    );
    r
}

/// Replies are rendered as plain serif text, with fenced code blocks in a dark monospace box.
/// Kept as the legacy plain renderer; the markdown module renders chats today.
#[allow(dead_code)]
fn render_reply(ui: &mut egui::Ui, text: &str) {
    for (i, chunk) in text.split("```").enumerate() {
        if i % 2 == 1 {
            let code = chunk
                .split_once('\n')
                .map(|(_, rest)| rest)
                .unwrap_or(chunk)
                .trim_end();
            egui::Frame::new()
                .fill(Color32::from_rgb(20, 20, 22))
                .corner_radius(12)
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(
                        egui::Label::new(RichText::new(code).monospace().size(15.0))
                            .wrap()
                            .selectable(true),
                    );
                });
        } else if !chunk.trim().is_empty() {
            ui.add(
                egui::Label::new(RichText::new(chunk.trim()).size(19.0))
                    .wrap()
                    .selectable(true),
            );
        }
    }
}

// ── state ────────────────────────────────────────────────────────────────────────────────────
#[derive(Clone, Serialize, Deserialize)]
pub struct Settings {
    /// Webapp address, e.g. `http://100.x.y.z:9120` (Tailscale) or `http://192.168.x.y:9120` (LAN).
    pub base_url: String,
    /// Deployment session token (`~/.hermes/webapp/deployment-token` on the PC). Held in memory
    /// only: the secure store (OS keychain / 0600 file) persists it, and `skip_serializing` keeps
    /// it out of eframe's plaintext storage. `default` still reads legacy values for migration.
    #[serde(default, skip_serializing)]
    pub token: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            base_url: option_env!("HERMES_DEFAULT_URL")
                .unwrap_or("https://your-pc.your-tailnet.ts.net")
                .into(),
            token: String::new(),
        }
    }
}

#[derive(Clone)]
struct Msg {
    role: String,
    content: String,
}

#[derive(Clone)]
struct SessionRow {
    id: String,
    title: String,
    preview: String,
    #[allow(dead_code)] // parsed from `message_count`; the panel shows counts per agent
    count: u64,
    /// Owning profile name (from `/api/profiles/sessions`); empty when the list came from the RPC.
    profile: String,
    /// Unix seconds of last activity; 0 when unknown.
    last_active: f64,
}

#[derive(Clone, Default)]
struct SearchHit {
    sid: String,
    title: String,
    preview: String,
    snippet: String,
    profile: String,
    last_active: f64,
}

#[derive(Clone)]
struct Profile {
    name: String,
    display: String,
    sub: String,
    description: String,
}

/// One open chat tab. The active tab's live values stay on HermesApp (composer/transcript read
/// `self.messages` etc.); switching stashes them here and loads the other tab's copy.
struct Tab {
    key: u64,
    sid: Option<String>,
    stored: Option<String>,
    title: String,
    profile: Option<String>,
    messages: Vec<Msg>,
    streaming: String,
    busy: bool,
    input: String,
    approval: Option<Approval>,
    tr: transcript::State,
}

#[derive(Clone)]
struct MarketItem {
    name: String,
    identifier: String,
    description: String,
    trust: String,
}

#[derive(Clone)]
struct PluginRow {
    key: String,
    name: String,
    version: String,
    source: String,
    enabled: bool,
    tools: usize,
    desc: String,
}

#[derive(PartialEq, Clone, Copy)]
enum SkillTab {
    Installed,
    Market,
}

#[derive(Clone)]
struct KTask {
    id: String,
    title: String,
    assignee: String,
    priority: i64,
    body: String,
}

#[derive(Clone)]
struct Connector {
    category: String,
    name: String,
    desc: String,
}

/// One REST call to the webapp, used for the parts the websocket protocol does not carry (Kanban).
fn rest_call(
    base: &str,
    token: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Result<Value, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .http_status_as_error(false)
        .build()
        .into();
    let url = format!("{}{path}", base.trim().trim_end_matches('/'));
    let resp = match (method, body) {
        ("GET", _) => agent
            .get(&url)
            .header("X-Hermes-Session-Token", token)
            .call(),
        ("POST", Some(b)) => agent
            .post(&url)
            .header("X-Hermes-Session-Token", token)
            .send_json(&b),
        ("PUT", Some(b)) => agent
            .put(&url)
            .header("X-Hermes-Session-Token", token)
            .send_json(&b),
        ("PATCH", Some(b)) => agent
            .patch(&url)
            .header("X-Hermes-Session-Token", token)
            .send_json(&b),
        ("DELETE", _) => agent
            .delete(&url)
            .header("X-Hermes-Session-Token", token)
            .call(),
        _ => return Err(format!("unsupported request {method} {path}")),
    };
    let mut resp = resp.map_err(|e| format!("network: {e}"))?;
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

#[derive(Clone)]
struct Approval {
    request_id: String,
    text: String,
    choices: Vec<String>,
}

type Booted = Result<(Client, Receiver<Incoming>), String>;
type Answer = Receiver<Result<Value, String>>;

#[derive(Debug, PartialEq, Clone, Copy)]
enum Screen {
    Home,
    Chat,
    Settings,
    Skills,
    Plugins,
    Files,
    Kanban,
    Connections,
    Commands,
    AutoRouter,
    Agents,
    Market,
    Routines,
    Inbox,
    Library,
    Messaging,
    Center,
    Council,
    Research,
    Audit,
    PlatformDev,
    Phone,
    LittleBit,
    Lobby,
    Powerkit,
    Terminal,
    StackHub,
    OneStack,
    ClaudeRef,
    HostExec,
    Jarvis,
    Privacy,
    Port,
    Craft,
    Spend,
    ErrFix,
}

impl Screen {
    /// Every screen variant, for nav coverage tests. The compiler cannot enumerate variants, so
    /// keep this list in sync with the enum (the exhaustive matches in shell.rs catch additions).
    #[allow(dead_code)]
    pub(crate) const ALL: [Screen; 36] = [
        Screen::Home,
        Screen::Chat,
        Screen::Settings,
        Screen::Skills,
        Screen::Plugins,
        Screen::AutoRouter,
        Screen::Files,
        Screen::Kanban,
        Screen::Connections,
        Screen::Commands,
        Screen::Agents,
        Screen::Market,
        Screen::Routines,
        Screen::Inbox,
        Screen::Library,
        Screen::Messaging,
        Screen::Center,
        Screen::Council,
        Screen::Research,
        Screen::Audit,
        Screen::PlatformDev,
        Screen::Phone,
        Screen::LittleBit,
        Screen::Lobby,
        Screen::Powerkit,
        Screen::Terminal,
        Screen::StackHub,
        Screen::OneStack,
        Screen::ClaudeRef,
        Screen::HostExec,
        Screen::Jarvis,
        Screen::Privacy,
        Screen::Port,
        Screen::Craft,
        Screen::Spend,
        Screen::ErrFix,
    ];
}

#[derive(PartialEq, Clone, Copy)]
enum Conn {
    Off,
    Connecting,
    On,
}

pub struct HermesApp {
    settings: Settings,
    /// OS keychain / 0600 file store for the gateway token and council keys.
    secrets: secrets::Store,
    /// True after migrating a legacy plaintext token: forces an immediate eframe save so the
    /// old plaintext token is scrubbed from app.ron on the first frame.
    scrub_legacy_storage: bool,
    screen: Screen,
    conn: Conn,
    /// Automatic reconnect: next attempt time and consecutive failure count.
    retry_at: Option<Instant>,
    retry_n: u32,
    status: String,
    boot_rx: Option<Receiver<Booted>>,
    client: Option<Client>,
    incoming: Option<Receiver<Incoming>>,
    sid: Option<String>,
    title: String,
    profile: Option<String>,
    messages: Vec<Msg>,
    streaming: String,
    busy: bool,
    input: String,
    profiles: Vec<Profile>,
    sessions: Vec<SessionRow>,
    approval: Option<Approval>,
    create_rx: Option<Answer>,
    list_rx: Option<Answer>,
    profiles_rx: Option<Answer>,
    resume_rx: Option<Answer>,
    submit_rx: Option<Answer>,
    // utility session: carries shell.exec for the Files screen without touching a chat
    util_sid: Option<String>,
    util_rx: Option<Answer>,
    skills: Vec<(String, Vec<String>)>,
    skills_rx: Option<Answer>,
    skill_tab: SkillTab,
    skill_filter: String,
    market: Vec<MarketItem>,
    market_page: u64,
    market_pages: u64,
    market_rx: Option<Answer>,
    install_rx: Option<Answer>,
    installing: String,
    plugins: Vec<PluginRow>,
    plugins_rx: Option<Answer>,
    autoroute: autoroute::State,
    toggle_rx: Option<Answer>,
    path: String,
    want_dir: Option<String>,
    entries: Vec<(String, bool)>,
    files_rx: Option<Answer>,
    show_hidden: bool,
    ctx: egui::Context,
    /// Wide window (desktop or tablet): sidebar layout instead of the phone layout.
    wide: bool,
    auto_send: bool,
    cmds: Vec<commands::Cmd>,
    cmd_catalog_rx: Option<Answer>,
    cmd_q: String,
    cmd_kind: Option<commands::Kind>,
    cmd_sel: Option<commands::Cmd>,
    cmd_arg: String,
    cmd_out: String,
    cmd_rx: Option<Answer>,
    cmd_confirm: bool,
    agents: agents::State,
    mkt: market::State,
    routines: routines::State,
    inbox: inbox::State,
    library: library::State,
    messaging: messaging::State,
    center: center::State,
    council: council::State,
    research: research::State,
    audit: audit::State,
    platform_dev: platform_dev::State,
    phone: phone::State,
    littlebit: littlebit::State,
    lobby: lobby::State,
    powerkit: powerkit::State,
    terminal: terminal::State,
    stackhub: stackhub::State,
    onestack: onestack::State,
    claude_ref: claude_ref::State,
    host_exec: host_exec::State,
    spend: spend::State,
    errfix: errfix::State,
    jarvis: jarvis::State,
    port: port::State,
    craft: craft::State,
    privacy: privacy::State,
    prefs: prefs::State,
    tr: transcript::State,
    voice: voice::State,
    last_wide: Option<bool>,
    #[allow(dead_code)]
    kb_shown: bool,
    board: Vec<(String, Vec<KTask>)>,
    kb_sel: usize,
    kb_open: String,
    kb_title: String,
    kb_assignee: String,
    board_rx: Option<Answer>,
    kb_act_rx: Option<Answer>,
    catalog: Vec<Connector>,
    accounts: usize,
    catalog_rx: Option<Answer>,
    accounts_rx: Option<Answer>,
    conn_filter: String,
    machine: String,
    model_line: String,
    machine_rx: Option<Answer>,
    model_rx: Option<Answer>,
    // ── app shell: tabs, chats panel, search, rename/delete ──
    tabs: Vec<Tab>,
    tab_active: u64,
    tab_next: u64,
    /// Tab a pending session.create / session.resume answer belongs to (survives tab switches).
    create_tab: Option<u64>,
    resume_tab: Option<u64>,
    /// Expanded agent card in the Chats panel (profile name).
    sel_agent: Option<String>,
    /// Agent whose full chat list is shown (past the 6-row fold).
    show_all_agent: Option<String>,
    search_q: String,
    search_rx: Option<Answer>,
    search_hits: Vec<SearchHit>,
    search_failed: String,
    search_sent: String,
    search_at: Option<Instant>,
    /// Session id being renamed + draft text (the edit lives here so focus survives repaints).
    renaming: Option<(String, String)>,
    /// Session id whose row action strip is open.
    row_menu: Option<String>,
    /// Session id awaiting delete confirmation.
    confirm_del: Option<String>,
    rename_rx: Option<Answer>,
    rename_target: Option<(String, String)>,
    delete_rx: Option<Answer>,
    delete_target: Option<(String, String)>,
    /// `session.close` of a live chat ahead of its delete (the gateway refuses the latter live).
    close_rx: Option<Answer>,
    close_target: Option<(String, String)>,
    /// REST list of chats across all profiles; the RPC list is the fallback when it fails.
    rest_sessions_rx: Option<Answer>,
    rest_ok: bool,
    chat_counts: HashMap<String, u64>,
    ws_sessions: Vec<SessionRow>,
    /// (texture, last attempt unix secs) per agent name; a miss is retried once a second so an
    /// avatar module that starts returning textures later still gets used.
    avatar_cache: HashMap<String, (Option<egui::TextureHandle>, f64)>,
    more_open: bool,
    /// Ids of chats the gateway flags unread (REST list `unread`).
    unread_ids: std::collections::HashSet<String>,
    phone_search: bool,
    phone_only_active: bool,
    chat_menu_open: bool,
    chat_menu_armed: bool,
}

const KEY_SETTINGS: &str = "settings";

/// Waits for the gateway to answer `/api/status` (it returns 403/503 for a few seconds after a
/// restart), then opens the socket. Runs on a worker thread so the UI never blocks.
fn boot(s: Settings, ctx: egui::Context) -> Booted {
    let base = s.base_url.trim().trim_end_matches('/').to_string();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(5)))
        .http_status_as_error(false)
        .build()
        .into();
    let mut last = String::from("no answer");
    for _ in 0..40 {
        match agent
            .get(&format!("{base}/api/status"))
            .header("X-Hermes-Session-Token", s.token.trim())
            .call()
        {
            Ok(r) if r.status().as_u16() == 200 => {
                let url = rpc::ws_url(&base, s.token.trim());
                return Client::connect(&url, move || ctx.request_repaint());
            }
            Ok(r) => last = format!("gateway answered HTTP {}", r.status()),
            Err(e) => last = format!("cannot reach {base}: {e}"),
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    Err(last)
}

fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// User/assistant turns of a `session.resume` reply, skipping blank and tool/system rows.
fn parse_messages(v: &Value) -> Vec<Msg> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let role = m["role"].as_str()?.to_string();
            let content = if m["content"].is_null() {
                text_of(&m["text"])
            } else {
                text_of(&m["content"])
            };
            (!content.trim().is_empty() && (role == "user" || role == "assistant"))
                .then_some(Msg { role, content })
        })
        .collect()
}

fn nanos() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

impl HermesApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut settings: Settings = cc
            .storage
            .and_then(|st| eframe::get_value(st, KEY_SETTINGS))
            .unwrap_or_default();
        if let Some(d) = secrets::config_dir() {
            if let Err(e) = std::fs::create_dir_all(&d) {
                log::warn!("could not create config dir {}: {e}", d.display());
            }
        }
        let secrets = secrets::Store::open();
        // Migrate any legacy plaintext token out of eframe storage (and defensively out of
        // prefs.json) into the secure store. `adopt_gateway_token` also loads the stored token
        // when there is no legacy value. Saving later scrubs the token from app.ron, and
        // `scrub_legacy_storage` triggers that save on the first frame.
        let legacy_token = std::mem::take(&mut settings.token);
        let mut scrub_legacy_storage = !legacy_token.trim().is_empty();
        settings.token = secrets::adopt_gateway_token(&secrets, &legacy_token);
        if let Some(p) = secrets::config_dir().map(|d| d.join("prefs.json")) {
            if secrets::migrate_token_from_json(&p, &secrets) {
                scrub_legacy_storage = true;
            }
        }
        // eframe has no storage path on Android (file_storage::storage_dir() = None), so base_url
        // is also written to config_dir()/prefs.json by persist_settings(). It wins over eframe
        // storage: it is the copy updated on every Connect / field edit on both platforms.
        if let Some(u) = secrets::load_pref("base_url") {
            settings.base_url = u;
        }
        // Desktop launch override, e.g. `HERMES_TOKEN=$(cat ~/.hermes/webapp/deployment-token) hermes-mobile-desktop`.
        if let Ok(u) = std::env::var("HERMES_URL") {
            settings.base_url = u;
        }
        if let Ok(t) = std::env::var("HERMES_TOKEN") {
            settings.token = t;
        }
        install_theme(&cc.egui_ctx);
        // Phones have high DPI; bump size so it is usable with a thumb.
        cc.egui_ctx.set_zoom_factor(if cfg!(target_os = "android") {
            1.15
        } else {
            1.0
        });
        let have_token = !settings.token.trim().is_empty();
        let mut app = Self {
            settings,
            secrets,
            scrub_legacy_storage,
            screen: if have_token {
                Screen::Home
            } else {
                Screen::Settings
            },
            conn: Conn::Off,
            retry_at: None,
            retry_n: 0,
            status: String::new(),
            boot_rx: None,
            client: None,
            incoming: None,
            sid: None,
            title: String::new(),
            profile: None,
            messages: vec![],
            streaming: String::new(),
            busy: false,
            input: String::new(),
            profiles: vec![],
            sessions: vec![],
            approval: None,
            create_rx: None,
            list_rx: None,
            profiles_rx: None,
            resume_rx: None,
            submit_rx: None,
            util_sid: None,
            util_rx: None,
            skills: vec![],
            skills_rx: None,
            skill_tab: SkillTab::Installed,
            skill_filter: String::new(),
            market: vec![],
            market_page: 1,
            market_pages: 1,
            market_rx: None,
            install_rx: None,
            installing: String::new(),
            plugins: vec![],
            plugins_rx: None,
            autoroute: Default::default(),
            toggle_rx: None,
            path: String::new(),
            want_dir: None,
            entries: vec![],
            files_rx: None,
            show_hidden: false,
            ctx: cc.egui_ctx.clone(),
            wide: false,
            auto_send: false,
            cmds: commands::baked(),
            cmd_catalog_rx: None,
            cmd_q: String::new(),
            cmd_kind: None,
            cmd_sel: None,
            cmd_arg: String::new(),
            cmd_out: String::new(),
            cmd_rx: None,
            cmd_confirm: false,
            agents: Default::default(),
            mkt: Default::default(),
            routines: Default::default(),
            inbox: Default::default(),
            library: Default::default(),
            messaging: Default::default(),
            center: Default::default(),
            council: Default::default(),
            research: Default::default(),
            audit: Default::default(),
            platform_dev: Default::default(),
            phone: Default::default(),
            littlebit: Default::default(),
            lobby: Default::default(),
            powerkit: Default::default(),
            terminal: Default::default(),
            stackhub: Default::default(),
            onestack: Default::default(),
            claude_ref: Default::default(),
            host_exec: Default::default(),
            spend: Default::default(),
            errfix: Default::default(),
            jarvis: Default::default(),
            port: Default::default(),
            craft: Default::default(),
            privacy: Default::default(),
            prefs: Default::default(),
            tr: Default::default(),
            voice: Default::default(),
            last_wide: None,
            kb_shown: false,
            board: vec![],
            kb_sel: 0,
            kb_open: String::new(),
            kb_title: String::new(),
            kb_assignee: String::new(),
            board_rx: None,
            kb_act_rx: None,
            catalog: vec![],
            accounts: 0,
            catalog_rx: None,
            accounts_rx: None,
            conn_filter: String::new(),
            machine: String::new(),
            model_line: String::new(),
            machine_rx: None,
            model_rx: None,
            tabs: vec![],
            tab_active: 0,
            tab_next: 0,
            create_tab: None,
            resume_tab: None,
            sel_agent: None,
            show_all_agent: None,
            search_q: String::new(),
            search_rx: None,
            search_hits: vec![],
            search_failed: String::new(),
            search_sent: String::new(),
            search_at: None,
            renaming: None,
            row_menu: None,
            confirm_del: None,
            rename_rx: None,
            rename_target: None,
            delete_rx: None,
            delete_target: None,
            close_rx: None,
            close_target: None,
            rest_sessions_rx: None,
            rest_ok: false,
            chat_counts: HashMap::new(),
            ws_sessions: vec![],
            avatar_cache: HashMap::new(),
            more_open: false,
            unread_ids: Default::default(),
            phone_search: false,
            phone_only_active: false,
            chat_menu_open: false,
            chat_menu_armed: false,
        };
        if have_token {
            app.connect(&cc.egui_ctx);
        }
        powerkit::run_lesson_guard();
        app
    }

    /// Writes the gateway token to the secret store and base_url to config_dir()/prefs.json.
    /// Called at Connect time and on every field edit — not only from `eframe::App::save`,
    /// because eframe has no storage path on Android and never calls `save()` there.
    fn persist_settings(&self) {
        let token = self.settings.token.trim();
        let res = if token.is_empty() {
            self.secrets.delete(secrets::GATEWAY_ACCOUNT)
        } else {
            self.secrets.set(secrets::GATEWAY_ACCOUNT, token)
        };
        if let Err(e) = res {
            log::warn!("could not persist gateway token: {e}");
        }
        if let Err(e) = secrets::store_pref("base_url", self.settings.base_url.trim()) {
            log::warn!("could not persist base_url: {e}");
        }
    }

    fn connect(&mut self, ctx: &egui::Context) {
        if self.conn == Conn::Connecting {
            return;
        }
        self.persist_settings();
        powerkit::run_lesson_guard();
        self.conn = Conn::Connecting;
        self.status = "Connecting…".into();
        self.client = None;
        self.incoming = None;
        self.sid = None;
        let (tx, rx) = channel();
        let (s, ctx) = (self.settings.clone(), ctx.clone());
        std::thread::spawn(move || {
            let r = boot(s, ctx.clone());
            let _ = tx.send(r);
            ctx.request_repaint();
        });
        self.boot_rx = Some(rx);
    }

    /// Stashes the live chat fields into the active tab entry (no-op before any tab exists).
    fn stash_active(&mut self) {
        let k = self.tab_active;
        let Some(t) = self.tabs.iter_mut().find(|t| t.key == k) else {
            return;
        };
        t.sid = self.sid.clone();
        t.title = self.title.clone();
        t.profile = self.profile.clone();
        t.messages = self.messages.clone();
        t.streaming = self.streaming.clone();
        t.busy = self.busy;
        t.input = self.input.clone();
        t.approval = self.approval.clone();
        t.tr = std::mem::take(&mut self.tr);
    }

    /// Copies the live chat fields into the active tab entry without touching the transcript
    /// state: used when navigating to another screen, where the live chat stays the truth.
    fn sync_active_to_tab(&mut self) {
        let k = self.tab_active;
        let Some(t) = self.tabs.iter_mut().find(|t| t.key == k) else {
            return;
        };
        t.sid = self.sid.clone();
        t.title = self.title.clone();
        t.profile = self.profile.clone();
        t.messages = self.messages.clone();
        t.streaming = self.streaming.clone();
        t.busy = self.busy;
        t.input = self.input.clone();
        t.approval = self.approval.clone();
    }

    /// Makes `key` the active tab, saving the previous one first.
    fn activate_tab(&mut self, key: u64) {
        if self.tab_active == key || !self.tabs.iter().any(|t| t.key == key) {
            return;
        }
        self.stash_active();
        let Some(t) = self.tabs.iter_mut().find(|t| t.key == key) else {
            return;
        };
        self.tab_active = key;
        self.sid = t.sid.clone();
        self.title = t.title.clone();
        self.profile = t.profile.clone();
        self.messages = t.messages.clone();
        self.streaming = t.streaming.clone();
        self.busy = t.busy;
        self.input = t.input.clone();
        self.approval = t.approval.clone();
        self.tr = std::mem::take(&mut t.tr);
        self.screen = Screen::Chat;
    }

    /// Resets the live chat fields; the caller then pushes a fresh Tab.
    fn clear_active_chat(&mut self) {
        self.messages.clear();
        self.tr = Default::default();
        self.streaming.clear();
        self.approval = None;
        self.busy = false;
        self.input.clear();
        self.sid = None;
        self.profile = None;
        self.title.clear();
    }

    /// Adds an empty tab and makes it active. Returns its key.
    fn new_tab(&mut self, title: &str, profile: Option<String>) -> u64 {
        self.tab_next += 1;
        let key = self.tab_next;
        self.tabs.push(Tab {
            key,
            sid: None,
            stored: None,
            title: title.to_string(),
            profile: profile.clone(),
            messages: vec![],
            streaming: String::new(),
            busy: false,
            input: String::new(),
            approval: None,
            tr: Default::default(),
        });
        self.tab_active = key;
        self.clear_active_chat();
        self.title = title.to_string();
        self.profile = profile;
        key
    }

    /// The active tab is a brand-new chat that was never sent: reuse it instead of stacking drafts.
    fn active_is_draft(&self) -> bool {
        self.tabs
            .iter()
            .find(|t| t.key == self.tab_active)
            .is_some_and(|t| t.sid.is_none() && t.stored.is_none() && t.messages.is_empty())
    }

    fn close_tab(&mut self, key: u64) {
        let Some(idx) = self.tabs.iter().position(|t| t.key == key) else {
            return;
        };
        let was_active = key == self.tab_active;
        self.tabs.remove(idx);
        if !was_active {
            return;
        }
        self.tab_active = 0;
        self.clear_active_chat();
        if let Some(next) = self
            .tabs
            .get(idx.min(self.tabs.len().saturating_sub(1)))
            .map(|t| t.key)
        {
            self.activate_tab(next);
        } else {
            self.screen = Screen::Home;
        }
    }

    fn open_new_chat(&mut self, profile: Option<String>) {
        if self.client.is_none() {
            return;
        }
        let title = "Untitled chat".to_string();
        let key = if self.active_is_draft() {
            // Reuse the empty draft slot (possibly for another agent) instead of stacking drafts.
            let k = self.tab_active;
            if let Some(t) = self.tabs.iter_mut().find(|t| t.key == k) {
                t.title = title.clone();
                t.profile = profile.clone();
                t.sid = None;
            }
            self.title = title.clone();
            self.profile = profile.clone();
            self.sid = None;
            k
        } else {
            self.new_tab(&title, profile.clone())
        };
        let params = match &profile {
            Some(p) => json!({"profile": p}),
            None => json!({}),
        };
        if profile.is_some() {
            self.sel_agent = profile;
        }
        if let Some(c) = &self.client {
            self.create_tab = Some(key);
            self.create_rx = Some(c.call("session.create", params));
        }
        self.screen = Screen::Chat;
    }

    fn refresh(&mut self) {
        if self.client.is_none() {
            return;
        }
        // Chats across every profile with their owning profile tag, like the official sidebar.
        // The RPC list stays as the fallback if this route is missing.
        self.rest_sessions_rx = Some(self.rest("GET", chatlist::CHATS_PATH.into(), None));
        if let Some(c) = &self.client {
            self.list_rx = Some(c.call("session.list", json!({"limit": 50})));
            self.profiles_rx = Some(c.call("profiles.list", json!({"include_sessions": false})));
            self.cmd_catalog_rx = Some(c.call("commands.catalog", json!({})));
            if self.util_sid.is_none() && self.util_rx.is_none() {
                self.util_rx = Some(c.call("session.create", json!({})));
            }
        }
    }

    fn resume(&mut self, row: &SessionRow) {
        if self.client.is_none() {
            return;
        }
        // Already open in a tab: just switch to it.
        if let Some(k) = self
            .tabs
            .iter()
            .find(|t| {
                t.stored.as_deref() == Some(row.id.as_str())
                    || t.sid.as_deref() == Some(row.id.as_str())
            })
            .map(|t| t.key)
        {
            self.activate_tab(k);
            self.screen = Screen::Chat;
            return;
        }
        let title = if !row.title.is_empty() {
            row.title.clone()
        } else if !row.preview.is_empty() {
            chatlist::short_title(&row.preview)
        } else {
            "Untitled chat".into()
        };
        let profile = if row.profile.is_empty() {
            None
        } else {
            Some(row.profile.clone())
        };
        let key = self.new_tab(&title, profile);
        if let Some(t) = self.tabs.iter_mut().find(|t| t.key == key) {
            t.stored = Some(row.id.clone());
        }
        if let Some(c) = &self.client {
            self.resume_tab = Some(key);
            self.resume_rx = Some(c.call("session.resume", json!({"session_id": row.id})));
        }
        if !row.profile.is_empty() {
            self.sel_agent = Some(row.profile.clone());
        }
        self.screen = Screen::Chat;
    }

    fn send(&mut self) {
        let text = self.input.trim().to_string();
        let (mode, style, custom) = self.composer_prompt_fields();
        self.send_message(text, &mode, &style, &custom);
    }

    /// Sends one prompt with explicit composer fields (safe to call while the composer holds its lock).
    fn send_message(&mut self, text: String, mode: &str, style: &str, custom_style: &str) {
        if text.is_empty() || self.busy {
            return;
        }
        let (Some(c), Some(sid)) = (&self.client, &self.sid) else {
            self.status = "Not connected yet.".into();
            return;
        };
        self.input.clear();
        self.messages.push(Msg {
            role: "user".into(),
            content: text.clone(),
        });
        // Name the tab after the first message until the gateway sends a real title.
        if self.title.is_empty() || self.title == "Untitled chat" {
            let t = chatlist::short_title(&text);
            self.title = t.clone();
            if let Some(tab) = self.tabs.iter_mut().find(|t| t.key == self.tab_active) {
                tab.title = t;
            }
        }
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.key == self.tab_active) {
            tab.busy = true;
        }
        self.busy = true;
        self.status = "Hermes is working…".into();
        let params = composer::with_prompt_style(
            json!({"session_id": sid, "text": text, "submission_id": format!("phone-{}", nanos())}),
            mode,
            style,
            custom_style,
        );
        self.submit_rx = Some(c.call("prompt.submit", params));
    }

    fn answer_approval(&mut self, choice: &str) {
        if let (Some(c), Some(sid), Some(a)) = (&self.client, &self.sid, self.approval.take()) {
            let _ = c.call(
                "approval.respond",
                json!({"session_id": sid, "choice": choice, "request_id": a.request_id}),
            );
        }
    }

    /// Pulls everything that arrived since the last frame into app state.
    fn poll(&mut self) {
        if let Some(rx) = &self.boot_rx {
            if let Ok(r) = rx.try_recv() {
                self.boot_rx = None;
                match r {
                    Ok((client, incoming)) => {
                        self.client = Some(client);
                        self.incoming = Some(incoming);
                        self.conn = Conn::On;
                        self.retry_n = 0;
                        self.retry_at = None;
                        self.status.clear();
                        self.refresh();
                        if self.screen == Screen::Settings {
                            self.screen = Screen::Home;
                        }
                    }
                    Err(e) => {
                        self.conn = Conn::Off;
                        // Never force the Settings page: the Chats panel offers "Open Settings",
                        // and the phone nav / More sheet always lead somewhere.
                        self.schedule_retry(format!("Failed: {e}"));
                    }
                }
            }
        }
        if let Some(rx) = &self.create_rx {
            if let Ok(r) = rx.try_recv() {
                self.create_rx = None;
                let key = self.create_tab.take().unwrap_or(self.tab_active);
                match r {
                    Ok(v) => {
                        let sid = v["session_id"].as_str().map(str::to_string);
                        if let Some(t) = self.tabs.iter_mut().find(|t| t.key == key) {
                            t.sid = sid.clone();
                        }
                        if key == self.tab_active {
                            self.sid = sid;
                        }
                        if self.auto_send && key == self.tab_active {
                            self.auto_send = false;
                            self.send();
                        } else if self.auto_send {
                            self.auto_send = false;
                        }
                    }
                    Err(e) => {
                        self.auto_send = false;
                        self.status = format!("Failed: new chat: {e}");
                    }
                }
            }
        }
        if let Some(rx) = &self.cmd_catalog_rx {
            if let Ok(r) = rx.try_recv() {
                self.cmd_catalog_rx = None;
                match r {
                    Ok(v) => {
                        let mut all = commands::parse_catalog(&v);
                        all.extend(commands::baked());
                        self.cmds = all;
                    }
                    Err(e) => self.status = format!("Failed: command catalog: {e}"),
                }
            }
        }
        if let Some(rx) = &self.cmd_rx {
            if let Ok(r) = rx.try_recv() {
                self.cmd_rx = None;
                self.cmd_out = match r {
                    Ok(v) => commands::render_reply(&v),
                    Err(e) => format!("Failed: {e}"),
                };
            }
        }
        if let Some(rx) = &self.list_rx {
            if let Ok(r) = rx.try_recv() {
                self.list_rx = None;
                match r {
                    Ok(v) => {
                        // Stored as the fallback list: the REST list carries each chat's profile.
                        self.ws_sessions = chatlist::parse_rows(&v["sessions"]);
                    }
                    Err(e) => self.status = format!("Failed: session list: {e}"),
                }
            }
        }
        if let Some(rx) = &self.profiles_rx {
            if let Ok(r) = rx.try_recv() {
                self.profiles_rx = None;
                match r {
                    Ok(v) => {
                        self.profiles = chatlist::parse_profiles(&v);
                    }
                    Err(e) => self.status = format!("Failed: agents: {e}"),
                }
            }
        }
        if let Some(rx) = &self.resume_rx {
            if let Ok(r) = rx.try_recv() {
                self.resume_rx = None;
                let key = self.resume_tab.take();
                match r {
                    Ok(v) => {
                        let sid = v["session_id"].as_str().map(str::to_string);
                        if let Some(mode) = v["info"]["agent_mode"]
                            .as_str()
                            .or_else(|| v["agent_mode"].as_str())
                        {
                            if let Some(id) = sid.as_deref() {
                                self.set_agent_mode_from_info(id, mode);
                            }
                        }
                        if let Some((style, custom)) = composer::style_from_value(&v) {
                            if let Some(id) = sid.as_deref() {
                                self.set_style_from_info(id, &style, custom.as_deref());
                            }
                        }
                        let msgs = parse_messages(&v["messages"]);
                        let title = v["title"]
                            .as_str()
                            .map(str::to_string)
                            .filter(|t| !t.is_empty());
                        if let Some(k) = key {
                            if let Some(t) = self.tabs.iter_mut().find(|t| t.key == k) {
                                t.sid = sid.clone();
                                t.messages = msgs.clone();
                                if let Some(tt) = &title {
                                    t.title = tt.clone();
                                }
                            }
                        }
                        // Only the active tab's live fields may be overwritten here.
                        if key.is_none_or(|k| k == self.tab_active) {
                            self.sid = sid;
                            self.messages = msgs;
                            if let Some(tt) = title {
                                self.title = tt;
                            }
                            self.status.clear();
                        }
                    }
                    Err(e) => self.status = format!("Failed: open chat: {e}"),
                }
            }
        }
        if let Some(rx) = &self.submit_rx {
            if let Ok(r) = rx.try_recv() {
                self.submit_rx = None;
                if let Err(e) = r {
                    // Put the unanswered text back so a retry is one tap.
                    if let Some(m) = self.messages.pop() {
                        self.input = m.content;
                    }
                    self.busy = false;
                    self.status = format!("Failed: {e}");
                }
            }
        }

        if let Some(rx) = &self.util_rx {
            if let Ok(r) = rx.try_recv() {
                self.util_rx = None;
                if let Ok(v) = r {
                    self.util_sid = v["session_id"].as_str().map(str::to_string);
                }
            }
        }
        if let Some(rx) = &self.skills_rx {
            if let Ok(r) = rx.try_recv() {
                self.skills_rx = None;
                match r {
                    Ok(v) => {
                        let mut cats: Vec<(String, Vec<String>)> = v["skills"]
                            .as_object()
                            .into_iter()
                            .flatten()
                            .map(|(k, a)| {
                                (
                                    k.clone(),
                                    a.as_array()
                                        .into_iter()
                                        .flatten()
                                        .filter_map(|n| n.as_str().map(str::to_string))
                                        .collect(),
                                )
                            })
                            .collect();
                        cats.sort();
                        self.skills = cats;
                    }
                    Err(e) => self.status = format!("Failed: skills: {e}"),
                }
            }
        }
        if let Some(rx) = &self.market_rx {
            if let Ok(r) = rx.try_recv() {
                self.market_rx = None;
                match r {
                    Ok(v) => {
                        self.market = v["items"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|i| MarketItem {
                                name: text_of(&i["name"]),
                                identifier: text_of(&i["identifier"]),
                                description: text_of(&i["description"]),
                                trust: text_of(&i["trust"]),
                            })
                            .collect();
                        self.market_page = v["page"].as_u64().unwrap_or(1);
                        self.market_pages = v["total_pages"].as_u64().unwrap_or(1);
                    }
                    Err(e) => self.status = format!("Failed: market: {e}"),
                }
            }
        }
        if let Some(rx) = &self.install_rx {
            if let Ok(r) = rx.try_recv() {
                self.install_rx = None;
                match r {
                    Ok(v) if v["installed"].as_bool() == Some(false) => {
                        let why: String = text_of(&v).chars().take(240).collect();
                        self.status =
                            format!("Failed: {} was not installed: {why}", self.installing);
                    }
                    Ok(_) => {
                        self.status = format!("Installed {}.", self.installing);
                        self.load_skills();
                    }
                    Err(e) => self.status = format!("Failed: install {}: {e}", self.installing),
                }
            }
        }
        if let Some(rx) = &self.plugins_rx {
            if let Ok(r) = rx.try_recv() {
                self.plugins_rx = None;
                match r {
                    Ok(v) => {
                        self.plugins = v["plugins"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|p| PluginRow {
                                key: text_of(&p["key"]),
                                name: text_of(&p["name"]),
                                version: text_of(&p["version"]),
                                source: text_of(&p["source"]),
                                enabled: p["status"].as_str() == Some("enabled"),
                                tools: p["tools"].as_array().map(|t| t.len()).unwrap_or(0),
                                desc: text_of(&p["description"]),
                            })
                            .collect()
                    }
                    Err(e) => self.status = format!("Failed: plugins: {e}"),
                }
            }
        }
        if let Some(rx) = &self.toggle_rx {
            if let Ok(r) = rx.try_recv() {
                self.toggle_rx = None;
                match r {
                    Ok(_) => self.load_plugins(),
                    Err(e) => self.status = format!("Failed: plugin toggle: {e}"),
                }
            }
        }
        if self.files_rx.is_none() {
            if let (Some(p), Some(sid), Some(c)) = (
                self.want_dir.clone(),
                self.util_sid.clone(),
                self.client.clone(),
            ) {
                self.want_dir = None;
                // Single-quote the path so a name with spaces or quotes cannot become shell syntax.
                let target = if p == "~" {
                    "~".to_string()
                } else {
                    format!("'{}'", p.replace('\'', "'\\''"))
                };
                let cmd = format!("cd {target} && ls -1pA --group-directories-first | head -150 && echo :: && pwd");
                self.files_rx =
                    Some(c.call("shell.exec", json!({"session_id": sid, "command": cmd})));
            }
        }
        if let Some(rx) = &self.files_rx {
            if let Ok(r) = rx.try_recv() {
                self.files_rx = None;
                match r {
                    Ok(v) if v["code"].as_i64() == Some(0) => {
                        let out = text_of(&v["stdout"]);
                        let (list, path) = out.rsplit_once("\n::\n").unwrap_or((&out, ""));
                        self.path = path.trim().to_string();
                        self.entries = list
                            .lines()
                            .filter(|l| !l.is_empty())
                            .map(|l| (l.trim_end_matches('/').to_string(), l.ends_with('/')))
                            .collect();
                        self.status.clear();
                    }
                    Ok(v) => self.status = format!("Failed: {}", text_of(&v["stderr"]).trim()),
                    Err(e) => self.status = format!("Failed: files: {e}"),
                }
            }
        }

        if let Some(rx) = &self.board_rx {
            if let Ok(r) = rx.try_recv() {
                self.board_rx = None;
                match r {
                    Ok(v) => {
                        self.board = v["columns"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|c| {
                                let tasks = c["tasks"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .map(|t| KTask {
                                        id: text_of(&t["id"]),
                                        title: text_of(&t["title"]),
                                        assignee: text_of(&t["assignee"]),
                                        priority: t["priority"].as_i64().unwrap_or(0),
                                        body: text_of(&t["body"]),
                                    })
                                    .collect();
                                (text_of(&c["name"]), tasks)
                            })
                            .collect();
                        self.kb_sel = self.kb_sel.min(self.board.len().saturating_sub(1));
                    }
                    Err(e) => self.status = format!("Failed: board: {e}"),
                }
            }
        }
        if let Some(rx) = &self.kb_act_rx {
            if let Ok(r) = rx.try_recv() {
                self.kb_act_rx = None;
                match r {
                    Ok(_) => {
                        self.status.clear();
                        self.load_board();
                    }
                    Err(e) => self.status = format!("Failed: {e}"),
                }
            }
        }
        if let Some(rx) = &self.catalog_rx {
            if let Ok(r) = rx.try_recv() {
                self.catalog_rx = None;
                match r {
                    Ok(v) => {
                        self.catalog = v["connectors"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|c| Connector {
                                category: text_of(&c["category"]),
                                name: text_of(&c["name"]),
                                desc: text_of(&c["description"]),
                            })
                            .collect()
                    }
                    Err(e) => self.status = format!("Failed: connections: {e}"),
                }
            }
        }
        if let Some(rx) = &self.accounts_rx {
            if let Ok(r) = rx.try_recv() {
                self.accounts_rx = None;
                if let Ok(v) = r {
                    self.accounts = v["accounts"].as_array().map(|a| a.len()).unwrap_or(0);
                }
            }
        }
        if let Some(rx) = &self.machine_rx {
            if let Ok(r) = rx.try_recv() {
                self.machine_rx = None;
                if let Ok(v) = r {
                    let m = &v["machine"];
                    self.machine = format!(
                        "{} · {} GB RAM · {}{}",
                        text_of(&m["cpu_model"]),
                        text_of(&m["ram_gb"]),
                        text_of(&m["os_family"]),
                        if v["has_nvidia_gpu"].as_bool() == Some(true) {
                            " · NVIDIA GPU"
                        } else {
                            ""
                        }
                    );
                }
            }
        }
        if let Some(rx) = &self.model_rx {
            if let Ok(r) = rx.try_recv() {
                self.model_rx = None;
                if let Ok(v) = r {
                    self.model_line =
                        format!("{} via {}", text_of(&v["model"]), text_of(&v["provider"]));
                }
            }
        }

        chatlist::poll(self);

        let mut events = vec![];
        if let Some(rx) = &self.incoming {
            while let Ok(i) = rx.try_recv() {
                events.push(i);
            }
        }
        for i in events {
            match i {
                Incoming::Event(kind, sid, p) => self.on_event(&kind, &sid, &p),
                Incoming::Request(_, method, _) => {
                    self.status =
                        format!("Hermes sent a request this app cannot answer yet: {method}");
                }
                Incoming::Closed(why) => {
                    self.conn = Conn::Off;
                    self.client = None;
                    self.incoming = None;
                    self.util_sid = None;
                    self.busy = false;
                    // A dropped socket (sleep, tailnet blip, gateway restart) must not stick the
                    // app on "disconnected": retry with backoff until the gateway answers.
                    self.schedule_retry(format!("Disconnected ({why})"));
                }
            }
        }
        self.retry_tick();
        self.autoroute_poll();
    }

    /// Arms the next automatic reconnect attempt and shows when it will happen.
    fn schedule_retry(&mut self, why: String) {
        let delay = reconnect_delay(self.retry_n);
        self.retry_n = self.retry_n.saturating_add(1);
        self.retry_at = Some(Instant::now() + delay);
        self.status = format!("{why} · retrying in {}s", delay.as_secs());
        self.ctx.request_repaint_after(delay);
    }

    /// Fires the scheduled reconnect when it is due (called every frame from `poll`).
    fn retry_tick(&mut self) {
        if self.conn != Conn::Off || self.settings.token.trim().is_empty() {
            return;
        }
        if let Some(at) = self.retry_at {
            if Instant::now() >= at {
                self.retry_at = None;
                let ctx = self.ctx.clone();
                self.connect(&ctx);
            }
        }
    }

    fn on_event(&mut self, kind: &str, sid: &str, p: &Value) {
        if kind == "sessions.changed" {
            // A chat was created, renamed or deleted somewhere: re-read the list only.
            if self.client.is_some() {
                self.rest_sessions_rx = Some(self.rest("GET", chatlist::CHATS_PATH.into(), None));
                if let Some(c) = &self.client {
                    self.list_rx = Some(c.call("session.list", json!({"limit": 50})));
                }
            }
            return;
        }
        if kind == "session.info" {
            if let Some(mode) = p["agent_mode"]
                .as_str()
                .or_else(|| p["info"]["agent_mode"].as_str())
            {
                self.set_agent_mode_from_info(sid, mode);
            }
            if let Some((style, custom)) = composer::style_from_value(p) {
                self.set_style_from_info(sid, &style, custom.as_deref());
            }
            return;
        }
        // Everything else is per-session. Another open tab still gets its reply; other chats are ignored.
        if !sid.is_empty() && self.sid.as_deref() != Some(sid) {
            let Some(t) = self.tabs.iter_mut().find(|t| t.sid.as_deref() == Some(sid)) else {
                return;
            };
            match kind {
                "message.start" => t.streaming.clear(),
                "message.delta" => t.streaming.push_str(&text_of(&p["text"])),
                "message.complete" => {
                    let full = if p["content"].is_null() {
                        text_of(&p["text"])
                    } else {
                        text_of(&p["content"])
                    };
                    let content = if full.is_empty() {
                        std::mem::take(&mut t.streaming)
                    } else {
                        full
                    };
                    t.streaming.clear();
                    let failed = p["status"].as_str() == Some("error")
                        || p["outcome"]
                            .as_str()
                            .is_some_and(|o| o != "completed" && o != "complete");
                    if !failed {
                        t.messages.push(Msg {
                            role: "assistant".into(),
                            content,
                        });
                    }
                    t.busy = false;
                }
                "error" => t.busy = false,
                _ => {}
            }
            return;
        }
        self.transcript_event(kind, p);
        match kind {
            "message.start" => self.streaming.clear(),
            "message.delta" => self.streaming.push_str(&text_of(&p["text"])),
            "message.complete" => {
                // The gateway sends the final text as `content`; older paths used `text`.
                let full = if p["content"].is_null() {
                    text_of(&p["text"])
                } else {
                    text_of(&p["content"])
                };
                let content = if full.is_empty() {
                    std::mem::take(&mut self.streaming)
                } else {
                    full
                };
                self.streaming.clear();
                let failed = p["status"].as_str() == Some("error")
                    || p["outcome"]
                        .as_str()
                        .is_some_and(|o| o != "completed" && o != "complete");
                if failed {
                    self.status = format!("Failed: {content}");
                } else {
                    self.status.clear();
                    self.messages.push(Msg {
                        role: "assistant".into(),
                        content,
                    });
                }
                self.busy = false;
            }
            "tool.start" => {
                let name = p["name"]
                    .as_str()
                    .or_else(|| p["tool"].as_str())
                    .unwrap_or("tool");
                self.status = format!("Using {name}…");
            }
            "tool.complete" => self.status = "Hermes is working…".into(),
            "approval.pending" | "approval.request" => {
                let choices: Vec<String> = p["choices"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|c| c.as_str().map(str::to_string))
                            .collect()
                    })
                    .filter(|v: &Vec<String>| !v.is_empty())
                    .unwrap_or_else(|| vec!["once".into(), "deny".into()]);
                let what = [&p["command"], &p["description"], &p["path"]]
                    .iter()
                    .map(|v| text_of(v))
                    .find(|s| !s.is_empty())
                    .unwrap_or_else(|| "Hermes wants to run something.".into());
                self.approval = Some(Approval {
                    request_id: text_of(&p["request_id"]),
                    text: what,
                    choices,
                });
            }
            "error" => {
                self.status = format!("Failed: {}", text_of(&p["message"]));
                self.busy = false;
            }
            _ => {}
        }
    }

    // ── screens ──────────────────────────────────────────────────────────────────────────────
    fn status_line(&self, ui: &mut egui::Ui) {
        if self.status.is_empty() {
            return;
        }
        let busy = self.busy || self.conn == Conn::Connecting;
        let c = if self.status.starts_with("Failed") {
            Color32::LIGHT_RED
        } else {
            MUTED
        };
        ui.horizontal(|ui| {
            if busy {
                ui.spinner();
            }
            ui.add(egui::Label::new(RichText::new(&self.status).color(c).size(15.0)).wrap());
        });
    }

    fn chat_ui(&mut self, ui: &mut egui::Ui) {
        // header: back, avatar + name, "..." menu (official phone layout)
        let mut back = false;
        let wide = self.wide;
        let name = self.profile.clone().unwrap_or_else(|| self.title.clone());
        let tex = self.agent_texture(&name);
        let mut menu = false;
        ui.horizontal(|ui| {
            if !wide {
                back = round_btn(ui, Icon::Back).clicked();
            }
            let (r, p) = ui.allocate_painter(egui::vec2(46.0, 46.0), Sense::hover());
            match &tex {
                Some(t) => {
                    let rect =
                        egui::Rect::from_center_size(r.rect.center(), egui::vec2(44.0, 44.0));
                    egui::Image::from_texture(egui::load::SizedTexture::new(t.id(), rect.size()))
                        .corner_radius(22.0)
                        .paint_at(ui, rect);
                }
                None => paint_avatar(&p, r.rect.center(), 22.0, &name),
            }
            ui.label(RichText::new(&self.title).font(FontId::new(21.0, bold())));
            if !wide {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    menu = round_btn(ui, Icon::Dots).clicked();
                });
            }
        });
        if menu {
            self.chat_menu_open = !self.chat_menu_open;
            self.chat_menu_armed = false;
        }
        if self.chat_menu_open && !wide {
            self.chat_menu_ui(ui);
        }
        if back {
            self.screen = Screen::Home;
            return;
        }
        self.status_line(ui);

        self.composer_ui(ui);
        self.transcript_ui(ui);
    }

    #[allow(dead_code)]
    fn settings_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.header(ui, "Settings") {
            return;
        }
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                let card = || {
                    egui::Frame::new()
                        .fill(CARD)
                        .corner_radius(28)
                        .inner_margin(18)
                };
                card().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new("Hermes address").color(MUTED).size(15.0));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.settings.base_url)
                            .desired_width(f32::INFINITY),
                    );
                    ui.label(RichText::new("Session token").color(MUTED).size(15.0));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.settings.token)
                            .password(true)
                            .desired_width(f32::INFINITY),
                    );
                    ui.horizontal(|ui| {
                        #[cfg(target_os = "android")]
                        {
                            if ui.button("Paste token").clicked() {
                                match android_clipboard() {
                                    Some(t) => self.settings.token = t.trim().to_string(),
                                    None => self.status = "Failed: the clipboard is empty".into(),
                                }
                            }
                        }
                        ui.label(
                            RichText::new(format!(
                                "{} characters",
                                self.settings.token.trim().len()
                            ))
                            .color(MUTED)
                            .size(14.0),
                        );
                    });
                    let label = if self.conn == Conn::On {
                        "Reconnect"
                    } else {
                        "Connect"
                    };
                    if ui
                        .add_enabled(self.conn != Conn::Connecting, egui::Button::new(label))
                        .clicked()
                    {
                        self.retry_n = 0;
                        self.retry_at = None;
                        self.connect(ctx);
                    }
                    self.status_line(ui);
                });
                ui.add_space(8.0);
                card().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for (k, v) in [("Model", &self.model_line), ("Machine", &self.machine)] {
                        ui.label(RichText::new(k).color(MUTED).size(15.0));
                        ui.add(
                            egui::Label::new(if v.is_empty() { "…" } else { v.as_str() }).wrap(),
                        );
                    }
                });
                ui.add_space(8.0);
                card().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let state = match self.conn {
                        Conn::Off => "not connected",
                        Conn::Connecting => "connecting",
                        Conn::On => "connected",
                    };
                    for (k, v) in [
                        ("Gateway", state.to_string()),
                        ("Agents", self.profiles.len().to_string()),
                        ("Chats", self.sessions.len().to_string()),
                    ] {
                        ui.horizontal(|ui| {
                            ui.label(k);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let c = if k == "Gateway" && self.conn == Conn::On {
                                    ACCENT
                                } else {
                                    MUTED
                                };
                                ui.label(RichText::new(v).color(c));
                            });
                        });
                    }
                });
            });
    }
}

impl HermesApp {
    fn load_skills(&mut self) {
        if let Some(c) = &self.client {
            self.skills_rx = Some(c.call("skills.manage", json!({"action": "list"})));
        }
    }

    fn load_market(&mut self, page: u64) {
        if let Some(c) = &self.client {
            self.market_rx = Some(c.call(
                "skills.manage",
                json!({"action": "browse", "page": page, "page_size": 20}),
            ));
        }
    }

    fn load_plugins(&mut self) {
        if let Some(c) = &self.client {
            self.plugins_rx = Some(c.call("plugins.manage", json!({"action": "list"})));
        }
    }

    fn open_screen(&mut self, sc: Screen) {
        // Leaving a chat keeps its tab; the tab strip (desktop) or Back brings it back.
        self.sync_active_to_tab();
        // Desktop: Chats means "the chat you had open" when a tab is still there (the panel lists
        // the others). Phone: Chats is the list itself.
        let sc = if sc == Screen::Home
            && self.wide
            && self.tabs.iter().any(|t| t.key == self.tab_active)
        {
            Screen::Chat
        } else {
            sc
        };
        if self.screen == Screen::Jarvis && sc != Screen::Jarvis {
            self.voice_stop_speaking();
        }
        self.screen = sc;
        match sc {
            Screen::Skills if self.skills.is_empty() => self.load_skills(),
            Screen::Plugins => self.load_plugins(),
            Screen::AutoRouter => self.autoroute_open(),
            Screen::Files if self.path.is_empty() => self.want_dir = Some("~".into()),
            Screen::Kanban => self.load_board(),
            Screen::Connections => self.load_connections(),
            Screen::Agents => self.agents_open(),
            Screen::Market => self.market_open(),
            Screen::Routines => self.routines_open(),
            Screen::Inbox => self.inbox_open(),
            Screen::Library => self.library_open(),
            Screen::Messaging => self.messaging_open(),
            Screen::Center => self.center_open(),
            Screen::Council => self.council_open(),
            Screen::Research => self.research_open(),
            Screen::Audit => self.audit_open(),
            Screen::PlatformDev => self.platform_dev_open(),
            Screen::Phone => self.phone_open(),
            Screen::LittleBit => self.littlebit_open(),
            Screen::Lobby => self.lobby_open(),
            Screen::Powerkit => self.powerkit_open(),
            Screen::Terminal => self.terminal_open(),
            Screen::StackHub => self.stackhub_open(),
            Screen::OneStack => self.onestack_open(),
            Screen::ClaudeRef => self.claude_ref_open(),
            Screen::HostExec => self.host_exec_open(),
            Screen::Port => self.port_open(),
            Screen::Craft => self.craft_open(),
            Screen::Spend => self.spend_open(),
            Screen::ErrFix => self.errfix_open(),
            Screen::Jarvis => self.jarvis_open(),
            Screen::Privacy => self.privacy_open(),
            Screen::Settings => {
                self.load_about();
                self.prefs_open();
            }
            _ => {}
        }
    }

    /// Runs the selected command: slash through slash.exec, skills through command.dispatch, CLI through cli.exec.
    fn run_command(&mut self) {
        let Some(cmd) = self.cmd_sel.clone() else {
            return;
        };
        let Some(c) = &self.client else {
            self.cmd_out = "Failed: not connected".into();
            return;
        };
        let arg = self.cmd_arg.trim().to_string();
        let sid = self.sid.clone().or_else(|| self.util_sid.clone());
        let rx = match cmd.kind {
            commands::Kind::Slash | commands::Kind::Skill => {
                let Some(sid) = sid else {
                    self.cmd_out = "Failed: no session yet, wait a moment and retry".into();
                    return;
                };
                if cmd.kind == commands::Kind::Slash && cmd.slash_exec {
                    c.call("slash.exec", json!({"session_id": sid, "command": format!("{} {}", cmd.name, arg).trim()}))
                } else {
                    c.call("command.dispatch", json!({"session_id": sid, "name": cmd.name.trim_start_matches('/'), "arg": arg}))
                }
            }
            commands::Kind::Cli => {
                let mut argv = vec![cmd.name.clone()];
                argv.extend(arg.split_whitespace().map(str::to_string));
                c.call("cli.exec", json!({"argv": argv, "timeout": 60}))
            }
            commands::Kind::Noname => return,
        };
        self.cmd_rx = Some(rx);
        self.cmd_out = "Running…".into();
        self.cmd_confirm = false;
    }

    fn commands_ui(&mut self, ui: &mut egui::Ui) {
        if self.header(ui, "Commands") {
            return;
        }
        ui.add(
            egui::TextEdit::singleline(&mut self.cmd_q)
                .hint_text("Search commands and skills")
                .desired_width(f32::INFINITY),
        );
        ui.horizontal_wrapped(|ui| {
            let n = |k: Option<commands::Kind>| {
                self.cmds
                    .iter()
                    .filter(|c| k.is_none_or(|k| c.kind == k))
                    .count()
            };
            let tabs = [
                (None, "All"),
                (Some(commands::Kind::Slash), "Slash"),
                (Some(commands::Kind::Skill), "Skills"),
                (Some(commands::Kind::Cli), "Hermes CLI"),
                (Some(commands::Kind::Noname), "noname"),
            ];
            for (k, label) in tabs {
                let text = format!("{label} {}", n(k));
                if ui.selectable_label(self.cmd_kind == k, text).clicked() {
                    self.cmd_kind = k;
                }
            }
        });
        if let Some(sel) = self.cmd_sel.clone() {
            let mut run = false;
            egui::Frame::new()
                .fill(CARD)
                .corner_radius(14)
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(&sel.name).font(FontId::new(20.0, bold())));
                    ui.add(egui::Label::new(
                        RichText::new(format!("{}  ·  {}", sel.kind.tag(), sel.group))
                            .color(MUTED)
                            .size(14.0),
                    ));
                    if !sel.desc.is_empty() {
                        ui.add(egui::Label::new(RichText::new(&sel.desc).size(15.0)).wrap());
                    }
                    if sel.kind == commands::Kind::Noname {
                        ui.label(
                            RichText::new("Runs inside the noname terminal front-end, not here.")
                                .color(MUTED)
                                .size(14.0),
                        );
                    } else {
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.cmd_arg)
                                    .hint_text("arguments (optional)")
                                    .desired_width(ui.available_width() - 120.0),
                            );
                            let risky = commands::risky(&sel);
                            let label = if risky && self.cmd_confirm {
                                "Confirm"
                            } else {
                                "Run"
                            };
                            if ui.button(label).clicked() {
                                if risky && !self.cmd_confirm {
                                    self.cmd_confirm = true;
                                } else {
                                    run = true;
                                }
                            }
                        });
                        if !sel.subs.is_empty() {
                            ui.horizontal_wrapped(|ui| {
                                for o in &sel.subs {
                                    if ui.small_button(o).clicked() {
                                        self.cmd_arg = o.clone();
                                    }
                                }
                            });
                        }
                        if self.cmd_confirm {
                            ui.label(
                                RichText::new(
                                    "This changes or stops things. Press Confirm to run it.",
                                )
                                .color(Color32::from_rgb(0xd2, 0x99, 0x22))
                                .size(14.0),
                            );
                        }
                    }
                });
            if run {
                self.run_command();
            }
        }
        if !self.cmd_out.is_empty() {
            egui::Frame::new()
                .fill(Color32::from_rgb(8, 8, 12))
                .corner_radius(10)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::vertical()
                        .id_salt("cmd_out")
                        .max_height(200.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&self.cmd_out).monospace().size(13.0),
                                )
                                .wrap()
                                .selectable(true),
                            );
                        });
                });
        }
        let idx: Vec<usize> = (0..self.cmds.len())
            .filter(|&i| {
                self.cmd_kind.is_none_or(|k| self.cmds[i].kind == k)
                    && commands::matches(&self.cmds[i], &self.cmd_q)
            })
            .collect();
        ui.label(
            RichText::new(format!("{} shown", idx.len()))
                .color(MUTED)
                .size(13.0),
        );
        let mut pick = None;
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(
            ui,
            54.0,
            idx.len(),
            |ui, range| {
                for r in range {
                    let c = &self.cmds[idx[r]];
                    if cmd_row(
                        ui,
                        &c.name,
                        &c.desc,
                        c.kind.tag(),
                        self.cmd_sel
                            .as_ref()
                            .is_some_and(|s| s.name == c.name && s.kind == c.kind),
                    )
                    .clicked()
                    {
                        pick = Some(c.clone());
                    }
                }
            },
        );
        if let Some(c) = pick {
            self.cmd_sel = Some(c);
            self.cmd_arg.clear();
            self.cmd_out.clear();
            self.cmd_confirm = false;
        }
    }

    fn header(&mut self, ui: &mut egui::Ui, title: &str) -> bool {
        let mut back = false;
        let wide = self.wide;
        ui.horizontal(|ui| {
            if !wide {
                back = round_btn(ui, Icon::Back).clicked();
            }
            ui.heading(title);
        });
        if back {
            self.screen = Screen::Home;
        }
        back
    }

    fn skills_ui(&mut self, ui: &mut egui::Ui) {
        if self.header(ui, "Skills") {
            return;
        }
        self.status_line(ui);
        let total: usize = self.skills.iter().map(|(_, v)| v.len()).sum();
        let mut tab = self.skill_tab;
        ui.horizontal(|ui| {
            ui.selectable_value(
                &mut tab,
                SkillTab::Installed,
                format!("Installed ({total})"),
            );
            ui.selectable_value(&mut tab, SkillTab::Market, "Market");
        });
        self.skill_tab = tab;
        if tab == SkillTab::Market && self.market.is_empty() && self.market_rx.is_none() {
            self.load_market(1);
        }
        let mut goto_page = None;
        let mut install = None;
        if tab == SkillTab::Installed {
            ui.add(
                egui::TextEdit::singleline(&mut self.skill_filter)
                    .hint_text("Filter skills")
                    .desired_width(f32::INFINITY),
            );
            let f = self.skill_filter.trim().to_lowercase();
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| {
                    if f.is_empty() {
                        for (cat, names) in &self.skills {
                            egui::CollapsingHeader::new(format!("{cat} ({})", names.len())).show(
                                ui,
                                |ui| {
                                    for n in names {
                                        ui.label(n);
                                    }
                                },
                            );
                        }
                    } else {
                        let hits = self
                            .skills
                            .iter()
                            .flat_map(|(c, v)| v.iter().map(move |n| (c, n)))
                            .filter(|(_, n)| n.to_lowercase().contains(&f));
                        for (cat, n) in hits.take(200) {
                            ui.horizontal(|ui| {
                                ui.label(n);
                                ui.label(RichText::new(cat).color(MUTED).size(14.0));
                            });
                        }
                    }
                });
        } else {
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(self.market_page > 1, egui::Button::new("Prev"))
                    .clicked()
                {
                    goto_page = Some(self.market_page - 1);
                }
                ui.label(format!(
                    "page {} of {}",
                    self.market_page, self.market_pages
                ));
                if ui
                    .add_enabled(
                        self.market_page < self.market_pages,
                        egui::Button::new("Next"),
                    )
                    .clicked()
                {
                    goto_page = Some(self.market_page + 1);
                }
            });
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| {
                    for m in &self.market {
                        egui::Frame::new()
                            .fill(CARD)
                            .corner_radius(20)
                            .inner_margin(14)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(RichText::new(&m.name).font(FontId::new(20.0, bold())));
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&m.description).color(MUTED).size(15.0),
                                    )
                                    .wrap(),
                                );
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(&m.trust).color(MUTED).size(14.0));
                                    let busy = self.install_rx.is_some();
                                    if ui
                                        .add_enabled(!busy, egui::Button::new("Install"))
                                        .clicked()
                                    {
                                        install = Some((m.identifier.clone(), m.name.clone()));
                                    }
                                });
                            });
                    }
                });
        }
        if let Some(pg) = goto_page {
            self.load_market(pg);
        }
        if let (Some((id, name)), Some(c)) = (install, &self.client) {
            self.installing = name;
            self.status = format!("Installing {}…", self.installing);
            self.install_rx =
                Some(c.call("skills.manage", json!({"action": "install", "query": id})));
        }
    }

    fn plugins_ui(&mut self, ui: &mut egui::Ui) {
        if self.header(ui, "Plugins") {
            return;
        }
        self.status_line(ui);
        let on = self.plugins.iter().filter(|p| p.enabled).count();
        ui.label(
            RichText::new(format!("{} plugins, {on} enabled", self.plugins.len()))
                .color(MUTED)
                .size(15.0),
        );
        let mut toggle = None;
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                for p in &self.plugins {
                    egui::Frame::new()
                        .fill(CARD)
                        .corner_radius(20)
                        .inner_margin(14)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new(&p.name).font(FontId::new(20.0, bold())));
                            ui.label(
                                RichText::new(format!(
                                    "v{} · {} · {} tools",
                                    p.version, p.source, p.tools
                                ))
                                .color(MUTED)
                                .size(14.0),
                            );
                            let short: String = p
                                .desc
                                .lines()
                                .next()
                                .unwrap_or("")
                                .chars()
                                .take(140)
                                .collect();
                            if !short.is_empty() {
                                ui.add(
                                    egui::Label::new(RichText::new(short).color(MUTED).size(15.0))
                                        .wrap(),
                                );
                            }
                            let label = if p.enabled { "Disable" } else { "Enable" };
                            if ui
                                .add_enabled(self.toggle_rx.is_none(), egui::Button::new(label))
                                .clicked()
                            {
                                toggle = Some((p.key.clone(), !p.enabled));
                            }
                        });
                }
            });
        if let (Some((key, enable)), Some(c)) = (toggle, &self.client) {
            self.toggle_rx = Some(c.call(
                "plugins.manage",
                json!({"action": "toggle", "key": key, "enable": enable}),
            ));
        }
    }

    fn files_ui(&mut self, ui: &mut egui::Ui) {
        if self.header(ui, "Files") {
            return;
        }
        self.status_line(ui);
        ui.add(
            egui::Label::new(
                RichText::new(if self.path.is_empty() {
                    "…"
                } else {
                    &self.path
                })
                .color(MUTED)
                .size(15.0),
            )
            .wrap(),
        );
        let (mut home, mut up, mut enter) = (false, false, None);
        ui.horizontal(|ui| {
            home = ui.button("Home").clicked();
            up = ui
                .add_enabled(
                    !self.path.is_empty() && self.path != "/",
                    egui::Button::new("Up"),
                )
                .clicked();
            ui.checkbox(&mut self.show_hidden, "Hidden");
        });
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                for (name, dir) in self
                    .entries
                    .iter()
                    .filter(|(n, _)| self.show_hidden || !n.starts_with('.'))
                {
                    if *dir {
                        let b = egui::Button::new(RichText::new(format!("{name}/")).size(19.0))
                            .fill(CARD)
                            .min_size(egui::vec2(ui.available_width(), 44.0));
                        if ui.add(b).clicked() {
                            enter = Some(name.clone());
                        }
                    } else {
                        ui.label(RichText::new(name).color(MUTED));
                    }
                }
            });
        if home {
            self.want_dir = Some("~".into());
        } else if up {
            let parent = self
                .path
                .rsplit_once('/')
                .map(|(a, _)| if a.is_empty() { "/" } else { a })
                .unwrap_or("/");
            self.want_dir = Some(parent.to_string());
        } else if let Some(n) = enter {
            self.want_dir = Some(format!("{}/{}", self.path.trim_end_matches('/'), n));
        }
    }
}

impl HermesApp {
    fn rest(&self, method: &'static str, path: String, body: Option<Value>) -> Answer {
        let (tx, rx) = channel();
        let (base, token, ctx) = (
            self.settings.base_url.clone(),
            self.settings.token.trim().to_string(),
            self.ctx.clone(),
        );
        std::thread::spawn(move || {
            let _ = tx.send(rest_call(&base, &token, method, &path, body));
            ctx.request_repaint();
        });
        rx
    }

    fn load_board(&mut self) {
        self.board_rx = Some(self.rest("GET", "/api/plugins/kanban/board".into(), None));
    }

    fn load_connections(&mut self) {
        if let Some(c) = &self.client {
            self.catalog_rx = Some(c.call("connectors.catalog", json!({})));
            self.accounts_rx = Some(c.call("connectors.accounts", json!({})));
        }
    }

    fn load_about(&mut self) {
        if let Some(c) = &self.client {
            self.machine_rx = Some(c.call("machine.facts", json!({})));
            self.model_rx = Some(c.call("model.options", json!({})));
        }
    }

    fn kanban_ui(&mut self, ui: &mut egui::Ui) {
        if self.header(ui, "Kanban") {
            return;
        }
        self.status_line(ui);
        let mut sel = self.kb_sel;
        ui.horizontal_wrapped(|ui| {
            for (i, (name, tasks)) in self.board.iter().enumerate() {
                ui.selectable_value(&mut sel, i, format!("{name} ({})", tasks.len()));
            }
        });
        self.kb_sel = sel;
        let (mut toggle, mut patch, mut create) = (None, None, false);
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                if let Some((col, tasks)) = self.board.get(self.kb_sel) {
                    if tasks.is_empty() {
                        ui.label(RichText::new(format!("Nothing in {col}.")).color(MUTED));
                    }
                    for t in tasks {
                        egui::Frame::new()
                            .fill(CARD)
                            .corner_radius(20)
                            .inner_margin(14)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                let head = ui.add(
                                    egui::Label::new(
                                        RichText::new(&t.title).font(FontId::new(19.0, bold())),
                                    )
                                    .wrap()
                                    .sense(Sense::click()),
                                );
                                let who = if t.assignee.is_empty() {
                                    "unassigned"
                                } else {
                                    &t.assignee
                                };
                                ui.label(
                                    RichText::new(format!(
                                        "{who} · priority {} · {}",
                                        t.priority, t.id
                                    ))
                                    .color(MUTED)
                                    .size(13.0),
                                );
                                if head.clicked() {
                                    toggle = Some(t.id.clone());
                                }
                                if self.kb_open == t.id {
                                    if !t.body.is_empty() {
                                        ui.add(
                                            egui::Label::new(RichText::new(&t.body).size(16.0))
                                                .wrap()
                                                .selectable(true),
                                        );
                                    }
                                    ui.horizontal_wrapped(|ui| {
                                        for to in ["todo", "ready", "blocked", "done"] {
                                            if to != col
                                                && ui
                                                    .add_enabled(
                                                        self.kb_act_rx.is_none(),
                                                        egui::Button::new(format!("→ {to}")),
                                                    )
                                                    .clicked()
                                            {
                                                patch = Some((t.id.clone(), to.to_string()));
                                            }
                                        }
                                    });
                                }
                            });
                    }
                }
                ui.add_space(10.0);
                egui::Frame::new()
                    .fill(CARD)
                    .corner_radius(20)
                    .inner_margin(14)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new("New task").color(MUTED).size(15.0));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.kb_title)
                                .hint_text("Title")
                                .desired_width(f32::INFINITY),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut self.kb_assignee)
                                .hint_text("Assign to profile (optional)")
                                .desired_width(f32::INFINITY),
                        );
                        let ok = !self.kb_title.trim().is_empty() && self.kb_act_rx.is_none();
                        create = ui.add_enabled(ok, egui::Button::new("Create")).clicked();
                    });
            });
        if let Some(id) = toggle {
            self.kb_open = if self.kb_open == id {
                String::new()
            } else {
                id
            };
        }
        if let Some((id, to)) = patch {
            self.kb_act_rx = Some(self.rest(
                "PATCH",
                format!("/api/plugins/kanban/tasks/{id}"),
                Some(json!({"status": to})),
            ));
        }
        if create {
            let mut body = json!({"title": self.kb_title.trim()});
            if !self.kb_assignee.trim().is_empty() {
                body["assignee"] = json!(self.kb_assignee.trim());
            }
            self.kb_title.clear();
            self.kb_act_rx =
                Some(self.rest("POST", "/api/plugins/kanban/tasks".into(), Some(body)));
        }
    }

    fn connections_ui(&mut self, ui: &mut egui::Ui) {
        if self.header(ui, "Connections") {
            return;
        }
        self.status_line(ui);
        ui.label(
            RichText::new(format!(
                "{} connected accounts, {} available",
                self.accounts,
                self.catalog.len()
            ))
            .color(MUTED)
            .size(15.0),
        );
        ui.add(
            egui::TextEdit::singleline(&mut self.conn_filter)
                .hint_text("Filter")
                .desired_width(f32::INFINITY),
        );
        let f = self.conn_filter.trim().to_lowercase();
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                for c in self.catalog.iter().filter(|c| {
                    f.is_empty()
                        || c.name.to_lowercase().contains(&f)
                        || c.category.to_lowercase().contains(&f)
                }) {
                    egui::Frame::new()
                        .fill(CARD)
                        .corner_radius(20)
                        .inner_margin(14)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new(&c.name).font(FontId::new(19.0, bold())));
                            ui.label(RichText::new(&c.category).color(MUTED).size(13.0));
                            ui.add(
                                egui::Label::new(RichText::new(&c.desc).color(MUTED).size(15.0))
                                    .wrap(),
                            );
                        });
                }
            });
    }
}

impl HermesApp {
    /// Official empty stage: big greeting and the centered composer. Sending starts a new chat.
    fn welcome_ui(&mut self, ui: &mut egui::Ui) {
        if self.conn == Conn::On && self.model_line.is_empty() && self.model_rx.is_none() {
            self.load_about();
        }
        ui.add_space((ui.available_height() * 0.36).max(40.0));
        ui.vertical_centered(|ui| {
            ui.set_max_width(640.0);
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.label(
                    RichText::new("Welcome back.")
                        .font(FontId::new(48.0, bold()))
                        .color(D_HEAD),
                );
                ui.label(
                    RichText::new("What would you like your agent to work on?")
                        .color(D_SUB)
                        .size(17.0),
                );
                ui.add_space(10.0);
                let mut go = false;
                egui::Frame::new()
                    .fill(D_COMPOSER)
                    .corner_radius(14)
                    .stroke(Stroke::new(1.0, D_BORDER))
                    .inner_margin(egui::Margin::symmetric(14, 12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("+").size(24.0).color(D_SUB));
                            let r = ui.add(
                                egui::TextEdit::singleline(&mut self.input)
                                    .hint_text("Ask anything")
                                    .frame(egui::Frame::NONE)
                                    .desired_width(ui.available_width() - 250.0),
                            );
                            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                go = true;
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let (r, p) =
                                    ui.allocate_painter(egui::vec2(34.0, 34.0), Sense::click());
                                p.circle_filled(r.rect.center(), 17.0, D_PRIMARY);
                                p.text(
                                    r.rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    "↑",
                                    FontId::new(20.0, FontFamily::Proportional),
                                    Color32::WHITE,
                                );
                                if r.clicked() {
                                    go = true;
                                }
                                if !self.model_line.is_empty() {
                                    ui.label(
                                        RichText::new(self.model_line.lines().next().unwrap_or(""))
                                            .size(14.0)
                                            .color(D_FG),
                                    );
                                }
                            });
                        });
                    });
                if go && !self.input.trim().is_empty() && self.conn == Conn::On {
                    self.auto_send = true;
                    self.open_new_chat(None);
                }
                self.status_line(ui);
            });
        });
    }
}

impl eframe::App for HermesApp {
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        // eframe storage is plaintext: persist only non-secret settings (base_url). Settings.token
        // is `skip_serializing`, so it never reaches app.ron.
        eframe::set_value(storage, KEY_SETTINGS, &self.settings);
        // Keep the secure store (token) and prefs.json (base_url) in sync with the fields.
        self.persist_settings();
        self.scrub_legacy_storage = false;
    }

    /// Save right away after a legacy-token migration so app.ron stops containing the token.
    fn auto_save_interval(&self) -> Duration {
        if self.scrub_legacy_storage {
            Duration::ZERO
        } else {
            Duration::from_secs(30)
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll();
        self.wide = ui.available_width() > 820.0;
        if self.last_wide != Some(self.wide) {
            self.last_wide = Some(self.wide);
            ctx.set_visuals(if self.wide {
                desktop_visuals()
            } else {
                phone_visuals()
            });
            install_fonts(&ctx, self.wide);
        }
        #[cfg(target_os = "android")]
        {
            // egui does not open the Android soft keyboard by itself.
            let want = ctx.egui_wants_keyboard_input();
            if want != self.kb_shown {
                self.kb_shown = want;
                if let Some(a) = ANDROID_APP.get() {
                    if want {
                        a.show_soft_input(true);
                    } else {
                        a.hide_soft_input(true);
                    }
                }
            }
        }
        // Shortcuts: Ctrl+K command palette, Ctrl+N new chat, Ctrl+W close tab (desktop).
        // Per-frame hooks from the inbox, voice and prefs modules (all cheap no-ops when idle).
        self.inbox_tick();
        self.voice_poll();
        self.prefs_apply_look(&ctx);
        let (cmd_k, cmd_n, cmd_w) = ctx.input(|i| {
            let c = i.modifiers.command;
            (
                c && i.key_pressed(egui::Key::K),
                c && i.key_pressed(egui::Key::N),
                c && i.key_pressed(egui::Key::W),
            )
        });
        if cmd_k && self.conn == Conn::On {
            self.open_screen(Screen::Commands);
        }
        if cmd_n && self.wide && self.conn == Conn::On {
            self.open_new_chat(None);
        }
        if cmd_w && self.wide && !self.tabs.is_empty() {
            self.close_tab(self.tab_active);
        }
        // System bars / display cutout in egui points (all zero on desktop).
        let insets = android::safe_inset(ctx.pixels_per_point());
        let mut margin = egui::Margin::symmetric(16, 14);
        if self.wide {
            // Status bar spans the full width; rail and chats panel sit above it.
            self.status_bar_ui(ui);
            self.rail_ui(ui);
            if matches!(self.screen, Screen::Home | Screen::Chat) {
                egui::Panel::left("chats")
                    .exact_size(340.0)
                    .resizable(false)
                    .frame(egui::Frame::new().fill(D_PANEL).inner_margin(14))
                    .show(ui, |ui| {
                        self.chats_panel_ui(ui);
                    });
            }
            // keep the stage readable on big monitors
            let side = ((ui.available_width() - 860.0) / 2.0).clamp(16.0, 600.0) as i8;
            margin = egui::Margin::symmetric(side, 14);
        } else {
            // Phone: keep the header clear of the status bar / cutout and the sides clear of a
            // landscape cutout; the bottom nav pads itself above the gesture bar.
            margin.top = margin
                .top
                .saturating_add(insets.top.round().clamp(0.0, 120.0) as i8);
            margin.left = margin
                .left
                .saturating_add(insets.left.round().clamp(0.0, 120.0) as i8);
            margin.right = margin
                .right
                .saturating_add(insets.right.round().clamp(0.0, 120.0) as i8);
            if self.screen != Screen::Chat {
                self.phone_nav_ui(ui, insets.bottom);
            }
        }
        let wide = self.wide;
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(ui.visuals().panel_fill)
                    .inner_margin(margin),
            )
            .show(ui, |ui| {
                if wide && matches!(self.screen, Screen::Home | Screen::Chat) {
                    self.tab_strip_ui(ui);
                }
                match self.screen {
                    Screen::Home if wide => self.welcome_ui(ui),
                    Screen::Home => self.phone_chats_ui(ui),
                    Screen::Chat => self.chat_ui(ui),
                    Screen::Settings => self.prefs_ui(ui, &ctx),
                    Screen::Skills => self.skills_ui(ui),
                    Screen::Plugins => self.plugins_ui(ui),
                    Screen::AutoRouter => self.autoroute_ui(ui),
                    Screen::Files => self.files_ui(ui),
                    Screen::Kanban => self.kanban_ui(ui),
                    Screen::Connections => self.connections_ui(ui),
                    Screen::Commands => self.commands_ui(ui),
                    Screen::Agents => self.agents_ui(ui),
                    Screen::Market => self.market_ui(ui),
                    Screen::Routines => self.routines_ui(ui),
                    Screen::Inbox => self.inbox_ui(ui),
                    Screen::Library => self.library_ui(ui),
                    Screen::Messaging => self.messaging_ui(ui),
                    Screen::Center => self.center_ui(ui),
                    Screen::Council => self.council_ui(ui),
                    Screen::Research => self.research_ui(ui),
                    Screen::Audit => self.audit_ui(ui),
                    Screen::PlatformDev => self.platform_dev_ui(ui),
                    Screen::Phone => self.phone_ui(ui),
                    Screen::LittleBit => self.littlebit_ui(ui),
                    Screen::Lobby => self.lobby_ui(ui),
                    Screen::Powerkit => self.powerkit_ui(ui),
                    Screen::Terminal => self.terminal_ui(ui),
                    Screen::StackHub => self.stackhub_ui(ui),
                    Screen::OneStack => self.onestack_ui(ui),
                    Screen::ClaudeRef => self.claude_ref_ui(ui),
                    Screen::HostExec => self.host_exec_ui(ui),
                    Screen::Port => self.port_ui(ui),
                    Screen::Craft => self.craft_ui(ui),
                    Screen::Spend => self.spend_ui(ui),
                    Screen::ErrFix => self.errfix_ui(ui),
                    Screen::Jarvis => self.jarvis_ui(ui),
                    Screen::Privacy => self.privacy_ui(ui),
                }
            });
        self.more_sheet_ui(&ctx);
    }
}

#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    install_crypto_provider();
    android_logger::init_once(
        android_logger::Config::default().with_max_level(log::LevelFilter::Info),
    );
    let _ = ANDROID_APP.set(app.clone());
    android::set_activity(app.activity_as_ptr());
    let options = eframe::NativeOptions {
        android_app: Some(app),
        // eframe has no default data_dir on Android; save app.ron in our app-private files dir.
        persistence_path: storage_path(),
        ..Default::default()
    };
    eframe::run_native(
        "Hermes",
        options,
        Box::new(|cc| Ok(Box::new(HermesApp::new(cc)))),
    )
    .unwrap();
}

#[cfg(test)]
mod reconnect_tests {
    use super::*;

    #[test]
    fn reconnect_delay_backs_off_and_caps_at_30s() {
        let secs: Vec<u64> = (0..7).map(|n| reconnect_delay(n).as_secs()).collect();
        assert_eq!(secs, vec![2, 4, 8, 16, 30, 30, 30]);
    }
}

#[cfg(test)]
mod secret_storage_tests {
    use super::*;
    use eframe::Storage as _;
    use std::collections::HashMap;

    #[derive(Default)]
    struct MemStorage(HashMap<String, String>);

    impl eframe::Storage for MemStorage {
        fn get_string(&self, key: &str) -> Option<String> {
            self.0.get(key).cloned()
        }
        fn set_string(&mut self, key: &str, value: String) {
            self.0.insert(key.to_string(), value);
        }
        fn remove_string(&mut self, key: &str) {
            self.0.remove(key);
        }
        fn flush(&mut self) {}
    }

    #[derive(Serialize)]
    struct LegacySettings {
        base_url: String,
        token: String,
    }

    #[test]
    fn eframe_migration_moves_token_and_clears_plaintext() {
        let mut storage = MemStorage::default();
        // Simulate an old build: plaintext token in eframe storage.
        eframe::set_value(
            &mut storage,
            KEY_SETTINGS,
            &LegacySettings {
                base_url: "http://h:9120".into(),
                token: "legacy-tok".into(),
            },
        );
        assert!(storage
            .get_string(KEY_SETTINGS)
            .unwrap()
            .contains("legacy-tok"));

        let legacy: Settings = eframe::get_value(&storage, KEY_SETTINGS).unwrap();
        assert_eq!(legacy.token, "legacy-tok");
        let store = secrets::Store::memory();
        let token = secrets::adopt_gateway_token(&store, &legacy.token);
        assert_eq!(token, "legacy-tok");
        assert_eq!(
            store.get(secrets::GATEWAY_ACCOUNT).as_deref(),
            Some("legacy-tok")
        );

        // What save() now writes: base_url only, token omitted.
        let clean = Settings {
            base_url: legacy.base_url.clone(),
            token,
        };
        eframe::set_value(&mut storage, KEY_SETTINGS, &clean);
        let raw = storage.get_string(KEY_SETTINGS).unwrap();
        assert!(
            !raw.contains("legacy-tok"),
            "token stayed in plaintext storage: {raw}"
        );
        assert!(raw.contains("http://h:9120"));

        // Next launch: token comes back from the secure store, base_url from eframe storage.
        let loaded: Settings = eframe::get_value(&storage, KEY_SETTINGS).unwrap();
        assert!(
            loaded.token.is_empty(),
            "token must not come from eframe storage"
        );
        assert_eq!(loaded.base_url, "http://h:9120");
        assert_eq!(
            secrets::adopt_gateway_token(&store, &loaded.token),
            "legacy-tok"
        );
    }
}
