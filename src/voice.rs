//! Voice: dictation (mic -> text) and speech output. WORKER-OWNED FILE: edit only this file (see WORKERS.md). Everything in the parent module is reachable via `super::*`.
use super::*;

#[derive(Default)]
pub(crate) struct State {
    pub(crate) listening: bool,
}

impl HermesApp {
    /// Starts/stops dictation. Recognised text should be appended to `self.input`.
    pub(crate) fn voice_toggle(&mut self) {
        self.status = "Voice is not built yet.".into();
    }
    /// Speaks text aloud (stub: nothing).
    pub(crate) fn voice_speak(&mut self, _text: &str) {}
}
