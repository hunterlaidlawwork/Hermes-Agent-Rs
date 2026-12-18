// Android 15+ devices use 16 KB pages; an unaligned .so triggers a compatibility warning and
// Play rejects it. cargo-apk overrides RUSTFLAGS, so the flag goes through the build script.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        println!("cargo:rustc-link-arg-cdylib=-Wl,-z,max-page-size=16384");
    }
}
