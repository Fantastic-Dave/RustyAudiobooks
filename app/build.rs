fn main() {
    slint_build::compile_with_config("ui/main.slint", slint_build::CompilerConfiguration::new().with_style("material".into())).unwrap();
    // The sound library on the building machine may be newer than the systems the program is meant for.
    if std::env::var("CARGO_FEATURE_DESKTOP").is_ok() && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") { println!("cargo:rustc-link-arg-bins=-Wl,--allow-shlib-undefined") }
    // The Windows program carries its icon and version.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=../desktop/icon.ico");
        let mut r = winresource::WindowsResource::new();
        r.set_icon("../desktop/icon.ico").set("ProductName", "RustyAudiobooks").set("FileDescription", "RustyAudiobooks").set("OriginalFilename", "RustyAudiobooks.exe");
        r.compile().unwrap();
    }
}
