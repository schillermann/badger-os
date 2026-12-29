//! Composable [`AppHost`] persistence, time-travel, and save-chrome decorators in Elegant Objects
//! style:
//! - Value objects: [`NoteSnapshot`].
//! - Narrow contracts: [`TextDocumentHost`] (read/replace UTF-8 note text) and [`SaveStatusHost`]
//!   (publishes per-task [`SaveStatus`] for UI chrome decoration).
//! - Composable decorators:
//!   - [`PersistedNotesHost`]: intercepts `StandardVerb::Save` (pinned `VersionKind::Checkpoint`),
//!     `StandardVerb::PreviousVersion` (non-destructive time-travel), and [`AppHost::auto_save`]
//!     (rolling `VersionKind::AutoSave`), reading timestamps from an injected [`HostClock`] and
//!     delegating all versioning to `badger-storage` via any [`NoteArchive`] decorator stack.
//!   - [`SaveChromeHost`]: pure presentation decorator composing [`AppliedSaveHud`] over
//!     `origin.ui_tree` and [`SaveHints`] over `origin.command_hints` without touching storage.
//! - Deterministic fake: [`FakeTextHost`].

use badger_compositor::{
    AppCommandSpec, AppHost, AppInput, FixedClock, HostClock, KeyHint, LanguageTag, ShortcutSheet,
    TaskId, TaskKind, UiFault, UiTree, UiTreeSource,
};
use badger_storage::{
    CatalogFault, ContentCatalog, ContentHash, ContentTag, ContentTagStore, ContentTitle,
    ContentTitleStore, ObjectId, VersionHistory, VersionKind,
};

use crate::buffer::{TextBuffer, DEFAULT_DOC_BYTES, DEFAULT_HISTORY_CAP};
use crate::commands::EditorCommands;
use crate::diagnostics::NullDiagnostics;
use crate::keymap::{DualModeKeymap, Keymap, TextKey};
use crate::mode::{
    DocumentKind, EditorAction, EditorHints, EditorMode, EditorStrings, SaveHints, StaticHints,
};
use crate::session::EditorSession;
use crate::storage::{DocumentStoreFault, NoteArchive, NoteTarget, SaveStatus};
use crate::structure::{ClampedLens, ProseLens};
use crate::ui::{AppliedSaveHud, ModeHudUi, TextViewportUi, DEFAULT_VIEWPORT_LINES};

/// Default maximum simultaneously tracked open note tasks inside [`PersistedNotesHost`].
pub const DEFAULT_HOSTED_NOTES: usize = 16;

/// Immutable snapshot of a hosted text editor document (strictly 4 cohesive attributes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoteSnapshot<'a> {
    text: &'a str,
    mode: EditorMode,
    doc_kind: DocumentKind,
    strings: EditorStrings,
}

impl<'a> NoteSnapshot<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        text: &'a str,
        mode: EditorMode,
        doc_kind: DocumentKind,
        strings: EditorStrings,
    ) -> Self {
        Self {
            text,
            mode,
            doc_kind,
            strings,
        }
    }

    /// Active UTF-8 document text.
    #[must_use]
    pub const fn text(self) -> &'a str {
        self.text
    }

    /// Active editor interaction mode (`Write` or `Navigate`).
    #[must_use]
    pub const fn mode(self) -> EditorMode {
        self.mode
    }

    /// Structural document kind (`Prose` or `Code`).
    #[must_use]
    pub const fn doc_kind(self) -> DocumentKind {
        self.doc_kind
    }

    /// Active localized editor UI strings.
    #[must_use]
    pub const fn strings(self) -> EditorStrings {
        self.strings
    }
}

/// Small 2-method extension of [`AppHost`] granting read/replace access to hosted UTF-8 text
/// documents so [`PersistedNotesHost`] can decorate any host without coupling to concrete slots.
pub trait TextDocumentHost: AppHost {
    /// Returns an immutable [`NoteSnapshot`] for `task_id`, or `None` if not a hosted text task.
    fn note_snapshot(&self, task_id: TaskId) -> Option<NoteSnapshot<'_>>;

