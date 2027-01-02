//! Hardware-blind desktop app hosting, ADR-002 content-addressed archive envelopes (`R15`),
//! zero-heap `.bss`/stack storage slots, and [`HostedApps`] facade.

use core::cell::RefCell;

use badger_abi::LanguageTag;
use badger_calc::{BudgetedEvaluator, CalcSession, ParsedEvaluator};
use badger_compositor::{
    AppCommandSpec, AppHost, AppInput, ArcadeGame, AutoSaveHost, CardTags, ErrorNoticeKind,
    KeyHint, MediaSurfaceSource, SharedClock, ShortcutSheet, SurfaceGrant, TickEffect, UiFault,
    UiLimits, UiTree, UiTreeSource, VerifiedAppHost, VerticalDirection,
};
use badger_intent::{
    text_matches_needle, CommandText, ContentBodySearch, ContentTarget, StandardVerb,
};
use badger_kart::{BadgerKartSession, BadgerKartStrings};
use badger_maze::{BadgerMazeSession, HighScoreTable, HIGH_SCORE_WIRE_BYTES};
use badger_storage::{
    CatalogFault, ContentCatalog, ContentHash, ContentTag, ContentTagStore, ContentTitle,
    ContentTitleStore, ObjectId, ObjectStore, RetainedVersionStore, RootId, SharedObjectStore,
    StoreContentIndex, StoreVersionedObjects, VersionHistory, VersionKind,
};
use badger_store::StoreFault;
use badger_text::{
    ClampedLens, Clipboard, DiagnosticList, DocumentKind, DocumentStoreFault, DualModeKeymap,
    EditorAction, EditorCommands, EditorSession, GuardedNoteArchive, Keymap, ModeHudUi,
    NoteArchive, NoteSnapshot, NoteTarget, NullDiagnostics, PersistedNotesHost, ProseLens,
    RingDocumentLog, SaveChromeHost, SaveStatus, SavedNote, TextBuffer, TextDocumentHost, TextKey,
    TextViewportUi, VersionedNoteArchive, ViewState, DEFAULT_NOTE_AUTOSAVE_RETENTION,
    DEFAULT_VIEWPORT_LINES,
};
use badger_workspace::{TaskId, TaskKind, Workspace, MAX_WORKSPACE_TASKS};
use bomber_badger::{BomberBadgerSession, BomberBadgerStrings};

use crate::intent::StorageErrorNotice;
use crate::library::{
    ContentLibraryUi, ContentOpenRequest, LibraryAction, LibraryBrowser, LibraryNotice,
    LibraryUiStrings,
};
use crate::operator::{OperatorConsoleApp, OperatorNotice, OperatorRequest, OperatorUserList};
use crate::settings::{
    AccessibilitySettingsUi, DisplayPreservingSettings, HostUiStrings, RealmSettingsStore,
    SettingsItem, SettingsStore, SharedSettings,
};

/// Deterministic `badger-store` catalog root ID for user notes persisted across reboots.
pub const NOTE_CATALOG_ROOT: RootId = RootId::new(0x0002_0001);
/// Deterministic `badger-store` OS-wide version registry root ID persisted across reboots.
pub const NOTE_VERSION_ROOT: RootId = RootId::new(0x0002_0002);
/// Deterministic `badger-store` root ID for Badger Maze persistent save data (Hall of Fame).
pub const BADGER_MAZE_DATA_ROOT: RootId = RootId::new(0x0003_0001);
/// Deterministic `badger-store` root ID for Bomber Badger persistent save data.
pub const BOMBER_BADGER_DATA_ROOT: RootId = RootId::new(0x0003_0002);

type SharedStore<'a> = SharedObjectStore<'a, dyn ObjectStore + 'a>;
type RawArchive<'a> = VersionedNoteArchive<
    RetainedVersionStore<StoreVersionedObjects<SharedStore<'a>>>,
    StoreContentIndex<SharedStore<'a>>,
>;

/// Single named envelope encapsulating the ADR-002 versioned + guarded note archive (`R15`).
pub struct DesktopNoteArchive<'a> {
    store: &'a RefCell<dyn ObjectStore + 'a>,
    inner: GuardedNoteArchive<RawArchive<'a>, RingDocumentLog<16>>,
}

impl<'a> DesktopNoteArchive<'a> {
    #[inline(never)]
    fn build_inner(
        store: &'a RefCell<dyn ObjectStore + 'a>,
    ) -> Result<GuardedNoteArchive<RawArchive<'a>, RingDocumentLog<16>>, DocumentStoreFault> {
        let raw_versions =
            StoreVersionedObjects::open(SharedObjectStore::new(store), NOTE_VERSION_ROOT)
                .map_err(DocumentStoreFault::Version)?;
        let versions = RetainedVersionStore::new(raw_versions, DEFAULT_NOTE_AUTOSAVE_RETENTION);
        let index = StoreContentIndex::new(SharedObjectStore::new(store), NOTE_CATALOG_ROOT);
        let versioned = VersionedNoteArchive::open(versions, index)?;
        Ok(GuardedNoteArchive::new(
            versioned,
            1024,
            RingDocumentLog::empty(),
        ))
    }

    fn open(store: &'a RefCell<dyn ObjectStore + 'a>) -> Result<Self, DocumentStoreFault> {
        let inner = Self::build_inner(store)?;
        Ok(Self { store, inner })
    }

    #[inline(never)]
    fn reload(&mut self) -> Result<(), DocumentStoreFault> {
        self.inner = Self::build_inner(self.store)?;
        Ok(())
    }
}

