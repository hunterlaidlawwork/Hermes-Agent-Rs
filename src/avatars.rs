//! Avatars (bot-avatars-rs). WORKER-OWNED FILE: edit only this file (see WORKERS.md). Everything in the parent module is reachable via `super::*`.


/// Returns a square avatar texture for an agent name/seed, cached by the caller. Stub: None (caller draws a letter).
pub(crate) fn texture(_ctx: &egui::Context, _seed: &str, _px: u32) -> Option<egui::TextureHandle> {
    None
}