    /// Replaces the UTF-8 buffer of a hosted text editor task (e.g. when reopening a saved note
    /// or restoring a previous version), returning `true` if `task_id` accepted the loaded text.
    fn load_text(&mut self, task_id: TaskId, text: &str) -> bool;
}

impl<H: TextDocumentHost + ?Sized> TextDocumentHost for &mut H {
    fn note_snapshot(&self, task_id: TaskId) -> Option<NoteSnapshot<'_>> {
        (**self).note_snapshot(task_id)
    }

    fn load_text(&mut self, task_id: TaskId, text: &str) -> bool {
        (**self).load_text(task_id, text)
    }
}

/// Small 1-method extension of [`AppHost`] publishing per-task [`SaveStatus`] metadata for
/// presentation decorators such as [`SaveChromeHost`].
pub trait SaveStatusHost: AppHost {
    /// Returns `(SaveStatus, EditorMode, EditorStrings)` when `task_id` is a persisted document.
    fn save_chrome(&self, task_id: TaskId) -> Option<(SaveStatus, EditorMode, EditorStrings)>;
}

impl<H: SaveStatusHost + ?Sized> SaveStatusHost for &mut H {
    fn save_chrome(&self, task_id: TaskId) -> Option<(SaveStatus, EditorMode, EditorStrings)> {
        (**self).save_chrome(task_id)
    }
}

/// Compact persistence state stored in [`NoteBinding`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BindingState {
    Unsaved,
    Saved,
    Failed(DocumentStoreFault),
}

/// Immutable snapshot of the most recently persisted version for dirty-state reconciliation
/// across both raw-hash fakes and Merkle-chunked `badger-store` backends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SavedSnapshot {
    hash: ContentHash,
    content_digest: ContentHash,
    revision: u32,
}

impl SavedSnapshot {
    const fn new(hash: ContentHash, content_digest: ContentHash, revision: u32) -> Self {
        Self {
            hash,
            content_digest,
            revision,
        }
    }
}

/// Per-task persistence binding tracked by [`PersistedNotesHost`] (strictly 4 fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NoteBinding {
    task_id: TaskId,
    object_id: Option<ObjectId>,
    state: BindingState,
    last_saved: Option<SavedSnapshot>,
}

impl NoteBinding {
    const fn from_parts(
        task_id: TaskId,
        object_id: Option<ObjectId>,
        state: BindingState,
        last_saved: Option<SavedSnapshot>,
    ) -> Self {
        Self {
            task_id,
            object_id,
            state,
            last_saved,
        }
    }

    const fn unsaved(task_id: TaskId) -> Self {
        Self::from_parts(task_id, None, BindingState::Unsaved, None)
    }

    const fn saved(
        task_id: TaskId,
        object_id: Option<ObjectId>,
        hash: ContentHash,
        content_digest: ContentHash,
        revision: u32,
    ) -> Self {
        Self::from_parts(
            task_id,
            object_id,
            BindingState::Saved,
            Some(SavedSnapshot::new(hash, content_digest, revision)),
        )
    }

    const fn target(self) -> NoteTarget {
        match self.object_id {
            Some(id) => NoteTarget::Existing(id),
            None => NoteTarget::New,
        }
    }

    const fn status(self) -> SaveStatus {
        match (self.state, self.last_saved) {
            (BindingState::Saved, Some(snap)) => SaveStatus::Saved {
                hash: snap.hash,
                revision: snap.revision,
            },
            (BindingState::Failed(fault), _) => SaveStatus::Failed(fault),
            _ => SaveStatus::Unsaved,
        }
    }
}

/// [`AppHost`] decorator adding ADR-002/ADR-004 versioned note persistence, non-destructive
/// time-travel (`StandardVerb::PreviousVersion`), and [`ContentCatalog`] indexing on top of any
/// [`TextDocumentHost`], [`NoteArchive`], and [`HostClock`] (strictly 4 cohesive fields).
#[derive(Clone, Debug)]
pub struct PersistedNotesHost<H, A, C = FixedClock, const SLOTS: usize = DEFAULT_HOSTED_NOTES> {
    origin: H,
    archive: A,
    clock: C,
    bindings: [Option<NoteBinding>; SLOTS],
}