impl NoteArchive for DesktopNoteArchive<'_> {
    fn save_note(
        &mut self,
        target: NoteTarget,
        kind: VersionKind,
        timestamp_ms: u64,
        fallback_title: &str,
        text: &str,
    ) -> Result<SavedNote, DocumentStoreFault> {
        self.inner
            .save_note(target, kind, timestamp_ms, fallback_title, text)
    }

    fn restore_previous(
        &mut self,
        object_id: ObjectId,
        timestamp_ms: u64,
        fallback_title: &str,
    ) -> Result<SavedNote, DocumentStoreFault> {
        self.inner
            .restore_previous(object_id, timestamp_ms, fallback_title)
    }

    fn load_note_bytes(
        &mut self,
        hash: ContentHash,
        out: &mut [u8],
    ) -> Result<usize, DocumentStoreFault> {
        self.inner.load_note_bytes(hash, out)
    }

    fn object_id_for(&self, hash: ContentHash) -> Option<ObjectId> {
        self.inner.object_id_for(hash)
    }

    fn history(&self, object_id: ObjectId) -> VersionHistory {
        self.inner.history(object_id)
    }

    fn catalog(&self) -> &ContentCatalog {
        self.inner.catalog()
    }
}

impl ContentTagStore for DesktopNoteArchive<'_> {
    fn add_tag(&mut self, hash: ContentHash, tag: ContentTag) -> Result<(), CatalogFault> {
        self.inner.add_tag(hash, tag)
    }

    fn remove_tag(&mut self, hash: ContentHash, tag: ContentTag) -> Result<bool, CatalogFault> {
        self.inner.remove_tag(hash, tag)
    }

    fn replace_tag(
        &mut self,
        hash: ContentHash,
        from: ContentTag,
        to: ContentTag,
    ) -> Result<(), CatalogFault> {
        self.inner.replace_tag(hash, from, to)
    }
}

impl ContentTitleStore for DesktopNoteArchive<'_> {
    fn rename(&mut self, hash: ContentHash, title: ContentTitle) -> Result<(), CatalogFault> {
        self.inner.rename(hash, title)
    }
}

/// Zero-heap [`ContentBodySearch`] scanning persisted UTF-8 note objects in `badger-store`
/// strictly on explicit `search <text>` / `suche <text>` queries (100% offline).
#[derive(Clone, Copy)]
pub struct StoreBodySearch<'a> {
    store: SharedStore<'a>,
}

impl<'a> StoreBodySearch<'a> {
    /// Code-free primary constructor binding `store`.
    #[must_use]
    pub const fn new(store: &'a RefCell<dyn ObjectStore + 'a>) -> Self {
        Self {
            store: SharedObjectStore::new(store),
        }
    }
}

impl ContentBodySearch for StoreBodySearch<'_> {
    fn body_matches(&self, hash: ContentHash, needle: &str) -> bool {
        let mut store = self.store;
        let mut buf = [0u8; 1024];
        let Ok(len) = store.read_object(hash, &mut buf) else {
            return false;
        };
        core::str::from_utf8(&buf[..len]).is_ok_and(|text| text_matches_needle(text, needle))
    }
}

/// Full zero-heap text editor session hosted inside [`LocalAppHost`].
type BareMetalTextSession = EditorSession<ClampedLens<ProseLens>, NullDiagnostics, 1024, 8>;

/// One isolated app instance hosted in [`LocalAppHost`].
#[derive(Clone, Copy)]
#[allow(clippy::large_enum_variant)]
enum LocalApp {
    Settings,
    Calculator(CalcSession<BudgetedEvaluator<ParsedEvaluator>, 4>),
    Text(BareMetalTextSession),
    BadgerMaze(BadgerMazeSession),
    BomberBadger(BomberBadgerSession),
    BadgerKart(BadgerKartSession),
}

impl LocalApp {
    fn as_game(&self) -> Option<&dyn ArcadeGame> {
        match self {
            Self::BadgerMaze(game) => Some(game),
            Self::BomberBadger(game) => Some(game),
            Self::BadgerKart(game) => Some(game),
            Self::Settings | Self::Calculator(_) | Self::Text(_) => None,
        }
    }

    fn as_game_mut(&mut self) -> Option<&mut dyn ArcadeGame> {
        match self {
            Self::BadgerMaze(game) => Some(game),
            Self::BomberBadger(game) => Some(game),
            Self::BadgerKart(game) => Some(game),
            Self::Settings | Self::Calculator(_) | Self::Text(_) => None,
        }
    }

    fn surface_grant(&self) -> SurfaceGrant {
        if self.as_game().is_some() {
            SurfaceGrant::Media
        } else {
            SurfaceGrant::DeclarativeOnly
        }
    }

    fn media_surface(&self) -> Option<&dyn MediaSurfaceSource> {
        self.as_game().map(|game| game as &dyn MediaSurfaceSource)
    }

    fn tick_at(&mut self, now_ms: u64) -> TickEffect {
        self.as_game_mut()
            .map_or(TickEffect::Idle, |game| game.tick_effect(now_ms))
    }

    fn suspend_clock(&mut self) {
        if let Some(game) = self.as_game_mut() {
            game.suspend_clock();
        }
    }

    fn mix_audio(&mut self, out: &mut [[i16; 2]]) {
        if let Some(game) = self.as_game_mut() {
            game.mix_stereo_i16(out);
        } else {
            out.fill([0, 0]);
        }
    }
}

/// Fixed-capacity slot binding one [`TaskId`] to its isolated [`LocalApp`] instance.
#[derive(Clone, Copy)]
pub struct AppSlot {
    task_id: TaskId,
    app: LocalApp,
}

impl AppSlot {
    const fn new(task_id: TaskId, app: LocalApp) -> Self {
        Self { task_id, app }
    }
}

/// Replaceable in-process [`AppHost`] isolating one [`LocalApp`] instance per [`TaskId`].
pub struct LocalAppHost<'a, const MAX_SLOTS: usize = MAX_WORKSPACE_TASKS> {
    settings: &'a SharedSettings,
    clipboard: Clipboard,
    connected_gamepads: u8,
    store: Option<&'a RefCell<dyn ObjectStore + 'a>>,
    slots: &'a mut [Option<AppSlot>; MAX_SLOTS],
}

impl<'a, const MAX_SLOTS: usize> LocalAppHost<'a, MAX_SLOTS> {
    const fn new(
        settings: &'a SharedSettings,
        clipboard: Clipboard,
        store: Option<&'a RefCell<dyn ObjectStore + 'a>>,
        slots: &'a mut [Option<AppSlot>; MAX_SLOTS],
    ) -> Self {
        Self {
            settings,
            clipboard,
            connected_gamepads: 0,
            store,
            slots,
        }
    }

