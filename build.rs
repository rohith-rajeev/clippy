//! Windows: build the icon and version details into clippy.exe (Explorer,
//! the Start menu and the taskbar show them). Nothing to do elsewhere.

fn main() {
    println!("cargo:rerun-if-changed=assets/clippy.ico");
    let target_windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    // the resource compiler is only available on a Windows build machine
    if target_windows && cfg!(windows) {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/clippy.ico")
            .set("ProductName", "Clippy")
            .set("FileDescription", "Clippy – clipboard history")
            .set("CompanyName", "rohith-rajeev")
            .set("LegalCopyright", "MIT License");
        if let Err(e) = res.compile() {
            println!("cargo:warning=could not embed the Windows icon: {e}");
        }
    }
}
