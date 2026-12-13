# Badger OS – Desktop Prototype Continuation Notes

Quick-resume guide to pick up work on the **Classic PC Intent-First Desktop** from the exact current state.

> [!IMPORTANT]
> **Resume here (last session: 2026-12-10):** Phase 6, **ADR-001**, **Phase 7 QEMU Graphical Bring-Up**, **ADR-002**, **ADR-005**, **Phase 8 `x86_64` Classic PC Adapter & UEFI ESP Foundation**, and **Phase 8 Live `x86_64` UEFI ACPI Discovery, GOP Graphical Bring-Up & QEMU `q35` / VirtualBox `.vdi` Automation** are complete. All accepted ADRs in [**docs/DECISIONS.md**](docs/DECISIONS.md) (ADR-001, ADR-002, ADR-005) are implemented.
>
> Workflow used every session: implement in Elegant Objects / Yegor style with **Decorators** → review & fix critique → `cargo xtask policy` + `cargo test` + `cargo clippy --all-targets -- -D warnings` → commit message → `git push`.

---

## 1. Current State (Completed)

### Documentation & Visual Reference
* [**docs/DESKTOP_UI.md**](docs/DESKTOP_UI.md) — Full concept specification (Intent-First UX, LLM-free probabilistic engine, Single-Focus + Edge-to-Edge Fullscreen + 1-Key 2-Slot Split, Right-Side Live Task Status Rail, Structured Task Status IPC, Chord-Free `WASD` + One-Shot Command Mode).
* [**desktop-conzept.jpeg**](desktop-conzept.jpeg) — Visual reference (calm light-mode gradient canvas, floating top-left status pill, centered white focused card, right-side status-tinted `ACTIVE TASKS` cards with progress dots).
* [**docs/ROADMAP.md**](docs/ROADMAP.md) — Updated with **Phase 6: Classic PC Intent-First Desktop & Live Task Status Rail**.

### Implemented Crates (`#![no_std]`, `#![forbid(unsafe_code)]`, Zero-Heap)
* **[`abi/src/status.rs`](abi/src/status.rs)** — `TaskStatus` (`Idle`, `InProgress { done, total }`, `PendingInput`, `Done`, `Error`) encoded losslessly into a single 64-bit IPC register word.
* **[`services/workspace`](services/workspace/src/lib.rs)** (`badger-workspace`) — Hardware-agnostic workspace state machine:
  * `SingleFocus` default + 1-key edge-to-edge **`Fullscreen`** (hides chrome/rail for content-dense apps and restores previous rail state on exit) + 1-key 50/50 **`Split`** (max 2 tasks, no overlapping windows).
  * Right-side Live Task Status Rail (`Expanded` / `Compact` / `Hidden`, auto-compacts in Split mode, explicit `set_rail_mode`).
  * `jump_next_attention()` to jump straight to `Error` / `PendingInput` tasks, plus `close_task(id)` for closing any specific task cleanly.
* **[`services/intent`](services/intent/src/lib.rs)** (`badger-intent`) — LLM-free probabilistic intent engine:
  * Bilingual DE + EN cold-start seed vocabulary (e.g., *"möchte neue tabelle erstellen"*, *"create new spreadsheet"*, *"42 * 13"*).
  * Typo tolerance (umlaut folding, prefix matching, bounded Levenshtein distance).
  * Fixed-point integer scoring + per-user online learning (`UserIntentProfile`: token counts + bounded frecency).
  * Confidence threshold with automatic `WebSearch` fallback (e.g., *"Rezept Pfannkuchen"*).
  * Isolated `WebSearchBroker` boundary (`services/intent/src/web.rs`) with `FkWebSearchBroker` for offline simulation.
