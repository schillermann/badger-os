# Badger OS – Project Roadmap

High-level milestone checklist tracking the evolution of **Badger OS** from its initial bare-metal boot stub to an architecture-independent, capability-secured microkernel OS.

> See [**ARCHITECTURE.md**](ARCHITECTURE.md) for the technical design behind each milestone.

---

## Phase 0: Bootstrap & Foundation
Establish the build setup, early boot flow, architectural direction, and core/adapter separation.

- [x] Initial Cargo workspace & bare-metal `aarch64-unknown-none` target configuration
- [x] Minimal AArch64 `_start` boot stub (core parking, stack, `.bss` init) & QEMU `virt` linker script
- [x] Early PL011 UART serial output & panic handler
- [x] Define core architecture (`Adapter` pattern, `CapTable`, `1 Writer XOR N Readers`, single-primitive IPC, safe DMA)
- [x] Restructure `kernel/` into hardware-blind `badger-core` library + `adapter-aarch64` binary (with `cargo xtask` runner)
- [x] Add `adapter-linux-sim` skeleton to run and test `badger-core` directly as a host Linux process

---

## Phase 1: Adapter Contract, Traps & Memory Isolation
Bring up hardware memory protection, interrupts, and frame ownership tracking.

- [x] Define the `Platform` hardware-inversion trait (`KernelEvent`, `HardwareCapabilities`, protection-domain intents)
- [x] Implement physical frame allocator & page ownership state machine (`Exclusive` vs. `Frozen`) in `badger-core`
- [x] Set up AArch64 exception vector tables (`EL1` / `EL0` sync traps, faults, IRQs) & GIC interrupt controller
- [x] Implement AArch64 4-level MMU page tables (`TTBR0_EL1` / `TTBR1_EL1`) with strict `W^X` enforcement
- [x] Wire up hardware timer ticks (ARM Generic Timer) to drive kernel timekeeping

---

## Phase 2: Capabilities, User Space & Unified IPC
Run isolated unprivileged (`EL0`) processes communicating strictly through capabilities.

- [x] Implement per-process unforgeable `CapTable` (`PageCap`, `ChannelCap`, `MmioCap`, `IrqCap`, `DmaCap`, `TimerCap`)
- [x] Add preemptive scheduler, `EL0` context switching & per-process CPU/RAM quotas
- [x] Implement the single unified IPC syscall (`6 registers` + optional `CapTable` slot `move` / `freeze`)
- [x] Create the `badger-abi` user-space crate (safe syscall wrappers & reusable 4 KiB envelope pages)
- [x] **Milestone:** Run two isolated `EL0` Rust processes exchanging register calls and zero-copy `move` pages

---

## Phase 3: Zero-Trust User-Space Drivers & Safe DMA
Move all device drivers out of the kernel and confine third-party hardware access.

- [x] Support user-space MMIO mapping & IRQ delivery via `MmioCap` and `IrqCap` (migrate PL011 UART driver to `drivers/`)
- [x] Parse Flattened DeviceTree (FDT) at boot to discover board memory and peripherals dynamically
- [x] Build cache-line/page-aligned `badger-dma` crate with compile-time typestate (`DmaBuf` ↔ `InFlightDma`)
- [x] Implement kernel **DMA Quarantine** on process crash/termination (`panic = "abort"` zombie-DMA protection)
- [x] Implement controlled DMA handling (`DmaCap` validation for SoC DMA + IOMMU/SMMU page tables where available)

---

## Phase 4: Core System Services, App Sandbox & Privacy Brokers
Build a usable, privacy-preserving user-space environment on top of the microkernel.

