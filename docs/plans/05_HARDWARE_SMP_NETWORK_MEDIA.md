# Plan 05 – Hardware, SMP, Networking, Media & Platform Maturity

**Goal:** Evolve Badger OS from a single-core QEMU/VirtIO showcase into a true multicore, networked, multimedia-capable operating system running on real Classic PCs and Single-Board Computers with cryptographic software supply-chain integrity.

**Dependencies:** [Plan 01](01_IPC_AND_ABI_REFINEMENT.md) and [Plan 03](03_EL0_ISOLATION_AND_SECURITY.md) (stable EL0 IPC, `WaitSet`, multi-page buffer transfers, and EL0 driver isolation).

**Governing Principles & Rules:** [G1](../PRINCIPLES.md#g1), [G2](../PRINCIPLES.md#g2), [G3](../PRINCIPLES.md#g3), [G4](../PRINCIPLES.md#g4), [G5](../PRINCIPLES.md#g5) — `R2`, `R3`, `R5`, `R7`, `R10`, `R11`, `R12`, `R16`.

---

## 1. True Multicore (SMP) Support — `R2`, `R10`

- [ ] **Eliminate single-core assumptions:** Audit and replace single-core-only helpers (such as `OnceDmaSlot` with `unsafe impl Sync`) with proper synchronization primitives inside hardware adapters.
- [ ] **Secondary-core bring-up:**
  - [ ] Implement PSCI secondary CPU startup on `adapter-aarch64` and APIC INIT/SIPI startup on `adapter-x86_64` (using parsed ACPI `MADT`).
  - [ ] Add per-CPU kernel stacks and per-CPU trap/context state.
- [ ] **IPIs & TLB shootdowns:** Implement cross-core inter-processor interrupts and batched TLB shootdowns for `Move`/`Freeze` page transfers and unmaps (leveraging Plan 01's multi-page transfers and page pools to keep IPI overhead low).
- [ ] **SMP-aware scheduler:** Extend `kernel/core/src/schedule.rs` for multi-core run queues while preserving per-process CPU quotas and deterministic host simulation in `adapter-linux-sim`.

## 2. Isolated EL0 Networking Stack & TLS 1.3 — `R1`, `R2`, `R7`

- [ ] **EL0 network service (`services/network`):** Build a pure `#![no_std]`, `#![forbid(unsafe_code)]` IP/DHCP/DNS/TCP/UDP stack running in an unprivileged EL0 process above `drivers/virtio-net` (and future physical NIC drivers).
- [ ] **Enforce 3-tier `NetCap` end-to-end:**
  - [ ] `Offline` (default): zero network channel granted.
  - [ ] `LAN-Only`: strict private-range routing only (blocks public internet).
  - [ ] `Internet-Only`: strict public routing only (blocks loopback/RFC1918/link-local to neutralize DNS-rebinding).
- [ ] **TLS 1.3 & isolated `WebSearch`:** Integrate a verified `#![no_std]` TLS 1.3 client in an isolated EL0 process and connect `badger-intent`'s confidence-threshold `WebSearch` fallback + Git `Internet-Only` HTTPS/SSH workflows.

## 3. Real Hardware Drivers Beyond QEMU VirtIO — `R2`, `R3`, `R10`

- [ ] **USB xHCI & USB-HID driver (`drivers/usb-xhci`, `drivers/usb-hid`):** Enable real physical keyboards and mice on Classic PCs and Raspberry Pi with strict IOMMU/SMMU or `#![forbid(unsafe_code)]` `badger-dma` confinement (`R3`).
- [ ] **Real storage drivers (`drivers/nvme` / `drivers/ahci`):** Implement `BlockDevice` drivers for physical PC SSDs alongside Raspberry Pi SD/DMA.
- [ ] **Real ACPI Power, RTC & Battery telemetry:** Connect real hardware RTC, ACPI shutdown/reboot (`FADT`/`PM1`), and battery/AC status providers to the `TelemetrySource` traits introduced in Plan 02.
- [ ] **Physical NIC bring-up:** Add Ethernet driver(s) for target Classic PC / Raspberry Pi hardware (with Wi-Fi scoped as an isolated EL0 driver + brokered credential prompt).

## 4. Cryptographic App Signatures & Atomic A/B OS Updates — `R1`, `R12`

- [ ] **Ed25519 bundle attestation (`services/loader`):** Extend `badger-loader` beyond SHA-256 digest checks to verify Ed25519 cryptographic signatures against pinned device-owner / trusted-publisher keys before granting capabilities.
- [ ] **Atomic A/B OS updates with rollback (`badger-store`):** Implement end-to-end OS image staging into a `pending` system root, boot-time health confirmation (`confirmed`), and automatic fallback to the last confirmed root on boot/graphics failure (`ADR-005`).

## 5. Production Graphics, Unicode Fonts, Audio & Live CI — `R3`, `R11`, `R16`

- [ ] **Full Unicode vector / anti-aliased font rasterizer:** Upgrade `badger-compositor` from the 5×9 Latin-1 bitmap font to clean anti-aliased vector glyph rendering (cached in `Frozen` glyph atlas pages) for high-DPI displays.
- [ ] **Capability-gated Audio subsystem:** Implement isolated EL0 audio drivers (`virtio-sound` / Intel HDA / Raspberry Pi I2S) with zero network/storage capabilities routed strictly through `badger-privacy::MediaBroker` (zero-copy `PageCap` audio buffers, non-spoofable mic-active indicator, instant `RevocationEpoch` mute cut-off).
- [ ] **Live `x86_64` UEFI & multi-arch CI:** Provision CI runners with `x86_64-unknown-uefi`, `qemu-system-x86_64`, and OVMF to run `cargo xtask build-uefi-stub && cargo xtask smoke-x86_64` on every PR, plus bare-metal Classic PC / VirtualBox hardware verification checklists.

---

## Definition of Done

- [ ] SMP boots and schedules EL0 tasks across multiple cores on QEMU (`aarch64` and `x86_64`) with deterministic `adapter-linux-sim` multi-core tests.
- [ ] An isolated EL0 app performs an HTTPS/TLS 1.3 request strictly under `Internet-Only` `NetCap` while private LAN addresses are provably blocked.
- [ ] Signed app bundles verify via Ed25519, and a simulated failed OS update rolls back automatically to the last `confirmed` A/B root.
- [ ] `cargo xtask policy`, `cargo test`, `cargo clippy --workspace --all-targets -- -D warnings`, and multi-arch QEMU smoke probes pass in CI.