* **[`apps/desktop-shell`](apps/desktop-shell/src/lib.rs)** (`badger-desktop-shell`) — Interactive prototype wired to `cargo xtask desktop`:
  * `#![no_std]` `DesktopShell` state machine + VT100 renderer (`src/lib.rs`).
  * Polished graphical UI (`src/gui.rs`, `src/gui_ui.html`) matching `desktop-conzept.jpeg` with zero external crates:
    * **Visuals:** Calm Light (default) & Calm Dark theme toggle, frosted top-left status pill (clock, date, Wi-Fi/battery SVGs, conditional Attention chip), crisp SVG card chrome (`Split`, `Fullscreen`, `Close`, capability badge `Offline` / `Internet-Only`), non-dimming in-place Intent Search, and `?` shortcuts popover.
    * **Home Screen:** Serene empty state with 4 quick-start intent cards (*New Spreadsheet*, *Write a Note*, *Calculator*, *Web Search*).
    * **Interactive Apps (state preserved across task/layout switches):**
      * **Calculator:** Safe recursive-descent live math evaluator + keypad.
      * **Spreadsheet:** Editable cells with live row & grand totals, `+ Add Row`, and extra `Category` / `Notes` columns revealed automatically in **Fullscreen**.
      * **Note:** Editable H1 title, word counter, `+ Heading` / `+ Bullet` helpers, expands smoothly in Fullscreen.
      * **Background Tasks:** Real Rust state transitions — `Confirm & Continue` resolves `PendingInput` → `Done`, `Retry Connection` transitions `Error` → `InProgress`, `Advance Step` ticks progress.
      * **System Settings:** Live Light/Dark theme switch, Rail mode selector, Privacy & Network Tier overview.
    * **Unified `CapsLock` + Spatial `WASD` Navigation Mode:**
      * Single uniform toggle key **`CapsLock`** everywhere (Search, App, Active Tasks, Text Editors, Spreadsheets) — `Space` always stays free for typing.
      * **`Alt+A` / `Alt+D`** cycles cleanly across desktop regions (`Status ↔ Search ↔ App ↔ Active Tasks`) in NAV mode — including from inside editors.
      * **`W` / `A` / `S` / `D` + `Enter`** navigates and triggers inside each region (2D cursor in editors/spreadsheets, suggestions in Search, buttons/scroll in App, tasks in Active Tasks Rail).
      * **`1`–`9`** corner index badges always sit cleanly in the **top-left corner** of each Active Task card (subtle normally, accent-blue in NAV mode) and jump directly to Task `#1`–`#9` from anywhere in NAV mode.
      * Selecting a task via `Enter` / `1`–`9` / click moves focus directly into the opened App (`NAV · App` or `NAV · Editor`) instead of leaving focus in the right-side rail.
* **[`services/compositor/src/ui.rs`](services/compositor/src/ui.rs) — ADR-001 Declarative UI Trees:**
  * Immutable zero-heap `UiTree` (`Heading`, `Text`, `Action`, `Input`, `Progress`, `List`, `Table`, `MediaSurface`) with versioned wire encoding in one frozen page (`FrozenUiPage` → `WireUiTreeSource`).
  * Decorators `FrozenUiTree` (page round-trip), `HeadedUiTree` (title), `BoundedUiTree` (nodes/depth/text budget), `CapabilityGatedUiTree` (`SurfaceGrant`), `AuditedUiTree` + `RingUiLog`; pure `UiLayout` → `UiRects` geometry.
  * `UiTreeLayer` renders the tree inside the task's card body (`DesktopScene::with_ui(UiFrame)`); granted media blits only into its clipped rect, rejected trees show a compositor-drawn notice.
  * Loader: `ui=declarative|media` in `bundle/intent.manifest` → `CapabilityGrant::ui_surface()`, `UiSurfaceBoundedManifestSource`.
  * Desktop shell: polymorphic per-app sources behind `TaskUiTreeSource`, explicitly decorated as `CapabilityGatedUiTree(BoundedUiTree(FrozenUiTree(...)))`, drive the `/compositor` preview.

---

## 2. How to Run & Verify

