# Badger OS — Overview & Development Guide

This document covers Badger OS's core architectural highlights, tech stack, repository layout, toolchain setup, emulation targets, verification commands, and GDB debugging.

For deeper design specifications, see [**ARCHITECTURE.md**](ARCHITECTURE.md) and [**ROADMAP.md**](ROADMAP.md).

## Core Architecture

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

## Tech Stack

* **Language:** Rust (`no_std`)
* **Target Model:** Architecture-agnostic core + per-ISA Adapters
* **Reference Hardware Adapter:** `AArch64` (`aarch64-unknown-none`, ARMv8-A, EL1 Kernel / EL0 User Space)
* **Planned / Supported Platforms:** QEMU (`virt`, `raspi0`, `raspi3b`, `raspi4b`), Raspberry Pi (Zero Rev 1.3, 3 / 4 / 5, Zero 2 W), `x86_64`, `riscv64`, & hosted Linux simulation adapter

## Project Structure (Monorepo Layout)

```text
├── docs/           # Architectural specifications & design documents
├── kernel/         # Microkernel workspace crates
│   ├── core/       # Pure, hardware-independent microkernel library (`badger-core`)
│   └── adapters/   # Architecture & platform adapters (`adapter-aarch64`, `adapter-x86_64`, `adapter-rpi-zero`, `adapter-riscv64`, `adapter-linux-sim`)
├── xtask/          # Build, test, and QEMU emulation automation (`cargo xtask`)
├── abi/            # Thin user-space syscall, capability & 4 KiB envelope crate (`badger-abi`)
├── dma/            # Cache-line/page-aligned DMA typestate & descriptor ring crate (`badger-dma`)
├── drivers/        # Isolated user-space device drivers (first- & third-party)
├── apps/           # Isolated native Rust applications (`no_std`)
└── targets/        # Linker scripts & target configurations
```

## Setup & Prerequisites

### 1. System Packages (Ubuntu / Debian)

To build and emulate Badger OS on the `AArch64` reference target (including the graphical QEMU desktop), install the QEMU system emulator, GUI display backend, and multi-architecture GDB debugger:

```bash
sudo apt update
sudo apt install qemu-system-arm qemu-system-gui gdb-multiarch
```

*(Notes: `qemu-system-arm` includes the 64-bit `qemu-system-aarch64` binary. `qemu-system-gui` provides the GTK/SDL window backend required by `cargo xtask run-gui` on minimal/server Ubuntu installs; an active X11, Wayland, or WSLg session is also required. `gdb-multiarch` is only needed for GDB debugging.)*

For optional `x86_64` (UEFI `q35` + OVMF, or hybrid Legacy BIOS + UEFI Limine ISO) and `riscv64` builds/emulation:

```bash
sudo apt install qemu-system-x86 ovmf xorriso build-essential git qemu-system-misc
```

*(Notes: `xorriso` packages the hybrid BIOS+UEFI ISO for `cargo xtask usb-image`; `git` and `build-essential` are used automatically to fetch and build the `limine` CLI into `target/limine` unless `LIMINE_DIR` or `/usr/share/limine` is already present.)*

### 2. Rust Toolchain Setup

Each hardware platform has its own Rust target/component requirements:

* **Shared binary utilities (required for all bare-metal images via `rust-objcopy`):**
  ```bash
  rustup component add llvm-tools-preview
  cargo install cargo-binutils
  ```
* **`AArch64` (`run`, `run-gui`, `build`):**
  ```bash
  rustup target add aarch64-unknown-none
  ```