impl<H, A, C, const SLOTS: usize> PersistedNotesHost<H, A, C, SLOTS> {
    /// Code-free primary constructor.
    const fn from_parts(
        origin: H,
        archive: A,
        clock: C,
        bindings: [Option<NoteBinding>; SLOTS],
    ) -> Self {
        Self {
            origin,
            archive,
            clock,
            bindings,
        }
    }

    /// Secondary constructor wrapping `origin`, `archive`, and monotonic `clock`.
    #[must_use]
    pub const fn with_clock(origin: H, archive: A, clock: C) -> Self {
        Self::from_parts(origin, archive, clock, [None; SLOTS])
    }

    /// Borrows the wrapped host.
    #[must_use]
    pub const fn inner(&self) -> &H {
        &self.origin
    }

    /// Mutably borrows the wrapped host.
    #[must_use]
    pub fn inner_mut(&mut self) -> &mut H {
        &mut self.origin
    }

    /// Borrows the underlying [`NoteArchive`].
    #[must_use]
    pub const fn archive(&self) -> &A {
        &self.archive
    }

    /// Mutably borrows the underlying [`NoteArchive`] (e.g. to reload across encrypted realms).
    pub fn archive_mut(&mut self) -> &mut A {
        &mut self.archive
    }

    /// Clears all per-task persistence bindings without discarding saved notes in `archive`
    /// (used on residue-free logout when live RAM tasks are torn down).
    pub fn clear_bindings(&mut self) {
        self.bindings.fill(None);
    }

    /// Current [`SaveStatus`] tracked for `task_id`, if it is a bound note task.
    #[must_use]
    pub fn save_status(&self, task_id: TaskId) -> Option<SaveStatus> {
        self.find_binding(task_id).map(|b| b.status())
    }

    /// Stable logical [`ObjectId`] currently bound to `task_id`, once saved or reopened.
    #[must_use]
    pub fn object_id(&self, task_id: TaskId) -> Option<ObjectId> {
        self.find_binding(task_id).and_then(|b| b.object_id)
    }

    /// Most recently persisted [`ContentHash`] bound to `task_id` (if saved or reopened).
    #[must_use]
    pub fn content_hash(&self, task_id: TaskId) -> Option<ContentHash> {
        self.find_binding(task_id)
            .and_then(|b| b.last_saved)
            .map(|snap| snap.hash)
    }

    fn find_binding(&self, task_id: TaskId) -> Option<&NoteBinding> {
        self.bindings
            .iter()
            .flatten()
            .find(|b| b.task_id == task_id)
    }

    fn find_binding_mut(&mut self, task_id: TaskId) -> Option<&mut NoteBinding> {
        self.bindings
            .iter_mut()
            .flatten()
            .find(|b| b.task_id == task_id)
    }

    fn set_binding(&mut self, binding: NoteBinding) {
        if let Some(existing) = self.find_binding_mut(binding.task_id) {
            *existing = binding;
            return;
        }
        if let Some(empty) = self.bindings.iter_mut().find(|slot| slot.is_none()) {
            *empty = Some(binding);
        }
    }

    fn remove_binding(&mut self, task_id: TaskId) {
        for slot in &mut self.bindings {
            if slot.is_some_and(|b| b.task_id == task_id) {
                *slot = None;
            }
        }
    }
}

impl<H, A, const SLOTS: usize> PersistedNotesHost<H, A, FixedClock, SLOTS> {
    /// Secondary constructor using a zero [`FixedClock`] for deterministic tests.
    #[must_use]
    pub const fn new(origin: H, archive: A) -> Self {
        Self::with_clock(origin, archive, FixedClock::new(0))
    }
}