### Launch Graphical Desktop Prototype
```bash
cargo xtask desktop
```
Open **`http://127.0.0.1:7878`** in a browser (custom port: `cargo run -p badger-desktop-shell -- --port 8080`).

* VT100 terminal mode: `cargo run -p badger-desktop-shell -- --tui`
* Non-interactive VT100 snapshot: `cargo run -p badger-desktop-shell -- --demo`

### Keyboard Controls (Unified `CapsLock` + Spatial `WASD` Model)
* **`CapsLock`** (uniform toggle everywhere — Search, App, Active Tasks, Text Editors, Spreadsheets) → **Navigation / Command Mode** (press `CapsLock` again to return to typing; `Space` always stays free for typing):
  * **Global in NAV Mode:**
    * **`Alt+A` / `Alt+D`** — Switch region in a ring: **`Status` ↔ `Search` ↔ `App` ↔ `Active Tasks`**
    * **`1`–`9`** — Jump directly to open task `#1`–`#9` (top-left corner index in the Active Tasks Rail) and move focus into the app
  * **In Intent Search (`NAV · Search`):**
    * **`W` / `S`** (or `↑` / `↓`) — Browse fuzzy-filtered suggestions (unnumbered); **`A` / `D`** moves caret left/right
    * **`Enter`** — Run selected suggestion and move focus into the opened app
    * **`Esc`** — Close Search
  * **In Focused App (`NAV · App`):**
    * **`W` / `S`** (or `↑` / `↓`) — Cycle through app buttons/controls (or scroll content)
    * **`Enter`** — Trigger focused button
    * **`F`** (Fullscreen), **`T`** (Split), **`E`** (Alert), **`R`** (Rail), **`Q`** (Close), **`P`** (Advance background progress), **`Space`** (Search)
  * **In Active Tasks Rail (`NAV · Tasks`):**
    * **`W` / `S`** (or `↑` / `↓`) + **`Enter`** — Browse tasks and open/focus the selected app
    * **`F`**, **`T`**, **`E`**, **`R`**, **`Q`**, **`P`**, **`Space`** — Same 1-key desktop actions
  * **In Text Editors, Calculator & Spreadsheet Cells (`NAV · Editor`):**
    * **`W` / `A` / `S` / `D`** — 2D cursor (`↑` / `←` / `↓` / `→`) or editable table cell navigation without chords
    * **`Alt+A` / `Alt+D`** — Switch desktop region directly without leaving NAV mode; **`Tab`** jumps to the Active Tasks Rail (`1`–`9` jumps directly to a task)
* **Classic Fallback Shortcuts:** `Alt+W/A/S/D`, `Alt+Space` / `Ctrl+K` (Search), `F11` / `Alt+F` (Fullscreen), `?` (Shortcuts overview).

### Run Tests & Policy Checks
```bash
cargo xtask policy
cargo test
cargo clippy --all-targets -- -D warnings
```

---

## 3. Architectural & UX Decisions Locked In

1. **No LLM required:** Probabilistic scoring + curated DE/EN seeds + local online feedback loop covers single-step intents locally and deterministically (`< 10 ms`, zero `NetCap`).
2. **Strict Network Split:** `badger-intent` is always `Offline`. External queries only cross `WebSearchBroker` (`Internet-Only`) on explicit user confirmation.
3. **Calm Focus Model:** Single-Focus default + 1-key Edge-to-Edge Fullscreen (for content-dense apps) + 1-key 50/50 Split + Right-Side Live Task Status Rail.
4. **Chord-Free Left-Hand `WASD` + `Alt+A/D` Keyboard Model:** Unified **`CapsLock`** Navigation / Command Mode + spatial `WASD` (2D navigation inside apps, editors, spreadsheets, and lists) + **`Alt+A`/`Alt+D`** across desktop regions (`Status ↔ Search ↔ App ↔ Active Tasks`, including from inside editors) + global `1`–`9` task jump keeps `Space` free for typing, keeps the right hand free for the mouse, and stays 100% uniform across the OS and all apps via the trusted Compositor.
5. **Hardware-Blind Graphics Path:** UI state, layout, and pixel rendering live in `no_std` crates behind an abstract `Framebuffer` (`&mut [u32]` ARGB8888) + `InputEvent` interface. Simulate first on host, then plug into QEMU (`virtio-gpu` + `virtio-input`) or Raspberry Pi HDMI without changing UI code.

