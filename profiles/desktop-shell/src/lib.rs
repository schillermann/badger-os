//! # `badger-desktop-shell`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap keyboard-first Classic PC desktop
//! shell prototype for Badger OS:
//! - **Central Intent Surface:** Live type-ahead probabilistic intent bar (`badger-intent`)
//!   that turns *"möchte neue tabelle erstellen"* into a new spreadsheet and *"Rezept Pfannkuchen"*
//!   into isolated web search results—without an LLM.
//! - **Single-Focus + 1-Key 2-Slot Split:** Calm workspace layout (`badger-workspace`) with zero
//!   overlapping windows.
//! - **Right-Side Live Task Status Rail:** Displays structured [`TaskStatus`] updates for all
//!   background tasks with 1-key attention jumping (`Error` / `PendingInput`).
//! - **ADR-001 Declarative App UI:** polymorphic per-app sources behind
//!   [`ui_demo::TaskUiTreeSource`] publish semantic UI trees that the trusted compositor
//!   validates through its decorator stack before rendering them.

#![no_std]
#![forbid(unsafe_code)]

pub mod ui_demo;

use core::fmt::{self, Write};

use badger_abi::{LanguageTag, TaskStatus};
use badger_calc::BudgetedCalcAnswer;
use badger_intent::{
    ContentKind, DispatchFault, DispatchOutcome, FakeWebSearch, FixedStr, FocusPreservedRoute,
    FollowUpState, InlineAnswerLookup, IntentKind, IntentLookup, IntentRequest, IntentRoute,
    Intents, OpenTaskLookup, OpenTaskRef, ProfileFault, ProfileVault, ProposalList, QuickAction,
    QuickActionLookup, ResolvedAction, SuggestionList, SystemAction, TargetAppKind, WebSearch,
    WebSearchResults, MAX_CONFIRMATION_BYTES,
};
use badger_text::{
    ClampedLens, ContentHash, DocumentKind, DocumentStoreFault, DualModeKeymap, EditorMode,
    EditorSession, EditorStrings, Keymap, NoteArchive, NoteTarget, NullDiagnostics, ObjectId,
    ProseLens, SaveStatus, SavedNote, TextBuffer, TextKey, VersionKind, ViewState,
};
use badger_workspace::{
    AppSize, InlineText, RailMode, SplitSlot, TaskEntry, TaskId, TaskKind, Workspace,
    WorkspaceLayout,
};

/// Calm visual theme preference toggled by one-shot quick actions without stealing focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeAppearance {
    /// Calm Light default appearance.
    Light,
    /// Calm Dark appearance.
    Dark,
}

/// Audio mute state toggled by one-shot quick actions without stealing focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioMuteState {
    /// Audio output active.
    Active,
    /// Audio output muted.
    Muted,
}

/// Lightweight desktop system preferences mutated by ADR-005 one-shot [`QuickAction`]s
/// without stealing focus from the active workspace task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemPreferences {
    appearance: ThemeAppearance,
    audio: AudioMuteState,
    volume_percent: u8,
    brightness_percent: u8,
}

impl SystemPreferences {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn from_parts(
        appearance: ThemeAppearance,
        audio: AudioMuteState,
        volume_percent: u8,
        brightness_percent: u8,
    ) -> Self {
        Self {
            appearance,
            audio,
            volume_percent,
            brightness_percent,
        }
    }

    /// Secondary constructor with calm desktop defaults (Light, Active, 70% volume, 80% brightness).
    #[must_use]
    pub const fn new() -> Self {
        Self::from_parts(ThemeAppearance::Light, AudioMuteState::Active, 70, 80)
    }

    /// Current visual theme preference.
    #[must_use]
    pub const fn appearance(&self) -> ThemeAppearance {
        self.appearance
    }

    /// Current audio mute state.
    #[must_use]
    pub const fn audio(&self) -> AudioMuteState {
        self.audio
    }

    /// Current volume level (`0..=100`).
    #[must_use]
    pub const fn volume_percent(&self) -> u8 {
        self.volume_percent
    }

    /// Current display brightness level (`10..=100`).
    #[must_use]
    pub const fn brightness_percent(&self) -> u8 {
        self.brightness_percent
    }
}

impl Default for SystemPreferences {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemAction for SystemPreferences {
    fn execute(&mut self, action: QuickAction) -> FixedStr<MAX_CONFIRMATION_BYTES> {
        let mut msg = InlineText::<MAX_CONFIRMATION_BYTES>::empty();
        match action {
            QuickAction::ToggleDarkMode => {
                self.appearance = match self.appearance {
                    ThemeAppearance::Light => {
                        let _ = write_to_inline(&mut msg, format_args!("Dark mode enabled"));
                        ThemeAppearance::Dark
                    }
                    ThemeAppearance::Dark => {
                        let _ = write_to_inline(&mut msg, format_args!("Light mode enabled"));
                        ThemeAppearance::Light
                    }
                };
            }
            QuickAction::VolumeUp => {
                self.audio = AudioMuteState::Active;
                self.volume_percent = self.volume_percent.saturating_add(10).min(100);
                let _ = write_to_inline(&mut msg, format_args!("Volume: {}%", self.volume_percent));
            }
            QuickAction::VolumeDown => {
                self.volume_percent = self.volume_percent.saturating_sub(10);
                let _ = write_to_inline(&mut msg, format_args!("Volume: {}%", self.volume_percent));
            }
            QuickAction::ToggleMute => {
                self.audio = match self.audio {
                    AudioMuteState::Active => {
                        let _ = write_to_inline(&mut msg, format_args!("Audio muted"));
                        AudioMuteState::Muted
                    }
                    AudioMuteState::Muted => {
                        let _ = write_to_inline(&mut msg, format_args!("Audio unmuted"));
                        AudioMuteState::Active
                    }
                };
            }
            QuickAction::BrightnessUp => {
                self.brightness_percent = self.brightness_percent.saturating_add(10).min(100);
                let _ = write_to_inline(
                    &mut msg,
                    format_args!("Brightness: {}%", self.brightness_percent),
                );
            }
            QuickAction::BrightnessDown => {
                self.brightness_percent = self.brightness_percent.saturating_sub(10).max(10);
                let _ = write_to_inline(
                    &mut msg,
                    format_args!("Brightness: {}%", self.brightness_percent),
                );
            }
        }
        FixedStr::from_str_truncating(msg.as_str())
    }
}

/// Maximum UTF-8 byte length of the live intent query buffer.
pub const MAX_QUERY_BYTES: usize = 64;

/// Maximum cached web result panels kept alongside open tasks.
const MAX_WEB_CACHE: usize = 4;

/// Normalized keyboard input events consumed by [`DesktopShell`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyEvent {
    /// Printable character typed by the user.
    Char(char),
    /// Delete the last character in the Intent Surface.
    Backspace,
    /// Confirm the selected intent or action.
    Enter,
    /// Dismiss overlay or return to active task.
    Escape,
    /// Move selection up.
    Up,
    /// Move selection down.
    Down,
    /// Toggle/open the Central Intent Surface (`Ctrl+Space` or `F2`).
    ToggleIntent,
    /// Cycle focus to the next open task (`Ctrl+N`).
    NextTask,
    /// Cycle focus to the previous open task (`Ctrl+P`).
    PrevTask,
    /// Jump directly to the next `Error` or `PendingInput` task (`Ctrl+A`).
    JumpAttention,
    /// Toggle edge-to-edge Fullscreen mode for the focused task (`Ctrl+F` / `Alt+F` / `F11`).
    ToggleFullscreen,
    /// Toggle 50/50 2-Slot Split (`Ctrl+S`).
    ToggleSplit,
    /// Toggle right-side Live Task Status Rail (`Expanded <-> Hidden`, `Ctrl+R`).
    ToggleRail,
    /// Advance simulated background job progress (`Ctrl+T`).
    TickBackground,
    /// Close the currently focused task (`Ctrl+W`).
    CloseTask,
    /// Adjust the focused app card's width/height percentage (`Ctrl + W/A/S/D`).
    ResizeFocused {
        /// Width percentage delta.
        dw: i8,
        /// Height percentage delta.
        dh: i8,
    },
    /// Exit the prototype cleanly (`Ctrl+Q`).
    Quit,
}

#[derive(Clone, Copy)]
struct CachedWebView {
    task_id: TaskId,
    results: WebSearchResults,
}

const MAX_NOTE_EDITORS: usize = 4;
const NOTE_DOC_CAP: usize = 1024;
const NOTE_HIST_CAP: usize = 8;

type NoteSession =
    EditorSession<ClampedLens<ProseLens>, NullDiagnostics, NOTE_DOC_CAP, NOTE_HIST_CAP>;

struct NoteEditorSlot {
    task_id: TaskId,
    object_id: Option<ObjectId>,
    session: NoteSession,
    save_status: SaveStatus,
}

/// Bounded zero-heap pool of live [`badger_text::EditorSession`] instances keyed by [`TaskId`].
struct NoteEditorPool {
    slots: [Option<NoteEditorSlot>; MAX_NOTE_EDITORS],
    next_evict: usize,
}

impl NoteEditorPool {
    const fn empty() -> Self {
        Self {
            slots: [const { None }; MAX_NOTE_EDITORS],
            next_evict: 0,
        }
    }

