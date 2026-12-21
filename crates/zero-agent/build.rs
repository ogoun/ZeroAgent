//! Версия компилятора на момент сборки для `bfg doctor`.
//!
//! `CARGO_PKG_RUST_VERSION` — лишь минимальная поддерживаемая версия (MSRV),
//! поэтому фактическая берётся у компилятора, которым собирается крейт
//! (`$RUSTC --version`), и передаётся как `ZA_RUSTC_VERSION`.

use std::process::Command;

fn main() {
    // В отладочном bfg цепочка координатор → исполнитель → чекпоинт
    // превышает стандартный 1 МиБ MSVC. Резерв не выделяется целиком.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        println!("cargo:rustc-link-arg-bin=bfg=/STACK:8388608");
        println!("cargo:rerun-if-changed=app.manifest");
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("app.manifest");
        println!(
            "cargo:rustc-link-arg-bin=bfg=/MANIFESTINPUT:{}",
            path.display()
        );
        println!("cargo:rustc-link-arg-bin=bfg=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bin=bfg=/MANIFESTUAC:level='asInvoker' uiAccess='false'");
    }
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_owned());
    let version = Command::new(rustc)
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "rustc (версия неизвестна)".to_owned());
    println!("cargo:rustc-env=ZA_RUSTC_VERSION={version}");
    println!("cargo:rerun-if-env-changed=RUSTC");
}
