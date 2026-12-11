# Badger OS – Long-Term Backlog

This document tracks long-term architectural and platform goals that are **not** yet scheduled for near-term implementation. Active, near-term milestones live exclusively in [**ROADMAP.md**](ROADMAP.md).

---

## Architecture & Platform Targets

### Live `x86_64` UEFI PE32+ Bootloader Binary & Interactive VirtualBox / QEMU `q35` Smoke-Test CI
- Completed in Phase 8:
  - ACPI `RSDP v2 -> XSDT -> MADT / DMAR / IVRS` discovery (`badger-x86_64::acpi`), UEFI GOP `Framebuffer` adapter + decorators (`badger-x86_64::gop`), `adapter-x86_64` UEFI handoff (`profile-desktop` GOP + `profile-headless` graphics-free), `cargo xtask run-x86_64` (`q35` + OVMF) & `cargo xtask vbox-image` (`.vdi`).
  - Hardware-blind UEFI bootloader layer (`badger-x86_64::uefi_loader`: `UefiFirmware` / `FkUefiFirmware`, `PreferredResolutionGop`, `ValidatedAcpiHandoff`, `AuditedUefiBoot`, `UefiBootLoader` with `ExitBootServices` retry), dedicated `x86_64-unknown-uefi` PE32+ stub (`boot/uefi-x86_64` -> `bootx64.efi`), `cargo xtask build-uefi-stub` & `smoke-x86_64` (`QemuX86BootProbe` / `X86BootTranscript`), and full UEFI-to-GOP pixel-snapshot verification in `adapter-linux-sim`.
- Remaining long-term follow-up: CI runner provisioning with `x86_64-unknown-uefi` target + `qemu-system-x86_64` + OVMF firmware package for live CI execution of `cargo xtask build-uefi-stub && cargo xtask smoke-x86_64`, and bare-metal Classic PC / VirtualBox interactive testing on physical hardware.

### EL0 User-Space Migration of `virtio-gpu` & `virtio-input` (`MmioCap` / `DmaCap` / `IrqCap`)
- Move `virtio-gpu` and `virtio-input` out of the `adapter-aarch64` kernel bring-up path (`VerifiedDesktop`) into isolated `EL0` driver processes spawned by `init`, matching `drivers/pl011`.
- Deliver VirtIO-Input interrupts exclusively through `badger-core`'s `IrqRouter` + `IrqCap` (avoiding premature kernel-side `GICD` bypasses while the 100 Hz timer tick is active).
- Pair with damage-region clipping in `badger-compositor` for high-resolution displays (`1920x1080` UEFI GOP / Raspberry Pi HDMI).