    fn get(&self, task_id: TaskId) -> Option<&NoteSession> {
        self.slots
            .iter()
            .flatten()
            .find(|s| s.task_id == task_id)
            .map(|s| &s.session)
    }

    fn get_or_open(&mut self, task_id: TaskId, seed: &str) -> &mut NoteSession {
        if let Some(pos) = self
            .slots
            .iter()
            .position(|slot| slot.as_ref().is_some_and(|s| s.task_id == task_id))
        {
            return &mut self.slots[pos].as_mut().unwrap().session;
        }
        let idx = self
            .slots
            .iter()
            .position(Option::is_none)
            .unwrap_or_else(|| {
                let evict = self.next_evict % MAX_NOTE_EDITORS;
                self.next_evict = (self.next_evict + 1) % MAX_NOTE_EDITORS;
                evict
            });
        let buf = TextBuffer::<NOTE_DOC_CAP>::parse(seed).unwrap_or_else(|_| TextBuffer::empty());
        let session = EditorSession::new(
            buf,
            ViewState::initial(DocumentKind::Prose),
            ClampedLens::new(ProseLens::new()),
            NullDiagnostics::new(),
            badger_text::DiagnosticList::empty(),
        );
        self.slots[idx] = Some(NoteEditorSlot {
            task_id,
            object_id: None,
            session,
            save_status: SaveStatus::Unsaved,
        });
        &mut self.slots[idx].as_mut().unwrap().session
    }

    fn slot_mut(&mut self, task_id: TaskId) -> Option<&mut NoteEditorSlot> {
        self.slots
            .iter_mut()
            .flatten()
            .find(|s| s.task_id == task_id)
    }

    fn open_saved(
        &mut self,
        task_id: TaskId,
        object_id: Option<ObjectId>,
        text: &str,
        hash: ContentHash,
        revision: u32,
        language: LanguageTag,
    ) {
        let session = self.get_or_open(task_id, text);
        let buf = TextBuffer::<NOTE_DOC_CAP>::parse(text).unwrap_or_else(|_| TextBuffer::empty());
        let mut loaded = EditorSession::new(
            buf,
            ViewState::initial(DocumentKind::Prose),
            ClampedLens::new(ProseLens::new()),
            NullDiagnostics::new(),
            badger_text::DiagnosticList::empty(),
        );
        loaded.set_language(language);
        *session = loaded;
        if let Some(slot) = self.slot_mut(task_id) {
            slot.object_id = object_id;
            slot.save_status = SaveStatus::Saved { hash, revision };
        }
    }

    fn remove(&mut self, task_id: TaskId) {
        for slot in &mut self.slots {
            if slot.as_ref().is_some_and(|s| s.task_id == task_id) {
                *slot = None;
            }
        }
    }
}

fn map_shell_key_to_text(key: KeyEvent) -> Option<TextKey> {
    match key {
        KeyEvent::Char(ch) => Some(TextKey::Char(ch)),
        KeyEvent::Backspace => Some(TextKey::Backspace),
        KeyEvent::Enter => Some(TextKey::Enter),
        KeyEvent::Escape => Some(TextKey::Escape),
        KeyEvent::Up => Some(TextKey::Up),
        KeyEvent::Down => Some(TextKey::Down),
        _ => None,
    }
}

/// Workspace-backed [`IntentRoute`] opening or focusing dedicated least-privilege app tasks
/// (decorated by [`FocusPreservedRoute`] inside [`DesktopShell`]).
struct WorkspaceTaskRoute<'a, B> {
    workspace: &'a mut Workspace,
    intent_engine: &'a mut Intents,
    web_broker: &'a mut B,
    web_cache: &'a mut [Option<CachedWebView>; MAX_WEB_CACHE],
    web_cache_next: &'a mut usize,
    spreadsheet_counter: &'a mut u16,
    note_counter: &'a mut u16,
    notice: &'a mut InlineText<80>,
}

impl<'a, B> WorkspaceTaskRoute<'a, B> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        workspace: &'a mut Workspace,
        intent_engine: &'a mut Intents,
        web_broker: &'a mut B,
        web_cache: &'a mut [Option<CachedWebView>; MAX_WEB_CACHE],
        web_cache_next: &'a mut usize,
        spreadsheet_counter: &'a mut u16,
        note_counter: &'a mut u16,
        notice: &'a mut InlineText<80>,
    ) -> Self {
        Self {
            workspace,
            intent_engine,
            web_broker,
            web_cache,
            web_cache_next,
            spreadsheet_counter,
            note_counter,
            notice,
        }
    }
}

