use std::env;
use std::path::PathBuf;

fn main() {
    if env::var_os("CARGO_FEATURE_EL0_BIN").is_none() {
        return;
    }
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("none") {
        return;
    }
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let script_name = match target_arch.as_str() {
        "riscv64" => "../../targets/user-riscv64.ld",
        "x86_64" => "../../targets/user-x86_64.ld",
        _ => "../../targets/user-aarch64.ld",
    };
    let linker_script = manifest_dir.join(script_name);
    println!("cargo:rerun-if-changed={}", linker_script.display());
    println!("cargo:rustc-link-arg=-T{}", linker_script.display());
    println!("cargo:rustc-link-arg=-z");
    println!("cargo:rustc-link-arg=max-page-size=4096");
}
