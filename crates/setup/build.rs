//! Embeds the icon and version info in the executable.

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=setup.rc");
    println!("cargo:rerun-if-changed=../../assets/litebrisk-battery.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let version = std::env::var("CARGO_PKG_VERSION").expect("cargo sets CARGO_PKG_VERSION");
    let mut parts: Vec<String> = version
        .split(['.', '-', '+'])
        .take(3)
        .map(|s| s.parse::<u16>().unwrap_or(0).to_string())
        .collect();
    parts.resize(4, "0".into());
    let manifest = std::env::var("CARGO_MANIFEST_DIR")
        .expect("cargo sets CARGO_MANIFEST_DIR")
        .replace('\\', "/");
    let rc = std::fs::read_to_string("setup.rc")
        .expect("setup.rc is part of the crate")
        .replace("@VERSION_COMMAS@", &parts.join(","))
        .replace("@VERSION@", &version)
        .replace(
            "@ICON@",
            &format!("{manifest}/../../assets/litebrisk-battery.ico"),
        );
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets OUT_DIR")).join("setup.rc");
    std::fs::write(&out, rc).expect("OUT_DIR is writable");
    embed_resource::compile(&out, embed_resource::NONE)
        .manifest_optional()
        .expect("the resource compiler from the Windows SDK runs");
}