    const fn with_store(
        settings: &'a SharedSettings,
        store: &'a RefCell<dyn ObjectStore + 'a>,
        slots: &'a mut [Option<AppSlot>; MAX_SLOTS],
    ) -> Self {
        Self::new(settings, Clipboard::empty(), Some(store), slots)
    }

    fn load_badger_maze_scores(&self) -> HighScoreTable {
        let Some(store_cell) = self.store else {
            return HighScoreTable::empty();
        };
        let mut store = store_cell.borrow_mut();
        let Some(root) = store.resolve_root(BADGER_MAZE_DATA_ROOT) else {
            return HighScoreTable::empty();
        };
        let mut buf = [0u8; HIGH_SCORE_WIRE_BYTES];
        match store.read_object(root, &mut buf) {
            Ok(len) => HighScoreTable::decode(&buf[..len]).unwrap_or_else(HighScoreTable::empty),
            Err(_) => HighScoreTable::empty(),
        }
    }

    fn save_badger_maze_scores(&self, table: HighScoreTable) {
        let Some(store_cell) = self.store else {
            return;
        };
        let wire = table.encode();
        let mut store = store_cell.borrow_mut();
        let stage_and_commit = |s: &mut dyn ObjectStore| -> Result<(), StoreFault> {
            let hash = s.put_object(&wire)?;
            s.set_root(BADGER_MAZE_DATA_ROOT, hash)?;
            let _ = s.commit()?;
            Ok(())
        };
        if matches!(
            stage_and_commit(&mut *store),
            Err(StoreFault::ReserveExhausted)
        ) {
            store.discard_batch();
            if store.collect_garbage().is_ok() {
                let _ = stage_and_commit(&mut *store);
            }
        }
    }

    fn reset(&mut self) {
        self.settings.reset();
        self.clipboard = Clipboard::empty();
        self.slots.fill(None);
    }

    fn set_connected_gamepads(&mut self, mask: u8) {
        self.connected_gamepads = mask & 0x0F;
        for slot in self.slots.iter_mut().flatten() {
            if let Some(game) = slot.app.as_game_mut() {
                game.set_connected_gamepads(self.connected_gamepads);
            }
        }
    }

    fn broadcast_clipboard(&mut self, clipboard: Clipboard) {
        self.clipboard = clipboard;
        for slot in self.slots.iter_mut().flatten() {
            if let LocalApp::Text(session) = &mut slot.app {
                session.sync_clipboard(clipboard);
            }
        }
    }

    fn find_slot(&self, task_id: TaskId) -> Option<&AppSlot> {
        self.slots
            .iter()
            .flatten()
            .find(|slot| slot.task_id == task_id)
    }

    fn find_slot_mut(&mut self, task_id: TaskId) -> Option<&mut AppSlot> {
        self.slots
            .iter_mut()
            .flatten()
            .find(|slot| slot.task_id == task_id)
    }

    fn surface_grant(&self, task_id: TaskId) -> SurfaceGrant {
        self.find_slot(task_id)
            .map_or(SurfaceGrant::DeclarativeOnly, |slot| {
                slot.app.surface_grant()
            })
    }

    fn media_surface(&self, task_id: TaskId) -> Option<&dyn MediaSurfaceSource> {
        self.find_slot(task_id)?.app.media_surface()
    }

    fn tick_active(&mut self, active: Option<TaskId>, now_ms: u64) -> TickEffect {
        let mut effect = TickEffect::Idle;
        for slot in self.slots.iter_mut().flatten() {
            if Some(slot.task_id) == active {
                effect = effect.merge(slot.app.tick_at(now_ms));
            } else {
                slot.app.suspend_clock();
            }
        }
        effect
    }

    fn mix_audio_for(&mut self, active: Option<TaskId>, out: &mut [[i16; 2]]) {
        if let Some(slot) = active.and_then(|id| self.find_slot_mut(id)) {
            slot.app.mix_audio(out);
        } else {
            out.fill([0, 0]);
        }
    }
}

