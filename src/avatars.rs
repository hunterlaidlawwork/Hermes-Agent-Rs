//! Shaded agent portraits from `bot-avatars-rs` 0.4.0 (path dependency), whose avatar style is
//! **realistic anime** (polished anime key-visual AI art; the crate's offline renderer draws a
//! shaded portrait in that spirit). The generator is deterministic: the same agent name always
//! draws the same portrait (same face proportions, skin tone, eye colour and studio backdrop —
//! gradient skin, soft shadows, detailed eyes with catchlights, hair strands, thorn-branch crown
//! and red cheek paint). Host-installed profile avatars produced by `bot-avatars install --ai` are
//! realistic-anime key visuals from the same reference character.
//! Textures are cached process-wide by (seed, px) so a repaint never re-renders.
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// Generated egui textures keyed by `(seed, px)`. One egui context lives for the app's lifetime.
type Cache = Mutex<HashMap<(String, u32), egui::TextureHandle>>;

fn cache() -> &'static Cache {
    static CACHE: OnceLock<Cache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock(c: &Cache) -> std::sync::MutexGuard<'_, HashMap<(String, u32), egui::TextureHandle>> {
    // A panic while holding the cache lock must not brick every later avatar paint.
    c.lock().unwrap_or_else(|e| e.into_inner())
}

/// Returns a square shaded portrait avatar texture for an agent name/seed, cached by the caller.
/// `None` only when the seed is empty or the renderer fails (caller falls back to the letter circle).
pub(crate) fn texture(ctx: &egui::Context, seed: &str, px: u32) -> Option<egui::TextureHandle> {
    let seed = seed.trim().to_lowercase();
    if seed.is_empty() {
        return None;
    }
    let px = px.clamp(bot_avatars::render::MIN_SIZE, 512);
    let key = (seed.clone(), px);
    if let Some(h) = lock(cache()).get(&key) {
        return Some(h.clone());
    }
    // Role stays empty: the agent name alone is the seed (WORKERS.md: seed = agent name).
    let spec = bot_avatars::render::AvatarSpec::new(&seed, "").ok()?;
    let pix = bot_avatars::render::render_pixmap(&spec, px).ok()?;
    let size = [pix.width() as usize, pix.height() as usize];
    // tiny-skia stores premultiplied RGBA8; the generator paints an opaque studio backdrop.
    let image = egui::ColorImage::from_rgba_premultiplied(size, pix.data());
    let handle = ctx.load_texture(
        format!("portrait-avatar:{seed}:{px}"),
        image,
        egui::TextureOptions::LINEAR,
    );
    lock(cache()).insert(key, handle.clone());
    Some(handle)
}

/// PNG bytes of the same deterministic shaded portrait — used by the Agents screen to set a profile
/// avatar through `profiles.set_asset` (which accepts PNG/JPEG/WebP ≤ 2 MB).
pub(crate) fn png(seed: &str, px: u32) -> Result<Vec<u8>, String> {
    let spec =
        bot_avatars::render::AvatarSpec::new(seed, "").map_err(|e| format!("avatar seed: {e}"))?;
    let px = px.clamp(bot_avatars::render::MIN_SIZE, bot_avatars::render::MAX_SIZE);
    bot_avatars::render::render_png(&spec, px)
}

/// Standard base64 with padding (data URL body for `profiles.set_asset`); no extra crate needed.
pub(crate) fn b64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(T[((n >> 18) & 63) as usize] as char);
        out.push(T[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            T[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_is_deterministic_per_seed() {
        let a = png("alpha", 64).expect("render alpha");
        let b = png("alpha", 64).expect("render alpha again");
        assert_eq!(a, b, "same seed must produce the same PNG");
        assert_eq!(bot_avatars::hermes::validate_png(&a), Ok((64, 64)));
        let c = png("writer", 64).expect("render writer");
        assert_ne!(a, c, "different seeds must differ");
        assert!(png("", 64).is_err(), "empty seed is rejected");
    }

    #[test]
    fn b64_matches_standard_vectors() {
        assert_eq!(b64(b""), "");
        assert_eq!(b64(b"f"), "Zg==");
        assert_eq!(b64(b"fo"), "Zm8=");
        assert_eq!(b64(b"foo"), "Zm9v");
        assert_eq!(b64(b"foobar"), "Zm9vYmFy");
        assert_eq!(b64(&[0, 255, 128]), "AP+A");
    }

    #[test]
    fn texture_is_cached_and_reusable() {
        let ctx = egui::Context::default();
        let a = texture(&ctx, "alpha", 64).expect("portrait avatar texture");
        let b = texture(&ctx, "ALPHA", 64).expect("seeded cache hit");
        assert_eq!(a.id(), b.id(), "same seed reuses the cached texture");
        assert_eq!(a.resolution_vec2(), egui::vec2(64.0, 64.0));
        assert!(
            texture(&ctx, "  ", 64).is_none(),
            "blank seed has no avatar"
        );
    }
}
