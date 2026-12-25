// Embeds assets/arklight.ico into arklight.exe.
// (DPI PerMonitorV2 is set programmatically at startup; gpui_platform_windows already embeds the Windows manifest.)
fn main() {
    println!("cargo:rerun-if-changed=assets/arklight.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/arklight.ico");
        res.compile().expect("embed icon");
    }
}