---

## 4. Next Steps (Where to Resume)

- [x] **Hardware-Blind `no_std` Pixel Compositor (`services/compositor`):** Render the finalized desktop design (gradient canvas, status pill, centered card / fullscreen / 2-slot split, right-side live status rail, `WASD` command bar) into an abstract `ARGB8888` `Framebuffer` trait with host simulation (`<canvas>` stream at `/compositor` + pixel snapshot tests in `adapter-linux-sim`).
- [x] **Persist `UserIntentProfile` in `badger-store`:** Serialize learned token/frecency weights into the user's encrypted realm (`services/storage`) so learning survives restarts and is crypto-shredded on realm deletion (`ProfileVault`, `RealmProfileVault`, `CachedProfileVault`, `ReadOnlyProfileVault`, `AuditedProfileVault`).
- [x] **Declarative `IntentManifest` in `badger-loader`:** Let sandboxed apps declare supported intents + seed phrases in their `bundle/intent.manifest`, and launch them via a least-privilege `IntentBroker` (`BundleManifestSource`, `NetworkBoundedManifestSource`, `ManifestIntentBroker`, `LocalIntentOnlyBroker`, `AuditedIntentBroker`).
- [x] **Open-Task Switching in Intent Search:** Surface already-open tasks at the top of `badger-intent` suggestions (`Switch to: ...`) via `OpenTaskSwitchResolver` when the query matches an active task title.
- [x] **QEMU Graphical Bring-Up (`drivers/virtio-gpu` + `drivers/virtio-input`):** Wired unmodified `services/compositor` + `badger-workspace` + `badger-intent` onto `adapter-aarch64` in QEMU `virt` (`VerifiedDesktop` / `DesktopLive`, `ClippedDisplay` / `CountedDisplay` / `AuditedDisplay` / `CoalescedDisplay`, `NoRepeatRawSource` / `EvdevInputSource` / `CountedInputSource` / `AuditedInputSource`, `cargo xtask run-gui`) with native `1× CapsLock` `WASD` navigation and live dirty-rect scanout verification in QEMU smoke tests.
- [x] **ADR-001 Declarative UI Trees + `MediaSurface`** ([docs/DECISIONS.md](docs/DECISIONS.md#adr-001-hybrid-ui-model--declarative-ui-trees-by-default-capability-gated-mediasurface)): `services/compositor/src/ui.rs` (`UiTree`, `UiTreeSource`, decorators `BoundedUiTree` / `CapabilityGatedUiTree` / `AuditedUiTree`), `UiTreeLayer` in the render pipeline, `ui=declarative|media` in `IntentManifest`, pixel snapshot tests.
- [x] **ADR-002 Content-Addressed Storage + Path-Tree Projections** ([docs/DECISIONS.md](docs/DECISIONS.md#adr-002-content-addressed-storage-with-path-tree-projections-git-compatible)): `services/storage/src/{tree,project,projection,catalog}.rs` (`PathTree`, `GitTreeObject`, `ContentVault` decorators, `ProjectTreePortal` + `SubtreeScopedPortal`, Store-mode `.zip` + FAT32/archive projections, encrypted `RealmContentIndex`) + `ContentSearchResolver` in `badger-intent`.
- [x] **ADR-005 Separate Headless CLI & Desktop Profiles; App-Owned Intent Output & Follow-Ups** ([docs/DECISIONS.md](docs/DECISIONS.md#adr-005-separate-headless-cli--desktop-profiles-app-owned-intent-output--follow-ups)): mutually exclusive `profile-desktop` / `profile-headless` in `adapter-aarch64` + `DeviceProfile` & `DeviceProfileIsolationRule` in `xtask`; `QuickActionResolver`, `StatelessIntentSurface`, `FocusPreservingDispatcher`, `OfflineOnlyDispatcher`, `DomainIsolatedDispatcher`, `AuditedDispatcher` in `badger-intent`; wired into `badger-desktop-shell` and verified in `adapter-linux-sim` + QEMU.
- [x] **Phase 8 `x86_64` Classic PC Adapter & UEFI FAT32 ESP Foundation:** Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap `kernel/adapters/x86_64-hal` (`badger-x86_64`: 4-level paging with `W^X` & 12-bit `PCID`, `IDT` & `X86SyscallAbi`, `Local APIC` / `I/O APIC` & `APIC Timer`, Ring-3 `X86ContextBank`, `Intel VT-d` / `AMD-Vi` IOMMU, `COM1` UART, `Fat32EspImage` + `VerifiedEspImage` decorators), bare-metal `adapter-x86_64` (ADR-005 profiles + `targets/x86_64-uefi.ld`), `badger-abi::X86_64Gate`, `cargo xtask build-x86_64` & `esp-image`, and `adapter-linux-sim` end-to-end verification.
- [x] **Phase 8 Live `x86_64` UEFI ACPI Discovery, GOP Graphical Bring-Up & QEMU `q35` / VirtualBox `.vdi` Automation:** Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap `badger-x86_64::acpi` (`AcpiMemory` / `FkAcpiMemory` / `BoundedAcpiMemory`, `AcpiDiscovery` / `AcpiTableScanner` / `ChecksumVerifiedAcpi` / `AuditedAcpi` parsing `RSDP v2 -> XSDT -> MADT / DMAR / IVRS` into immutable `AcpiBoardTopology`), `badger-x86_64::gop` (`GopFramebuffer` / `FkGopFramebuffer` / `GopSnapshotHash` + `ClippedGopFramebuffer`, `BgrSwizzledFramebuffer`, `CountedGopFramebuffer` bridging `UefiFramebufferInfo` with stride & BGRX/RGBX onto unmodified `badger-compositor`), UEFI handoff (`badger_uefi_entry`) in `adapter-x86_64` (`profile-desktop` GOP + `profile-headless` graphics-free), `cargo xtask run-x86_64` / `run-x86_64-headless` (`q35` + OVMF) & `vbox-image` (`VirtualBoxVdiImage` VDI 1.1 decorator), and `adapter-linux-sim` end-to-end ACPI + Microkernel + GOP pixel snapshot verification.
- [x] **Phase 8 Live `x86_64` UEFI PE32+ Bootloader Binary & QEMU `q35` Smoke-Test Integration:** Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap `badger-x86_64::uefi_loader` (`UefiFirmware` / `FkUefiFirmware`, `UefiBootSequence` / `UefiBootLoader` with `ExitBootServices` stale-`MapKey` retry & memory-map normalization, decorators `PreferredResolutionGop`, `ValidatedAcpiHandoff`, `AuditedUefiBoot`), dedicated `x86_64-unknown-uefi` PE32+ stub (`boot/uefi-x86_64` -> `bootx64.efi` handing off post-`ExitBootServices` `UefiBootInfo` to `adapter-x86_64::badger_uefi_entry`), policy-audited in `xtask/src/policy.rs`, `cargo xtask build-uefi-stub` / `build-uefi-stub-headless` + `FilePreferredPayload` decorator in `UefiEspImageTask`/`VirtualBoxImageTask`, `QemuX86BootProbe` / `X86BootTranscript` / `QemuX86SmokeTest` (`cargo xtask smoke-x86_64`), and full-chain end-to-end simulation in `adapter-linux-sim`.