impl<B: WebSearch> IntentRoute for WorkspaceTaskRoute<'_, B> {
    fn dispatch(&mut self, request: IntentRequest<'_>) -> Result<DispatchOutcome, DispatchFault> {
        let query_str = request.query().trim();
        match request.action() {
            ResolvedAction::SwitchTask { task_id, .. } => {
                let id = TaskId::new(task_id);
                self.workspace
                    .focus_task(id)
                    .map_err(|_| DispatchFault::TargetUnavailable)?;
                if let Some(entry) = self.workspace.task(id) {
                    let mut msg = InlineText::<80>::empty();
                    let _ = write_to_inline(
                        &mut msg,
                        format_args!("Focused: {} [{}]", entry.title(), entry.status()),
                    );
                    *self.notice = msg;
                }
                Ok(DispatchOutcome::ExistingTaskFocused { task_id })
            }
            ResolvedAction::OpenContent { hash, kind, title } => {
                let task_kind = match kind {
                    ContentKind::Spreadsheet => TaskKind::Spreadsheet,
                    ContentKind::Note | ContentKind::Document => TaskKind::Note,
                    ContentKind::Photo | ContentKind::Project => TaskKind::BackgroundJob,
                };
                let mut detail = InlineText::<64>::empty();
                let _ = write_to_inline(&mut detail, format_args!("CAS {hash:?}"));
                let id = self
                    .workspace
                    .open_task(
                        task_kind,
                        title.as_str(),
                        detail.as_str(),
                        TaskStatus::Idle,
                        true,
                    )
                    .map_err(|_| DispatchFault::WorkspaceFull)?;
                *self.notice = InlineText::from_str_truncating("Opened content-addressed item");
                Ok(DispatchOutcome::AppTaskOpened {
                    task_id: id.raw(),
                    target: TargetAppKind::for_content(kind),
                    follow_up: FollowUpState::Settled,
                })
            }
            ResolvedAction::InlineAnswer(answer) => {
                let id = match answer.intent() {
                    IntentKind::CalculatorOpen => self
                        .workspace
                        .open_task(
                            TaskKind::Calculator,
                            "Calculator",
                            answer.payload(),
                            TaskStatus::Idle,
                            true,
                        )
                        .map_err(|_| DispatchFault::WorkspaceFull)?,
                    _ => return Err(DispatchFault::TargetUnavailable),
                };
                *self.notice = InlineText::from_str_truncating("Opened Calculator");
                Ok(DispatchOutcome::AppTaskOpened {
                    task_id: id.raw(),
                    target: TargetAppKind::for_intent(answer.intent()),
                    follow_up: FollowUpState::Settled,
                })
            }
            ResolvedAction::BuiltIn(intent) | ResolvedAction::LaunchApp { intent, .. } => {
                if !query_str.is_empty() {
                    self.intent_engine.record_selection(query_str, intent);
                }
                let id = match intent {
                    IntentKind::SpreadsheetCreate => {
                        *self.spreadsheet_counter = self.spreadsheet_counter.saturating_add(1);
                        let mut title = InlineText::<48>::empty();
                        let _ = write_to_inline(
                            &mut title,
                            format_args!("Spreadsheet #{}", *self.spreadsheet_counter),
                        );
                        let detail = if query_str.is_empty() {
                            "New empty table"
                        } else {
                            query_str
                        };
                        let id = self
                            .workspace
                            .open_task(
                                TaskKind::Spreadsheet,
                                title.as_str(),
                                detail,
                                TaskStatus::Idle,
                                true,
                            )
                            .map_err(|_| DispatchFault::WorkspaceFull)?;
                        *self.notice = InlineText::from_str_truncating(
                            "Created new spreadsheet — no app selection needed!",
                        );
                        id
                    }
                    IntentKind::NoteCreate => {
                        *self.note_counter = self.note_counter.saturating_add(1);
                        let mut title = InlineText::<48>::empty();
                        let _ = write_to_inline(
                            &mut title,
                            format_args!("Note #{}", *self.note_counter),
                        );
                        let detail = if query_str.is_empty() {
                            "Blank document"
                        } else {
                            query_str
                        };
                        let id = self
                            .workspace
                            .open_task(
                                TaskKind::Note,
                                title.as_str(),
                                detail,
                                TaskStatus::Idle,
                                true,
                            )
                            .map_err(|_| DispatchFault::WorkspaceFull)?;
                        *self.notice =
                            InlineText::from_str_truncating("Opened a fresh note workspace");
                        id
                    }
                    IntentKind::CalculatorOpen => {
                        let id = self
                            .workspace
                            .open_task(
                                TaskKind::Calculator,
                                "Calculator",
                                "",
                                TaskStatus::Idle,
                                true,
                            )
                            .map_err(|_| DispatchFault::WorkspaceFull)?;
                        *self.notice = InlineText::from_str_truncating("Opened Calculator");
                        id
                    }
                    IntentKind::SystemSettings => {
                        let id = self
                            .workspace
                            .open_task(
                                TaskKind::Settings,
                                "System Settings",
                                "Protected Settings Broker (Read-Only Snapshot)",
                                TaskStatus::Idle,
                                true,
                            )
                            .map_err(|_| DispatchFault::WorkspaceFull)?;
                        *self.notice = InlineText::from_str_truncating("Opened System Settings");
                        id
                    }
                    IntentKind::ContentLibrary => {
                        let id = self
                            .workspace
                            .open_task(
                                TaskKind::Library,
                                "Files & Tags",
                                "Content-Addressed Catalog & Categories",
                                TaskStatus::Idle,
                                true,
                            )
                            .map_err(|_| DispatchFault::WorkspaceFull)?;
                        *self.notice = InlineText::from_str_truncating("Opened Files & Tags");
                        id
                    }
                    IntentKind::OperatorConsole => {
                        let id = self
                            .workspace
                            .open_task(
                                TaskKind::OperatorConsole,
                                "Operator Console",
                                "Trusted-Path Multi-User Administration",
                                TaskStatus::Idle,
                                true,
                            )
                            .map_err(|_| DispatchFault::WorkspaceFull)?;
                        *self.notice = InlineText::from_str_truncating("Opened Operator Console");
                        id
                    }
                    IntentKind::BadgerMazeOpen => {
                        let id = self
                            .workspace
                            .open_task(
                                TaskKind::BadgerMaze,
                                "Badger Maze",
                                "Arcade Badger Maze",
                                TaskStatus::Idle,
                                true,
                            )
                            .map_err(|_| DispatchFault::WorkspaceFull)?;
                        *self.notice = InlineText::from_str_truncating("Opened Badger Maze");
                        id
                    }
                    IntentKind::BomberBadgerOpen => {
                        let id = self
                            .workspace
                            .open_task(
                                TaskKind::BomberBadger,
                                "Bomber Badger",
                                "4-Player SNES Bomber Badger",
                                TaskStatus::Idle,
                                true,
                            )
                            .map_err(|_| DispatchFault::WorkspaceFull)?;
                        *self.notice = InlineText::from_str_truncating("Opened Bomber Badger");
                        id
                    }
                    IntentKind::BadgerKartOpen => {
                        let id = self
                            .workspace
                            .open_task(
                                TaskKind::BadgerKart,
                                "Badger Kart",
                                "4-Player Mode-7 Badger Kart",
                                TaskStatus::Idle,
                                true,
                            )
                            .map_err(|_| DispatchFault::WorkspaceFull)?;
                        *self.notice = InlineText::from_str_truncating("Opened Badger Kart");
                        id
                    }
                    IntentKind::WebSearch => {
                        let search_term = if query_str.is_empty() {
                            "Badger OS"
                        } else {
                            query_str
                        };
                        let results = self.web_broker.search(search_term);
                        let mut title = InlineText::<48>::empty();
                        let _ = write_to_inline(&mut title, format_args!("Web: {search_term}"));
                        let task_id = self
                            .workspace
                            .open_task(
                                TaskKind::WebResults,
                                title.as_str(),
                                search_term,
                                TaskStatus::Done,
                                true,
                            )
                            .map_err(|_| DispatchFault::WorkspaceFull)?;
                        self.web_cache[*self.web_cache_next] =
                            Some(CachedWebView { task_id, results });
                        *self.web_cache_next = (*self.web_cache_next + 1) % MAX_WEB_CACHE;
                        *self.notice = InlineText::from_str_truncating(
                            "Fetched web results via isolated Internet-Only broker",
                        );
                        task_id
                    }
                };
                Ok(DispatchOutcome::AppTaskOpened {
                    task_id: id.raw(),
                    target: TargetAppKind::for_intent(intent),
                    follow_up: FollowUpState::Settled,
                })
            }
            ResolvedAction::WebQuery(q) => {
                let effective = if q.as_str().is_empty() {
                    query_str
                } else {
                    q.as_str()
                };
                let results = self.web_broker.search(effective);
                let task_id = self
                    .workspace
                    .open_task(
                        TaskKind::WebResults,
                        effective,
                        "Isolated Internet-Only results",
                        TaskStatus::Done,
                        true,
                    )
                    .map_err(|_| DispatchFault::WorkspaceFull)?;
                self.web_cache[*self.web_cache_next] = Some(CachedWebView { task_id, results });
                *self.web_cache_next = (*self.web_cache_next + 1) % MAX_WEB_CACHE;
                *self.notice = InlineText::from_str_truncating(
                    "Fetched web results via isolated Internet-Only broker",
                );
                Ok(DispatchOutcome::AppTaskOpened {
                    task_id: task_id.raw(),
                    target: TargetAppKind::for_intent(IntentKind::WebSearch),
                    follow_up: FollowUpState::Settled,
                })
            }
            ResolvedAction::QuickSystem(_)
            | ResolvedAction::AppCommand { .. }
            | ResolvedAction::TagContent { .. }
            | ResolvedAction::RenameContent { .. }
            | ResolvedAction::SearchFiles(_) => Err(DispatchFault::TargetUnavailable),
        }
    }
}

/// Complete, hardware-agnostic state machine and VT100 renderer for the Badger OS PC desktop.
pub struct DesktopShell<B> {
    workspace: Workspace,
    intent_engine: Intents,
    web_broker: B,
    intent_open: bool,
    query_bytes: [u8; MAX_QUERY_BYTES],
    query_len: usize,
    selected_idx: usize,
    notice: InlineText<80>,
    web_cache: [Option<CachedWebView>; MAX_WEB_CACHE],
    web_cache_next: usize,
    note_editors: NoteEditorPool,
    spreadsheet_counter: u16,
    note_counter: u16,
    preferences: SystemPreferences,
}

impl DesktopShell<FakeWebSearch> {
    /// Creates a demo-ready [`DesktopShell`] wired to [`FakeWebSearch`] and pre-populated
    /// with realistic background tasks in the right-side Live Task Status Rail.
    #[must_use]
    pub fn demo() -> Self {
        let mut shell = Self::new(FakeWebSearch::new());
        let _ = shell.workspace.open_task(
            TaskKind::BackgroundJob,
            "Build Badger OS",
            "cargo xtask build --release",
            TaskStatus::InProgress { done: 3, total: 5 },
            true,
        );
        let _ = shell.workspace.open_task(
            TaskKind::BackgroundJob,
            "Backup Photos",
            "badger-store snapshot -> NAS (LAN-Only)",
            TaskStatus::Done,
            false,
        );
        let _ = shell.workspace.open_task(
            TaskKind::BackgroundJob,
            "Sync Server",
            "Connection refused on peer 10.0.0.4",
            TaskStatus::Error,
            false,
        );
        let _ = shell.workspace.open_task(
            TaskKind::BackgroundJob,
            "Export Report",
            "Confirm overwrite of Q4-summary.csv?",
            TaskStatus::PendingInput,
            false,
        );
        shell.notice = InlineText::from_str_truncating(
            "Type what you want to do (e.g. 'neue tabelle erstellen' or 'Rezept Pfannkuchen')",
        );
        shell
    }
}

impl<B: WebSearch> DesktopShell<B> {
    /// Creates an empty [`DesktopShell`] with the Central Intent Surface open by default.
    #[must_use]
    pub fn new(web_broker: B) -> Self {
        Self {
            workspace: Workspace::new(),
            intent_engine: Intents::new(),
            web_broker,
            intent_open: true,
            query_bytes: [0; MAX_QUERY_BYTES],
            query_len: 0,
            selected_idx: 0,
            notice: InlineText::empty(),
            web_cache: [None; MAX_WEB_CACHE],
            web_cache_next: 0,
            note_editors: NoteEditorPool::empty(),
            spreadsheet_counter: 0,
            note_counter: 0,
            preferences: SystemPreferences::new(),
        }
    }

    /// Current UTF-8 text of the focused note editor session, if a note is focused and active.
    #[must_use]
    pub fn focused_note_text(&self) -> Option<&str> {
        let id = self.workspace.focused_id()?;
        let task = self.workspace.task(id)?;
        if task.kind() != TaskKind::Note {
            return None;
        }
        Some(
            self.note_editors
                .get(id)
                .map_or(task.detail(), EditorSession::text),
        )
    }

    /// Current [`EditorMode`] of the focused note editor session, if a note is focused.
    #[must_use]
    pub fn focused_note_mode(&self) -> Option<EditorMode> {
        let id = self.workspace.focused_id()?;
        let task = self.workspace.task(id)?;
        if task.kind() != TaskKind::Note {
            return None;
        }
        Some(
            self.note_editors
                .get(id)
                .map_or(EditorMode::Write, EditorSession::mode),
        )
    }

    /// Read-only access to the desktop's [`SystemPreferences`].
    #[must_use]
    pub const fn system_preferences(&self) -> &SystemPreferences {
        &self.preferences
    }

    /// Read-only access to the underlying [`Workspace`].
    #[must_use]
    pub const fn workspace(&self) -> &Workspace {
        &self.workspace
    }

