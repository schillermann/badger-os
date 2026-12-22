# Badger OS

A modern, high-security, **architecture-independent** microkernel operating system written in `no_std` Rust.

## Purpose

Badger OS brings Rust's ownership and zero-trust philosophy directly into the operating system architecture:

* **No ambient authority:** Every app and user-space driver operates solely through unforgeable kernel capabilities (`CapTable`).
* **No aliased mutable shared memory:** Kernel-enforced `1 Writer XOR N Readers` page ownership eliminates data races and TOCTOU exploits.
* **Zero-trust drivers & residue-free sandboxes:** Drivers run isolated in user space, apps are confined to private sandboxes, and `sudo`/`root` is eliminated in favor of multi-user realms.
* **Hardware-independent core:** A pure, assembly-free microkernel (`badger-core`) runs across `AArch64`, `RISC-V 64`, and a native Linux host simulator via thin hardware adapters.

## Target Devices

Badger OS is designed for three primary device classes:

1. **Headless Single-Board Computers (SBCs):** Single-board computers operating without a monitor (e.g., Raspberry Pi, edge appliances, or local network servers), managed over serial or network interfaces with no graphics stack required.
2. **Display-Board Monitors:** Monitors used as dedicated information boards, dashboards, or digital signage, presenting focused visual output (optionally interactive via touch, keyboard, or mouse) without the overhead of a full desktop environment.
3. **Classic PCs:** Traditional personal computers with full interactive display, keyboard, mouse, and touch input, multi-user realms, and general-purpose applications.

Interactive devices support control via **keyboard, mouse, or touch**.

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

* [**Principles & Derived Rules**](docs/PRINCIPLES.md) — Core architectural principles (`G1`–`G5`) and concrete rules (`R1`–`R16`) derived from them.
* [**Implementation Plans**](docs/plans/README.md) — Dependency-ordered execution plans (`01`–`05`) with actionable checklists for all open milestones.
* [**Development & Setup Guide**](docs/DEVELOPMENT.md) — Detailed architecture overview, project structure, toolchain setup, QEMU/Raspberry Pi emulation, tests, and GDB debugging.
* [**Architecture Specification**](docs/ARCHITECTURE.md) — In-depth design principles, memory ownership rules, IPC, and driver isolation model.
* [**Classic PC Desktop UI & Intent Shell**](docs/DESKTOP_UI.md) — Beginner-friendly, keyboard-first, intent-driven desktop concept with LLM-free probabilistic search.
* [**Roadmap**](docs/ROADMAP.md) — Near-term project milestones and progress.
* [**Architecture Decisions (ADR)**](docs/DECISIONS.md) — Binding accepted & rejected design decisions and the next implementation plan.
* [**Rust vs. C Trade-Off Analysis**](docs/RUST_VS_C.md) — Architectural pros and cons of implementing Badger OS in Rust versus C (excluding OOP).
* [**Backlog**](docs/BACKLOG.md) — Long-term goals and future platform targets not yet scheduled on the roadmap.