impl<H: TextDocumentHost, A: NoteArchive, C: HostClock, const SLOTS: usize>
    PersistedNotesHost<H, A, C, SLOTS>
{
    /// Snapshot of all indexed notes for `ContentSearchLookup`.
    #[must_use]
    pub fn catalog(&self) -> &ContentCatalog {
        self.archive.catalog()
    }

    /// Retained [`VersionHistory`] of the note currently bound to `task_id` (empty if unsaved).
    #[must_use]
    pub fn history(&self, task_id: TaskId) -> VersionHistory {
        self.object_id(task_id)
            .map_or_else(VersionHistory::empty, |id| self.archive.history(id))
    }

    /// Loads the saved UTF-8 note at `hash` from `archive` into an already-spawned `task_id`
    /// and binds it in [`SaveStatus::Saved`] state alongside its stable [`ObjectId`].
    pub fn open_saved_note<const CAP: usize>(
        &mut self,
        task_id: TaskId,
        hash: ContentHash,
    ) -> Result<(), DocumentStoreFault> {
        let buffer = self.archive.load_note::<CAP>(hash)?;
        let object_id = self.archive.object_id_for(hash);
        let rev = object_id
            .and_then(|id| self.archive.history(id).head())
            .map(|v| v.revision())
            .or_else(|| self.archive.catalog().get(hash).map(|rec| rec.revision()))
            .unwrap_or(1)
            .max(1);
        let digest = ContentHash::of(buffer.as_str().as_bytes());
        if self.origin.load_text(task_id, buffer.as_str()) {
            self.set_binding(NoteBinding::saved(task_id, object_id, hash, digest, rev));
        }
        Ok(())
    }

    fn save_bound_note(&mut self, task_id: TaskId, kind: VersionKind, timestamp_ms: u64) -> bool {
        let Some(snap) = self.origin.note_snapshot(task_id) else {
            return false;
        };
        let digest = ContentHash::of(snap.text().as_bytes());
        let (target, prev_id, prev_snap) = self
            .find_binding(task_id)
            .map_or((NoteTarget::New, None, None), |b| {
                (b.target(), b.object_id, b.last_saved)
            });
        let outcome = self.archive.save_note(
            target,
            kind,
            timestamp_ms,
            snap.strings().default_note_title(),
            snap.text(),
        );
        match outcome {
            Ok(saved) => {
                self.set_binding(NoteBinding::saved(
                    task_id,
                    Some(saved.object_id()),
                    saved.hash(),
                    digest,
                    saved.revision(),
                ));
            }
            Err(fault) => {
                self.set_binding(NoteBinding::from_parts(
                    task_id,
                    prev_id,
                    BindingState::Failed(fault),
                    prev_snap,
                ));
            }
        }
        true
    }

    #[inline(never)]
    fn restore_previous_bound_note(&mut self, task_id: TaskId, timestamp_ms: u64) -> bool {
        let Some(snap) = self.origin.note_snapshot(task_id) else {
            return false;
        };
        let Some(object_id) = self.object_id(task_id) else {
            return false;
        };
        let Ok(restored) = self.archive.restore_previous(
            object_id,
            timestamp_ms,
            snap.strings().default_note_title(),
        ) else {
            return false;
        };
        let Ok(buffer) = self.archive.load_note::<DEFAULT_DOC_BYTES>(restored.hash()) else {
            return false;
        };
        let digest = ContentHash::of(buffer.as_str().as_bytes());
        if self.origin.load_text(task_id, buffer.as_str()) {
            self.set_binding(NoteBinding::saved(
                task_id,
                Some(restored.object_id()),
                restored.hash(),
                digest,
                restored.revision(),
            ));
            true
        } else {
            false
        }
    }

    fn reconcile_dirty_state(&mut self, task_id: TaskId) {
        let Some(snap) = self.origin.note_snapshot(task_id) else {
            return;
        };
        let current_digest = ContentHash::of(snap.text().as_bytes());
        if let Some(binding) = self.find_binding_mut(task_id) {
            binding.state = match binding.last_saved {
                Some(saved) if saved.content_digest == current_digest => BindingState::Saved,
                _ => BindingState::Unsaved,
            };
        }
    }
}

