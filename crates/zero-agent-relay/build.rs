fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        println!("cargo:rerun-if-changed=app.manifest");
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("app.manifest");
        println!(
            "cargo:rustc-link-arg-bin=zero-agent-relay=/MANIFESTINPUT:{}",
            path.display()
        );
        println!("cargo:rustc-link-arg-bin=zero-agent-relay=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=zero-agent-relay=/MANIFESTUAC:level='asInvoker' uiAccess='false'"
        );
    }
}
