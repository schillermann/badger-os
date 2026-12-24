fn main() {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let linker_script = format!("{manifest_dir}/../../targets/x86_64-limine.ld");
    println!("cargo:rerun-if-changed={linker_script}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("none") {
        println!("cargo:rustc-link-arg=-T{linker_script}");
    }
}