impl<H: TextDocumentHost, A: NoteArchive, C: HostClock, const SLOTS: usize> AppHost
    for PersistedNotesHost<H, A, C, SLOTS>
{
    fn spawn(&mut self, task_id: TaskId, kind: TaskKind, seed: &str) {
        self.origin.spawn(task_id, kind, seed);
        if kind == TaskKind::Note {
            self.set_binding(NoteBinding::unsaved(task_id));
        } else {
            self.remove_binding(task_id);
        }
    }

    fn despawn(&mut self, task_id: TaskId) {
        self.remove_binding(task_id);
        self.origin.despawn(task_id);
    }

    fn deliver(&mut self, task_id: TaskId, input: AppInput) -> bool {
        if let Some(snap) = self.origin.note_snapshot(task_id) {
            let is_save = input == AppInput::Action(EditorCommands::SAVE_ACTION_ID)
                || matches!(
                    input,
                    AppInput::Char(ch)
                        if DualModeKeymap::new().translate(snap.mode(), TextKey::Char(ch))
                            == Some(EditorAction::Save)
                );
            if is_save {
                return self.save_bound_note(task_id, VersionKind::Checkpoint, self.clock.now_ms());
            }
            if input == AppInput::Action(EditorCommands::PREVIOUS_VERSION_ACTION_ID) {
                return self.restore_previous_bound_note(task_id, self.clock.now_ms());
            }
        }
        let changed = self.origin.deliver(task_id, input);
        if changed {
            self.reconcile_dirty_state(task_id);
        }
        changed
    }

    fn ui_tree(&self, task_id: TaskId) -> Option<Result<UiTree, UiFault>> {
        self.origin.ui_tree(task_id)
    }

    fn command_hints(&self, task_id: TaskId) -> &'static [KeyHint] {
        self.origin.command_hints(task_id)
    }

    fn shortcut_sheet(&self, task_id: TaskId) -> Option<ShortcutSheet> {
        self.origin.shortcut_sheet(task_id)
    }

    fn commands(&self, task_id: TaskId) -> &'static [AppCommandSpec] {
        if self.find_binding(task_id).is_some() {
            let kind = self
                .origin
                .note_snapshot(task_id)
                .map_or(DocumentKind::Prose, NoteSnapshot::doc_kind);
            EditorCommands::new(kind).persisted_specs()
        } else {
            self.origin.commands(task_id)
        }
    }

    fn set_language(&mut self, language: LanguageTag) {
        self.origin.set_language(language);
    }

    fn auto_save(&mut self, task_id: TaskId, now_ms: u64) -> bool {
        let Some(binding) = self.find_binding(task_id) else {
            return false;
        };
        if binding.state == BindingState::Saved {
            return false;
        }
        if binding.object_id.is_none()
            && self
                .origin
                .note_snapshot(task_id)
                .is_some_and(|snap| snap.text().trim().is_empty())
        {
            return false;
        }
        self.save_bound_note(task_id, VersionKind::AutoSave, now_ms)
    }
}

impl<H: TextDocumentHost, A: NoteArchive, C: HostClock, const SLOTS: usize> SaveStatusHost
    for PersistedNotesHost<H, A, C, SLOTS>
{
    fn save_chrome(&self, task_id: TaskId) -> Option<(SaveStatus, EditorMode, EditorStrings)> {
        let status = self.save_status(task_id)?;
        let snap = self.origin.note_snapshot(task_id)?;
        Some((status, snap.mode(), snap.strings()))
    }
}

impl<H, A: ContentTagStore, C, const SLOTS: usize> ContentTagStore
    for PersistedNotesHost<H, A, C, SLOTS>
{
    fn add_tag(&mut self, hash: ContentHash, tag: ContentTag) -> Result<(), CatalogFault> {
        self.archive.add_tag(hash, tag)
    }

    fn remove_tag(&mut self, hash: ContentHash, tag: ContentTag) -> Result<bool, CatalogFault> {
        self.archive.remove_tag(hash, tag)
    }

    fn replace_tag(
        &mut self,
        hash: ContentHash,
        from: ContentTag,
        to: ContentTag,
    ) -> Result<(), CatalogFault> {
        self.archive.replace_tag(hash, from, to)
    }
}

impl<H, A: ContentTitleStore, C, const SLOTS: usize> ContentTitleStore
    for PersistedNotesHost<H, A, C, SLOTS>
{
    fn rename(&mut self, hash: ContentHash, title: ContentTitle) -> Result<(), CatalogFault> {
        self.archive.rename(hash, title)
    }
}

