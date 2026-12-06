//! Embeds the application icon (and version information) in the Windows executable.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::path::Path::new("assets/icon.ico").is_file()
    {
        let mut resource = winresource::WindowsResource::new();
        // resource 1: also loaded at run time as the window icon
        resource.set_icon_with_id("assets/icon.ico", "1");
        resource.set("ProductName", "Guitab");
        if let Err(error) = resource.compile() {
            println!("cargo:warning=icon not embedded: {error}");
        }
    }
}