    /// Read-only access to the underlying [`Intents`].
    #[must_use]
    pub const fn intent_engine(&self) -> &Intents {
        &self.intent_engine
    }

    /// Switches the active OS language pack for intent resolution and hosted note editors.
    pub fn set_language(&mut self, language: LanguageTag) {
        self.intent_engine.set_language(language);
        for slot in self.note_editors.slots.iter_mut().flatten() {
            slot.session.set_language(language);
        }
    }

    /// Returns `true` while the Central Intent Surface overlay is open.
    #[must_use]
    pub const fn is_intent_open(&self) -> bool {
        self.intent_open
    }

    /// Current live query typed into the Central Intent Surface.
    #[must_use]
    pub fn query(&self) -> &str {
        core::str::from_utf8(&self.query_bytes[..self.query_len]).unwrap_or("")
    }

    /// Currently highlighted suggestion index in the Central Intent Surface.
    #[must_use]
    pub const fn selected_index(&self) -> usize {
        self.selected_idx
    }

    /// Current status notice message.
    #[must_use]
    pub fn notice(&self) -> &str {
        self.notice.as_str()
    }

    /// Cached web search results for a `WebResults` task, if available.
    #[must_use]
    pub fn web_results(&self, id: TaskId) -> Option<&WebSearchResults> {
        self.web_results_for(id)
    }

    /// Replaces the live intent query buffer (used by graphical text inputs).
    pub fn set_query(&mut self, text: &str) {
        self.clear_query();
        for ch in text.chars() {
            self.push_query_char(ch);
        }
        self.selected_idx = 0;
        self.intent_open = true;
    }