/// Pure presentation [`AppHost`] decorator composing [`AppliedSaveHud`] over `origin.ui_tree` and
/// [`SaveHints`] over `origin.command_hints` for any [`SaveStatusHost`], keeping UI chrome
/// decoupled from storage and persistence logic.
#[derive(Clone, Debug)]
pub struct SaveChromeHost<H> {
    origin: H,
}

impl<H> SaveChromeHost<H> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: H) -> Self {
        Self { origin }
    }

    /// Borrows the wrapped host.
    #[must_use]
    pub const fn inner(&self) -> &H {
        &self.origin
    }

    /// Mutably borrows the wrapped host.
    #[must_use]
    pub fn inner_mut(&mut self) -> &mut H {
        &mut self.origin
    }
}

impl<H: SaveStatusHost> AppHost for SaveChromeHost<H> {
    fn spawn(&mut self, task_id: TaskId, kind: TaskKind, seed: &str) {
        self.origin.spawn(task_id, kind, seed);
    }

    fn despawn(&mut self, task_id: TaskId) {
        self.origin.despawn(task_id);
    }

    fn deliver(&mut self, task_id: TaskId, input: AppInput) -> bool {
        self.origin.deliver(task_id, input)
    }

    fn ui_tree(&self, task_id: TaskId) -> Option<Result<UiTree, UiFault>> {
        let raw = self.origin.ui_tree(task_id)?;
        let Some((status, _, strings)) = self.origin.save_chrome(task_id) else {
            return Some(raw);
        };
        let decorated = match raw {
            Ok(tree) => AppliedSaveHud::new(status, strings).apply(tree),
            Err(fault) => Err(fault),
        };
        Some(decorated)
    }

    fn command_hints(&self, task_id: TaskId) -> &'static [KeyHint] {
        let base = self.origin.command_hints(task_id);
        let Some((status, mode, strings)) = self.origin.save_chrome(task_id) else {
            return base;
        };
        SaveHints::with_strings(StaticHints::new(base), mode, status.is_unsaved(), strings).hints()
    }

    fn shortcut_sheet(&self, task_id: TaskId) -> Option<ShortcutSheet> {
        self.origin.shortcut_sheet(task_id)
    }

    fn commands(&self, task_id: TaskId) -> &'static [AppCommandSpec] {
        self.origin.commands(task_id)
    }

    fn set_language(&mut self, language: LanguageTag) {
        self.origin.set_language(language);
    }

    fn auto_save(&mut self, task_id: TaskId, now_ms: u64) -> bool {
        self.origin.auto_save(task_id, now_ms)
    }
}

type FakeTextSession<const DOC_CAP: usize> =
    EditorSession<ClampedLens<ProseLens>, NullDiagnostics, DOC_CAP, DEFAULT_HISTORY_CAP>;

/// Deterministic zero-heap [`TextDocumentHost`] fake hosting up to `SLOTS` live `EditorSession`
/// instances for isolated unit tests of [`PersistedNotesHost`] and `VerifiedAppHost` stacks.
#[derive(Clone, Debug)]
pub struct FakeTextHost<const SLOTS: usize = 4, const DOC_CAP: usize = DEFAULT_DOC_BYTES> {
    slots: [Option<(TaskId, FakeTextSession<DOC_CAP>)>; SLOTS],
    language: LanguageTag,
}

impl<const SLOTS: usize, const DOC_CAP: usize> FakeTextHost<SLOTS, DOC_CAP> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: [const { None }; SLOTS],
            language: LanguageTag::EN,
        }
    }

    fn find(&self, task_id: TaskId) -> Option<&FakeTextSession<DOC_CAP>> {
        self.slots
            .iter()
            .flatten()
            .find(|(id, _)| *id == task_id)
            .map(|(_, s)| s)
    }

    fn find_mut(&mut self, task_id: TaskId) -> Option<&mut FakeTextSession<DOC_CAP>> {
        self.slots
            .iter_mut()
            .flatten()
            .find(|(id, _)| *id == task_id)
            .map(|(_, s)| s)
    }
}

