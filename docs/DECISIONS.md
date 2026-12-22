# Badger OS – Architecture Decision Records (ADR)

Short, binding records of architectural decisions, including the **rejected** alternatives, so future work never re-litigates settled questions.

> Status values: **Accepted** (to be implemented), **Implemented**, **Rejected** (do not pursue without a new ADR).
> Implementation style for all accepted ADRs: Elegant Objects (Yegor Bugayenko) — immutable value objects, code-free primary constructors, small polymorphic contracts, composition via **Decorators**, `Fake*` fakes for tests, pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

## Core Engineering Principles

> Full core principles (`G1`–`G5`) and their traceable derived rules (`R1`–`R16`) are documented in [**PRINCIPLES.md**](PRINCIPLES.md); coding guidelines for avoiding generic decorator towers live in [**AGENTS.md**](../AGENTS.md).

Every design and implementation change in Badger OS is bound by two guiding principles:

1. **Avoid historical baggage wherever possible:** Do not inherit legacy OS protocols, redundant compatibility layers, or prototype/self-test leftovers in live runtime paths. Only bridge legacy formats at explicit external boundaries (e.g., UEFI, FAT32, Git, hardware MMIO specs).
2. **Avoid unnecessary complexity wherever possible:** Keep the trusted core and drivers as small and direct as possible. Do not add speculative abstractions, premature wiring, or duplicate hardware ownership before a concrete architectural requirement justifies the complexity.