    /// Hydrates the shell's [`Intents`] from a persisted [`ProfileVault`], if present.
    pub fn load_intent_profile<V: ProfileVault>(
        &mut self,
        vault: &mut V,
    ) -> Result<bool, ProfileFault> {
        if let Some(profile) = vault.load()? {
            self.intent_engine = Intents::with_profile(profile);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Persists the shell's learned [`UserIntentProfile`](badger_intent::UserIntentProfile) into
    /// a [`ProfileVault`].
    pub fn save_intent_profile<V: ProfileVault>(&self, vault: &mut V) -> Result<(), ProfileFault> {
        vault.save(self.intent_engine.profile())
    }

    /// Explicitly saves the currently focused note editor session into any ADR-002 [`NoteArchive`]
    /// (per ADR-004), returning the content-addressed [`SavedNote`] receipt or `Ok(None)` when no
    /// note task is focused.
    pub fn save_focused_note<A: NoteArchive>(
        &mut self,
        archive: &mut A,
    ) -> Result<Option<SavedNote>, DocumentStoreFault> {
        let Some(id) = self.workspace.focused_id() else {
            return Ok(None);
        };
        let Some(task) = self.workspace.task(id) else {
            return Ok(None);
        };
        if task.kind() != TaskKind::Note {
            return Ok(None);
        }
        let seed = InlineText::<80>::from_str_truncating(task.detail());
        let fallback_title =
            EditorStrings::for_language(self.intent_engine.language()).default_note_title();
        let _ = self.note_editors.get_or_open(id, seed.as_str());
        let Some(slot) = self.note_editors.slot_mut(id) else {
            return Ok(None);
        };
        let target = match slot.object_id {
            Some(id) => NoteTarget::Existing(id),
            None => NoteTarget::New,
        };
        let saved = archive.save_note(
            target,
            VersionKind::Checkpoint,
            0,
            fallback_title,
            slot.session.text(),
        )?;
        slot.object_id = Some(saved.object_id());
        slot.save_status = SaveStatus::Saved {
            hash: saved.hash(),
            revision: saved.revision(),
        };
        let mut msg = InlineText::<80>::empty();
        let _ = write_to_inline(
            &mut msg,
            format_args!(
                "Saved note '{}' (rev {})",
                saved.title().as_str(),
                saved.revision()
            ),
        );
        self.notice = msg;
        Ok(Some(saved))
    }

    /// Reopens a saved note from any ADR-002 [`NoteArchive`] by [`ContentHash`] into a fresh
    /// focused workspace task.
    pub fn open_saved_note<A: NoteArchive>(
        &mut self,
        archive: &mut A,
        hash: ContentHash,
    ) -> Result<TaskId, DocumentStoreFault> {
        let buffer = archive.load_note::<NOTE_DOC_CAP>(hash)?;
        let object_id = archive.object_id_for(hash);
        let (title, revision) = archive.catalog().get(hash).map_or(("Note", 1), |rec| {
            (rec.title().as_str(), rec.revision().max(1))
        });
        let id = self
            .workspace
            .open_task(TaskKind::Note, title, "", TaskStatus::Idle, true)
            .map_err(|_| DocumentStoreFault::InvalidUtf8)?;
        let lang = self.intent_engine.language();
        self.note_editors
            .open_saved(id, object_id, buffer.as_str(), hash, revision, lang);
        self.intent_open = false;
        self.set_focus_notice(id);
        Ok(id)
    }

    /// Selects and executes a specific proposal by index (open-task switch or intent).
    pub fn confirm_suggestion(&mut self, index: usize) {
        let proposals = self.proposals();
        if let Some(chosen) = proposals.get(index) {
            self.execute_action(chosen.action());
        }
    }

    /// Focuses a specific task by [`TaskId`] and closes the Intent Surface overlay.
    pub fn focus_task_by_id(&mut self, id: TaskId) {
        self.intent_open = false;
        if self.workspace.focus_task(id).is_ok() {
            self.set_focus_notice(id);
        }
    }

    /// Focuses `id` into the requested [`SplitSlot`] when 2-Slot Split is active (or focuses
    /// normally otherwise), keeping the opposite split slot untouched.
    pub fn focus_task_in_slot(&mut self, id: TaskId, slot: SplitSlot) {
        self.intent_open = false;
        let _ = self.workspace.focus_split_slot(slot);
        if self.workspace.focus_task(id).is_ok() {
            self.set_focus_notice(id);
        }
    }

    /// Focuses `id` in Single-Focus mode (leaving Split/Fullscreen cleanly).
    pub fn focus_single_by_id(&mut self, id: TaskId) {
        self.intent_open = false;
        if self.workspace.focus_single(id).is_ok() {
            self.set_focus_notice(id);
        }
    }

    /// Focuses a paired 2-Slot Split context (`left` | `right`) with `active` focused.
    pub fn focus_pair_by_id(&mut self, left: TaskId, right: TaskId, active: SplitSlot) {
        self.intent_open = false;
        if self.workspace.focus_pair(left, right, active).is_ok() {
            let focused = match active {
                SplitSlot::Left => left,
                SplitSlot::Right => right,
            };
            self.set_focus_notice(focused);
        }
    }

    /// Closes a specific task by [`TaskId`].
    pub fn close_task_by_id(&mut self, id: TaskId) {
        if self.workspace.close_task(id).is_ok() {
            let mut msg = InlineText::<80>::empty();
            let _ = write_to_inline(&mut msg, format_args!("Closed {id}"));
            self.notice = msg;
        }
    }

    /// Updates a task's [`TaskStatus`] (e.g., confirming a `PendingInput` prompt or retrying an `Error`).
    pub fn resolve_task(&mut self, id: TaskId, status: TaskStatus, notice: &str) {
        if self.workspace.update_status(id, status).is_ok() {
            self.notice = InlineText::from_str_truncating(notice);
        }
    }

    /// Explicitly sets the right-side status rail mode.
    pub fn set_rail_mode(&mut self, mode: RailMode) {
        self.workspace.set_rail_mode(mode);
        self.notice = InlineText::from_str_truncating(match mode {
            RailMode::Expanded => "Right Status Rail: Expanded",
            RailMode::Hidden => "Right Status Rail: Hidden",
        });
    }

    /// Sets a task's per-app card [`AppSize`] (e.g. from mouse drag on the bottom-right triangle).
    pub fn set_task_size(&mut self, id: TaskId, size: AppSize) {
        if let Ok(true) = self.workspace.set_task_size(id, size) {
            let mut msg = InlineText::<80>::empty();
            let _ = write_to_inline(
                &mut msg,
                format_args!(
                    "App size: {}% x {}%",
                    size.width_percent(),
                    size.height_percent()
                ),
            );
            self.notice = msg;
        }
    }

    /// Computes live ranked intent suggestions for the current query (built-in engine only).
    #[must_use]
    pub fn suggestions(&self) -> SuggestionList {
        self.intent_engine.rank(self.query())
    }

    /// Computes live ranked proposals combining open-task switching (`Switch to: …`),
    /// focus-preserving one-shot quick actions ([`QuickActionLookup`]), isolated app inline
    /// answers ([`InlineAnswerLookup`]), and probabilistic intent classification via
    /// [`OpenTaskLookup`].
    #[must_use]
    pub fn proposals(&self) -> ProposalList {
        let with_inline =
            InlineAnswerLookup::new(&self.intent_engine, BudgetedCalcAnswer::new(1024));
        let mut with_tasks =
            OpenTaskLookup::<_, { badger_workspace::MAX_WORKSPACE_TASKS }>::new(with_inline);
        for task in self.workspace.tasks() {
            with_tasks.add_task(OpenTaskRef::new(
                task.id().raw(),
                task.title(),
                task.status().needs_attention(),
            ));
        }
        QuickActionLookup::for_language(with_tasks, *self.intent_engine.language_pack())
            .resolve(self.query())
    }

    /// Processes a single [`KeyEvent`]. Returns `false` when the user requests to quit.
    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        match key {
            KeyEvent::Quit => return false,
            KeyEvent::ResizeFocused { dw, dh } => {
                if self.workspace.resize_focused(dw, dh) {
                    if let Some(size) = self
                        .workspace
                        .focused_id()
                        .and_then(|id| self.workspace.task(id))
                        .map(TaskEntry::size)
                    {
                        let mut msg = InlineText::<80>::empty();
                        let _ = write_to_inline(
                            &mut msg,
                            format_args!(
                                "App size: {}% x {}%",
                                size.width_percent(),
                                size.height_percent()
                            ),
                        );
                        self.notice = msg;
                    }
                }
                return true;
            }
            KeyEvent::ToggleIntent => {
                self.intent_open = !self.intent_open;
                self.selected_idx = 0;
                return true;
            }
            KeyEvent::NextTask => {
                self.intent_open = false;
                if let Some(id) = self.workspace.focus_next() {
                    self.set_focus_notice(id);
                }
                return true;
            }
            KeyEvent::PrevTask => {
                self.intent_open = false;
                if let Some(id) = self.workspace.focus_prev() {
                    self.set_focus_notice(id);
                }
                return true;
            }
            KeyEvent::JumpAttention => {
                self.intent_open = false;
                if let Some(id) = self.workspace.jump_next_attention() {
                    self.set_focus_notice(id);
                } else {
                    self.notice =
                        InlineText::from_str_truncating("No tasks need attention right now");
                }
                return true;
            }
            KeyEvent::ToggleFullscreen => {
                self.intent_open = false;
                match self.workspace.toggle_fullscreen() {
                    Ok(WorkspaceLayout::Fullscreen(_)) => {
                        self.notice = InlineText::from_str_truncating(
                            "Fullscreen mode active — press Esc to exit",
                        );
                    }
                    Ok(WorkspaceLayout::SingleFocus(_)) => {
                        self.notice = InlineText::from_str_truncating("Exited Fullscreen mode");
                    }
                    Ok(_) | Err(_) => {
                        self.notice = InlineText::from_str_truncating(
                            "Open a task first to enter Fullscreen mode",
                        );
                    }
                }
                return true;
            }
            KeyEvent::ToggleSplit => {
                self.intent_open = false;
                match self.workspace.toggle_split() {
                    Ok(WorkspaceLayout::Split { .. }) => {
                        self.notice = InlineText::from_str_truncating(
                            "2-Slot Split active (50/50) — press Ctrl+S again for Single-Focus",
                        );
                    }
                    Ok(WorkspaceLayout::SingleFocus(_)) => {
                        self.notice =
                            InlineText::from_str_truncating("Returned to Single-Focus mode");
                    }
                    Ok(WorkspaceLayout::Empty | WorkspaceLayout::Fullscreen(_)) | Err(_) => {
                        self.notice = InlineText::from_str_truncating(
                            "Open at least two tasks to use 2-Slot Split",
                        );
                    }
                }
                return true;
            }
            KeyEvent::ToggleRail => {
                let mode = self.workspace.toggle_rail();
                self.notice = InlineText::from_str_truncating(match mode {
                    RailMode::Expanded => "Right Status Rail: Expanded",
                    RailMode::Hidden => "Right Status Rail: Hidden",
                });
                return true;
            }
            KeyEvent::TickBackground => {
                self.tick_background_jobs();
                return true;
            }
            KeyEvent::CloseTask => {
                let closing_id = self.workspace.focused_id();
                if let Some(closed) = self.workspace.close_focused() {
                    if let Some(id) = closing_id {
                        self.note_editors.remove(id);
                    }
                    let mut msg = InlineText::<80>::empty();
                    let _ = write_to_inline(&mut msg, format_args!("Closed {closed}"));
                    self.notice = msg;
                }
                return true;
            }
            _ => {}
        }

        if self.intent_open {
            self.handle_intent_key(key);
        } else if key == KeyEvent::Escape && self.workspace.exit_fullscreen() {
            self.notice = InlineText::from_str_truncating("Exited Fullscreen mode");
        } else if !self.handle_focused_note_key(key) && key == KeyEvent::Char('/') {
            self.intent_open = true;
            self.selected_idx = 0;
        }
        true
    }

    fn handle_focused_note_key(&mut self, key: KeyEvent) -> bool {
        let Some(id) = self.workspace.focused_id() else {
            return false;
        };
        let Some(task) = self.workspace.task(id) else {
            return false;
        };
        if task.kind() != TaskKind::Note {
            return false;
        }
        let seed = InlineText::<80>::from_str_truncating(task.detail());
        let session = self.note_editors.get_or_open(id, seed.as_str());
        if key == KeyEvent::Char('/') && session.mode() == EditorMode::Navigate {
            return false;
        }
        let Some(text_key) = map_shell_key_to_text(key) else {
            return false;
        };
        if let Some(action) = DualModeKeymap::new().translate(session.mode(), text_key) {
            let _ = session.apply(action);
        }
        true
    }

    fn handle_intent_key(&mut self, key: KeyEvent) {
        let proposals = self.proposals();
        let count = proposals.len();

        match key {
            KeyEvent::Escape => {
                if self.query_len > 0 {
                    self.clear_query();
                } else if self.workspace.task_count() > 0 {
                    self.intent_open = false;
                }
            }
            KeyEvent::Up => {
                if count > 0 {
                    self.selected_idx = (self.selected_idx + count - 1) % count;
                }
            }
            KeyEvent::Down => {
                if count > 0 {
                    self.selected_idx = (self.selected_idx + 1) % count;
                }
            }
            KeyEvent::Backspace => {
                self.pop_query_char();
                self.selected_idx = 0;
            }
            KeyEvent::Char(ch) => {
                self.push_query_char(ch);
                self.selected_idx = 0;
            }
            KeyEvent::Enter => {
                if let Some(chosen) = proposals.get(self.selected_idx).or_else(|| proposals.top()) {
                    self.execute_action(chosen.action());
                }
            }
            _ => {}
        }
    }

    fn execute_action(&mut self, action: ResolvedAction) {
        let query_copy = InlineText::<MAX_QUERY_BYTES>::from_str_truncating(self.query());
        let mut dispatcher = FocusPreservedRoute::new(
            WorkspaceTaskRoute::new(
                &mut self.workspace,
                &mut self.intent_engine,
                &mut self.web_broker,
                &mut self.web_cache,
                &mut self.web_cache_next,
                &mut self.spreadsheet_counter,
                &mut self.note_counter,
                &mut self.notice,
            ),
            &mut self.preferences,
        );
        if let Ok(DispatchOutcome::QuickActionConfirmed { confirmation, .. }) =
            dispatcher.dispatch(IntentRequest::new(action, query_copy.as_str()))
        {
            self.notice = InlineText::from_str_truncating(confirmation.as_str());
        }
        self.clear_query();
        self.selected_idx = 0;
        self.intent_open = false;
    }

    fn tick_background_jobs(&mut self) {
        let mut updates: [(TaskId, TaskStatus); 16] = [(TaskId::new(0), TaskStatus::Idle); 16];
        let mut count = 0usize;

        for entry in self.workspace.tasks() {
            if let TaskStatus::InProgress { done, total } = entry.status() {
                let next_status = if total > 0 && done + 1 >= total {
                    TaskStatus::Done
                } else {
                    TaskStatus::InProgress {
                        done: done.saturating_add(1),
                        total,
                    }
                };
                if count < updates.len() {
                    updates[count] = (entry.id(), next_status);
                    count += 1;
                }
            }
        }

        for &(id, status) in &updates[..count] {
            let _ = self.workspace.update_status(id, status);
        }
        self.notice = if count > 0 {
            InlineText::from_str_truncating("Ticked background task progress in right Status Rail")
        } else {
            InlineText::from_str_truncating("All background jobs are settled")
        };
    }

    fn set_focus_notice(&mut self, id: TaskId) {
        if let Some(entry) = self.workspace.task(id) {
            let mut msg = InlineText::<80>::empty();
            let _ = write_to_inline(
                &mut msg,
                format_args!("Focused: {} [{}]", entry.title(), entry.status()),
            );
            self.notice = msg;
        }
    }

    fn clear_query(&mut self) {
        self.query_len = 0;
    }

    fn push_query_char(&mut self, ch: char) {
        let mut buf = [0u8; 4];
        let encoded = ch.encode_utf8(&mut buf);
        if self.query_len + encoded.len() <= MAX_QUERY_BYTES {
            self.query_bytes[self.query_len..self.query_len + encoded.len()]
                .copy_from_slice(encoded.as_bytes());
            self.query_len += encoded.len();
        }
    }

    fn pop_query_char(&mut self) {
        if self.query_len == 0 {
            return;
        }
        let mut new_len = self.query_len - 1;
        while new_len > 0 && !is_utf8_char_boundary(self.query_bytes[new_len]) {
            new_len -= 1;
        }
        self.query_len = new_len;
    }

    fn web_results_for(&self, id: TaskId) -> Option<&WebSearchResults> {
        self.web_cache
            .iter()
            .flatten()
            .find(|cached| cached.task_id == id)
            .map(|cached| &cached.results)
    }

    /// Renders the complete desktop UI as a clean VT100 frame into `out`.
    pub fn render_vt100(&self, out: &mut impl Write) -> fmt::Result {
        const TOTAL_WIDTH: usize = 98;
        let rail_width: usize = match self.workspace.rail_mode() {
            RailMode::Expanded => 28,
            RailMode::Hidden => 0,
        };
        let main_width = if rail_width > 0 {
            TOTAL_WIDTH - rail_width - 1
        } else {
            TOTAL_WIDTH
        };

        // Clear screen and move cursor home.
        out.write_str("\x1b[2J\x1b[H")?;

        // Top bar
        let mode_label = match self.workspace.layout() {
            WorkspaceLayout::Empty => "Home",
            WorkspaceLayout::SingleFocus(_) => "Single-Focus",
            WorkspaceLayout::Fullscreen(_) => "Fullscreen",
            WorkspaceLayout::Split { .. } => "2-Slot Split (50/50)",
        };
        let alerts = self.workspace.attention_count();
        writeln!(
            out,
            "\x1b[1;36m BADGER OS \x1b[0m| Mode: \x1b[1m{mode_label}\x1b[0m | Attention: \x1b[33m{alerts}\x1b[0m | Learned: {}",
            self.intent_engine.profile().total_selections()
        )?;
        write_rule(out, TOTAL_WIDTH)?;

        // Prepare right rail rows (up to 18 visible lines)
        let mut rail_lines: [InlineText<32>; 18] = [InlineText::empty(); 18];
        self.build_rail_lines(&mut rail_lines);

        // Prepare main area rows (18 lines)
        let mut main_lines: [InlineText<104>; 18] = [InlineText::empty(); 18];
        if self.intent_open {
            self.build_intent_lines(&mut main_lines, main_width);
        } else {
            self.build_workspace_lines(&mut main_lines, main_width);
        }

        // Composite main area (left) + Live Task Status Rail (right)
        for row in 0..18 {
            write_padded(out, main_lines[row].as_str(), main_width)?;
            if rail_width > 0 {
                out.write_str("│")?;
                write_padded(out, rail_lines[row].as_str(), rail_width)?;
            }
            out.write_str("\r\n")?;
        }

        write_rule(out, TOTAL_WIDTH)?;
        if !self.notice.is_empty() {
            writeln!(out, " \x1b[2m{}\x1b[0m\r", self.notice.as_str())?;
        }
        writeln!(
            out,
            " [Ctrl+Space] Intent [Ctrl+N/P] Switch [Ctrl+A] Alert [Ctrl+F] Full [Ctrl+S] Split [Ctrl+R] Rail [Ctrl+Q] Quit\r"
        )?;
        Ok(())
    }

    fn build_intent_lines(&self, lines: &mut [InlineText<104>; 18], width: usize) {
        let proposals = self.proposals();
        let _ = write_to_inline(&mut lines[1], format_args!("  What would you like to do?"));
        let _ = write_to_inline(&mut lines[2], format_args!("  > {}_", self.query()));
        let _ = write_to_inline(
            &mut lines[3],
            format_args!(
                "  {}",
                "----------------------------------------------------"
            ),
        );

        let mut row = 5usize;
        for (idx, item) in proposals.iter().enumerate() {
            if row >= 15 {
                break;
            }
            let marker = if idx == self.selected_idx {
                "[Enter]"
            } else {
                " [ ↓ ] "
            };
            let pointer = if idx == self.selected_idx { ">" } else { " " };
            if item.is_web() && !self.query().trim().is_empty() {
                let _ = write_to_inline(
                    &mut lines[row],
                    format_args!(
                        " {pointer} {marker} Search web: \"{}\" ({}%)",
                        self.query().trim(),
                        item.confidence()
                    ),
                );
            } else {
                let label = item.label_text();
                let _ = write_to_inline(
                    &mut lines[row],
                    format_args!(
                        " {pointer} {marker} {} ({}%)",
                        label.as_str(),
                        item.confidence()
                    ),
                );
            }
            let _ = write_to_inline(
                &mut lines[row + 1],
                format_args!("            [{}]", item.category()),
            );
            row += 2;
        }

        if width >= 50 {
            let _ = write_to_inline(
                &mut lines[15],
                format_args!("  Try: 'neue tabelle erstellen', '42 * 13', 'Rezept Pfannkuchen'"),
            );
            let _ = write_to_inline(
                &mut lines[16],
                format_args!("  [↑/↓] Choose   [Enter] Run   [Esc] Clear/Close"),
            );
        }
    }

    fn build_workspace_lines(&self, lines: &mut [InlineText<104>; 18], width: usize) {
        match self.workspace.layout() {
            WorkspaceLayout::Empty => {
                let _ = write_to_inline(
                    &mut lines[6],
                    format_args!("  No active task. Press [Ctrl+Space] or [/] to start."),
                );
            }
            WorkspaceLayout::SingleFocus(id) | WorkspaceLayout::Fullscreen(id) => {
                if let Some(entry) = self.workspace.task(id) {
                    self.render_task_pane(entry, lines, 0, width);
                }
            }
            WorkspaceLayout::Split { left, right, .. } => {
                let half = width.saturating_sub(3) / 2;
                let mut left_lines: [InlineText<104>; 18] = [InlineText::empty(); 18];
                let mut right_lines: [InlineText<104>; 18] = [InlineText::empty(); 18];
                if let Some(l) = self.workspace.task(left) {
                    self.render_task_pane(l, &mut left_lines, 0, half);
                }
                if let Some(r) = self.workspace.task(right) {
                    self.render_task_pane(r, &mut right_lines, 0, half);
                }
                for row in 0..18 {
                    let _ = write_split_row(
                        &mut lines[row],
                        left_lines[row].as_str(),
                        right_lines[row].as_str(),
                        half,
                    );
                }
            }
        }
    }

    fn render_task_pane(
        &self,
        entry: &TaskEntry,
        lines: &mut [InlineText<104>; 18],
        start_row: usize,
        _width: usize,
    ) {
        let _ = write_to_inline(
            &mut lines[start_row],
            format_args!(
                " {} {}  [{}]",
                entry.status().glyph(),
                entry.title(),
                entry.kind().label()
            ),
        );
        let _ = write_to_inline(
            &mut lines[start_row + 1],
            format_args!(" Status: {} | {}", entry.status(), entry.detail()),
        );
        let _ = write_to_inline(
            &mut lines[start_row + 2],
            format_args!(" --------------------------------------------------"),
        );

        match entry.kind() {
            TaskKind::Spreadsheet => {
                let _ = write_to_inline(
                    &mut lines[start_row + 4],
                    format_args!("   |    A (Item)    |   B (Qty)  |  C (Total)"),
                );
                let _ = write_to_inline(
                    &mut lines[start_row + 5],
                    format_args!(" --+----------------+------------+------------"),
                );
                let _ = write_to_inline(
                    &mut lines[start_row + 6],
                    format_args!(" 1 | [Ready]        |          0 |       0.00"),
                );
                let _ = write_to_inline(
                    &mut lines[start_row + 7],
                    format_args!(" 2 |                |            |           "),
                );
                let _ = write_to_inline(
                    &mut lines[start_row + 8],
                    format_args!(" 3 |                |            |           "),
                );
                let _ = write_to_inline(
                    &mut lines[start_row + 10],
                    format_args!(" Sandboxed Offline Container (Zero NetCap)"),
                );
            }
            TaskKind::WebResults => {
                if let Some(results) = self.web_results_for(entry.id()) {
                    let mut row = start_row + 4;
                    for (i, item) in results.iter().enumerate() {
                        if row + 2 >= lines.len() {
                            break;
                        }
                        let _ = write_to_inline(
                            &mut lines[row],
                            format_args!(" {}. {}  ({})", i + 1, item.title(), item.source()),
                        );
                        let _ = write_to_inline(
                            &mut lines[row + 1],
                            format_args!("    {}", item.snippet()),
                        );
                        row += 3;
                    }
                }
            }
            TaskKind::Calculator => {
                let _ = write_to_inline(
                    &mut lines[start_row + 4],
                    format_args!(" Expression: {}", entry.detail()),
                );
                let eval_result = badger_calc::Expression::parse(entry.detail()).and_then(|expr| {
                    badger_calc::Evaluator::evaluate(
                        &mut badger_calc::ParsedEvaluator::new(),
                        &expr,
                    )
                });
                match eval_result {
                    Ok(value) => {
                        let _ = write_to_inline(
                            &mut lines[start_row + 5],
                            format_args!(" Result:     = {value}"),
                        );
                    }
                    Err(fault) => {
                        let _ = write_to_inline(
                            &mut lines[start_row + 5],
                            format_args!(" Status:     {fault}"),
                        );
                    }
                }
                let _ = write_to_inline(
                    &mut lines[start_row + 7],
                    format_args!(" Sandboxed Offline Calculator (Zero NetCap)"),
                );
            }
            TaskKind::Note => {
                if let Some(session) = self.note_editors.get(entry.id()) {
                    let buf = session.buffer();
                    let (cur_line, cur_col) = buf.line_col(session.selection().start());
                    let _ = write_to_inline(
                        &mut lines[start_row + 4],
                        format_args!(
                            " [{}] Z{} L{}:{}  (Esc: Mode | e/q: Sel | +/-: Zoom)",
                            session.mode().label(),
                            session.zoom().level(),
                            cur_line + 1,
                            cur_col + 1,
                        ),
                    );
                    let mut row = start_row + 5;
                    for line_idx in 0..buf.line_count() {
                        if row >= lines.len() {
                            break;
                        }
                        if !session.is_line_visible(line_idx) {
                            continue;
                        }
                        if let Some((s, e)) = buf.line_range(line_idx) {
                            let marker = if line_idx == cur_line {
                                if session.mode() == EditorMode::Navigate {
                                    ">"
                                } else {
                                    "|"
                                }
                            } else {
                                " "
                            };
                            let _ = write_to_inline(
                                &mut lines[row],
                                format_args!(" {marker} {}", &buf.as_str()[s..e]),
                            );
                            row += 1;
                        }
                    }
                } else {
                    let _ = write_to_inline(
                        &mut lines[start_row + 4],
                        format_args!(" [WRITE] Z0 L1:1  (Esc: Navigate | Type directly)"),
                    );
                    let _ = write_to_inline(
                        &mut lines[start_row + 5],
                        format_args!(" | {}", entry.detail()),
                    );
                }
            }
            TaskKind::Library => {
                let _ = write_to_inline(
                    &mut lines[start_row + 4],
                    format_args!(" Files & Tags  |  Content-Addressed Catalog (ADR-002)"),
                );
                let _ = write_to_inline(
                    &mut lines[start_row + 5],
                    format_args!(" Filter by type or #category across all file kinds."),
                );
            }
            TaskKind::Settings => {
                let _ = write_to_inline(
                    &mut lines[start_row + 4],
                    format_args!(" Theme: Minimal Calm  |  Rail: Right (Default)"),
                );
                let _ = write_to_inline(
                    &mut lines[start_row + 5],
                    format_args!(" Intent Engine: Offline Probabilistic (Zero LLM)"),
                );
                let _ = write_to_inline(
                    &mut lines[start_row + 6],
                    format_args!(" Network Policy: Offline / LAN-Only / Internet-Only"),
                );
            }
            TaskKind::OperatorConsole => {
                let _ = write_to_inline(
                    &mut lines[start_row + 4],
                    format_args!(" Trusted-Path Operator Console (sudo-free user admin)"),
                );
            }
            TaskKind::BadgerMaze => {
                let _ = write_to_inline(
                    &mut lines[start_row + 4],
                    format_args!(" Badger Maze Arcade (Arrows / WASD, Space Pause, R Restart)"),
                );
            }
            TaskKind::BomberBadger => {
                let _ = write_to_inline(
                    &mut lines[start_row + 4],
                    format_args!(" Bomber Badger 4P (Controllers / Arrows, B1-B4 / Space Bomb)"),
                );
            }
            TaskKind::BadgerKart => {
                let _ = write_to_inline(
                    &mut lines[start_row + 4],
                    format_args!(" Badger Kart Mode-7 4P (Arrows / Pad, Space Drift, E Item)"),
                );
            }
            TaskKind::BackgroundJob => {
                let _ = write_to_inline(
                    &mut lines[start_row + 4],
                    format_args!(" Command/Detail: {}", entry.detail()),
                );
                let _ = write_to_inline(
                    &mut lines[start_row + 6],
                    format_args!(" Press [Ctrl+T] to advance live background progress."),
                );
            }
        }
    }

    fn build_rail_lines(&self, lines: &mut [InlineText<32>; 18]) {
        match self.workspace.rail_mode() {
            RailMode::Hidden => {}
            RailMode::Expanded => {
                let _ = write_to_inline(&mut lines[0], format_args!(" LIVE TASK STATUS"));
                let _ = write_to_inline(&mut lines[1], format_args!(" ------------------------"));
                let mut row = 2usize;
                for entry in self.workspace.tasks() {
                    if row + 1 >= lines.len() {
                        break;
                    }
                    let focus = if self.workspace.focused_id() == Some(entry.id()) {
                        ">"
                    } else {
                        " "
                    };
                    let _ = write_to_inline(
                        &mut lines[row],
                        format_args!("{focus}{} {}", entry.status().glyph(), entry.title()),
                    );
                    let _ =
                        write_to_inline(&mut lines[row + 1], format_args!("   {}", entry.status()));
                    row += 2;
                }
            }
        }
    }
}

const fn is_utf8_char_boundary(byte: u8) -> bool {
    (byte & 0b1100_0000) != 0b1000_0000
}

fn write_rule(out: &mut impl Write, width: usize) -> fmt::Result {
    for _ in 0..width {
        out.write_char('─')?;
    }
    out.write_str("\r\n")
}

fn write_padded(out: &mut impl Write, text: &str, width: usize) -> fmt::Result {
    let mut written = 0usize;
    for ch in text.chars() {
        if written >= width {
            break;
        }
        out.write_char(ch)?;
        written += 1;
    }
    while written < width {
        out.write_char(' ')?;
        written += 1;
    }
    Ok(())
}

fn write_split_row(
    dest: &mut InlineText<104>,
    left: &str,
    right: &str,
    half: usize,
) -> fmt::Result {
    let mut buf = InlineBuf::<104>::new();
    write_padded(&mut buf, left, half)?;
    buf.write_str(" │ ")?;
    write_padded(&mut buf, right, half)?;
    *dest = InlineText::from_str_truncating(buf.as_str());
    Ok(())
}

struct InlineBuf<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> InlineBuf<N> {
    const fn new() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> Write for InlineBuf<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for ch in s.chars() {
            let mut tmp = [0u8; 4];
            let enc = ch.encode_utf8(&mut tmp);
            if self.len + enc.len() > N {
                break;
            }
            self.bytes[self.len..self.len + enc.len()].copy_from_slice(enc.as_bytes());
            self.len += enc.len();
        }
        Ok(())
    }
}

