# Plan 02 – Desktop Extraction & Runtime Hygiene

**Goal:** Extract the ~4,500-line desktop orchestration out of `kernel/adapters/aarch64/src/desktop.rs` into a hardware-blind `#![no_std]`, `#![forbid(unsafe_code)]` crate (`services/desktop`), break up deep generic decorator towers (`R15`), unify input routing, replace demo stubs with real platform clocks/inputs, and eliminate remaining `CapsLock` legacy code.

**Dependencies:** Can start in parallel with the design phase of [Plan 01](01_IPC_AND_ABI_REFINEMENT.md); completing this plan unlocks fast host testing and identical desktop execution on `aarch64`, `x86_64` (UEFI GOP), `riscv64`, and `adapter-linux-sim`.

**Governing Principles & Rules:** [G3](../PRINCIPLES.md#g3), [G4](../PRINCIPLES.md#g4), [G5](../PRINCIPLES.md#g5) — `R10`, `R13`, `R14`, `R15`, `R16`.

---

## 1. Extract Hardware-Blind `services/desktop` Crate — `R10`, `R16`

- [ ] **Create `services/desktop` (`badger-desktop`):** Pure `#![no_std]`, `#![forbid(unsafe_code)]` library crate registered in workspace `Cargo.toml` and `xtask/src/policy.rs`.
- [ ] **Move architecture-independent desktop components out of `kernel/adapters/aarch64/src/desktop.rs`:**
  - [ ] `DesktopSession`, `DesktopFocus`, `GatedDesktop`, `HostedApps`, `AutoSaveHost`, `SaveChromeHost`, `IntentSurface`, and desktop self-tests.
  - [ ] Define narrow, dyn-compatible boundary traits (`DesktopDisplay`, `DesktopInput`, `DesktopClock`, `DesktopStorage`, `AppHost`) so hardware adapters remain thin wiring layers.
- [ ] **Wire identical `services/desktop` across targets:**
  - [ ] `kernel/adapters/aarch64` (`profile-desktop`) becomes a thin composition root over VirtIO-GPU/Input/Blk + ARM Generic Timer.
  - [ ] `kernel/adapters/x86_64` (`profile-desktop`) reuses the exact same `services/desktop` over UEFI GOP.
  - [ ] `kernel/adapters/linux-sim` runs full desktop end-to-end flows (auto-save, time-travel, split focus, language switching, power modal, logout) in `< 0.2 s` host unit tests.

## 2. Eliminate Generic Decorator Towers — `R15`, `AGENTS.md`

- [ ] **Audit & flatten `GatedDesktop<...>` and storage/archive chains:**
  - [ ] Replace deeply nested generic types (such as `AuditedNoteArchive<MaxBytesNoteArchive<VersionedNoteArchive<RetainedObjects<DeduplicatedObjects<StoreVersionedObjects<...>>>>>>`) with:
    1. Named domain **envelopes** for cohesive 2–3-layer stacks, and
    2. `&mut dyn Trait` (100% `#![no_std]`, zero-heap) across subsystem boundaries.
- [ ] **Lighten hot stack boundaries:** Convert large by-value return paths (`UiTree`, `ContentCatalog`, `VersionRegistry`) across subsystem calls to caller-supplied `&mut` output buffers or 4 KiB `PageBuffer`s to eliminate EL1 debug stack pressure.
- [ ] **Verify object-safety:** Ensure all subsystem boundary traits (`ObjectStore`, `VersionedObjects`, `AppHost`, `InputSource`, `MonotonicClock`) stay dyn-compatible (`<= 5` methods).

## 3. Unify Input Pipeline & Treat `Settings` as a Regular App — `G4`, `G5`

- [ ] **Merge dual-track input routing:** Replace the split between imperative `handle_app_input` (before `DesktopControls`) and `SettingsControls` (after `DesktopControls`) with a single explicit decorator routing chain:
  `Modal` → `Global Alt-Shortcuts` → `Active Region`.
- [ ] **Promote `Settings` to a regular `AppHost` app:** Remove special-case `SettingsControls` routing hooks from the desktop loop so `Settings` behaves identically to `badger-text` and `badger-calc`.

## 4. Runtime, Hardware & Self-Test Hygiene — `R10`, `R16`, `G5`

- [ ] **Isolate `NavSelfTest` from the live session:** Run `NavSelfTest` on a dedicated verification session (matching `PowerSelfTest`) so users boot into a clean initial session instead of leftover split/rail self-test state.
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
