# Plan 03 – EL0 Isolation & Security Activation

**Goal:** Turn Badger OS's existing, tested security mechanisms into the live default runtime path—moving apps and VirtIO drivers out of privileged EL1 into isolated EL0 processes, activating encrypted user realms and `RealmGate`, introducing real hardware entropy and a memory-hard KDF, and wiring dynamic `ChannelCap` delegation and orderly 2-phase shutdown end-to-end.

**Dependencies:** [Plan 01](01_IPC_AND_ABI_REFINEMENT.md) (`WaitSet`, dynamic `ChannelCap` delegation, multi-page transfers, `AdminChannelCap`) and [Plan 02](02_DESKTOP_EXTRACTION_AND_HYGIENE.md) (`services/desktop` extracted with clean `AppHost` / storage / display boundaries).

**Governing Principles & Rules:** [G1](../PRINCIPLES.md#g1), [G2](../PRINCIPLES.md#g2), [G3](../PRINCIPLES.md#g3), [G4](../PRINCIPLES.md#g4), [G5](../PRINCIPLES.md#g5) — `R1`, `R2`, `R3`, `R4`, `R7`, `R8`, `R9`, `R11`.

---

## 1. Migrate Desktop Apps from EL1 (`LocalAppHost`) to EL0 (`El0AppHost`) — `R2`, `R11`

- [ ] **Implement `El0AppHost`:** Launch `badger-text`, `badger-calc`, and `Settings` as unprivileged EL0 processes loaded by `badger-loader` from immutable `bundle/` `Frozen` pages.
- [ ] **Wire `UiTree` & input over IPC (`R5`, `R6`, `R11`):**
  - [ ] Apps receive semantic input events over their dedicated `ChannelCap` and publish declarative `UiTree` snapshots via 4 KiB `FrozenUiPage` transfers (`CapTransfer::Freeze`).
  - [ ] Desktop compositor multiplexes all active app channels, input, and timers via `WaitSet` (`Plan 01`).
- [ ] **Crash isolation & calm recovery:** Verify that a deliberate panic inside `badger-text` or `badger-calc` terminates only that EL0 domain while the trusted compositor displays a calm recovery card (*"App restarted — latest Auto-Save ready"*) with zero impact on the kernel or other tasks.
- [ ] **Retire EL1 `LocalAppHost` from production boot profiles:** Permanently eliminate the 256 KiB EL1 boot-stack bottleneck (`OPEN_POINTS_CHECKLIST.md` Section E).

## 2. Quota-Bounded Dynamic Memory in EL0 — `R8`

- [ ] **Enforce the clean Zero-Heap boundary:** Keep `badger-core`, `badger-abi`, and drivers 100% zero-heap, while providing a small, deterministic, quota-bounded EL0 page/arena allocator (`RamQuota`-backed `PageCap`s) for user-space applications and large storage services.
- [ ] **Verify quota containment:** Add host and EL0 tests confirming that a runaway app hitting its `RamQuota` receives a clean allocation failure / crash without affecting sibling apps or kernel stability.

## 3. Migrate `virtio-gpu` & `virtio-input` to Isolated EL0 Drivers — `R2`, `R3`

- [ ] **EL0 `virtio-input` driver process:** Spawn via `init` with only its device `MmioCap`, `IrqCap`, and an output `ChannelCap` to the trusted compositor (zero storage or network capabilities); deliver interrupts strictly via `IrqLines` + `IrqCap` + `WaitSet`.
- [ ] **EL0 `virtio-gpu` driver process:** Spawn via `init` with strictly scoped `MmioCap`, `IrqCap`, `DmaCap`, and framebuffer scanout `ChannelCap` from the compositor.
- [ ] **Damage-region clipping:** Pass dirty-rect regions from `badger-compositor` to the EL0 GPU driver so high-resolution displays (`1920×1080` UEFI GOP / HDMI) flush only changed tiles.
- [ ] **DMA crash quarantine test:** Verify that crashing the EL0 GPU/input driver triggers kernel DMA quarantine without corrupting foreign memory.

## 4. Activate Encrypted User Realms & Trusted-Path `RealmGate` — `R1`, `R12`

- [ ] **Enable `RealmStorage` in the live desktop:** Replace unencrypted direct `LogStore` writes (`NOTE_VERSION_ROOT` / `NOTE_CATALOG_ROOT`) with `RealmStorage` (`ChaCha20-Poly1305` per-user AEAD encryption + crypto-shredding on logout/delete) as a composable `ObjectStore` / `VersionedObjects` layer.
- [ ] **Remove demo auto-login (`mario` / `password`):** Boot `profile-desktop` directly into the trusted-path `RealmGate` login screen (with optional explicit dev/test feature flag strictly excluded from normal builds).
- [ ] **Persist realm accounts, `SettingsState`, and `UserIntentProfile`:** Store user credentials/metadata, preferences, and intent learning profiles encrypted inside the unlocked user realm so they survive reboots cleanly.

## 5. End-to-End Dynamic `ChannelCap` Portals & Revocation — `R1`, `R7`
*(Applying Plan 01's delegation mechanism to real desktop workflows)*

- [ ] **Scoped app `data/` container channels:** Storage service mints a container-scoped `ChannelCap` per launched EL0 app (zero upward traversal, zero cross-app visibility).
- [ ] **Single-file Portal grant:** Trusted File Picker Portal mints and transfers a single-object `ChannelCap` (read-only or read-write) to an app at runtime and revokes it deterministically on close.
- [ ] **Revocable Media/Sensor session channels:** Wire `badger-privacy::MediaBroker` to mint ephemeral session `ChannelCap`s with non-spoofable compositor capture indicators and immediate `RevocationEpoch` cut-off on mute or window close.

## 6. Real Hardware Entropy, CSPRNG & Memory-Hard KDF — `R1`, `R3`

- [ ] **Hardware entropy ingestion:** Add entropy drivers/adapters for `virtio-rng`, AArch64 `RNDR`, and x86_64 `RDRAND`/`RDSEED` behind a clean `EntropySource` trait (with fail-closed behavior if entropy is unavailable in production profiles).
- [ ] **Kernel & service CSPRNG:** Replace constant/deterministic seeds in `ProvisionedAuthority` (`0xBADC_0FFE_E000_0000`) and `SlidingAslrBias` (ASLR) with CSPRNG output for ASLR, AEAD nonces, salts, and session tokens.
- [ ] **Memory-hard passphrase KDF:** Upgrade `RealmKey::derive_from_passphrase` from iterated SHA-256 to Argon2id (or scrypt) with configurable memory/time parameters appropriate for both SBCs and Classic PCs.

## 7. Orderly 2-Phase Shutdown & Separate Lock State — `R9`, `ADR-004`

- [ ] **Trusted-Path Power Modal integration:** Display active `TaskStatus::InProgress` and `TaskStatus::PendingInput` tasks inside the trusted power modal before confirmation (no app-owned veto popups).
- [ ] **Phase 1 (Cooperative flush):** Broadcast `LifecycleEvent::SessionClosing` over each app's `AdminChannelCap` with a strict bounded deadline so apps atomically flush drafts to `badger-store`.
- [ ] **Phase 2 (Deterministic teardown):** After acknowledgments or deadline expiry, revoke all session `CapTable` handles, terminate stalled tasks, zeroize decrypted realm keys in RAM, and transition cleanly to `RealmGate` or `MachinePower`.
- [ ] **Dedicated `Lock` state:** Implement compositor-only display/input pause (`Lock`) strictly separated from residue-free `Log Out`.

---

## Definition of Done

- [ ] No untrusted app or VirtIO driver runs in EL1 in `profile-desktop`.
- [ ] Live boot authenticates through `RealmGate`, encrypts all realm writes with `ChaCha20-Poly1305` + memory-hard KDF, and zeroes realm keys on logout.
- [ ] `cargo xtask policy`, `cargo test`, `cargo clippy --workspace --all-targets -- -D warnings`, and QEMU `run-gui` / `smoke-x86_64` verification pass cleanly.