impl<const SLOTS: usize, const DOC_CAP: usize> Default for FakeTextHost<SLOTS, DOC_CAP> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const SLOTS: usize, const DOC_CAP: usize> AppHost for FakeTextHost<SLOTS, DOC_CAP> {
    fn spawn(&mut self, task_id: TaskId, kind: TaskKind, seed: &str) {
        if kind != TaskKind::Note {
            return;
        }
        let buf = TextBuffer::<DOC_CAP>::parse(seed).unwrap_or_else(|_| TextBuffer::empty());
        let mut session = EditorSession::open(
            buf,
            DocumentKind::Prose,
            ClampedLens::new(ProseLens::new()),
            NullDiagnostics::new(),
        );
        session.set_language(self.language);
        if let Some(existing) = self.find_mut(task_id) {
            *existing = session;
            return;
        }
        if let Some(empty) = self.slots.iter_mut().find(|s| s.is_none()) {
            *empty = Some((task_id, session));
        }
    }

    fn despawn(&mut self, task_id: TaskId) {
        for slot in &mut self.slots {
            if slot.as_ref().is_some_and(|(id, _)| *id == task_id) {
                *slot = None;
            }
        }
    }

    fn deliver(&mut self, task_id: TaskId, input: AppInput) -> bool {
        let Some(session) = self.find_mut(task_id) else {
            return false;
        };
        let key = match input {
            AppInput::Char(ch) => TextKey::Char(ch),
            AppInput::Backspace => TextKey::Backspace,
            AppInput::Delete => TextKey::Delete,
            AppInput::Enter => TextKey::Enter,
            AppInput::Tab => return false,
            AppInput::Escape => TextKey::Escape,
            AppInput::Home => TextKey::Home,
            AppInput::End => TextKey::End,
            AppInput::ArrowUp => TextKey::Up,
            AppInput::ArrowDown => TextKey::Down,
            AppInput::ArrowLeft => TextKey::Left,
            AppInput::ArrowRight => TextKey::Right,
            AppInput::Action(action_id) => {
                return EditorCommands::new(session.doc_kind()).dispatch(session, action_id);
            }
            AppInput::Gamepad(_) => return false,
        };
        DualModeKeymap::new()
            .translate(session.mode(), key)
            .is_some_and(|action| {
                !matches!(action, EditorAction::Save) && session.apply(action).is_ok()
            })
    }

    fn ui_tree(&self, task_id: TaskId) -> Option<Result<UiTree, UiFault>> {
        let session = self.find(task_id)?;
        let hud = session.hud();
        Some(ModeHudUi::new(TextViewportUi::new(session, DEFAULT_VIEWPORT_LINES), hud).ui_tree())
    }

    fn command_hints(&self, task_id: TaskId) -> &'static [KeyHint] {
        self.find(task_id).map_or(&[], EditorSession::command_hints)
    }

    fn shortcut_sheet(&self, task_id: TaskId) -> Option<ShortcutSheet> {
        self.find(task_id).map(EditorSession::shortcut_sheet)
    }

    fn commands(&self, task_id: TaskId) -> &'static [AppCommandSpec] {
        self.find(task_id)
            .map_or(&[], |s| EditorCommands::new(s.doc_kind()).specs())
    }

    fn set_language(&mut self, language: LanguageTag) {
        self.language = language;
        for (_, session) in self.slots.iter_mut().flatten() {
            session.set_language(language);
        }
    }
}

impl<const SLOTS: usize, const DOC_CAP: usize> TextDocumentHost for FakeTextHost<SLOTS, DOC_CAP> {
    fn note_snapshot(&self, task_id: TaskId) -> Option<NoteSnapshot<'_>> {
        let session = self.find(task_id)?;
        Some(NoteSnapshot::new(
            session.text(),
            session.mode(),
            session.doc_kind(),
            session.strings(),
        ))
    }

    fn load_text(&mut self, task_id: TaskId, text: &str) -> bool {
        let lang = self.language;
        let Some(session) = self.find_mut(task_id) else {
            return false;
        };
        let Ok(buf) = TextBuffer::<DOC_CAP>::parse(text) else {
            return false;
        };
        let mut loaded = EditorSession::open(
            buf,
            DocumentKind::Prose,
            ClampedLens::new(ProseLens::new()),
            NullDiagnostics::new(),
        );
        loaded.set_language(lang);
        *session = loaded;
        true
    }
}
