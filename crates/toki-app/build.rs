//! Puts the icon into the Windows executables.

fn main() {
    println!("cargo::rerun-if-changed=assets/icon.ico");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon_with_id("assets/icon.ico", "1");
    // Only the picture in Explorer is lost without it.
    if let Err(e) = resource.compile() {
        println!("cargo::warning=the executable gets no icon: {e}");
    }
}
