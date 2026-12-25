fn main() {
    // Gives the Windows executable its icon and version info.
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("resources/icon.ico");
        res.set("ProductName", "Reqlo");
        res.set("FileDescription", "Reqlo");
        if let Err(e) = res.compile() {
            println!("cargo:warning=no Windows resources: {e}");
        }
    }
}