impl<const MAX_SLOTS: usize> AppHost for LocalAppHost<'_, MAX_SLOTS> {
    fn spawn(&mut self, task_id: TaskId, kind: TaskKind, seed: &str) {
        let app = match kind {
            TaskKind::Settings => LocalApp::Settings,
            TaskKind::Calculator => LocalApp::Calculator(CalcSession::seeded(
                seed,
                BudgetedEvaluator::new(ParsedEvaluator::new(), 1024),
            )),
            TaskKind::Note => {
                let buf = TextBuffer::<1024>::parse(seed).unwrap_or_else(|_| TextBuffer::empty());
                let mut session = EditorSession::new(
                    buf,
                    ViewState::initial(DocumentKind::Prose),
                    ClampedLens::new(ProseLens::new()),
                    NullDiagnostics::new(),
                    DiagnosticList::empty(),
                );
                session.sync_clipboard(self.clipboard);
                session.set_language(self.settings.get().language());
                LocalApp::Text(session)
            }
            TaskKind::BadgerMaze => {
                let scores = self.load_badger_maze_scores();
                LocalApp::BadgerMaze(BadgerMazeSession::with_language_and_high_scores(
                    self.settings.get().language(),
                    scores,
                ))
            }
            TaskKind::BomberBadger => {
                LocalApp::BomberBadger(BomberBadgerSession::with_language_and_gamepads(
                    self.settings.get().language(),
                    self.connected_gamepads,
                ))
            }
            TaskKind::BadgerKart => {
                LocalApp::BadgerKart(BadgerKartSession::with_language_and_gamepads(
                    self.settings.get().language(),
                    self.connected_gamepads,
                ))
            }
            _ => return,
        };
        if let Some(existing) = self.find_slot_mut(task_id) {
            existing.app = app;
            return;
        }
        if let Some(empty) = self.slots.iter_mut().find(|slot| slot.is_none()) {
            *empty = Some(AppSlot::new(task_id, app));
        }
    }

    fn despawn(&mut self, task_id: TaskId) {
        for slot in self.slots.iter_mut() {
            if slot.is_some_and(|s| s.task_id == task_id) {
                *slot = None;
            }
        }
    }

    fn deliver(&mut self, task_id: TaskId, input: AppInput) -> bool {
        let Some(slot) = self.find_slot_mut(task_id) else {
            return false;
        };
        match &mut slot.app {
            LocalApp::Calculator(calc) => match input {
                AppInput::Action(id) => calc.apply_action(id),
                AppInput::Char('c' | 'C') => {
                    calc.clear();
                    true
                }
                AppInput::Char(ch) => calc.push_char(ch),
                AppInput::Backspace | AppInput::Delete => calc.backspace(),
                AppInput::Enter => {
                    let _ = calc.commit();
                    true
                }
                AppInput::Escape
                | AppInput::Tab
                | AppInput::Home
                | AppInput::End
                | AppInput::ArrowUp
                | AppInput::ArrowDown
                | AppInput::ArrowLeft
                | AppInput::ArrowRight
                | AppInput::Gamepad(_) => false,
            },
            LocalApp::Text(session) => {
                let text_key = match input {
                    AppInput::Char(ch) => TextKey::Char(ch),
                    AppInput::Backspace => TextKey::Backspace,
                    AppInput::Delete => TextKey::Delete,
                    AppInput::Enter => TextKey::Enter,
                    AppInput::Tab | AppInput::Gamepad(_) => return false,
                    AppInput::Escape => TextKey::Escape,
                    AppInput::Home => TextKey::Home,
                    AppInput::End => TextKey::End,
                    AppInput::ArrowUp => TextKey::Up,
                    AppInput::ArrowDown => TextKey::Down,
                    AppInput::ArrowLeft => TextKey::Left,
                    AppInput::ArrowRight => TextKey::Right,
                    AppInput::Action(action_id) => {
                        let before_clip = session.clipboard();
                        let handled =
                            EditorCommands::new(session.doc_kind()).dispatch(session, action_id);
                        let after_clip = session.clipboard();
                        if after_clip != before_clip {
                            self.broadcast_clipboard(after_clip);
                        }
                        return handled;
                    }
                };
                if let Some(action) = DualModeKeymap::new().translate(session.mode(), text_key) {
                    if matches!(action, EditorAction::Save) {
                        return false;
                    }
                    let before_clip = session.clipboard();
                    let applied = session.apply(action).is_ok();
                    let after_clip = session.clipboard();
                    if after_clip != before_clip {
                        self.broadcast_clipboard(after_clip);
                    }
                    applied
                } else {
                    false
                }
            }
            LocalApp::Settings => match input {
                AppInput::ArrowUp | AppInput::Char('w' | 'W') => {
                    self.settings
                        .set(self.settings.get().step(VerticalDirection::Up));
                    true
                }
                AppInput::ArrowDown | AppInput::Tab | AppInput::Char('s' | 'S') => {
                    self.settings
                        .set(self.settings.get().step(VerticalDirection::Down));
                    true
                }
                AppInput::Enter
                | AppInput::ArrowLeft
                | AppInput::ArrowRight
                | AppInput::Char('a' | 'A' | 'd' | 'D') => {
                    let before_lang = self.settings.get().language();
                    let next = self.settings.get().toggle_selected();
                    self.settings.set(next);
                    if next.language() != before_lang {
                        self.set_language(next.language());
                    }
                    true
                }
                AppInput::Action(1) => {
                    self.settings.set(
                        self.settings
                            .get()
                            .with_selected(SettingsItem::Theme)
                            .cycle_theme(),
                    );
                    true
                }
                AppInput::Action(2) => {
                    self.settings.set(
                        self.settings
                            .get()
                            .with_selected(SettingsItem::TextSize)
                            .cycle_text_scale(),
                    );
                    true
                }
                AppInput::Action(3) => {
                    let next = self
                        .settings
                        .get()
                        .with_selected(SettingsItem::Language)
                        .cycle_language();
                    self.settings.set(next);
                    self.set_language(next.language());
                    true
                }
                AppInput::Action(4) => {
                    self.settings.set(
                        self.settings
                            .get()
                            .with_selected(SettingsItem::Keyboard)
                            .cycle_keyboard(),
                    );
                    true
                }
                _ => false,
            },
            LocalApp::BadgerMaze(game) => {
                let changed = game.handle_input(input);
                let dirty = game.take_dirty_high_scores();
                if let Some(table) = dirty {
                    self.save_badger_maze_scores(table);
                }
                changed
            }
            LocalApp::BomberBadger(game) => game.handle_input(input),
            LocalApp::BadgerKart(game) => game.handle_input(input),
        }
    }

    fn ui_tree(&self, task_id: TaskId) -> Option<Result<UiTree, UiFault>> {
        let slot = self.find_slot(task_id)?;
        match &slot.app {
            LocalApp::Settings => Some(AccessibilitySettingsUi::new(self.settings.get()).ui_tree()),
            LocalApp::Calculator(calc) => {
                let mut copy = *calc;
                Some(copy.ui_tree())
            }
            LocalApp::Text(session) => {
                let hud = session.hud();
                Some(
                    ModeHudUi::new(TextViewportUi::new(session, DEFAULT_VIEWPORT_LINES), hud)
                        .ui_tree(),
                )
            }
            LocalApp::BadgerMaze(game) => Some(game.ui_tree()),
            LocalApp::BomberBadger(game) => Some(game.ui_tree()),
            LocalApp::BadgerKart(game) => Some(game.ui_tree()),
        }
    }

    fn command_hints(&self, task_id: TaskId) -> &'static [KeyHint] {
        let Some(slot) = self.find_slot(task_id) else {
            return &[];
        };
        let strings = HostUiStrings::for_language(self.settings.get().language());
        match &slot.app {
            LocalApp::Text(session) => session.command_hints(),
            LocalApp::Calculator(_) => strings.calc_sheet.entries(),
            LocalApp::Settings => strings.settings_sheet.entries(),
            LocalApp::BadgerMaze(game) => game.command_hints(),
            LocalApp::BomberBadger(game) => BomberBadgerStrings::command_hints(game.language()),
            LocalApp::BadgerKart(game) => BadgerKartStrings::command_hints(game.language()),
        }
    }

    fn shortcut_sheet(&self, task_id: TaskId) -> Option<ShortcutSheet> {
        let strings = HostUiStrings::for_language(self.settings.get().language());
        let slot = self.find_slot(task_id)?;
        match &slot.app {
            LocalApp::Text(session) => Some(session.shortcut_sheet()),
            LocalApp::Calculator(_) => Some(strings.calc_sheet),
            LocalApp::Settings => Some(strings.settings_sheet),
            LocalApp::BadgerMaze(game) => Some(game.shortcut_sheet()),
            LocalApp::BomberBadger(game) => {
                Some(BomberBadgerStrings::shortcut_sheet(game.language()))
            }
            LocalApp::BadgerKart(game) => Some(BadgerKartStrings::shortcut_sheet(game.language())),
        }
    }

    fn commands(&self, task_id: TaskId) -> &'static [AppCommandSpec] {
        let Some(slot) = self.find_slot(task_id) else {
            return &[];
        };
        match &slot.app {
            LocalApp::Text(session) => EditorCommands::new(session.doc_kind()).specs(),
            LocalApp::Calculator(_)
            | LocalApp::Settings
            | LocalApp::BadgerMaze(_)
            | LocalApp::BomberBadger(_)
            | LocalApp::BadgerKart(_) => &[],
        }
    }

    fn set_language(&mut self, language: LanguageTag) {
        self.settings
            .set(self.settings.get().with_language(language));
        for slot in self.slots.iter_mut().flatten() {
            match &mut slot.app {
                LocalApp::Text(session) => session.set_language(language),
                LocalApp::BadgerMaze(game) => game.set_language(language),
                LocalApp::BomberBadger(game) => game.set_language(language),
                LocalApp::BadgerKart(game) => game.set_language(language),
                LocalApp::Settings | LocalApp::Calculator(_) => {}
            }
        }
    }
}

