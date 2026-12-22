//! Build script: embeds the application icon and version metadata into the
//! Windows executable (the icon users see in Explorer and on the taskbar).
//!
//! Only runs when the build host is Windows, which is where release and CI
//! Windows binaries are produced; other targets skip it entirely.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");

    #[cfg(windows)]
    {
        use std::env;
        let version = env::var("CARGO_PKG_VERSION").unwrap_or_default();
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/icon.ico");
        resource.set("ProductName", "Rondone");
        resource.set("FileDescription", "Rondone web browser");
        resource.set("OriginalFilename", "rondone.exe");
        resource.set("LegalCopyright", "MIT License");
        resource.set("FileVersion", &version);
        resource.set("ProductVersion", &version);
        if let Err(err) = resource.compile() {
            println!("cargo:warning=cannot embed Windows resources: {err}");
        }
    }
}
