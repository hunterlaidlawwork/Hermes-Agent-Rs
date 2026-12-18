//! Desktop build: the same app as the phone, with the sidebar layout once the window is wide.
// Windows release builds: no console window behind the GUI.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> eframe::Result {
    hermes_mobile::install_crypto_provider();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 780.0])
            .with_min_inner_size([360.0, 560.0]),
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native(
        "Hermes",
        options,
        Box::new(|cc| Ok(Box::new(hermes_mobile::HermesApp::new(cc)))),
    )
}
