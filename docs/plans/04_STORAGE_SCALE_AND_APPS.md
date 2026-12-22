# Plan 04 – Storage Scale & Daily-Driver Apps

**Goal:** Lift fixed prototype limits in `badger-storage` and `badger-text`, turn the universal content-addressed versioning layer into an OS-wide time-travel experience (inspired by Plan 9 Venti/Fossil), and complete the remaining usability and i18n milestones needed for genuine daily-driver dogfooding.

**Dependencies:** [Plan 03](03_EL0_ISOLATION_AND_SECURITY.md) (quota-bounded EL0 dynamic memory `R8` and live encrypted `RealmStorage`).

**Governing Principles & Rules:** [G1](../PRINCIPLES.md#g1), [G2](../PRINCIPLES.md#g2), [G4](../PRINCIPLES.md#g4), [G5](../PRINCIPLES.md#g5) — `R8`, `R11`, `R12`, `R14`, `R16`.

---

## 1. Scalable Paginated Indexes Over `badger-store` — `R8`, `R12`

- [ ] **Multi-level Merkle index (B-Tree / HAMT):** Replace fixed single-chunk limits (`DEFAULT_MAX_CATALOG_RECORDS = 16`, `VersionRegistry = 16 × 8`, 472-byte `RootCatalog` pinning ~12 blobs) with a chunked, content-addressed Merkle B-Tree or HAMT stored directly in `badger-store`.
- [ ] **Scale & crash-safety verification:** Test with thousands of objects, hundreds of revisions per object, garbage collection under near-full disk reserve, and deterministic crash injection in `adapter-linux-sim`.
- [ ] **Unified OS object store:** Route `Note`, `Calc`, `Settings`, `UserIntentProfile`, and future apps through the same encrypted `VersionedObjects` + `ContentIndex` service instead of app-specific storage silos.
- [ ] **Flat OS-wide `Tags` polish & Smart Views (ADR-002):**
  - [ ] Add an inverted tag index inside the Merkle catalog so `#tag` filters across `>= 10,000` objects stay sub-5 ms without scanning all records.
  - [ ] Preserve UTF-8 display spelling on `ContentTag` (e.g. display `Bücher`, match folded `buecher`) and add live tag autocomplete when typing `tag …` in Intent Search.
  - [ ] Support pinned **Smart Views** (saved live `CatalogFilter` queries such as `#steuer & #2026`) discoverable directly from Intent Search, keeping user objects strictly path-free (zero stored folder/export path fields).

## 2. Daily-Driver `badger-text` Editor — `R8`, `R11`

- [ ] **Remove the 1 KiB document cap (`TextBuffer::<1024>`):** Migrate `badger-text` in EL0 to a chunk-backed / gap-buffer or piece-table text buffer backed by quota-bounded EL0 memory so multi-megabyte notes and real Rust source files edit smoothly.
- [ ] **Fix `TextViewportUi` scrolling & Semantic Zoom (`apps/text/src/ui.rs`):**
  - [ ] Compute `start_line` over *visible* lines (respecting soft-wrap and `Blocks`/`Outline` semantic zoom) rather than raw line indices so the cursor can never fall outside the viewport.
  - [ ] Maintain a persistent scroll offset (calm edge-triggered scrolling instead of jumping on every line past center).
- [ ] **Complete basic editing key delivery:** Pass `PageUp`, `PageDown`, and in-app `Tab` (indentation / code editing) through `virtio-input`, `badger-compositor`, and `badger-text`.
- [ ] **Wire Code Mode & live diagnostics in the graphical desktop:**
  - [ ] Expose a dedicated code-editing intent / mode toggle switching between `DocumentKind::Prose` and `DocumentKind::Code` with `CodeLens` (indentation-based semantic zoom).
  - [ ] Connect `BracketDiagnostics` (and an optional isolated EL0 IPC `DiagnosticSource`) live in the desktop editor.
- [ ] **Inline rich formatting & diagnostic underlines:** Add optional inline emphasis spans (bold/italic) and per-token diagnostic underlines on wrapped `EditableLine` slices in `badger-compositor` while preserving ADR-001's 4 KiB `FrozenUiPage` invariant.

## 3. OS-Wide Visual Time-Travel & Diff UX — `R11`, `R12`
*(Inspired by Plan 9 Venti/Fossil immutable history, surfaced as a universal OS verb)*

- [ ] **Universal History overlay:** Build a lightweight declarative `UiTree` History/Timeline card in the compositor/storage layer that works for *any* focused versioned object across apps (showing timestamp, `Checkpoint` vs. `AutoSave` marker, preview, and non-destructive restore).
- [ ] **Side-by-side / inline diff view:** Allow comparing two revisions of a text/code/settings object directly from the History card without mutating current state.
- [ ] **Versioned `Settings`:** Make system/user preferences a regular versioned object in the user realm so accidental changes can be inspected and rolled back via Intent Search or History.

## 4. Complete Remaining i18n Milestones (`docs/I18N_PLAN.md`) — `G4`, `G5`

- [ ] **Localized `IntentManifest`s (`services/loader`):** Support multiple BCP-47 `LanguageTag` bundles per app manifest with deterministic fallback (`de-DE` → `de` → app default).
- [ ] **Zero-capability CAS `TranslationPack`s (`badger-storage`):** Support pure-data community translation overlays (`TranslationPack { target_app_hash, language, entries }`) holding `0` capabilities so third-party apps gain new languages without recompilation.
- [ ] **Per-task / per-document language & keyboard layout:** Add optional `Task::language: Option<LanguageTag>` so split workflows (e.g., German prose on the left with `DE-QWERTZ`, English code on the right with `US-QWERTY`) switch layout and search vocabulary automatically with focus.

---

## Definition of Done

- [ ] `badger-store` + `badger-storage` host benchmarks/tests pass with `>= 1,000` cataloged versioned objects and crash-injection recovery.
- [ ] Real Rust source files from the Badger OS repo open, edit, scroll smoothly, show diagnostics, auto-save, and restore previous versions inside `badger-text`.
- [ ] `cargo xtask policy`, `cargo test`, and `cargo clippy --workspace --all-targets -- -D warnings` pass cleanly.
