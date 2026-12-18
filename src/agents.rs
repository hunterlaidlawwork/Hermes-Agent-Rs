//! Agents screen. WORKER-OWNED FILE: edit only this file (see WORKERS.md). Everything in the parent module is reachable via `super::*`.
use super::*;

/// All state for this screen lives here; add fields (receivers, lists, form text) as needed.
#[derive(Default)]
pub(crate) struct State {}

impl HermesApp {
    /// Called each time the user navigates to this screen: kick off loads here.
    pub(crate) fn agents_open(&mut self) {}

    pub(crate) fn agents_ui(&mut self, ui: &mut egui::Ui) {
        if self.header(ui, "Agents") {
            return;
        }
        ui.label(RichText::new("Agents: not built yet.").color(MUTED));
    }
}