impl<const MAX_SLOTS: usize> TextDocumentHost for LocalAppHost<'_, MAX_SLOTS> {
    fn note_snapshot(&self, task_id: TaskId) -> Option<NoteSnapshot<'_>> {
        let slot = self.find_slot(task_id)?;
        match &slot.app {
            LocalApp::Text(session) => Some(NoteSnapshot::new(
                session.text(),
                session.mode(),
                session.doc_kind(),
                session.strings(),
            )),
            LocalApp::Calculator(_)
            | LocalApp::Settings
            | LocalApp::BadgerMaze(_)
            | LocalApp::BomberBadger(_)
            | LocalApp::BadgerKart(_) => None,
        }
    }

    fn load_text(&mut self, task_id: TaskId, text: &str) -> bool {
        if !self
            .find_slot(task_id)
            .is_some_and(|slot| matches!(slot.app, LocalApp::Text(_)))
        {
            return false;
        }
        self.spawn(task_id, TaskKind::Note, text);
        true
    }
}

type PersistedNoteHost<'a> = PersistedNotesHost<
    LocalAppHost<'a>,
    DesktopNoteArchive<'a>,
    &'a SharedClock,
    MAX_WORKSPACE_TASKS,
>;

/// Named envelope encapsulating [`SaveChromeHost`] over [`PersistedNoteHost`] (`R15`) with
/// cohesive domain methods so callers never chain `.inner().inner()`.
pub struct ChromedNoteHost<'a> {
    inner: SaveChromeHost<PersistedNoteHost<'a>>,
}

impl<'a> ChromedNoteHost<'a> {
    const fn from_inner(inner: SaveChromeHost<PersistedNoteHost<'a>>) -> Self {
        Self { inner }
    }

    const fn new(persisted: PersistedNoteHost<'a>) -> Self {
        Self::from_inner(SaveChromeHost::new(persisted))
    }

    fn save_status(&self, task_id: TaskId) -> Option<SaveStatus> {
        self.inner.inner().save_status(task_id)
    }

    fn content_hash(&self, task_id: TaskId) -> Option<ContentHash> {
        self.inner.inner().content_hash(task_id)
    }

    fn note_text(&self, task_id: TaskId) -> Option<&str> {
        self.inner
            .inner()
            .inner()
            .note_snapshot(task_id)
            .map(NoteSnapshot::text)
    }

    fn catalog(&self) -> &ContentCatalog {
        self.inner.inner().catalog()
    }

    fn history(&self, task_id: TaskId) -> VersionHistory {
        self.inner.inner().history(task_id)
    }

    fn add_tag(&mut self, hash: ContentHash, tag: ContentTag) -> Result<(), CatalogFault> {
        self.inner.inner_mut().add_tag(hash, tag)
    }

    fn remove_tag(&mut self, hash: ContentHash, tag: ContentTag) -> Result<bool, CatalogFault> {
        self.inner.inner_mut().remove_tag(hash, tag)
    }

    fn replace_tag(
        &mut self,
        hash: ContentHash,
        from: ContentTag,
        to: ContentTag,
    ) -> Result<(), CatalogFault> {
        self.inner.inner_mut().replace_tag(hash, from, to)
    }

    fn rename(&mut self, hash: ContentHash, title: ContentTitle) -> Result<(), CatalogFault> {
        self.inner.inner_mut().rename(hash, title)
    }

    fn open_saved_note<const CAP: usize>(
        &mut self,
        task_id: TaskId,
        hash: ContentHash,
    ) -> Result<(), DocumentStoreFault> {
        self.inner.inner_mut().open_saved_note::<CAP>(task_id, hash)
    }

    fn reset_notes(&mut self) {
        let persisted = self.inner.inner_mut();
        persisted.clear_bindings();
        persisted.inner_mut().reset();
    }

    fn reload_archive(&mut self) -> Result<(), DocumentStoreFault> {
        self.inner.inner_mut().archive_mut().reload()
    }

    fn local(&self) -> &LocalAppHost<'a> {
        self.inner.inner().inner()
    }

    fn local_mut(&mut self) -> &mut LocalAppHost<'a> {
        self.inner.inner_mut().inner_mut()
    }

    fn surface_grant(&self, task_id: TaskId) -> SurfaceGrant {
        self.local().surface_grant(task_id)
    }

    fn media_surface(&self, task_id: TaskId) -> Option<&dyn MediaSurfaceSource> {
        self.local().media_surface(task_id)
    }

    fn tick_active(&mut self, active: Option<TaskId>, now_ms: u64) -> TickEffect {
        self.local_mut().tick_active(active, now_ms)
    }

    fn mix_audio_for(&mut self, active: Option<TaskId>, out: &mut [[i16; 2]]) {
        self.local_mut().mix_audio_for(active, out);
    }
}

