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

/// wgpu device limits for iOS. egui-wgpu's default descriptor requests
/// `wgpu::Limits::default()`, whose `max_inter_stage_shader_variables` is 16 (the WebGPU
/// default). The iOS Simulator's Metal GPU ("Apple iOS simulator GPU") allows at most 15, so
/// `request_device` fails with "Limit 'max_inter_stage_shader_variables' value 16 is better
/// than allowed 15" and eframe exits. Request the adapter's own limits instead.
#[cfg(target_os = "ios")]
fn ios_wgpu_options() -> eframe::egui_wgpu::WgpuConfiguration {
    use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup, WgpuSetupCreateNew};
    use eframe::wgpu;
    use std::sync::Arc;

    let mut config = WgpuConfiguration::default();
    config.wgpu_setup = WgpuSetup::CreateNew(WgpuSetupCreateNew {
        device_descriptor: Arc::new(|adapter| {
            let supported = adapter.limits();
            let limits = wgpu::Limits {
                // egui uses a depth buffer sized to the surface; keep 4k+ displays in mind.
                max_texture_dimension_2d: 8192.min(supported.max_texture_dimension_2d),
                ..supported
            };
            wgpu::DeviceDescriptor {
                label: Some("egui wgpu device"),
                required_limits: limits,
                ..Default::default()
            }
        }),
        ..WgpuSetupCreateNew::without_display_handle()
    });
    config
}

fn main() -> eframe::Result {
    if std::env::var_os("HERMES_LOG").is_some() {
        let _ = log::set_logger(&STDERR_LOG);
        log::set_max_level(log::LevelFilter::Debug);
    }
    hermes_mobile::install_crypto_provider();
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1180.0, 780.0])
        .with_min_inner_size([360.0, 560.0]);
    // Desktop window: taskbar/dock icon from assets/icon.png and a title distinct from the OG app.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let desktop_icon = {
        viewport = viewport.with_title("Hermes Agent (Rust)");
        match eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")) {
            Ok(icon) => {
                viewport = viewport.with_icon(icon.clone());
                Some(icon)
            }
            Err(e) => {
                eprintln!("window icon: {e}");
                None
            }
        }
    };
    let options = eframe::NativeOptions {
        viewport,
        persist_window: false,
        // eframe has no default data_dir on iOS; use our config dir so app.ron persists.
        persistence_path: hermes_mobile::storage_path(),
        #[cfg(target_os = "ios")]
        wgpu_options: ios_wgpu_options(),
        ..Default::default()
    };
    eframe::run_native(
        "Hermes Agent (Rust)",
        options,
        Box::new(move |cc| {
            // Some Linux WMs drop the build-time icon when glutin finalizes the window; re-apply
            // it once the window exists so _NET_WM_ICON is always populated.
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            if let Some(icon) = desktop_icon {
                cc.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::Icon(Some(std::sync::Arc::new(
                        icon,
                    ))));
            }
            Ok(Box::new(hermes_mobile::HermesApp::new(cc)))
        }),
    )
}
