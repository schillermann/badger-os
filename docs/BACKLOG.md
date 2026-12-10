# Badger OS – Long-Term Backlog

This document tracks long-term architectural and platform goals that are **not** yet scheduled for near-term implementation. Active, near-term milestones live exclusively in [**ROADMAP.md**](ROADMAP.md).

---

## Architecture & Platform Targets

### Live `x86_64` UEFI Firmware & VirtualBox / QEMU `q35` Graphical Bring-Up
- Add `x86_64-unknown-uefi` bootloader stub (`EFI/BOOT/BOOTX64.EFI`) wiring live UEFI GOP framebuffer + ACPI MADT/DMAR/IVRS tables into `adapter-x86_64` (`badger-x86_64::UefiBootInfo`).
- Add automated `qemu-system-x86_64` (OVMF) and VirtualBox `.vdi`/`.iso` smoke-test targets in `cargo xtask`.
