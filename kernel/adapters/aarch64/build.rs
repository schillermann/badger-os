use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir
        .join("../../..")
        .canonicalize()
        .expect("workspace root must exist");
    let linker_script = workspace_root.join("targets/qemu-virt.ld");
    let user_linker_script = workspace_root.join("targets/user-aarch64.ld");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let user_target_dir = out_dir.join("user-target");

    println!("cargo:rerun-if-changed={}", linker_script.display());
    println!("cargo:rerun-if-changed={}", user_linker_script.display());
    println!(
        "cargo:rerun-if-changed={}",
        workspace_root.join("abi/src").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        workspace_root.join("apps/ipc-client").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        workspace_root.join("apps/ipc-server").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        workspace_root.join("drivers/pl011").display()
    );
    println!("cargo:rustc-link-arg=-T{}", linker_script.display());

    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let status = Command::new(cargo)
        .current_dir(&workspace_root)
        .args([
            "build",
            "--package",
            "badger-app-ipc-client",
            "--package",
            "badger-app-ipc-server",
            "--package",
            "badger-driver-pl011",
            "--target",
            "aarch64-unknown-none",
            "--release",
            "--locked",
            "--target-dir",
        ])
        .arg(&user_target_dir)
        .status()
        .expect("failed to invoke cargo for EL0 user-space apps and drivers");

    assert!(
        status.success(),
        "building EL0 user-space apps and drivers failed with status {status}"
    );

    let bin_dir = user_target_dir.join("aarch64-unknown-none/release");
    let client_elf = bin_dir.join("badger-app-ipc-client");
    let server_elf = bin_dir.join("badger-app-ipc-server");
    let pl011_elf = bin_dir.join("badger-driver-pl011");
    assert!(
        client_elf.is_file(),
        "missing built EL0 client ELF at {}",
        client_elf.display()
    );
    assert!(
        server_elf.is_file(),
        "missing built EL0 server ELF at {}",
        server_elf.display()
    );
    assert!(
        pl011_elf.is_file(),
        "missing built EL0 PL011 driver ELF at {}",
        pl011_elf.display()
    );

    println!(
        "cargo:rustc-env=BADGER_IPC_CLIENT_ELF={}",
        client_elf.display()
    );
    println!(
        "cargo:rustc-env=BADGER_IPC_SERVER_ELF={}",
        server_elf.display()
    );
    println!(
        "cargo:rustc-env=BADGER_DRIVER_PL011_ELF={}",
        pl011_elf.display()
    );
}