| ADR | Title | Status | Date |
| :-- | :-- | :-- | :-- |
| [001](#adr-001-hybrid-ui-model--declarative-ui-trees-by-default-capability-gated-mediasurface) | Hybrid UI model: declarative UI trees + capability-gated `MediaSurface` | **Implemented** (2026-12-09) | 2026-12-08 |
| [002](#adr-002-content-addressed-storage-with-path-tree-projections-git-compatible) | Content-addressed storage with path-tree projections (Git-compatible) | **Implemented** (2026-12-09) | 2026-12-08 |
| [003](#adr-003-reject-verifiable-bytecode-capability-modules-keep-native-rust-elf) | Reject verifiable bytecode modules (keep native Rust ELF) | **Rejected** | 2026-12-08 |
| [004](#adr-004-reject-orthogonal-persistence-keep-explicit-lifecycle--saving) | Reject orthogonal persistence (keep explicit lifecycle & saving) | **Rejected** | 2026-12-08 |
| [005](#adr-005-separate-headless-cli--desktop-profiles-app-owned-intent-output--follow-ups) | Separate Headless CLI & Desktop profiles; app-owned intent output & follow-ups | **Implemented** (2026-12-10) | 2026-12-09 |

Context: these decisions came out of the question *"What would Badger OS look like free of all historical baggage (POSIX, X11/Wayland, ELF/C-ABI, scancodes, file paths)?"* after Phase 6 (intent-first desktop + `badger-compositor`) was completed.

---

## ADR-001: Hybrid UI model — declarative UI trees by default, capability-gated `MediaSurface`

**Status:** Implemented (2026-12-09).

### Context
X11/Wayland-style designs hand every app a pixel buffer, forcing each app to ship its own rendering stack and letting it fake chrome, spoof dialogs, or draw inconsistent UIs. A pure "apps never touch pixels" model fails for video playback, camera preview, 3D, CAD, image editing, maps, and high-frequency visualizations.

### Decision
1. **Default:** Apps never receive a framebuffer. They publish an immutable, zero-heap **declarative UI tree** (semantic nodes: `Text`, `Heading`, `Table`, `Action`, `Input`, `Progress`, `List`, …) written into a page and handed to the compositor via `freeze` (`1 Writer XOR N Readers`, zero-copy).
2. **Exception:** A single **`MediaSurface`** node embeds an isolated pixel region (`DmaBuf`) inside the tree. It is only accepted if the app's `bundle/intent.manifest` declares it (e.g. `ui=media`) and the loader grants the corresponding capability.
3. The **trusted compositor** always owns chrome, focus, the status rail, theming (Calm Light/Dark), and the uniform `CapsLock` + `WASD` navigation — also around `MediaSurface` regions. Apps never see raw key scancodes outside their focus.

### Consequences
- ➕ ~90–95 % of apps (office, settings, tools, messaging) become tiny, visually consistent, and accessible by construction; no GPU attack surface for them.
- ➕ Media/3D apps remain possible without weakening the default.
- ➖ The compositor grows a UI-tree interpreter and layout engine (must stay bounded: max depth, max node count).
- ➖ Apps needing custom widgets must either compose existing nodes or request `MediaSurface`.

### Implementation plan (completed)
| Step | Location | Content |
| :-- | :-- | :-- |
| 1 | `services/compositor/src/ui.rs` (new) | Immutable zero-heap `UiTree` / `UiNode` value objects (`Text`, `Heading`, `Table`, `Action`, `Progress`, `List`, `MediaSurface { rect_hint, surface_id }`), fixed-capacity node arena, stable binary wire encoding (versioned, like `UserIntentProfile`). |
| 2 | same | Contract `UiTreeSource` (yields a validated tree) + `FakeUiTreeSource`. |
| 3 | same | **Decorators:** `BoundedUiTree` (max depth / node count / text bytes), `CapabilityGatedUiTree` (rejects `MediaSurface` without grant), `AuditedUiTree` + `RingUiLog`. |
| 4 | `services/compositor/src/layer.rs` | `UiTreeLayer<L>` decorator rendering the tree inside the focused card via `ClippedFramebuffer`; `MediaSurface` blits only into its granted, clipped rect. |
| 5 | `services/loader/src/intent.rs` | Parse `ui=declarative|media` in `IntentManifest`; extend `CapabilityGrant` with `media_surface: bool`. |
| 6 | `apps/desktop-shell`, `kernel/adapters/linux-sim` | Render a demo app tree in the `/compositor` preview; deterministic pixel snapshot tests incl. rejected `MediaSurface`. |
| 7 | Verification | `cargo xtask policy`, `cargo test`, `cargo clippy ... --all-targets -- -D warnings`; then commit + push. |

### As implemented
| Piece | Where | Notes |
| :-- | :-- | :-- |
| Value objects | [`ui.rs`](../services/compositor/src/ui.rs) | `UiText` (rejects, never truncates), `UiNode` (`Heading`, `Text`, `Action`, `Input`, `Progress`, `List`, `Table`, `MediaSurface`), `UiElement`, `UiTree` (32-node pre-order arena, structurally valid by construction via immutable `with(depth, node)`). |
| Wire format | same | `"UT"` magic + `UI_TREE_FORMAT_VERSION = 1` + node count; per node `tag, depth, p0:u16, p1:u16, p2:u32, len, text`. Strict decode (canonical payloads, no trailing bytes). Worst case `MAX_UI_WIRE_BYTES` ≤ one 4 KiB page (compile-time assert). `FrozenUiPage` = write once, then read-only `WireUiTreeSource` readers; the `FrozenUiTree` decorator forces every tree through this round-trip. |
| Contracts & decorators | same | `UiTreeSource`, `WireUiTreeSource`, `FakeUiTreeSource`; decorators `FrozenUiTree` (page round-trip), `HeadedUiTree` (prepends a title), `BoundedUiTree` + `UiLimits` (default 24 nodes / depth 3 / 512 text bytes), `CapabilityGatedUiTree` + `SurfaceGrant`, `AuditedUiTree` + `RingUiLog`. Arena slots are `Option<UiElement>` (no placeholder null objects). |
| Geometry | same | `UiLayout::new(tree, body)` (code-free constructor) → `rects()` → immutable `UiRects`: pure deterministic per-node rects, always clipped to the card body; tables lay out row-major grids; media rects clamp to their hint and the body. |
| Media pixels | same | `MediaSurfaceSource` contract (local coordinates only) + `FakeMediaSurface` checkerboard fake. |
| Rendering | [`layer.rs`](../services/compositor/src/layer.rs), [`scene.rs`](../services/compositor/src/scene.rs) | `DesktopScene::with_ui(UiFrame::from_outcome(task, &outcome))` binds one task's tree or fault; the `CardBody` value object locates the visible card body; `UiTreeLayer` sits between `WorkspaceCardsLayer` and `StatusRailLayer`, replaces only the card body (chrome stays compositor-owned), blits media strictly into its `UiLayout` rect, and draws an unspoofable `UI REJECTED BY COMPOSITOR` notice on faults. |
| Loader | [`intent.rs`](../services/loader/src/intent.rs) | `ui=declarative|media` → `UiSurface`; `CapabilityGrant::ui_surface()` (typed, no boolean flag); `SurfaceBoundedManifests` policy decorator (e.g. declarative-only realms). |
| Demo & tests | [`ui_demo.rs`](../apps/desktop-shell/src/ui_demo.rs), `kernel/adapters/linux-sim` | Polymorphic per-app sources (`SpreadsheetUi`, `CalculatorUi`, `NoteUi`, `SettingsUi`, `WebResultsUi`, `BackgroundJobUi`) behind `TaskUiTreeSource` + `HeadedUiTree`; the `/compositor` preview composes `CapabilityGatedUiTree(BoundedUiTree(FrozenUiTree(TaskUiTreeSource)))` explicitly. Pixel snapshot tests cover determinism, media confinement, and rejected `MediaSurface` without grant. |

---

## ADR-002: Content-addressed storage with path-tree projections (Git-compatible)

**Status:** Implemented (2026-12-09).

### Context
Hierarchical paths (`/home/user/Documents/final_v2.xlsx`) are hard for beginners, enable path-traversal bugs, and invite ambient filesystem authority. However, developers must keep working with Git/GitHub, `cargo`, editors, USB sticks (FAT32), and ZIP files, all of which expect named directory trees.

### Decision
- **Internally**, everything is stored content-addressed in `badger-store` (Merkle tree, A/B root commits, dedup, integrity).
- **For end users**, everyday content (notes, sheets, photos, documents) is organized with **flat `Tags`** — one canonical concept and one clear path everywhere (no competing terms like *Categories*/*Labels*/*Folders*, no tag hierarchies, no extra tag-reordering UI, and **no stored folder/export path field** on user objects). Tags are displayed in the user's insertion order for natural reading flow (e.g. `#urlaub #deutschland #berlin`) while remaining order-independent for search and filtering.
  - Metadata (`kind`, `title`, `tags`, `revision`) binds to a stable logical `ObjectId` so tags survive edits, auto-saves, and time travel across every `ContentKind` without mutating file bytes.
  - `ContentKind` is searched directly (EN/DE) without consuming a user tag slot.
  - Tags are **always visible** in the trusted compositor card header for every open saved file, and edited via one uniform OS command (`Alt+Space` → `tag <name>`, toggling add/remove) or the OS-wide `Files & Tags` library (`#tag` filters strictly across all file types).
- **For projects and exchange**, a *project object* exposes a deterministic **path-tree projection** (`name → content hash`, exactly like a Git *tree* object). Developer tools receive it through a portal/capability scoped to that one project; inside it, `src/main.rs`, `Cargo.toml`, `.git/` work normally.
- Import/export projections cover USB/FAT32, ZIP, and web uploads (any export folder layout is computed strictly at export time, never stored as a legacy path field on user objects).

### Answer to "Can I still collaborate on GitHub?"
**Yes, without restriction.** Git itself is a content-addressed Merkle DAG where paths are just a view; Badger OS mirrors that model. Required pieces: project path-tree portal, `Internet-Only` `NetCap` for `git push`/`fetch`, SSH keys stored in the encrypted user realm.

### Consequences
- ➕ Integrity, dedup, snapshots/time travel, no `../` escapes, fine-grained object capabilities.
- ➖ Needs a solid local search index, transparent GC, and projection layers for the outside world.
- Building blocks already present: `ScopedPath` (rejects `..`/absolute paths) and `ContainerArchive` (path → bytes) in `services/storage`.

### As implemented
| Piece | Where | Notes |
| :-- | :-- | :-- |
| Content trees & Git framing | [`tree.rs`](../services/storage/src/tree.rs) | Immutable `EntryName`, `EntryKind` (`Blob`/`Executable`/`Tree`), `TreeEntry` (Git canonical `cmp_git`), `PathTree`, `GitTreeObject` (`"tree <len>\0..."` SHA-256 object format), `ContentVault` (`StoreContentVault`, `FakeContentVault`), decorators `ReadOnlyContentVault`, `CachedTreeVault`, `AutoGcContentVault`, `AuditedContentVault` + generic `AuditSink`/`RingAuditLog`. |
| Project portals & time travel | [`project.rs`](../services/storage/src/project.rs) | `ProjectId`, `ProjectRights`, `ProjectCap`, `ProjectSnapshot`, `ProjectPortalRegistry` (`ProjectGate`), `ProjectTreePortal` (`VaultProjectPortal`, `FakeProjectPortal`), decorators `GatedProjectPortal`, `SubtreeScopedPortal` (confines a tool to e.g. `src/`), `AuditedProjectPortal`. |
| Import/export projections | [`projection.rs`](../services/storage/src/projection.rs) | `ProjectionSource` / `ProjectionSink` contracts, `PortalProjectionSource/Sink`, `ArchiveProjectionSource/Sink`, Store-mode PKZIP with IEEE CRC-32 (`ZipProjectionSource/Sink` blocking Zip-Slip), `FakeVolume`, decorators `Fat32SafeProjectionSink`, `MaxSizeBoundedSink`, `PrefixFilteredSink`, `AuditedProjectionSink`. |
| Tag/intent index & search | [`catalog.rs`](../services/storage/src/catalog.rs), [`resolver.rs`](../services/intent/src/resolver.rs), [`library.rs`](../kernel/adapters/aarch64/src/library.rs) | `ContentCatalog` v2 (`ObjectId`-linked records, `MAX_RECORD_TAGS = 8`, `CatalogFilter`, `ContentTagStore` / `IndexedTagStore`), `ResolvedAction::OpenContent` & `ResolvedAction::TagContent`, `ContentSearchLookup` (`#tag` strict filter + localized `ContentKind` terms), `TagContentLookup` (`tag <name>`), always-visible tag header chrome, and OS-wide `Files & Tags` library (`TaskKind::Library`). |

---

## ADR-003: Reject verifiable bytecode capability modules; keep native Rust ELF

**Status:** Rejected.

### Considered
Shipping apps as ISA-independent, pre-verified modules (e.g. Wasm Component Model / typed bytecode) AOT-compiled on install, replacing ELF64 + relocations.

### Why rejected
- 5–20 % performance overhead for SIMD/memory-heavy workloads.
- The AOT compiler becomes part of the trusted computing base (a compiler bug breaks the sandbox).
- Ecosystem friction (threads, atomics, intrinsics, existing C/C++ libraries).

### Decision
Keep **native Rust ELF** loaded by `badger-loader` (PIE-only, arch pinning, quotas, RELRO, W^X, digest/attestation policies) plus build-time `#![forbid(unsafe_code)]` verification via `cargo xtask policy`. Revisit only with a new ADR.

---

## ADR-004: Reject orthogonal persistence; keep explicit lifecycle & saving

**Status:** Rejected.

### Considered
Transparently persisting the entire running system/app memory so that power loss or reboot resumes exactly where the user left off, with no boot scripts or "Save" dialogs.

### Why rejected
- A reboot no longer heals corrupted state or leaks — the corruption is persisted too.
- Frozen memory snapshots break across app updates (schema/layout migrations).
- Ephemeral external resources (TCP sockets, DMA handles, short-lived tokens) cannot be meaningfully restored.

### Decision
Keep a **classic explicit lifecycle**: boot → realm unlock → apps start fresh; apps save explicitly. **Targeted, versioned state persistence per feature remains allowed** (precedent: `UserIntentProfile` via `ProfileVault` with `PROFILE_FORMAT_VERSION`), but never as a global system principle. Revisit only with a new ADR.

---

## ADR-005: Separate Headless CLI & Desktop profiles; app-owned intent output & follow-ups

**Status:** Implemented (2026-12-10).

### Context
Badger OS currently contains both a text-based interactive shell (`apps/shell`, introduced in Phase 4) and a graphical Intent-First Desktop (`apps/desktop-shell`, introduced in Phase 6). Two design questions needed a binding boundary:
1. Does a Classic PC desktop need a non-graphical text shell in its boot path, or is that historical baggage?
2. When a user executes an action in the Central Intent Surface, where should its output and follow-up prompts live?

### Decision
1. **Strict Device-Profile Separation (`badger-shell` vs. `badger-desktop-shell`):**
   - **Classic PC profile** boots directly into the graphical Compositor and Intent-First Desktop (`badger-desktop-shell`), with no bare-metal text shell in the desktop boot path. Broken graphics updates are handled by A/B system-root rollback in `badger-store`, not by dropping end users into a Linux-style rescue TTY.
   - **Headless SBC / Bring-up profile** uses `badger-shell` over serial/network with no graphics or compositor stack.
   - **Developer CLI workflows on Classic PCs** (e.g. `git`, `cargo` alongside [ADR-002](#adr-002-content-addressed-storage-with-path-tree-projections-git-compatible)), when needed, run inside a regular sandboxed desktop app—not as a non-graphical boot mode.
2. **Stateless Intent Surface; App-Owned Output & Follow-Up Inputs:**
   - The trusted Central Intent Surface remains minimal and stateless: it resolves an intent and dispatches it.
   - Any intent that produces readable output or requires follow-up input (e.g. calculation results, Wi-Fi password, settings forms, search results) opens or focuses its **dedicated, least-privilege target app** as a workspace task rendering a declarative [`UiTree`](#adr-001-hybrid-ui-model--declarative-ui-trees-by-default-capability-gated-mediasurface) (and signaling later follow-ups via `PendingInput` in the Status Rail).
   - **Exception (Focus Preservation):** Trivial one-shot system actions without follow-up input (e.g. volume, brightness, dark mode) execute without stealing focus from the active task, showing only a brief non-intrusive confirmation.
   - **Rejected alternative:** Routing all intent outputs into a single catch-all "intent output app" is rejected because it would accumulate cross-domain capabilities and undermine zero-trust isolation.

### Consequences
- ➕ Trusted Intent Surface stays tiny, auditable, and free of app-specific dialog logic or credentials.
- ➕ Capability isolation is preserved: every follow-up prompt runs strictly inside the specialized app/broker holding only the required capabilities.
- ➕ Declarative `UiTree` tasks (4 KiB frozen page) make opening a dedicated app fast and visually uniform rather than heavy.
- ➖ Classic PC and Headless SBC boot wiring should be separated into explicit profiles (removing `ShellKernel` from the desktop boot chain in `adapter-aarch64` when desktop bring-up matures).

### As implemented
| Piece | Where | Notes |
| :-- | :-- | :-- |
| Mutually exclusive boot profiles | [`kernel/adapters/aarch64/Cargo.toml`](../kernel/adapters/aarch64/Cargo.toml), [`main.rs`](../kernel/adapters/aarch64/src/main.rs), [`pl011.rs`](../kernel/adapters/aarch64/src/pl011.rs) | `profile-desktop` (default: `VerifiedDesktop`, VirtIO-GPU/Input, `badger-compositor`, zero `badger-shell`) vs. `profile-headless` (`ShellKernel` + `badger-shell` over UART, zero graphics/compositor stack), enforced with `compile_error!` mutual exclusion. |
| Build, QEMU & policy automation | [`xtask/src/cargo.rs`](../xtask/src/cargo.rs), [`qemu.rs`](../xtask/src/qemu.rs), [`cli.rs`](../xtask/src/cli.rs), [`policy.rs`](../xtask/src/policy.rs) | Polymorphic `DeviceProfile` (`DesktopDeviceProfile` / `HeadlessDeviceProfile`) driving `build` / `build-headless` / `run` / `run-gui`, dual-profile Clippy & QEMU smoke probes, plus `OptionalDependencyRule` / `DeviceProfileIsolationRule` in `cargo xtask policy`. |
| Quick actions & focus preservation | [`services/intent/src/resolver.rs`](../services/intent/src/resolver.rs) | Immutable `QuickAction` (`ToggleDarkMode`, `VolumeUp/Down`, `ToggleMute`, `BrightnessUp/Down`), `ResolvedAction::QuickSystem`, and `QuickActionLookup` decorator with bilingual DE+EN matching. |
| Stateless Intent Surface & decorators | [`services/intent/src/dispatch.rs`](../services/intent/src/dispatch.rs) | `IntentRoute`, `SystemAction`, `StatelessIntentSurface`, `FakeIntentRoute`, `FakeSystemAction`, and decorators `FocusPreservedRoute` (no focus steal), `OfflineOnlyRoute`, `DomainIsolatedRoute` (rejects cross-domain catch-all apps), `AuditedRoute` + `RingDispatchLog`. |
| Desktop shell & app-owned `UiTree` | [`apps/desktop-shell/src/lib.rs`](../apps/desktop-shell/src/lib.rs), [`ui_demo.rs`](../apps/desktop-shell/src/ui_demo.rs), `kernel/adapters/linux-sim` | `DesktopShell` composes `QuickActionLookup` and `FocusPreservedRoute(WorkspaceTaskRoute, &mut SystemPreferences)`; `CalculatorUi::with_expression` owns intent calculation output in its declarative `UiTree`; end-to-end ADR-005 test in `adapter-linux-sim`. |
