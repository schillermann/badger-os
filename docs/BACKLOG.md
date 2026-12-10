# Badger OS – Long-Term Backlog

This document tracks long-term architectural and platform goals that are **not** yet scheduled for near-term implementation. Active, near-term milestones live exclusively in [**ROADMAP.md**](ROADMAP.md).

---

## Architecture & Platform Targets

### Live `x86_64` UEFI PE32+ Bootloader Binary & Interactive VirtualBox / QEMU `q35` Smoke-Test CI
- Completed in Phase 8: ACPI `RSDP v2 -> XSDT -> MADT / DMAR / IVRS` discovery (`badger-x86_64::acpi`), UEFI GOP `Framebuffer` adapter + decorators (`badger-x86_64::gop`), `adapter-x86_64` UEFI handoff (`profile-desktop` GOP + `profile-headless` graphics-free), `cargo xtask run-x86_64` (`q35` + OVMF) & `cargo xtask vbox-image` (`.vdi`), and end-to-end ACPI + Microkernel + GOP pixel-snapshot verification in `adapter-linux-sim`.
- Remaining long-term follow-up: dedicated `x86_64-unknown-uefi` PE32+ stub crate (`EFI/BOOT/BOOTX64.EFI`) invoking `ExitBootServices` on bare-metal UEFI firmware, plus CI runner provisioning with `qemu-system-x86_64` + OVMF for live QEMU `q35` serial smoke tests.
