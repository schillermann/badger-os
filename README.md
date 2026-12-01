# Badger OS

A modern, high-security, **architecture-independent** operating system featuring a **pure-Rust microkernel core**, thin **hardware adapters**, **capability-based isolation**, and **zero-trust user-space drivers & applications**.

> 📖 For an in-depth look at the design principles, memory ownership rules, IPC, and driver isolation model, see [**docs/ARCHITECTURE.md**](docs/ARCHITECTURE.md). Track project milestones in [**docs/ROADMAP.md**](docs/ROADMAP.md).

## 🚀 Core Architecture

Badger OS is built on a strict **Defense-in-Depth** model that brings Rust's compile-time ownership philosophy into the operating system architecture itself:

* **Hardware-Independent Kernel via Adapters (Dependency Inversion):**
  The kernel logic (`badger-core`) is designed as a pure, hardware-blind Rust library with zero inline assembly. Thin architecture-specific **Adapters** (starting with **AArch64**, extensible to `riscv64`, `x86_64`, and a hosted Linux simulator) handle CPU boot, traps, MMU/IOMMU tables, and hardware capability reporting. Where non-enforcement hardware features are absent, upper software or toolchain layers compensate transparently.
* **Unforgeable Per-Process Capability Tables (`CapTable`):**
  Every process (both apps and third-party drivers) operates with zero ambient authority. Resources—including time—are referenced strictly via local, unforgeable `CapTable` handles (`PageCap`, `ChannelCap`, `MmioCap`, `IrqCap`, `DmaCap`, `TimerCap`) managed inside the kernel.
* **Kernel-Enforced Memory Ownership (`1 Writer XOR N Readers`):**
  Aliased mutable shared memory does not exist in Badger OS—eliminating entire classes of data races and TOCTOU / double-fetch exploits. Every physical memory page is either **`Exclusive`** (read/write by strictly **one** process) or **`Frozen`** (read-only across **N** processes). Large payloads transfer ownership in zero-copy fashion via capability `move`.
* **Single Minimal IPC Primitive:**
  Inter-Process Communication uses one unified, verifiable mechanism: a **fixed register payload (6 words / 48 bytes) + optional `CapTable` slot transfer (`move` or `freeze`)**—avoiding complex, error-prone cross-address-space kernel `memcpy` paths.
* **Zero-Trust User-Space Drivers & Safe DMA:**
  Kernel and Adapters form the minimal trusted core; both **applications** and **third-party device drivers** run isolated in unprivileged user space. DMA safety combines cache-line/page-aligned buffers, **DMA quarantine** on driver crashes, `DmaCap` verification for SoC DMA channels, and IOMMU hardware isolation (or a verified `#![forbid(unsafe_code)]` Rust policy on boards without an IOMMU).
* **Zero-Residue App Sandboxes, `sudo`-Free Multi-User & Brokered Privacy:**
  Apps have no global filesystem path access; each app is strictly confined to an immutable `bundle/` (`Frozen` `PageCap`s) and a private `data/` `ChannelCap`, guaranteeing 100% residue-free uninstallation while a crash-safe copy-on-write store with atomic root commits protects all state against power loss. Multi-user realms eliminate `sudo`/`root` (device ownership operates solely via a hardware-intercepted Trusted Path), networking uses coarse 3-tier `NetCap` scopes (`Offline` / `LAN-Only` / `Internet-Only`), clipboard sharing requires a hardware user gesture, and sensitive peripherals (microphone, camera) use network-blind drivers plus revocable session capabilities.
* **Monolanguage Rust Ecosystem & Native Performance:**
  Kernel, adapters, system services, drivers, and applications are written in `no_std` Rust—delivering type-safe IPC and native machine-code execution without heavy runtime interpreters.

## 🛠️ Tech Stack

* **Language:** Rust (`no_std`)
* **Target Model:** Architecture-agnostic core + per-ISA Adapters
* **Reference Hardware Adapter:** `AArch64` (`aarch64-unknown-none`, ARMv8-A, EL1 Kernel / EL0 User Space)
* **Planned / Supported Platforms:** QEMU (`virt`, `raspi3b`, `raspi4b`), Raspberry Pi (3 / 4 / 5, Zero 2 W), future `riscv64` & hosted Linux simulation adapter

## 📂 Project Structure (Target Monorepo Layout)

```text
├── docs/           # Architectural specifications & design documents
├── kernel/         # Microkernel workspace crates
│   ├── core/       # Pure, hardware-independent microkernel library (`badger-core`)
│   └── adapters/   # Architecture & platform adapters (`adapter-aarch64`, `adapter-linux-sim`, planned `riscv64`)
├── xtask/          # Build, test, and QEMU emulation automation (`cargo xtask`)
├── abi/            # Thin user-space syscall, capability & 4 KiB envelope crate (`badger-abi`)
├── dma/            # Cache-line/page-aligned DMA typestate & descriptor ring crate (`badger-dma`)
├── drivers/        # Isolated user-space device drivers (first- & third-party)
├── apps/           # Isolated native Rust applications (`no_std`)
└── targets/        # Linker scripts & target configurations
```

## 🚀 Getting Started (AArch64 Reference Target)

### 1. Prerequisites (Ubuntu / Debian)

To build and emulate Badger OS on the `AArch64` reference target, install the QEMU system emulator and multi-architecture GDB debugger:

```bash
sudo apt update
sudo apt install qemu-system-arm gdb-multiarch
```

*(Note: The `qemu-system-arm` package includes the 64-bit `qemu-system-aarch64` binary).*

### 2. Rust Toolchain Setup

Add the bare-metal `AArch64` target and LLVM binary utilities to your Rust toolchain:

```bash
# Add the bare-metal 64-bit ARM target
rustup target add aarch64-unknown-none

# Install LLVM tools for inspecting ELF binaries and generating raw kernel images
rustup component add llvm-tools-preview
cargo install cargo-binutils
```

### 3. Emulating with QEMU

#### Generic `virt` Machine (Recommended for Kernel Development)
Emulates a generic ARMv8-A virtual board (`Cortex-A72`, GIC, PL011 UART, MMU):

```bash
# Run fmt, clippy, host unit tests, bare-metal build, and QEMU EL1/EL2 smoke tests
cargo xtask test

# Run badger-core directly on the Linux host via adapter-linux-sim
cargo xtask sim

# Build and boot adapter-aarch64 in QEMU (press Ctrl+A then X to exit)
cargo xtask run
```

Or invoke QEMU manually after `cargo xtask build`:

```bash
qemu-system-aarch64 \
  -M virt \
  -cpu cortex-a72 \
  -smp 4 \
  -m 512M \
  -net none \
  -nographic \
  -kernel target/aarch64-unknown-none/debug/adapter-aarch64.img
```

#### Raspberry Pi Emulation (`raspi3b` / `raspi4b`)
To test Raspberry Pi-specific peripherals (GPIO, Mini-UART / PL011, Mailbox):

```bash
qemu-system-aarch64 \
  -M raspi3b \
  -serial null -serial stdio \
  -display none \
  -kernel kernel8.img
```

### 4. Debugging with GDB

Append `-S -s` to your QEMU command to pause execution at startup and open a GDB server on port `1234`, then connect from a second terminal:

```bash
gdb-multiarch target/aarch64-unknown-none/debug/adapter-aarch64 -ex "target remote :1234"
```
