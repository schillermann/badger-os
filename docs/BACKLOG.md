# Badger OS – Long-Term Backlog

This document tracks long-term architectural and platform goals that are **not** yet scheduled for near-term implementation. Active, near-term milestones live exclusively in [**ROADMAP.md**](ROADMAP.md).

---

## Architecture & Platform Targets

### Live `x86_64` UEFI PE32+ Bootloader Binary & Interactive VirtualBox / QEMU `q35` Smoke-Test CI
- Completed in Phase 8:
  - ACPI `RSDP v2 -> XSDT -> MADT / DMAR / IVRS` discovery (`badger-x86_64::acpi`), UEFI GOP `Framebuffer` adapter + decorators (`badger-x86_64::gop`), `adapter-x86_64` UEFI handoff (`profile-desktop` GOP + `profile-headless` graphics-free), `cargo xtask run-x86_64` (`q35` + OVMF) & `cargo xtask vbox-image` (`.vdi`).
  - Hardware-blind UEFI bootloader layer (`badger-x86_64::uefi_loader`: `UefiFirmware` / `FakeUefiFirmware`, `PreferredResolutionGop`, `ValidatedAcpiHandoff`, `AuditedUefiBoot`, `UefiBootStage` with `ExitBootServices` retry), dedicated `x86_64-unknown-uefi` PE32+ stub (`boot/uefi-x86_64` -> `bootx64.efi`), `cargo xtask build-uefi-stub` & `smoke-x86_64` (`QemuX86BootProbe` / `X86BootTranscript`), and full UEFI-to-GOP pixel-snapshot verification in `adapter-linux-sim`.
- Remaining long-term follow-up: CI runner provisioning with `x86_64-unknown-uefi` target + `qemu-system-x86_64` + OVMF firmware package for live CI execution of `cargo xtask build-uefi-stub && cargo xtask smoke-x86_64`, and bare-metal Classic PC / VirtualBox interactive testing on physical hardware.

### EL0 User-Space Migration of `virtio-gpu` & `virtio-input` (`MmioCap` / `DmaCap` / `IrqCap`)
- Move `virtio-gpu` and `virtio-input` out of the `adapter-aarch64` kernel bring-up path (`VerifiedDesktop`) into isolated `EL0` driver processes spawned by `init`, matching `drivers/pl011`.
- Deliver VirtIO-Input interrupts exclusively through `badger-core`'s `IrqLines` + `IrqCap` (avoiding premature kernel-side `GICD` bypasses while the 100 Hz timer tick is active).
- Pair with damage-region clipping in `badger-compositor` for high-resolution displays (`1920x1080` UEFI GOP / Raspberry Pi HDMI).

### Orderly 2-Phase App Shutdown on Session End (`Log Out` / `Restart` / `Shut Down`)
- Surface active `TaskStatus::InProgress` and `TaskStatus::PendingInput` workspace tasks directly inside the Trusted-Path Power modal before confirmation, eliminating app-owned veto popups that can spoof or indefinitely block session teardown.
- **Phase 1 (Cooperative Flush):** Send a typed `LifecycleEvent::SessionClosing` IPC notification with a strict, bounded deadline so well-behaved apps atomically flush pending drafts into their `badger-store` `data/` container and exit cleanly.
- **Phase 2 (Deterministic Revocation):** Once all apps confirm or the deadline expires, deterministically revoke remaining `CapTable` handles, terminate any stalled tasks, zeroize decrypted realm keys in RAM, and transition cleanly to the Trusted-Path `RealmGate` (or `MachinePower` transition).
- Optional future **Lock** state (pausing display and input exclusively via the Trusted Compositor while keeping active tasks running) strictly separated from residue-free `Log Out` (per ADR-004).

---

## Technical Debt