- [x] Implement `init` / Root Capability Manager (spawns drivers and apps from declarative manifests with least-privilege `CapTable` grants)
- [x] Add VirtIO block & network user-space drivers for QEMU `virt` (with coarse 3-tier `Offline` / `LAN-Only` / `Internet-Only` `NetCap` enforcement)
- [x] Build `badger-store` core as `no_std` library with a `BlockDevice` trait (append-only log, content-hash Merkle tree, A/B root-pointer commit with `pending`/`confirmed` system roots, root pinning, free-space reserve, GC, flash-wear-friendly batched group commits), tested on `adapter-linux-sim` with crash injection
- [x] Build capability-based storage & package service on top of `badger-store` (`bundle/` + `data/` app confinement, per-user encrypted realms with crypto-shredding, quotas & single-file portal grants)
- [x] Implement `sudo`-free Multi-User Login / Operator Console via Trusted Path, protected System Settings Service, gesture-only Compositor clipboard & Media/Sensor Broker (revocable Mic/Camera session `ChannelCap`s)
- [x] Create dynamic ELF application loader, interactive shell & demo applications in `apps/`

---

## Phase 5: Real Hardware & Multi-Architecture Proof
Prove both real-world board readiness and true ISA independence.

- [x] Bring up Raspberry Pi support (Pi 3 / 4 / 5: GPIO, Mailbox, SD/DMA controller)
- [x] Implement a second architecture adapter (`adapter-riscv64` on QEMU `virt`) running unmodified `badger-core`, `drivers/`, and `apps/`
- [x] Add build/loader verification policies (e.g., enforcing `#![forbid(unsafe_code)]` for bus-master drivers on IOMMU-less boards)

---

## Phase 6: Classic PC Intent-First Desktop & Live Task Status Rail
Deliver a beginner-friendly, 100% keyboard-operable desktop centered on user intents and live background task visibility (see [**DESKTOP_UI.md**](DESKTOP_UI.md)).

- [x] Add zero-heap register-encoded `TaskStatus` IPC wire format in `badger-abi` (`Idle`, `InProgress { done, total }`, `PendingInput`, `Done`, `Error`)
- [x] Build `badger-workspace` (`no_std`, `#![forbid(unsafe_code)]`): Single-Focus default, 1-key 50/50 2-Slot Split, right-side Live Task Status Rail (with auto-compact), and attention-jump navigation
- [x] Build `badger-intent` (`no_std`, `#![forbid(unsafe_code)]`): LLM-free probabilistic intent engine with bilingual (DE/EN) cold-start seeds, typo tolerance, online user learning, confidence-threshold Web Search fallback, and isolated `WebSearchBroker` boundary
- [x] Build interactive keyboard-first VT100 prototype (`apps/desktop-shell`, runnable via `cargo xtask desktop`)
- [x] Persist `UserIntentProfile` inside encrypted `badger-store` user realms & wire declarative `IntentManifest`s into `badger-loader`
- [x] Add graphical Framebuffer Compositor renderer reusing `badger-workspace` and `badger-intent` unchanged

---

## Phase 7: Declarative App UI & Graphical Bring-Up
Let apps describe *what* to show instead of drawing pixels, and bring the compositor up on real (virtual) hardware (see [**DECISIONS.md**](DECISIONS.md)).

- [x] **ADR-001:** Declarative zero-heap UI trees (`UiTree`) rendered by the trusted compositor, with capability-gated `MediaSurface` for video/camera/3D apps (`ui=media` in `IntentManifest`)
- [x] QEMU graphical bring-up: `drivers/virtio-gpu` (dirty-rect scanout) + `drivers/virtio-input` (semantic input events) on `adapter-aarch64`
- [x] **ADR-002:** Content-addressed `PathTree` storage, Git-compatible `ProjectTreePortal`s, ZIP/FAT32/archive projections, and tag-indexed `badger-intent` discovery (`ContentSearchResolver`)

---

## Phase 8: `x86_64` Classic PC Adapter & UEFI Boot Foundation
Extend Badger OS's architecture-independent microkernel to standard `x86_64` Classic PCs, VirtualBox, and QEMU `x86_64`.