impl AppHost for ChromedNoteHost<'_> {
    fn spawn(&mut self, task_id: TaskId, kind: TaskKind, seed: &str) {
        self.inner.spawn(task_id, kind, seed);
    }

    fn despawn(&mut self, task_id: TaskId) {
        self.inner.despawn(task_id);
    }

    fn deliver(&mut self, task_id: TaskId, input: AppInput) -> bool {
        self.inner.deliver(task_id, input)
    }

    fn ui_tree(&self, task_id: TaskId) -> Option<Result<UiTree, UiFault>> {
        self.inner.ui_tree(task_id)
    }

    fn command_hints(&self, task_id: TaskId) -> &'static [KeyHint] {
        self.inner.command_hints(task_id)
    }

    fn shortcut_sheet(&self, task_id: TaskId) -> Option<ShortcutSheet> {
        self.inner.shortcut_sheet(task_id)
    }

    fn commands(&self, task_id: TaskId) -> &'static [AppCommandSpec] {
        self.inner.commands(task_id)
    }

    fn set_language(&mut self, language: LanguageTag) {
        self.inner.set_language(language);
    }

    fn auto_save(&mut self, task_id: TaskId, now_ms: u64) -> bool {
        self.inner.auto_save(task_id, now_ms)
    }
}

/// Auto-saving, chrome-decorated app host type alias backed by `&'a mut dyn DesktopArchive`.
pub type AutoSavedHost<'a> =
    AutoSaveHost<ChromedNoteHost<'a>, &'a SharedClock, MAX_WORKSPACE_TASKS>;

/// Pure `#![forbid(unsafe_code)]`, zero-heap backing slots holding shared settings, clock,
/// and per-task app instances (can live in bare-metal `.bss` or on a host test stack).
pub struct DesktopStorageSlots {
    settings: SharedSettings,
    clock: SharedClock,
    app_slots: [Option<AppSlot>; MAX_WORKSPACE_TASKS],
}

impl DesktopStorageSlots {
    /// Code-free `const` constructor suitable for static `.bss` or stack placement.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            settings: SharedSettings::standard(),
            clock: SharedClock::new(0),
            app_slots: [None; MAX_WORKSPACE_TASKS],
        }
    }
}

impl Default for DesktopStorageSlots {
    fn default() -> Self {
        Self::new()
    }
}

/// Companion zero-heap slot holding the mounted [`AutoSavedHost`] without stack copies (`R8`).
pub struct DesktopHostSlot<'a> {
    host: Option<AutoSavedHost<'a>>,
}

impl DesktopHostSlot<'_> {
    /// Code-free `const` constructor suitable for static `.bss` or stack placement.
    #[must_use]
    pub const fn new() -> Self {
        Self { host: None }
    }
}

impl Default for DesktopHostSlot<'_> {
    fn default() -> Self {
        Self::new()
    }
}

/// Mounted hardware-blind desktop host paired with its injected monotonic clock, shared settings,
/// and offline full-text body search handle.
pub struct MountedDesktop<'a> {
    pub(crate) host: &'a mut AutoSavedHost<'a>,
    pub(crate) clock: &'a SharedClock,
    pub(crate) settings: &'a SharedSettings,
    pub(crate) body_search: StoreBodySearch<'a>,
}

impl<'a> MountedDesktop<'a> {
    /// Mounts a full ADR-002 versioned & auto-saved desktop host over `store` inside caller-owned
    /// `storage` and `host_slot` without heap allocation or `unsafe` (`R8`, `R15`).
    #[inline(never)]
    pub fn mount(
        store: &'a RefCell<dyn ObjectStore + 'a>,
        storage: &'a mut DesktopStorageSlots,
        host_slot: &'a mut DesktopHostSlot<'a>,
    ) -> Result<Self, DocumentStoreFault> {
        let DesktopStorageSlots {
            settings,
            clock,
            app_slots,
        } = storage;
        let archive = DesktopNoteArchive::open(store)?;
        let settings_ref: &'a SharedSettings = &*settings;
        let clock_ref: &'a SharedClock = &*clock;
        let local = LocalAppHost::with_store(settings_ref, store, app_slots);
        let persisted = PersistedNotesHost::with_clock(local, archive, clock_ref);
        let host = host_slot.host.insert(AutoSaveHost::new(
            ChromedNoteHost::new(persisted),
            clock_ref,
        ));
        Ok(Self {
            host,
            clock: clock_ref,
            settings: settings_ref,
            body_search: StoreBodySearch::new(store),
        })
    }
}

/// Encapsulated desktop app-host facade hiding persistence and UI verification behind domain
/// operations while always enforcing [`VerifiedAppHost`] on every published [`UiTree`] (strictly
/// 5 cohesive attributes).
pub struct HostedApps<'a> {
    host: &'a mut AutoSavedHost<'a>,
    settings: &'a SharedSettings,
    library: LibraryBrowser,
    operator: OperatorConsoleApp,
    body_search: StoreBodySearch<'a>,
}

impl<'a> HostedApps<'a> {
    const fn new(
        host: &'a mut AutoSavedHost<'a>,
        settings: &'a SharedSettings,
        library: LibraryBrowser,
        operator: OperatorConsoleApp,
        body_search: StoreBodySearch<'a>,
    ) -> Self {
        Self {
            host,
            settings,
            library,
            operator,
            body_search,
        }
    }

    pub(crate) const fn declarative_default(
        host: &'a mut AutoSavedHost<'a>,
        settings: &'a SharedSettings,
        body_search: StoreBodySearch<'a>,
    ) -> Self {
        Self::new(
            host,
            settings,
            LibraryBrowser::empty(),
            OperatorConsoleApp::empty(),
            body_search,
        )
    }