* **`x86_64` (`usb-image`, `run-x86_64`, `build-limine-x86_64` — see [Section D](#d-bootable-usb-stick-on-real-x86_64-hardware-legacy-bios--uefi)):**
  ```bash
  rustup target add x86_64-unknown-none x86_64-unknown-uefi
  ```
* **`RISC-V 64` (`run-riscv64`, `build-riscv64`):**
  ```bash
  rustup target add riscv64gc-unknown-none-elf
  ```
* **Raspberry Pi Zero Rev 1.3 (`build-rpi-zero` — see [Section E](#e-raspberry-pi-zero-rev-13-bcm2835-armv6--badger-arcade-tv-desktop)):**
  ```bash
  rustup component add rust-src
  ```

## Running & Emulating Badger OS

Badger OS supports both native host execution and bare-metal QEMU emulation thanks to its hardware-independent **Adapter** architecture:

### A. Native Linux Host Shell & Desktop Prototype (No Emulator Required)

Because `badger-core`, `badger-storage`, `badger-loader`, `badger-privacy`, `badger-workspace`, `badger-intent`, `badger-compositor`, and `badger-shell` are hardware-blind Rust crates, you can run them directly on Linux:

```bash
# Launch the interactive graphical Desktop prototype in your browser at http://127.0.0.1:7878
cargo xtask desktop

# Launch the interactive Badger OS shell natively on Linux (type 'exit' or Ctrl+D to quit)
cargo xtask shell

# Or run a deterministic non-interactive 4-cycle kernel simulation
cargo xtask sim
```

### B. Bare-Metal Emulation in QEMU (`AArch64`, `x86_64` UEFI & `RISC-V 64`)

```bash
# Build `adapter-aarch64` [profile-desktop] and boot the interactive graphical desktop in QEMU
# (VirtIO-GPU 640x480 dirty-rect scanout + VirtIO-Input keyboard; requires `qemu-system-gui` & X11/Wayland)
cargo xtask run-gui

# Build `adapter-aarch64` [profile-headless] and boot the interactive PL011 UART shell in QEMU
# (Ctrl+A then X to exit QEMU)
cargo xtask run

# Build `adapter-x86_64` [profile-desktop], generate a UEFI FAT32 ESP image & boot QEMU q35 + OVMF GOP
# (renders the initial UEFI GOP desktop frame; serial-only variant: `cargo xtask run-x86_64-headless`)
cargo xtask run-x86_64

# Run automated QEMU q35 + OVMF serial smoke probe (ACPI + Intel VT-d + GOP)
cargo xtask smoke-x86_64

# Export a VirtualBox VDI 1.1 UEFI disk image (`badger-uefi-esp.vdi`)
cargo xtask vbox-image

# Build hybrid Legacy BIOS + UEFI Limine ISO (`target/badger-x86_64.iso`, native GOP/EDID resolution)
# (requires `x86_64-unknown-none` + `xorriso`, plus `git` & `build-essential` or `LIMINE_DIR`)
cargo xtask usb-image --release

# Build hybrid Limine ISO and boot QEMU q35 in Legacy-BIOS mode (no OVMF)
cargo xtask run-limine-x86_64

# Run automated Legacy-BIOS QEMU q35 serial smoke probe for the Limine ISO
cargo xtask smoke-limine-x86_64

# Build and boot `adapter-riscv64` in QEMU (RV64GC / OpenSBI)
cargo xtask run-riscv64
```

Inside the interactive UART shell (`badger[alice]> `), try:
`help`, `whoami`, `apps`, `run demo-calc`, `ps`, `sudo kill 1` *(demonstrates `sudo`-free refusal)*, `kill 1`, `settings`, `echo hello`, `exit`.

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

### C. Raspberry Pi Emulation (`raspi3b` / `raspi4b`)

To test Raspberry Pi-specific peripherals (GPIO, Mini-UART / PL011, Mailbox):

```bash
qemu-system-aarch64 \
  -M raspi3b \
  -serial null -serial stdio \
  -display none \
  -kernel kernel8.img
```

### D. Bootable USB Stick on Real `x86_64` Hardware (Legacy BIOS + UEFI)

Badger OS can build a universal hybrid Legacy BIOS + UEFI Limine ISO (`target/badger-x86_64.iso`) to boot directly on bare-metal 64-bit `x86_64` PCs—both Legacy BIOS systems (such as the **Asus Eee PC 1015PX**) and modern 64-bit UEFI machines (such as the **Microsoft Surface Pro 3**)—without Linux.

1. **Install prerequisites** (if not already installed from [Setup & Prerequisites](#setup--prerequisites)):

   ```bash
   sudo apt update
   sudo apt install xorriso build-essential git
   rustup target add x86_64-unknown-none
   ```

2. **Build the hybrid ISO image** (native display resolution, `profile-desktop`):

   ```bash
   cargo xtask usb-image --release
   ```

   *(Optional: verify the ISO in Legacy-BIOS QEMU before flashing with `cargo xtask run-limine-x86_64` or `cargo xtask smoke-limine-x86_64`.)*

3. **Identify, unmount, and flash your USB stick:**

   ```bash
   # Inspect connected block devices carefully BEFORE running dd!
   lsblk

   # Unmount any auto-mounted partitions (do NOT click "Eject" in your file manager)
   sudo umount /dev/sdX* 2>/dev/null || true

   # Replace /dev/sdX with the whole USB device (e.g. /dev/sdb — NOT /dev/sdb1).
   # WARNING: This permanently overwrites all data on /dev/sdX.
   sudo dd if=target/badger-x86_64.iso of=/dev/sdX bs=4M status=progress oflag=sync
   sync
   ```

4. **Boot from the USB stick:**
   * On UEFI systems with Secure Boot enabled (e.g., **Microsoft Surface Pro 3**), disable **Secure Boot** once in UEFI setup (`Volume Up + Power`), then boot from USB (`Volume Down + Power`). On Legacy BIOS systems (e.g., **Asus Eee PC 1015PX**), press `ESC` immediately after power-on and select the USB stick.
   * Limine automatically boots `Badger OS Live Demo (RAM - no install)` (`cmdline: badger.mode=live-demo`) after 2 seconds into 64-bit Long Mode.

5. **What to expect in the live session:**
   * **Ephemeral Passwordless Live-Demo (`Demo`):** Boots directly onto the interactive desktop with zero fake user passwords. Choosing **Log Out** (`Alt+P`) locks the volatile RAM realm and displays the real `RealmGate` Lockscreen with a single-action **`RESUME LIVE-DEMO`** button (no password required), while `Alt+O` opens the Operator Console via Trusted-Path confirmation so you can create additional password-authenticated test users and switch realms in RAM without touching SATA.
   * **Interactive Desktop:** `badger-text` welcome note, `Alt+Space` Intent overlay (with inline calculator), `Alt+T` Split View, `badger-calc`, light/dark/high-contrast/Commodore 64 themes, `US/DE` keyboard layout pill, and live CMOS RTC clock (`HH:MM`).
   * **Power Control (ACPI):** `Ctrl+Alt+P` (or Intent `poweroff` / `shutdown` / `herunterfahren`) powers off cleanly; `Ctrl+Alt+R` (or `reboot` / `restart` / `neustart`) reboots.
   * **Current Hardware Scope:** The default Live-Demo entry runs purely in **volatile RAM**—the internal SATA/AHCI disk is never mounted or modified. Input supports both **PS/2 (`i8042`)** keyboard/touchpad and **USB xHCI HID Boot Protocol** keyboards/mice; touchscreen, networking, audio, and multicore SMP are not enabled on bare-metal `x86_64` yet.

6. **Permanent GPT A/B Installation & USB Updates (100% Native, Without Linux):**
   * `cargo xtask usb-image --release` embeds a SHA-256-verified update package (`/boot/badger-update.bin`) and adds a second Limine menu entry: **`Install / Update Badger OS (Internal SATA Disk)`**.
   * Limine loads `/boot/badger-update.bin` into RAM via `LIMINE_MODULE_REQUEST`, and Badger OS launches its graphical **System Installer** (`badger-desktop::InstallerWizard` + `badger-compositor::InstallerCompositor`) while logging English technical diagnostics to `COM1` serial:
     * **Step 1 (Language & Keyboard):** Choose `English (US · QWERTY)` or `Deutsch (DE · QWERTZ)` via keyboard or pointer; the active keyboard layout synchronizes immediately.
     * **Step 2 (Review & Confirm):** Displays a clear localized summary for either a **First Install** (with explicit data-erasure warning for the 4-partition GPT A/B + `badger-store` layout) or a non-destructive **A/B Slot Update** (`A -> B` or `B -> A`, leaving the previous slot and Partition 4 `badger-store` untouched).
     * **Step 3 & 4 (Progress & Completion):** Renders a graphical progress bar during disk write and SHA-256 readback verification, then prompts to remove the USB stick and Restart or Shut Down via ACPI.

### E. Raspberry Pi Zero Rev 1.3 (`BCM2835` ARMv6) — Badger Arcade TV Desktop

Badger OS includes a dedicated bare-metal 32-bit ARMv6 adapter (`adapter-rpi-zero`) that boots **Badger Arcade** (`badger-console`: `badger-maze` and `bomber-badger`) directly to an HDMI TV with USB-OTG gamepad support (`badger-usb-dwc2` + `badger-usb-hid`).

1. **Install prerequisites (required for Raspberry Pi Zero):**

   `armv6-none-eabi` is a Tier-3 Rust target with no prebuilt `core` library, so `cargo xtask build-rpi-zero` builds `core` and `compiler_builtins` via `-Z build-std` and requires `rust-src`, `llvm-tools`, and `cargo-binutils`:

   ```bash
   rustup component add rust-src llvm-tools
   cargo install cargo-binutils
   ```

   *(For optional local QEMU emulation via `qemu-system-arm -M raspi0`, also install `sudo apt install qemu-system-arm`.)*

2. **Build the SD-card boot artifacts (`kernel.img` + `config.txt`):**

   ```bash
   cargo xtask build-rpi-zero --release
   ```

   This writes `target/badger-rpi-zero/kernel.img` and `target/badger-rpi-zero/config.txt` (720p60 HDMI TV defaults). By default the adapter renders `640×360` double-buffered and lets the VideoCore HVS scale 2× in hardware to 720p for smooth ARMv6 frame rates (optional Cargo features on `adapter-rpi-zero`: `fb-540p`, `fb-720p`).

3. **Prepare the microSD card on Linux (MBR + FAT32):**

   Insert the microSD card and verify its device, partition table, filesystem, and mount point:

   ```bash
   lsblk -o NAME,SIZE,PTTYPE,FSTYPE,MOUNTPOINT,RM,TRAN
   ```

   The Raspberry Pi Zero Boot-ROM requires an **MBR (`dos`)** partition table with a **FAT32 (`vfat`)** primary partition (**not** GPT or exFAT).

   *(Only if the card is not already `dos` + `vfat` — warning: erases `/dev/sdX`, replace with your actual SD card device:)*

   ```bash
   sudo umount /dev/sdX* 2>/dev/null || true
   sudo parted -s /dev/sdX mklabel msdos mkpart primary fat32 1MiB 100%
   sudo mkfs.vfat -F 32 -n BADGER /dev/sdX1
   udisksctl mount -b /dev/sdX1
   ```

   Copy `kernel.img` and `config.txt`, download the three official BCM2835 VideoCore firmware files (`bootcode.bin`, `start.elf`, `fixup.dat` — do **not** use Pi 4 `start4.elf`/`fixup4.dat`), verify all 5 files, and safely unmount:

   ```bash
   MNT="/run/media/$USER/<YOUR-SD-MOUNT>"

   cp target/badger-rpi-zero/kernel.img target/badger-rpi-zero/config.txt "$MNT/"

   BASE="https://github.com/raspberrypi/firmware/raw/master/boot"
   for f in bootcode.bin start.elf fixup.dat; do
     curl -fL --retry 3 "$BASE/$f" -o "$MNT/$f"
   done

   ls -lh "$MNT"   # must contain: bootcode.bin, start.elf, fixup.dat, config.txt, kernel.img
   sync
   udisksctl unmount -b /dev/sdX1
   ```

   *(Alternatively, copy `bootcode.bin`, `start.elf`, and `fixup.dat` from the boot partition of an existing Raspberry Pi OS SD card.)*

4. **Boot on TV with a USB-OTG gamepad:**

   * Insert the microSD card and connect **Mini-HDMI** to the TV.
   * Plug a standard USB HID gamepad (via a Micro-USB OTG adapter) into the **middle `USB` data port** — **not** the outer `PWR` port *(hot-plugging is also detected automatically)*.
   * Connect 5 V power to the **outer `PWR` port**.
   * **Controls:** `D-Pad` switches game tiles (*Badger Maze*, *Bomber Badger*) and moves in-game, `A` launches / confirms, `Start + Select` returns to the Badger Arcade launcher.

5. **Optional: Emulate locally in QEMU (`raspi0`):**

   ```bash
   qemu-system-arm -M raspi0 -serial stdio -kernel target/badger-rpi-zero/kernel.img
   ```

   *(For detailed hardware bring-up notes and milestones, see [docs/plans/RPI_ZERO_CONSOLE_DESKTOP_PLAN.md](plans/RPI_ZERO_CONSOLE_DESKTOP_PLAN.md).)*

## Verification & Quality Gate

```bash
# Run fmt, clippy, build policies, host unit tests, Linux sim, AArch64/RISC-V builds & QEMU smoke tests
cargo xtask test

# Run individual checks
cargo xtask lint      # cargo fmt --check, clippy -D warnings & policy audit
cargo xtask policy    # verify #![forbid(unsafe_code)], badger-dma & #![no_std] rules
cargo xtask check     # type-check host crates, adapter-aarch64 & adapter-riscv64
```

## Debugging with GDB

Append `-S -s` to your QEMU command to pause execution at startup and open a GDB server on port `1234`, then connect from a second terminal:

```bash
gdb-multiarch target/aarch64-unknown-none/debug/adapter-aarch64 -ex "target remote :1234"
```

## FAQ

* **`dd: failed to open '/dev/sdX': No medium found` (and `lsblk` shows `0B`):**
  This usually happens after clicking **Eject / Safely Remove** in a desktop file manager, which sends a SCSI eject/power-off command to the USB stick. Unplug and replug the stick, re-check its device name with `lsblk`, unmount partitions only via `sudo umount /dev/sdX1` (never Eject), and re-run `dd`.
* **Why `oflag=sync` and `sync` when flashing?**
  Linux buffers writes to USB drives in RAM; `oflag=sync` flushes each written block immediately and `sync` ensures all remaining kernel buffers are committed before unplugging.
