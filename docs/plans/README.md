# Badger OS – Implementation Plans

Actionable, dependency-ordered execution plans consolidating all open architectural, security, usability, and platform milestones. Every plan aligns with [**PRINCIPLES.md**](../PRINCIPLES.md) (`G1`–`G5`, `R1`–`R16`), [**DECISIONS.md**](../DECISIONS.md), and [**AGENTS.md**](../../AGENTS.md).

## Execution Order

| Order | Plan | Primary Rules | Purpose |
| :--- | :--- | :--- | :--- |
| **01** | [**IPC & ABI Refinement**](01_IPC_AND_ABI_REFINEMENT.md) | `R5`, `R6`, `R7`, `R9`, `R14`, `R16` | Complete the IPC foundation (`WaitSet` + `Badge`, dynamic `ChannelCap` delegation/revocation, multi-page buffer transfers, lean typed wire convention, `AdminChannelCap` introspection & proxy interposition) *before* migrating services to EL0. |
| **02** | [**Desktop Extraction & Hygiene**](02_DESKTOP_EXTRACTION_AND_HYGIENE.md) | `R10`, `R13`, `R15`, `R16` | Extract the ~4,500-line AArch64 desktop host into hardware-blind `services/desktop`, eliminate generic decorator towers, unify input routing, wire real clocks & multi-input, and strip remaining `CapsLock` legacy code. |
| **03** | [**EL0 Isolation & Security Activation**](03_EL0_ISOLATION_AND_SECURITY.md) | `R1`, `R2`, `R3`, `R7`, `R8`, `R9` | Activate existing security islands in the live boot path: `El0AppHost`, EL0 `virtio-gpu`/`virtio-input`, quota-bounded EL0 memory, encrypted `RealmStorage` + `RealmGate`, hardware entropy/CSPRNG/memory-hard KDF, dynamic `ChannelCap` portals, and orderly 2-phase shutdown. |
| **04** | [**Storage Scale & Daily-Driver Apps**](04_STORAGE_SCALE_AND_APPS.md) | `R8`, `R11`, `R12`, `R14` | Remove fixed toy limits with paginated `badger-store` indexes, make `badger-text` daily-driver ready (large docs, smooth scrolling, Code Mode + diagnostics, inline formatting), add OS-wide History/Diff time-travel, persist realm settings/profiles, and finish open i18n items. |
| **05** | [**Hardware, SMP, Network & Media**](05_HARDWARE_SMP_NETWORK_MEDIA.md) | `R2`, `R3`, `R10`, `R11`, `R16` | True multicore SMP, isolated EL0 TCP/IP + TLS 1.3 stack under 3-tier `NetCap`, real hardware drivers beyond QEMU VirtIO (USB-HID/xHCI, NVMe/AHCI, real ACPI/RTC/power), Ed25519 app signatures & A/B OS updates, vector Unicode fonts, capability-gated audio, and live `x86_64` UEFI CI. |

## Optional / Independent Hardware Port Plans

| Plan | Primary Rules | Purpose |
| :--- | :--- | :--- |
| [**Asus Eee PC 1015PX (`x86_64`, Legacy BIOS) Bare-Metal Bring-Up**](EEEPC_1015PX_X86_64_PLAN.md) | `G3`, `G5`, `R3`, `R10`, `R13`, `R16` | Hardware-verified 64-bit `x86_64` bare-metal bring-up (without Linux) for the Atom N570 Eee PC 1015PX via a thin Limine boot shim (`boot/limine-x86_64`), reusing `adapter-x86_64`, ACPI v2 + APIC, `drivers/ps2`, and `drivers/ahci` with zero 32-bit legacy baggage. |
| [**I²C-HID Touchscreen Support (`x86_64` / Surface Pro 3)**](I2C_HID_TOUCHSCREEN_PLAN.md) | `G2`, `G3`, `G4`, `G5`, `R3`, `R8`, `R10`, `R14`, `R15`, `R16` | Lean, zero-heap, `#![forbid(unsafe_code)]` Synopsys DesignWare I²C + HID-over-I²C 1.0 polling driver (`drivers/i2c-hid`) enabling single-finger tap and cursor tracking on `PNP0C50` / Surface Pro 3 `NTRG0001` touchscreens without an AML interpreter or GPIO IRQ router. |
| [**Raspberry Pi Zero Rev 1.3 (`BCM2835` ARMv6) PlayStation Console Desktop & HDMI**](RPI_ZERO_CONSOLE_DESKTOP_PLAN.md) | `G3`, `G4`, `R3`, `R8`, `R10`, `R13`, `R14`, `R15`, `R16` | PlayStation-style black-background console desktop (`services/console`) with procedural covers, 3 live gameplay screenshots per tile, VideoCore HDMI framebuffer (`drivers/rpi`), bare-metal ARMv6 adapter (`kernel/adapters/rpi-zero`), and DWC2 USB-OTG gamepad host driver (`drivers/usb-dwc2`). |

## How to Use These Plans

1. Work **top-down by dependency order** (`01` → `05`) unless a task is explicitly independent.
2. Check off items (`- [x]`) only after their verification criteria pass (`cargo xtask policy`, `cargo test`, `cargo clippy`, and target-specific `adapter-linux-sim` / QEMU checks).
3. Follow [**AGENTS.md**](../../AGENTS.md) on every change—especially `R15` (avoiding generic decorator towers via named envelopes, `&mut dyn Trait`, or EL0 IPC).
