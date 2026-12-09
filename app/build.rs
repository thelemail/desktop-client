fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=windows/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    winresource::WindowsResource::new()
        .set_icon("windows/icon.ico")
        .set("ProductName", "Thelemail")
        .set("FileDescription", "Thelemail")
        .set("OriginalFilename", "thelemail-desktop.exe")
        .compile()
        .expect("compile the version resource");
}