### Inline Rich Formatting & Diagnostic Underlines (`badger-compositor`, `badger-text`)
- Completed: `UiTree` v2 shared 2.5 KiB UTF-8 `TextPool` inside the 4 KiB `FrozenUiPage` (`MAX_UI_TEXT_BYTES = 256`), `SoftWrap` + `SoftWrappedLayout` decorator, compositor-native `UiNode::EditableLine` (zero-shift caret, Navigate block cursor, selection highlight), and data-centric `UiNode::HeaderMeta`.
- Remaining follow-up: optional inline emphasis spans (bold/italic) and per-token diagnostic underlines directly on wrapped `EditableLine` slices while preserving ADR-001's zero-heap 4 KiB page invariant.

### Remove `CapsLock` References from Navigation Mode (`docs/DESKTOP_UI.md`, `badger-compositor`)
- `CapsLock` should not exist as a system key in Badger OS. Existing references in `docs/DESKTOP_UI.md` and `services/compositor/src/ui.rs` need to be cleaned up and replaced with an explicit, non-`CapsLock` mode-toggle convention.

### Code Mode & Live Diagnostics in Graphical Desktop (`badger-text`, `adapter-aarch64`, `badger-intent`)
- `LocalAppHost` in `kernel/adapters/aarch64/src/desktop.rs` currently spawns `TaskKind::Note` strictly as `DocumentKind::Prose` with `NullDiagnostics`.
- Follow-up: expose a dedicated code-editing intent / mode switch wiring `DocumentKind::Code`, `CodeLens` (indentation-based semantic zoom), and `BracketDiagnostics` (or an isolated IPC `DiagnosticSource`) live in `run-gui`.

### IRQ-Driven & Ring-3 / EL0 Isolation for `badger-ahci` (`drivers/ahci`, `adapter-x86_64`, `services/storage`)
- `AhciPort` currently runs synchronously in kernel Ring 0 using bounded polling (`GHC.IE = 0`, `PxIE = 0`). This is fine for the single-task USB installer (`updater.rs`), but consumes CPU/battery and blocks the desktop loop during slow HDD seeks/flushes on Partition 4 (`badger-store`).
- Follow-up (deferred until the general `x86_64` Ring-3 service bootstrap): wire AHCI IOAPIC/MSI interrupts (`GHC.IE = 1`, `PxIE` enabled), migrate `badger-ahci` into an isolated EL0/Ring-3 driver service holding only `MmioCap(BAR5)` + `IrqCap` + `DmaCap`, and connect `badger-store` via typed `ChannelCap` zero-copy page transfers (`R2`, `R3`, `R6`, `R15`).

### Unify or Profile-Split `badger-privacy::settings` and `badger-desktop::settings` (`R13`, `G4`, `G5`)
- Two independent settings models currently coexist:
  - `services/privacy/src/settings.rs` (`SettingsVault`, `FrozenSettingsSnapshot`, `Theme`) — used by the headless shell (`apps/shell`) and privacy tests, currently mixing device-agnostic settings (`Locale`, `TimeFormat`) with GUI fields (`Theme`, `FontScalePercent`, `ReducedMotion`) and not wired to the live desktop.
  - `services/desktop/src/settings.rs` (`SettingsState`, `SettingsRecord`, `RealmSettingsStore`, `DevicePrefsStore`) — used by the live graphical desktop with encrypted per-user persistence (`USER_SETTINGS_ROOT`) and `badger_compositor::ThemeMode` (`Light`, `Dark`, `HighContrast`, `Commodore64`).
- Follow-up (once isolated EL0 apps actively consume read-only `FrozenSettingsSnapshot`s): keep `profile-headless` (e.g., Raspberry Pi Zero / servers) strictly decoupled from compositor/desktop crates (`R13`), preserve full per-user UI customization inside each user's encrypted realm while denying apps direct write access, and eliminate the duplicated `Theme` / `ThemeMode` and settings models by either scoping `badger-privacy::settings` strictly to profile-agnostic system preferences or bridging desktop preferences into a single canonical snapshot contract.
