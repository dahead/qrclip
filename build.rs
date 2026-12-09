//! Gives the Windows executable its program icon. Every other target builds
//! unchanged, and a Windows build without a resource compiler still succeeds,
//! just without the icon.

use std::env;
use std::path::PathBuf;
use std::process::Command;

const RESOURCE_DIR: &str = "windows";
const RESOURCE_SCRIPT: &str = "windows/qrclip.rc";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={RESOURCE_DIR}");
    println!("cargo:rerun-if-env-changed=WINDRES");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if let Err(reason) = embed_icon() {
        println!("cargo:warning=building without the program icon: {reason}");
    }
}

fn embed_icon() -> Result<(), String> {
    let out_dir = env::var("OUT_DIR").map_err(|_| "OUT_DIR is not set".to_string())?;
    let object = PathBuf::from(out_dir).join("icon.o");
    let windres = windres();

    let status = Command::new(&windres)
        .args(["--include-dir", RESOURCE_DIR, "--output-format", "coff"])
        .arg("--output")
        .arg(&object)
        .arg(RESOURCE_SCRIPT)
        .status()
        .map_err(|error| format!("cannot run {windres}: {error}"))?;
    if !status.success() {
        return Err(format!("{windres} failed with {status}"));
    }

    println!("cargo:rustc-link-arg-bins={}", object.display());
    Ok(())
}

/// The resource compiler: `WINDRES` if set, the plain name when building on
/// Windows itself, otherwise the cross tool that mingw-w64 installs.
fn windres() -> String {
    if let Ok(tool) = env::var("WINDRES") {
        return tool;
    }
    if cfg!(windows) {
        return "windres".to_string();
    }
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_else(|_| "x86_64".to_string());
    format!("{arch}-w64-mingw32-windres")
}