- [x] Implement pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap `kernel/adapters/x86_64-hal` (`badger-x86_64`) conforming to `badger-core::Platform` & `badger-core::Iommu`: 4-level paging (`PML4 -> PDPT -> PD -> PT`) with strict `W^X` & 12-bit `PCID`, `IDT` & `X86SyscallAbi`, `Local APIC` / `I/O APIC` & `APIC Timer`, Ring-3 `X86ContextBank`, `Intel VT-d` / `AMD-Vi` IOMMU, `COM1` UART, and `UEFI` handoff + verified `FAT32` ESP image builder (`Fat32EspImage` / `VerifiedEspImage`)
- [x] Add bare-metal `kernel/adapters/x86_64` (`adapter-x86_64`) with ADR-005 mutually exclusive `profile-desktop` / `profile-headless` features, `targets/x86_64-uefi.ld`, `badger-abi::X86_64Gate`, `cargo xtask build-x86_64` & `cargo xtask esp-image`, policy audits, and `adapter-linux-sim` end-to-end verification
- [x] **Live `x86_64` UEFI ACPI Discovery, GOP Graphical Bring-Up & QEMU `q35` / VirtualBox Automation:**
  - Pure `#![no_std]` ACPI `RSDP v2 -> XSDT -> MADT / DMAR / IVRS` discovery (`badger-x86_64::acpi`: `AcpiMemory`, `FkAcpiMemory`, `AcpiTableScanner`, `AcpiBoardTopology`, decorators `BoundedAcpiMemory`, `ChecksumVerifiedAcpi`, `AuditedAcpi`)
  - UEFI GOP linear framebuffer adapter (`badger-x86_64::gop`: `GopFramebuffer`, `FkGopFramebuffer`, `GopSnapshotHash`, decorators `ClippedGopFramebuffer`, `BgrSwizzledFramebuffer`, `CountedGopFramebuffer`) running unmodified `badger-compositor` + `badger-workspace` + `badger-intent` with stride & RGBX/BGRX support
  - UEFI handoff (`badger_uefi_entry`) in `adapter-x86_64` (`profile-desktop` renders via GOP + Compositor; `profile-headless` remains strictly graphics-free per ADR-005), `cargo xtask run-x86_64` / `run-x86_64-headless` (`q35` + OVMF + Intel VT-d) & `cargo xtask vbox-image` (`VirtualBoxVdiImage` VDI 1.1 decorator), and `adapter-linux-sim` end-to-end ACPI + Microkernel + GOP pixel snapshot verification
- [x] **Live `x86_64` UEFI PE32+ Bootloader Binary & QEMU `q35` Smoke-Test Integration:**
  - Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap hardware-blind UEFI bootloader layer (`badger-x86_64::uefi_loader`: `UefiFirmware` / `FkUefiFirmware`, `UefiBootSequence` / `UefiBootLoader`, memory-map normalization, `ExitBootServices` stale-`MapKey` retry, and composable decorators `PreferredResolutionGop`, `ValidatedAcpiHandoff`, `AuditedUefiBoot`)
  - Dedicated `x86_64-unknown-uefi` PE32+ bootloader stub (`boot/uefi-x86_64` -> `EFI/BOOT/BOOTX64.EFI`) isolating UEFI `SystemTable` FFI behind `RawUefiFirmware` and handing off post-`ExitBootServices` `UefiBootInfo` directly into `adapter-x86_64::badger_uefi_entry` (`profile-desktop` GOP vs. `profile-headless` graphics-free per ADR-005), audited in `xtask/src/policy.rs`
  - `cargo xtask build-uefi-stub` / `build-uefi-stub-headless` with decorator-based `FilePreferredPayload` -> `FallbackPeStubPayload` embedding in `UefiEspImageTask` / `VirtualBoxImageTask`, plus `QemuX86BootProbe` / `X86BootTranscript` / `QemuX86SmokeTest` (`cargo xtask smoke-x86_64`) and full-chain end-to-end simulation in `adapter-linux-sim`
