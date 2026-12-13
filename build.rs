//! Embeds the icon and version information in the Windows executables.

fn main() {
    println!("cargo:rerun-if-changed=assets/ferrosweep.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/ferrosweep.ico");
        res.set("FileDescription", "Ferrosweep uninstaller");
        res.set("ProductName", "Ferrosweep");
        if let Err(e) = res.compile() {
            // A missing resource compiler should not break the build: the
            // program works the same, only without its icon.
            println!("cargo:warning=could not embed the Windows icon: {e}");
        }
    }
}
