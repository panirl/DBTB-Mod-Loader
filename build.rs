//! Windows resources: the blue four-star dragon ball icon and version metadata
//! are embedded into the .exe. On other targets this script does nothing.
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winres::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("FileDescription", "DBTB Mod Loader");
        res.set("ProductName", "DBTB Mod Loader");
        res.set("CompanyName", "panirl");
        res.set("LegalCopyright", "Copyright (c) panirl");
        res.set("FileVersion", env!("CARGO_PKG_VERSION"));
        res.set("ProductVersion", env!("CARGO_PKG_VERSION"));
        res.set("OriginalFilename", "dbtb-mod-loader.exe");
        res.compile().expect("failed to compile Windows resources");
    }
}
