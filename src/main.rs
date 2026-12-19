//! Desktop build: the same app as the phone, with the sidebar layout once the window is wide.
// Windows release builds: no console window behind the GUI.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// Minimal stderr logger, enabled only when `HERMES_LOG` is set. eframe logs init failures
/// (e.g. no wgpu adapter / surface on iOS Simulator) through `log` and then exits, so without a
/// logger the reason is invisible in CI and on device.
struct StderrLog;

impl log::Log for StderrLog {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, r: &log::Record<'_>) {
        eprintln!("[{} {}] {}", r.level(), r.target(), r.args());
    }
    fn flush(&self) {}
}

static STDERR_LOG: StderrLog = StderrLog;

fn main() -> eframe::Result {
    if std::env::var_os("HERMES_LOG").is_some() {
        let _ = log::set_logger(&STDERR_LOG);
        log::set_max_level(log::LevelFilter::Debug);
    }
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
