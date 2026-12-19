// Puts assets/arklight.ico into arklight.exe, so Explorer, the taskbar and shortcuts show it.
fn main() {
    println!("cargo:rerun-if-changed=assets/arklight.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new().set_icon("assets/arklight.ico").compile().expect("embed icon");
    }
}
