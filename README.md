# Badger OS

A modern, high-security, **architecture-independent** microkernel operating system written in `no_std` Rust.

## Purpose

Badger OS brings Rust's ownership and zero-trust philosophy directly into the operating system architecture:

* **No ambient authority:** Every app and user-space driver operates solely through unforgeable kernel capabilities (`CapTable`).
* **No aliased mutable shared memory:** Kernel-enforced `1 Writer XOR N Readers` page ownership eliminates data races and TOCTOU exploits.
* **Zero-trust drivers & residue-free sandboxes:** Drivers run isolated in user space, apps are confined to private sandboxes, and `sudo`/`root` is eliminated in favor of multi-user realms.
* **Hardware-independent core:** A pure, assembly-free microkernel (`badger-core`) runs across `AArch64`, `RISC-V 64`, and a native Linux host simulator via thin hardware adapters.

## Quick Start

### Try it immediately on Linux (no emulator required)

```bash
cargo xtask shell
```

### Boot bare-metal in QEMU (`AArch64`)

Requires `qemu-system-arm`, `aarch64-unknown-none`, and `cargo-binutils` (see [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md#setup--prerequisites)):

```bash
cargo xtask run
```

Inside the interactive shell (`badger[alice]> `), try:
`help`, `whoami`, `apps`, `run demo-calc`, `ps`, `sudo kill 1`, `exit`.

## Documentation

* [**Development & Setup Guide**](docs/DEVELOPMENT.md) — Detailed architecture overview, project structure, toolchain setup, QEMU/Raspberry Pi emulation, tests, and GDB debugging.
* [**Architecture Specification**](docs/ARCHITECTURE.md) — In-depth design principles, memory ownership rules, IPC, and driver isolation model.
* [**Roadmap**](docs/ROADMAP.md) — Project milestones and progress.
