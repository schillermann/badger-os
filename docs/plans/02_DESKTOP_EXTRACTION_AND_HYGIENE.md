# Plan 02 – Desktop Extraction & Runtime Hygiene

**Goal:** Extract the ~4,500-line desktop orchestration out of `kernel/adapters/aarch64/src/desktop.rs` into a hardware-blind `#![no_std]`, `#![forbid(unsafe_code)]` crate (`services/desktop`), break up deep generic decorator towers (`R15`), unify input routing, replace demo stubs with real platform clocks/inputs, and eliminate remaining `CapsLock` legacy code.

**Dependencies:** Can start in parallel with the design phase of [Plan 01](01_IPC_AND_ABI_REFINEMENT.md); completing this plan unlocks fast host testing and identical desktop execution on `aarch64`, `x86_64` (UEFI GOP), `riscv64`, and `adapter-linux-sim`.

**Governing Principles & Rules:** [G3](../PRINCIPLES.md#g3), [G4](../PRINCIPLES.md#g4), [G5](../PRINCIPLES.md#g5) — `R10`, `R13`, `R14`, `R15`, `R16`.

---

## 1. Extract Hardware-Blind `services/desktop` Crate — `R10`, `R16`

- [x] **Create `services/desktop` (`badger-desktop`):** Pure `#![no_std]`, `#![forbid(unsafe_code)]` library crate registered in workspace `Cargo.toml` and `xtask/src/policy.rs`.
- [x] **Move architecture-independent desktop components out of `kernel/adapters/aarch64/src/desktop.rs`:**
  - [x] `DesktopSession`, `DesktopFocus`, `GatedDesktop`, `HostedApps`, `AutoSaveHost`, `SaveChromeHost`, `IntentSurface`, `ContentLibrary`, and desktop host tests.
  - [x] Define narrow, dyn-compatible boundary contracts (`DesktopArchive`, `Framebuffer`, `MachinePower`, `SessionAuthority`) so hardware adapters remain thin wiring layers.
- [x] **Wire identical `services/desktop` across targets:**
  - [x] `kernel/adapters/aarch64` (`profile-desktop`) becomes a thin composition root over VirtIO-GPU/Input/Blk + GIC.
  - [x] `kernel/adapters/x86_64` (`profile-desktop`) reuses the exact same `services/desktop` over UEFI GOP / Limine + PS/2 + CMOS RTC + ACPI power.
  - [x] `services/desktop` & `kernel/adapters/linux-sim` run full desktop end-to-end flows (Intent typing, auto-save, split focus, language/keyboard switching, power modal, logout, cold reboot) in `< 0.2 s` host unit tests.

## 2. Eliminate Generic Decorator Towers — `R15`, `AGENTS.md`

- [x] **Audit & flatten `GatedDesktop<...>` and storage/archive chains:**
  - [x] Replace deeply nested generic types with named domain envelopes (`DesktopVersionStore`, `DesktopContentIndex`, `DesktopNoteArchive`, `ChromedNoteHost`, `DesktopAuthority`) and `&mut dyn Trait` (`DesktopArchive`, `ObjectStore`, `Framebuffer`) across subsystem boundaries.
- [ ] **Lighten hot stack boundaries:** Convert large by-value return paths (`UiTree`, `ContentCatalog`, `VersionRegistry`) across subsystem calls to caller-supplied `&mut` output buffers or 4 KiB `PageBuffer`s to eliminate EL1 debug stack pressure.
- [ ] **Verify object-safety:** Ensure all subsystem boundary traits (`ObjectStore`, `VersionedObjects`, `AppHost`, `InputSource`, `MonotonicClock`) stay dyn-compatible (`<= 5` methods).

## 3. Unify Input Pipeline & Treat `Settings` as a Regular App — `G4`, `G5`

- [x] **Promote `Settings` to a regular `AppHost` app:** Removed special-case `SettingsControls` / `StepSettings` / `ToggleSelectedSetting` hooks from `badger-compositor` and `DesktopSession` so `Settings` handles keyboard & action input directly inside `LocalAppHost` identically to `badger-text` and `badger-calc`.
- [x] **Flatten desktop control chains:** Replaced nested generic control decorator chaining in `DesktopSession::apply` with a flat `ControlsChain`.

## 4. Runtime, Hardware & Self-Test Hygiene — `R10`, `R16`, `G5`

- [x] **Isolate boot verification from the live session:** Run AArch64 boot dirty-rect & intent verification on a dedicated RAM-backed verification session so users boot into a clean initial live session.
- [ ] **Replace synthetic clock ticking (`elapsed_ms += 10`):** Wire the real hardware `MonotonicClock` / `TimeSource` (ARM Generic Timer on `aarch64`, APIC/TSC timer on `x86_64`, `FakeClock` in `linux-sim`) directly into `SharedClock` so `AutoSaveHost` 3-second timeouts and rail-peek timers are polling-rate independent.
- [ ] **Support multiple `virtio-input` devices simultaneously:** Enumerate all `VirtioDeviceKind::Input` slots on the FDT bus and compose them via a combined `InputSource` decorator (supporting keyboard + mouse/tablet concurrently).
- [ ] **Remove all remaining `CapsLock` & old `Alt+A/D` legacy artifacts:**
  - [ ] Clean up `docs/DESKTOP_UI.md`, `services/compositor/src/ui.rs`, and `adapter-aarch64` (`[GFX]` logs, unused `DesktopCommand` arms).
  - [ ] Replace remaining hardcoded demo telemetry stubs (clock `"10:00"`, date `"WED 09 DEC"`, battery/network status) with explicit `TelemetrySource` traits (with honest unavailable/stub indicators where hardware drivers are not yet present).

---

## Definition of Done

- [ ] `kernel/adapters/aarch64/src/desktop.rs` reduced from ~4,500 lines to a thin board adapter/composition root.
- [ ] `cargo xtask policy` passes (including `services/desktop` audited as `#![no_std]` + `#![forbid(unsafe_code)]`).
- [ ] `cargo test` passes with new sub-second `services/desktop` end-to-end host tests in `adapter-linux-sim`.
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes cleanly.
- [ ] `cargo xtask run-gui` boots cleanly into an unpolluted live session with real timer-driven `AutoSaveHost`.