    pub(crate) fn body_search(&self) -> &dyn ContentBodySearch {
        &self.body_search
    }

    fn verify_tree(raw: Result<UiTree, UiFault>, grant: SurfaceGrant) -> Result<UiTree, UiFault> {
        VerifiedAppHost::new((), UiLimits::compositor_default(), grant).verify_tree(raw)
    }

    pub(crate) fn media_surface(&self, task_id: TaskId) -> Option<&dyn MediaSurfaceSource> {
        self.host.inner().media_surface(task_id)
    }

    pub(crate) fn tick_active(&mut self, active: Option<TaskId>, now_ms: u64) -> TickEffect {
        self.host.inner_mut().tick_active(active, now_ms)
    }

    pub(crate) fn mix_audio_for(&mut self, active: Option<TaskId>, out: &mut [[i16; 2]]) {
        self.host.inner_mut().mix_audio_for(active, out);
    }

    fn language(&self) -> LanguageTag {
        self.settings.get().language()
    }

    /// Current note persistence status for `task_id`, if it hosts a persisted note.
    #[must_use]
    pub fn save_status(&self, task_id: TaskId) -> Option<SaveStatus> {
        self.host.inner().save_status(task_id)
    }

    /// Content hash bound to `task_id`, if persisted.
    #[must_use]
    pub fn content_hash(&self, task_id: TaskId) -> Option<ContentHash> {
        self.host.inner().content_hash(task_id)
    }

    pub(crate) fn open_task_for_hash(
        &self,
        workspace: &Workspace,
        hash: ContentHash,
    ) -> Option<TaskId> {
        workspace
            .tasks()
            .map(|task| task.id())
            .find(|&id| self.content_hash(id) == Some(hash))
    }

    /// Current plain-text contents of a hosted note task, if any.
    #[must_use]
    pub fn note_text(&self, task_id: TaskId) -> Option<&str> {
        self.host.inner().note_text(task_id)
    }

    pub(crate) fn take_pending_open(&mut self) -> Option<ContentOpenRequest> {
        self.library.take_pending_open()
    }

    pub(crate) fn reload_user_settings(&mut self) -> bool {
        let display_scale = self.settings.get().visual().display_scale();
        let mut realm_store = RealmSettingsStore::new(&mut self.body_search.store);
        let mut preserving = DisplayPreservingSettings::new(&mut realm_store, display_scale);
        if let Ok(Some(restored)) = preserving.load() {
            self.settings.set(restored);
            self.set_language(restored.language());
            true
        } else {
            false
        }
    }

    pub(crate) fn object_store_mut(&mut self) -> &mut dyn ObjectStore {
        &mut self.body_search.store
    }

    pub(crate) fn reset_session(&mut self) {
        self.library = LibraryBrowser::empty();
        self.operator.reset();
        self.host.clear_pending();
        self.host.inner_mut().reset_notes();
    }

    pub(crate) fn reload_archive(&mut self) -> Result<(), DocumentStoreFault> {
        self.host.inner_mut().reload_archive()
    }

    /// Explicitly resets the in-RAM note catalog & version cache while the encrypted realm is
    /// locked so zero metadata from the logged-out user remains in memory.
    pub(crate) fn clear_cached_archive(&mut self) {
        let _ = self.host.inner_mut().reload_archive();
    }

    pub(crate) const fn is_operator_open(&self) -> bool {
        self.operator.is_open()
    }

    pub(crate) fn sync_operator_users(&mut self, users: OperatorUserList) {
        self.operator.sync_users(users);
    }

    pub(crate) fn take_pending_operator_request(&mut self) -> Option<OperatorRequest> {
        self.operator.take_pending()
    }

    pub(crate) fn apply_operator_unlock(&mut self, res: Result<(), badger_privacy::AuthFault>) {
        self.operator.apply_unlock_result(res);
    }

    pub(crate) fn apply_operator_notice(&mut self, notice: OperatorNotice, return_to_list: bool) {
        self.operator.apply_operation_notice(notice, return_to_list);
    }

    pub(crate) fn lock_operator_ui(&mut self) {
        self.operator.lock_ui();
    }

    /// Snapshot of the persisted ADR-002 [`ContentCatalog`].
    #[must_use]
    pub fn catalog(&self) -> &ContentCatalog {
        self.host.inner().catalog()
    }

    /// Version history of the note bound to `task_id`.
    #[must_use]
    pub fn history(&self, task_id: TaskId) -> VersionHistory {
        self.host.inner().history(task_id)
    }

    pub(crate) fn add_tag(
        &mut self,
        hash: ContentHash,
        tag: ContentTag,
    ) -> Result<(), CatalogFault> {
        self.host.inner_mut().add_tag(hash, tag)
    }

    pub(crate) fn remove_tag(
        &mut self,
        hash: ContentHash,
        tag: ContentTag,
    ) -> Result<bool, CatalogFault> {
        self.host.inner_mut().remove_tag(hash, tag)
    }

    pub(crate) fn replace_tag(
        &mut self,
        hash: ContentHash,
        from: ContentTag,
        to: ContentTag,
    ) -> Result<(), CatalogFault> {
        self.host.inner_mut().replace_tag(hash, from, to)
    }

    pub(crate) fn rename(
        &mut self,
        hash: ContentHash,
        title: ContentTitle,
    ) -> Result<(), CatalogFault> {
        self.host.inner_mut().rename(hash, title)
    }

    pub(crate) fn content_target(&self, task_id: TaskId) -> Option<ContentTarget> {
        if let Some(hash) = self
            .content_hash(task_id)
            .filter(|&hash| self.catalog().get(hash).is_some())
        {
            return Some(ContentTarget::Saved(hash));
        }
        self.save_status(task_id)
            .map(|_| ContentTarget::Draft(task_id.raw()))
    }

