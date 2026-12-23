//! Compiles the icon and version information (llvm-rc).
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    let out = format!("{}/app.res", std::env::var("OUT_DIR").unwrap());
    let rc = std::env::var("LLVM_RC").unwrap_or("llvm-rc-18".into());
    match Command::new(&rc).args(["/FO", &out, "app.rc"]).current_dir("assets").status() {
        Ok(s) if s.success() => println!("cargo:rustc-link-arg-bins={out}"),
        _ => println!("cargo:warning={rc} not available: executable built without its icon"),
    }
}
