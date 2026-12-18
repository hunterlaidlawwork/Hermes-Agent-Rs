//! Platform helpers (JNI on Android, no-ops on desktop). WORKER-OWNED FILE: edit only this file (see WORKERS.md). Everything in the parent module is reachable via `super::*`.
//! Every function must compile and be a harmless no-op off Android.

/// Posts a system notification. Returns true if shown.
pub(crate) fn notify(_title: &str, _body: &str) -> bool {
    false
}

/// Opens the system file picker; returns (file name, bytes) of the chosen file.
pub(crate) fn pick_file() -> Option<(String, Vec<u8>)> {
    None
}

/// Opens a URL in the system browser.
pub(crate) fn open_url(_url: &str) -> bool {
    false
}

/// Scans a QR code with the camera; returns its text.
pub(crate) fn scan_qr() -> Option<String> {
    None
}