    pub(crate) fn resolve_target_hash(
        &mut self,
        target: ContentTarget,
        fallback: ErrorNoticeKind,
    ) -> Result<ContentHash, ErrorNoticeKind> {
        match target {
            ContentTarget::Saved(hash) => Ok(hash),
            ContentTarget::Draft(raw_id) => {
                let id = TaskId::new(raw_id);
                if let Some(hash) = self.content_hash(id) {
                    return Ok(hash);
                }
                let save_action = self
                    .commands(id)
                    .iter()
                    .find_map(|spec| {
                        matches!(spec.text(), CommandText::Verb(StandardVerb::Save))
                            .then_some(spec.action_id())
                    })
                    .ok_or(fallback)?;
                let _ = self.deliver(id, AppInput::Action(save_action));
                if let Some(hash) = self.content_hash(id) {
                    return Ok(hash);
                }
                if let Some(SaveStatus::Failed(fault)) = self.save_status(id) {
                    return Err(StorageErrorNotice::from_document(fault, fallback).kind());
                }
                Err(fallback)
            }
        }
    }

    pub(crate) fn card_tags(&self, task_id: TaskId) -> CardTags {
        if let Some(rec) = self
            .content_hash(task_id)
            .and_then(|hash| self.catalog().get(hash))
        {
            return CardTags::saved(rec.tags());
        }
        if self.save_status(task_id).is_some() {
            return CardTags::saved(core::iter::empty());
        }
        CardTags::transient()
    }

    pub(crate) fn saved_title(&self, task_id: TaskId) -> Option<&str> {
        self.content_hash(task_id)
            .and_then(|hash| self.catalog().get(hash))
            .map(|rec| rec.title().as_str())
    }

    pub(crate) fn open_saved_note<const CAP: usize>(
        &mut self,
        task_id: TaskId,
        hash: ContentHash,
    ) -> Result<(), DocumentStoreFault> {
        self.host.inner_mut().open_saved_note::<CAP>(task_id, hash)
    }

    pub(crate) fn flush_task(&mut self, task_id: TaskId) -> bool {
        self.host.flush_task(task_id)
    }

    pub(crate) fn flush_all(&mut self) -> bool {
        self.host.flush_all()
    }

    pub(crate) fn tick(&mut self) -> bool {
        self.host.tick()
    }

    pub(crate) fn set_connected_gamepads(&mut self, mask: u8) {
        self.host
            .inner_mut()
            .local_mut()
            .set_connected_gamepads(mask);
    }
}

impl AppHost for HostedApps<'_> {
    fn spawn(&mut self, task_id: TaskId, kind: TaskKind, seed: &str) {
        if kind == TaskKind::Library {
            self.library.attach(task_id);
            return;
        }
        if kind == TaskKind::OperatorConsole {
            self.operator.attach(task_id);
            return;
        }
        self.host.spawn(task_id, kind, seed);
    }

    fn despawn(&mut self, task_id: TaskId) {
        if self.library.owns(task_id) {
            self.library.detach(task_id);
            return;
        }
        if self.operator.owns(task_id) {
            self.operator.detach(task_id);
            return;
        }
        self.host.despawn(task_id);
    }

    fn deliver(&mut self, task_id: TaskId, input: AppInput) -> bool {
        if self.operator.owns(task_id) {
            return self.operator.handle_input(input);
        }
        if self.library.owns(task_id) {
            let action = self
                .library
                .handle_input(input, self.host.inner().catalog());
            return match action {
                LibraryAction::Unchanged => false,
                LibraryAction::Changed => true,
                LibraryAction::AddTag(hash, tag) => {
                    let notice = match self.add_tag(hash, tag) {
                        Ok(()) => LibraryNotice::TagAdded,
                        Err(CatalogFault::TooManyTags) => LibraryNotice::TagsFull,
                        Err(CatalogFault::ReadOnly) => LibraryNotice::ReadOnly,
                        Err(_) => LibraryNotice::TagInvalid,
                    };
                    self.library.set_notice(notice);
                    true
                }
                LibraryAction::RemoveTag(hash, tag) => {
                    let notice = match self.remove_tag(hash, tag) {
                        Ok(true) => LibraryNotice::TagRemoved,
                        Ok(false) => LibraryNotice::None,
                        Err(CatalogFault::ReadOnly) => LibraryNotice::ReadOnly,
                        Err(_) => LibraryNotice::None,
                    };
                    self.library.set_notice(notice);
                    true
                }
            };
        }
        self.host.deliver(task_id, input)
    }

    fn ui_tree(&self, task_id: TaskId) -> Option<Result<UiTree, UiFault>> {
        if self.operator.owns(task_id) {
            return Some(Self::verify_tree(
                self.operator.ui_tree(self.language()),
                SurfaceGrant::DeclarativeOnly,
            ));
        }
        if self.library.owns(task_id) {
            let mut source = ContentLibraryUi::new(self.catalog(), &self.library, self.language());
            return Some(Self::verify_tree(
                source.ui_tree(),
                SurfaceGrant::DeclarativeOnly,
            ));
        }
        let grant = self.host.inner().surface_grant(task_id);
        self.host
            .ui_tree(task_id)
            .map(|raw| Self::verify_tree(raw, grant))
    }

    fn command_hints(&self, task_id: TaskId) -> &'static [KeyHint] {
        if self.operator.owns(task_id) {
            return self.operator.shortcut_sheet(self.language()).entries();
        }
        if self.library.owns(task_id) {
            return LibraryUiStrings::for_language(self.language())
                .sheet
                .entries();
        }
        self.host.command_hints(task_id)
    }

    fn shortcut_sheet(&self, task_id: TaskId) -> Option<ShortcutSheet> {
        if self.operator.owns(task_id) {
            return Some(self.operator.shortcut_sheet(self.language()));
        }
        if self.library.owns(task_id) {
            return Some(LibraryUiStrings::for_language(self.language()).sheet);
        }
        self.host.shortcut_sheet(task_id)
    }

    fn commands(&self, task_id: TaskId) -> &'static [AppCommandSpec] {
        if self.operator.owns(task_id) || self.library.owns(task_id) {
            return &[];
        }
        self.host.commands(task_id)
    }

    fn set_language(&mut self, language: LanguageTag) {
        self.host.set_language(language);
    }

    fn auto_save(&mut self, task_id: TaskId, now_ms: u64) -> bool {
        if self.operator.owns(task_id) || self.library.owns(task_id) {
            return false;
        }
        self.host.auto_save(task_id, now_ms)
    }
}