fn write_to_inline<const N: usize>(
    dest: &mut InlineText<N>,
    args: fmt::Arguments<'_>,
) -> fmt::Result {
    let mut buf = InlineBuf::<N>::new();
    buf.write_fmt(args)?;
    *dest = InlineText::from_str_truncating(buf.as_str());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn type_text<B: WebSearch>(shell: &mut DesktopShell<B>, text: &str) {
        for ch in text.chars() {
            assert!(shell.handle_key(KeyEvent::Char(ch)));
        }
    }

    #[test]
    fn typing_german_spreadsheet_intent_creates_spreadsheet_task() {
        let mut shell = DesktopShell::demo();
        shell.set_language(LanguageTag::DE);
        type_text(&mut shell, "möchte neue tabelle erstellen");
        assert_eq!(
            shell.suggestions().top().unwrap().intent(),
            IntentKind::SpreadsheetCreate
        );

        assert!(shell.handle_key(KeyEvent::Enter));
        assert!(!shell.is_intent_open());
        let focused = shell.workspace().focused_id().unwrap();
        assert_eq!(
            shell.workspace().task(focused).unwrap().kind(),
            TaskKind::Spreadsheet
        );
    }

    #[test]
    fn typing_pancake_recipe_opens_isolated_web_search_results() {
        let mut shell = DesktopShell::demo();
        type_text(&mut shell, "Rezept Pfannkuchen");
        assert_eq!(
            shell.suggestions().top().unwrap().intent(),
            IntentKind::WebSearch
        );

        assert!(shell.handle_key(KeyEvent::Enter));
        let focused = shell.workspace().focused_id().unwrap();
        let entry = shell.workspace().task(focused).unwrap();
        assert_eq!(entry.kind(), TaskKind::WebResults);
        assert!(entry.title().contains("Pfannkuchen"));
    }

    #[test]
    fn attention_jump_and_two_slot_split_work_via_keyboard() {
        let mut shell = DesktopShell::demo();
        assert!(shell.handle_key(KeyEvent::JumpAttention));
        let err_id = shell.workspace().focused_id().unwrap();
        assert_eq!(
            shell.workspace().task(err_id).unwrap().status(),
            TaskStatus::Error
        );

        assert!(shell.handle_key(KeyEvent::ToggleSplit));
        assert!(matches!(
            shell.workspace().layout(),
            WorkspaceLayout::Split { left, .. } if left == err_id
        ));
        assert_eq!(shell.workspace().rail_mode(), RailMode::Expanded);
    }

    #[test]
    fn renders_clean_vt100_frame_without_heap() {
        let shell = DesktopShell::demo();
        let mut out = InlineBuf::<4096>::new();
        shell.render_vt100(&mut out).unwrap();
        let rendered = out.as_str();
        assert!(rendered.contains("BADGER OS"));
        assert!(rendered.contains("LIVE TASK STATUS"));
        assert!(rendered.contains("What would you like to do?"));
    }

    #[test]
    fn fullscreen_toggle_and_escape_work_via_keyboard() {
        let mut shell = DesktopShell::demo();
        let focused = shell.workspace().focused_id().unwrap();

        assert!(shell.handle_key(KeyEvent::ToggleFullscreen));
        assert!(!shell.is_intent_open());
        assert_eq!(
            shell.workspace().layout(),
            WorkspaceLayout::Fullscreen(focused)
        );
        assert_eq!(shell.workspace().rail_mode(), RailMode::Hidden);

        assert!(shell.handle_key(KeyEvent::Escape));
        assert_eq!(
            shell.workspace().layout(),
            WorkspaceLayout::SingleFocus(focused)
        );
        assert_eq!(shell.workspace().rail_mode(), RailMode::Expanded);
    }

    #[test]
    fn resolves_pending_task_and_clears_attention() {
        let mut shell = DesktopShell::demo();
        let initial_alerts = shell.workspace().attention_count();
        assert!(initial_alerts >= 1);

        assert!(shell.handle_key(KeyEvent::JumpAttention));
        let alert_id = shell.workspace().focused_id().unwrap();
        shell.resolve_task(alert_id, TaskStatus::Done, "Confirmed");
        assert_eq!(
            shell.workspace().task(alert_id).unwrap().status(),
            TaskStatus::Done
        );
        assert_eq!(shell.workspace().attention_count(), initial_alerts - 1);
    }

    #[test]
    fn open_task_switching_surfaces_active_task_and_focuses_it_on_enter() {
        let mut shell = DesktopShell::demo();
        shell.set_query("backup");

        let top = shell.proposals().top().expect("top proposal");
        assert_eq!(top.label_text().as_str(), "Switch to: Backup Photos");
        assert_eq!(top.category(), "Open Task");

        assert!(shell.handle_key(KeyEvent::Enter));
        assert!(!shell.is_intent_open());
        let focused = shell.workspace().focused_id().unwrap();
        assert_eq!(
            shell.workspace().task(focused).unwrap().title(),
            "Backup Photos"
        );
    }

    #[test]
    fn profile_vault_persists_and_restores_learned_intents_across_shell_restart() {
        let mut vault =
            badger_intent::CachedProfileVault::new(badger_intent::FakeProfileVault::new());

        let mut shell_a = DesktopShell::demo();
        assert!(!shell_a.load_intent_profile(&mut vault).unwrap());
        shell_a.set_query("monatsabrechnung");
        shell_a.confirm_suggestion(1); // train or use record directly via repeated selection
        shell_a.set_query("neue tabelle");
        shell_a.confirm_suggestion(0);
        shell_a.save_intent_profile(&mut vault).unwrap();

        let mut shell_b = DesktopShell::demo();
        assert!(shell_b.load_intent_profile(&mut vault).unwrap());
        assert_eq!(
            shell_b.intent_engine().profile().total_selections(),
            shell_a.intent_engine().profile().total_selections()
        );
    }

    #[test]
    fn quick_system_actions_preserve_active_task_focus_and_show_brief_confirmation() {
        let mut shell = DesktopShell::demo();
        let initial_focused = shell.workspace().focused_id().unwrap();
        let initial_count = shell.workspace().task_count();
        assert_eq!(
            shell.system_preferences().appearance(),
            ThemeAppearance::Light
        );

        // Execute one-shot quick action ("dark mode") — must NOT steal focus or open a task.
        shell.set_query("dark mode");
        let top = shell.proposals().top().expect("top proposal");
        assert_eq!(top.category(), "Quick Action");
        assert!(shell.handle_key(KeyEvent::Enter));

        assert!(!shell.is_intent_open());
        assert_eq!(shell.workspace().focused_id(), Some(initial_focused));
        assert_eq!(shell.workspace().task_count(), initial_count);
        assert_eq!(
            shell.system_preferences().appearance(),
            ThemeAppearance::Dark
        );
        assert_eq!(shell.notice(), "Dark mode enabled");

        // Switch to German and execute German one-shot quick action ("lauter") — still preserves focus.
        shell.set_language(LanguageTag::DE);
        shell.set_query("lauter");
        assert!(shell.handle_key(KeyEvent::Enter));
        assert_eq!(shell.workspace().focused_id(), Some(initial_focused));
        assert_eq!(shell.workspace().task_count(), initial_count);
        assert_eq!(shell.system_preferences().volume_percent(), 80);
        assert_eq!(shell.notice(), "Volume: 80%");
    }

    #[test]
    fn focus_task_in_slot_swaps_only_the_active_split_slot() {
        let mut shell = DesktopShell::demo();
        assert!(shell.handle_key(KeyEvent::ToggleSplit));
        let (left_id, right_id) = match shell.workspace().layout() {
            WorkspaceLayout::Split { left, right, .. } => (left, right),
            other => panic!("expected split layout, got {other:?}"),
        };
        let third_id = shell
            .workspace()
            .tasks()
            .map(TaskEntry::id)
            .find(|&id| id != left_id && id != right_id)
            .expect("demo workspace has >= 3 tasks");

        // Preview a 3rd task into the right slot: left must remain untouched.
        shell.focus_task_in_slot(third_id, SplitSlot::Right);
        assert_eq!(
            shell.workspace().layout(),
            WorkspaceLayout::Split {
                left: left_id,
                right: third_id,
                active: SplitSlot::Right,
            }
        );

        // Reverting right slot restores the original split layout cleanly.
        shell.focus_task_in_slot(right_id, SplitSlot::Right);
        assert_eq!(
            shell.workspace().layout(),
            WorkspaceLayout::Split {
                left: left_id,
                right: right_id,
                active: SplitSlot::Right,
            }
        );
    }

    #[test]
    fn focused_note_supports_live_dual_mode_editing_formatting_and_intent_reopen() {
        let mut shell = DesktopShell::new(FakeWebSearch::new());
        // Open a fresh note task via Intent Surface.
        shell.set_query("write a note");
        assert!(shell.handle_key(KeyEvent::Enter));
        assert!(!shell.is_intent_open());
        assert_eq!(shell.focused_note_mode(), Some(EditorMode::Write));

        // Type in Write mode (including '/' which must NOT hijack focus in Write mode).
        for ch in "Hi/".chars() {
            assert!(shell.handle_key(KeyEvent::Char(ch)));
        }
        assert!(!shell.is_intent_open());
        assert!(shell.focused_note_text().unwrap().starts_with("Hi/"));

        // Press Esc -> Navigate mode, move left onto "Hi", expand word, toggle Bold, then Undo.
        assert!(shell.handle_key(KeyEvent::Escape));
        assert_eq!(shell.focused_note_mode(), Some(EditorMode::Navigate));
        assert!(shell.handle_key(KeyEvent::Char('a')));
        assert!(shell.handle_key(KeyEvent::Char('a')));
        assert!(shell.handle_key(KeyEvent::Char('e')));
        assert!(shell.handle_key(KeyEvent::Char('b')));
        assert!(shell.focused_note_text().unwrap().starts_with("**Hi**/"));
        assert!(shell.handle_key(KeyEvent::Char('u')));
        assert!(shell.focused_note_text().unwrap().starts_with("Hi/"));

        // Pressing '/' in Navigate mode reopens the Central Intent Surface cleanly.
        assert!(shell.handle_key(KeyEvent::Char('/')));
        assert!(shell.is_intent_open());
    }

    #[test]
    fn focused_note_saves_and_reopens_through_note_archive_decorator_stack() {
        use badger_text::{
            AuditedNoteArchive, FakeNoteArchive, MaxBytesNoteArchive, NoteArchive,
            ReadOnlyNoteArchive, RingDocumentLog,
        };

        let mut archive = AuditedNoteArchive::new(
            MaxBytesNoteArchive::new(FakeNoteArchive::<8, 1024>::new(), 256),
            RingDocumentLog::<8>::empty(),
        );
        let mut shell = DesktopShell::new(FakeWebSearch::new());
        shell.set_query("write a note");
        assert!(shell.handle_key(KeyEvent::Enter));
        for ch in "# Rezept\nPfannkuchen".chars() {
            assert!(shell.handle_key(KeyEvent::Char(ch)));
        }
        let saved = shell.save_focused_note(&mut archive).unwrap().unwrap();
        assert_eq!(saved.title().as_str(), "Rezept");
        assert_eq!(saved.revision(), 1);
        assert_eq!(archive.log().len(), 1);
        assert_eq!(archive.catalog().len(), 1);
        let expected_text = InlineText::<80>::from_str_truncating(
            shell.focused_note_text().expect("focused note text"),
        );

        // Close note and reopen from archive -> exact content restored!
        assert!(shell.handle_key(KeyEvent::CloseTask));
        let reopened = shell.open_saved_note(&mut archive, saved.hash()).unwrap();
        assert_eq!(shell.workspace().focused_id(), Some(reopened));
        assert_eq!(shell.focused_note_text(), Some(expected_text.as_str()));
        assert!(shell
            .focused_note_text()
            .unwrap()
            .starts_with("# Rezept\nPfannkuchen"));

        // ReadOnlyNoteArchive decorator rejects save cleanly.
        let mut ro = ReadOnlyNoteArchive::new(FakeNoteArchive::<4, 256>::new());
        assert_eq!(
            shell.save_focused_note(&mut ro).unwrap_err(),
            DocumentStoreFault::ReadOnly
        );
    }
}
