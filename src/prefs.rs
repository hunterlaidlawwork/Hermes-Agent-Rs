//! Settings screen. WORKER-OWNED FILE: edit only this file (see WORKERS.md). Everything in the parent module is reachable via `super::*`.
use super::*;

#[derive(Default)]
pub(crate) struct State {}

impl HermesApp {
    pub(crate) fn prefs_open(&mut self) {}

    /// Stub delegates to the original settings form (connection address/token). Replace with the full page;
    /// keep the connection form working, copy its logic from `settings_ui` in lib.rs.
    pub(crate) fn prefs_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.settings_ui(ui, ctx);
    }
}
