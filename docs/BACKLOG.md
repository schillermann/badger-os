# Badger OS – Long-Term Backlog

This document tracks long-term architectural and platform goals that are **not** yet scheduled for near-term implementation. Active, near-term milestones live exclusively in [**ROADMAP.md**](ROADMAP.md).

---

## Architecture & Platform Targets

### `x86_64` Adapter (`adapter-x86_64`) & VirtualBox / Classic PC Boot
- Implement an `x86_64` hardware adapter (`kernel/adapters/x86_64`) conforming to the `badger-core` `Platform` trait (long mode, IDT/interrupts, APIC/IOAPIC, 4-level paging with `W^X` & PCID/ASID handling, IOMMU / Intel VT-d & AMD-Vi support).
- Add UEFI boot support and bootable disk/ISO image generation (via `cargo xtask`) so Badger OS can boot natively on standard `x86_64` Classic PCs as well as in **VirtualBox** (and QEMU `x86_64`).

### Content-Addressed Storage with Path-Tree Projections ([ADR-002](DECISIONS.md#adr-002-content-addressed-storage-with-path-tree-projections-git-compatible))
- Store all user content content-addressed in `badger-store`; end users find content via intents/tags instead of folders.
- Expose deterministic path-tree projections for projects (Git/GitHub, `cargo`, editors) through scoped portals, plus import/export projections for USB/FAT32 and ZIP.
