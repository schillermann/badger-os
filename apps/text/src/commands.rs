//! Executable [`EditorCommands`] catalog and dispatcher bridging `badger-text` into Badger OS
//! Intent Search (`AppCommandSpec` + `AppInput::Action(u16)`) without leaking editor internals
//! across crate or EL0-IPC boundaries.

use badger_compositor::{AppCommandSpec, StandardVerb};

use crate::diagnostics::DiagnosticSource;
use crate::mode::{DocumentKind, EditorAction, InlineFormat, JumpTarget};
use crate::session::EditorSession;
use crate::structure::StructureLens;

const CMD_UNDO: u16 = 1;
const CMD_REDO: u16 = 2;
const CMD_COPY: u16 = 3;
const CMD_CUT: u16 = 4;
const CMD_PASTE: u16 = 5;
const CMD_LINE_START: u16 = 6;
const CMD_LINE_END: u16 = 7;
const CMD_DOC_START: u16 = 8;
const CMD_DOC_END: u16 = 9;
const CMD_PREV_WORD: u16 = 10;
const CMD_NEXT_WORD: u16 = 11;
const CMD_MOVE_LINE_UP: u16 = 12;
const CMD_MOVE_LINE_DOWN: u16 = 13;
const CMD_ZOOM_OUT: u16 = 14;
const CMD_ZOOM_IN: u16 = 15;
const CMD_TOGGLE_MODE: u16 = 16;
const CMD_BOLD: u16 = 17;
const CMD_ITALIC: u16 = 18;
const CMD_HEADING: u16 = 19;
const CMD_LIST: u16 = 20;
const CMD_NEXT_DIAGNOSTIC: u16 = 21;
/// Opaque `AppInput::Action` identifier for explicit ADR-004 document saving (checkpoint).
pub const CMD_SAVE: u16 = 22;
/// Opaque `AppInput::Action` identifier for non-destructive restoration of the previous version.
pub const CMD_PREVIOUS_VERSION: u16 = 23;

const SPEC_UNDO: AppCommandSpec = AppCommandSpec::verb(CMD_UNDO, StandardVerb::Undo, "U");
const SPEC_REDO: AppCommandSpec = AppCommandSpec::verb(CMD_REDO, StandardVerb::Redo, "SHIFT+U");
const SPEC_COPY: AppCommandSpec = AppCommandSpec::verb(CMD_COPY, StandardVerb::Copy, "C");
const SPEC_CUT: AppCommandSpec = AppCommandSpec::verb(CMD_CUT, StandardVerb::Cut, "X");
const SPEC_PASTE: AppCommandSpec = AppCommandSpec::verb(CMD_PASTE, StandardVerb::Paste, "V");
const SPEC_LINE_START: AppCommandSpec =
    AppCommandSpec::verb(CMD_LINE_START, StandardVerb::LineStart, "SHIFT+A");
const SPEC_LINE_END: AppCommandSpec =
    AppCommandSpec::verb(CMD_LINE_END, StandardVerb::LineEnd, "SHIFT+D");
const SPEC_DOC_START: AppCommandSpec =
    AppCommandSpec::verb(CMD_DOC_START, StandardVerb::DocStart, "G");
const SPEC_DOC_END: AppCommandSpec =
    AppCommandSpec::verb(CMD_DOC_END, StandardVerb::DocEnd, "SHIFT+G");
const SPEC_PREV_WORD: AppCommandSpec =
    AppCommandSpec::verb(CMD_PREV_WORD, StandardVerb::PrevWord, "SHIFT+Q");
const SPEC_NEXT_WORD: AppCommandSpec =
    AppCommandSpec::verb(CMD_NEXT_WORD, StandardVerb::NextWord, "SHIFT+E");
const SPEC_MOVE_LINE_UP: AppCommandSpec =
    AppCommandSpec::verb(CMD_MOVE_LINE_UP, StandardVerb::MoveLineUp, "SHIFT+W");
const SPEC_MOVE_LINE_DOWN: AppCommandSpec =
    AppCommandSpec::verb(CMD_MOVE_LINE_DOWN, StandardVerb::MoveLineDown, "SHIFT+S");
const SPEC_ZOOM_OUT: AppCommandSpec =
    AppCommandSpec::verb(CMD_ZOOM_OUT, StandardVerb::ZoomOut, "-");
const SPEC_ZOOM_IN: AppCommandSpec = AppCommandSpec::verb(CMD_ZOOM_IN, StandardVerb::ZoomIn, "+");
const SPEC_TOGGLE_MODE: AppCommandSpec =
    AppCommandSpec::verb(CMD_TOGGLE_MODE, StandardVerb::ToggleMode, "ESC");
const SPEC_BOLD: AppCommandSpec = AppCommandSpec::verb(CMD_BOLD, StandardVerb::Bold, "B");
const SPEC_ITALIC: AppCommandSpec = AppCommandSpec::verb(CMD_ITALIC, StandardVerb::Italic, "K");
const SPEC_HEADING: AppCommandSpec = AppCommandSpec::verb(CMD_HEADING, StandardVerb::Heading, "H");
const SPEC_LIST: AppCommandSpec = AppCommandSpec::verb(CMD_LIST, StandardVerb::List, "L");
const SPEC_NEXT_DIAGNOSTIC: AppCommandSpec =
    AppCommandSpec::verb(CMD_NEXT_DIAGNOSTIC, StandardVerb::NextDiagnostic, "N");
const SPEC_SAVE: AppCommandSpec = AppCommandSpec::verb(CMD_SAVE, StandardVerb::Save, "CTRL+ENTER");
const SPEC_PREVIOUS_VERSION: AppCommandSpec =
    AppCommandSpec::verb(CMD_PREVIOUS_VERSION, StandardVerb::PreviousVersion, "");

const PROSE_COMMANDS: [AppCommandSpec; 20] = [
    SPEC_UNDO,
    SPEC_REDO,
    SPEC_COPY,
    SPEC_CUT,
    SPEC_PASTE,
    SPEC_LINE_START,
    SPEC_LINE_END,
    SPEC_DOC_START,
    SPEC_DOC_END,
    SPEC_PREV_WORD,
    SPEC_NEXT_WORD,
    SPEC_MOVE_LINE_UP,
    SPEC_MOVE_LINE_DOWN,
    SPEC_ZOOM_OUT,
    SPEC_ZOOM_IN,
    SPEC_TOGGLE_MODE,
    SPEC_BOLD,
    SPEC_ITALIC,
    SPEC_HEADING,
    SPEC_LIST,
];

const CODE_COMMANDS: [AppCommandSpec; 17] = [
    SPEC_UNDO,
    SPEC_REDO,
    SPEC_COPY,
    SPEC_CUT,
    SPEC_PASTE,
    SPEC_LINE_START,
    SPEC_LINE_END,
    SPEC_DOC_START,
    SPEC_DOC_END,
    SPEC_PREV_WORD,
    SPEC_NEXT_WORD,
    SPEC_MOVE_LINE_UP,
    SPEC_MOVE_LINE_DOWN,
    SPEC_ZOOM_OUT,
    SPEC_ZOOM_IN,
    SPEC_TOGGLE_MODE,
    SPEC_NEXT_DIAGNOSTIC,
];

const PROSE_PERSISTED_COMMANDS: [AppCommandSpec; 22] = [
    SPEC_UNDO,
    SPEC_REDO,
    SPEC_COPY,
    SPEC_CUT,
    SPEC_PASTE,
    SPEC_LINE_START,
    SPEC_LINE_END,
    SPEC_DOC_START,
    SPEC_DOC_END,
    SPEC_PREV_WORD,
    SPEC_NEXT_WORD,
    SPEC_MOVE_LINE_UP,
    SPEC_MOVE_LINE_DOWN,
    SPEC_ZOOM_OUT,
    SPEC_ZOOM_IN,
    SPEC_TOGGLE_MODE,
    SPEC_BOLD,
    SPEC_ITALIC,
    SPEC_HEADING,
    SPEC_LIST,
    SPEC_SAVE,
    SPEC_PREVIOUS_VERSION,
];

const CODE_PERSISTED_COMMANDS: [AppCommandSpec; 19] = [
    SPEC_UNDO,
    SPEC_REDO,
    SPEC_COPY,
    SPEC_CUT,
    SPEC_PASTE,
    SPEC_LINE_START,
    SPEC_LINE_END,
    SPEC_DOC_START,
    SPEC_DOC_END,
    SPEC_PREV_WORD,
    SPEC_NEXT_WORD,
    SPEC_MOVE_LINE_UP,
    SPEC_MOVE_LINE_DOWN,
    SPEC_ZOOM_OUT,
    SPEC_ZOOM_IN,
    SPEC_TOGGLE_MODE,
    SPEC_NEXT_DIAGNOSTIC,
    SPEC_SAVE,
    SPEC_PREVIOUS_VERSION,
];

/// Immutable command catalog and opaque-ID dispatcher for [`EditorSession`] (single source of
/// truth pairing Intent Search [`AppCommandSpec`]s with [`EditorAction`]s).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditorCommands {
    doc_kind: DocumentKind,
}

impl EditorCommands {
    /// Opaque `AppInput::Action` identifier for explicit ADR-004 document saving (checkpoint).
    pub const SAVE_ACTION_ID: u16 = CMD_SAVE;

    /// Opaque `AppInput::Action` identifier for restoring the previous document version.
    pub const PREVIOUS_VERSION_ACTION_ID: u16 = CMD_PREVIOUS_VERSION;

    /// Code-free primary constructor scoped to `doc_kind`.
    #[must_use]
    pub const fn new(doc_kind: DocumentKind) -> Self {
        Self { doc_kind }
    }

    /// Returns all executable [`AppCommandSpec`]s available for this document kind (in-memory only).
    #[must_use]
    pub const fn specs(self) -> &'static [AppCommandSpec] {
        match self.doc_kind {
            DocumentKind::Prose => &PROSE_COMMANDS,
            DocumentKind::Code => &CODE_COMMANDS,
        }
    }

    /// Returns all executable [`AppCommandSpec`]s including [`StandardVerb::Save`] for persisted
    /// documents decorated by [`crate::PersistedNotesHost`].
    #[must_use]
    pub const fn persisted_specs(self) -> &'static [AppCommandSpec] {
        match self.doc_kind {
            DocumentKind::Prose => &PROSE_PERSISTED_COMMANDS,
            DocumentKind::Code => &CODE_PERSISTED_COMMANDS,
        }
    }

    /// Resolves opaque `action_id` into its [`EditorAction`] when permitted for this document kind.
    #[must_use]
    pub const fn action_for(self, action_id: u16) -> Option<EditorAction> {
        match action_id {
            CMD_UNDO => Some(EditorAction::Undo),
            CMD_REDO => Some(EditorAction::Redo),
            CMD_COPY => Some(EditorAction::Copy),
            CMD_CUT => Some(EditorAction::Cut),
            CMD_PASTE => Some(EditorAction::Paste),
            CMD_LINE_START => Some(EditorAction::Jump(JumpTarget::LineStart)),
            CMD_LINE_END => Some(EditorAction::Jump(JumpTarget::LineEnd)),
            CMD_DOC_START => Some(EditorAction::Jump(JumpTarget::DocStart)),
            CMD_DOC_END => Some(EditorAction::Jump(JumpTarget::DocEnd)),
            CMD_PREV_WORD => Some(EditorAction::Jump(JumpTarget::PrevWord)),
            CMD_NEXT_WORD => Some(EditorAction::Jump(JumpTarget::NextWord)),
            CMD_MOVE_LINE_UP => Some(EditorAction::MoveSelectionUp),
            CMD_MOVE_LINE_DOWN => Some(EditorAction::MoveSelectionDown),
            CMD_ZOOM_OUT => Some(EditorAction::ZoomOut),
            CMD_ZOOM_IN => Some(EditorAction::ZoomIn),
            CMD_TOGGLE_MODE => Some(EditorAction::ToggleMode),
            CMD_BOLD if matches!(self.doc_kind, DocumentKind::Prose) => {
                Some(EditorAction::Format(InlineFormat::Bold))
            }
            CMD_ITALIC if matches!(self.doc_kind, DocumentKind::Prose) => {
                Some(EditorAction::Format(InlineFormat::Italic))
            }
            CMD_HEADING if matches!(self.doc_kind, DocumentKind::Prose) => {
                Some(EditorAction::Format(InlineFormat::HeadingCycle))
            }
            CMD_LIST if matches!(self.doc_kind, DocumentKind::Prose) => {
                Some(EditorAction::Format(InlineFormat::ListToggle))
            }
            CMD_NEXT_DIAGNOSTIC if matches!(self.doc_kind, DocumentKind::Code) => {
                Some(EditorAction::JumpToNextDiagnostic)
            }
            _ => None,
        }
    }

    /// Executes the command identified by `action_id` against `session`; returns `true` when
    /// `action_id` matched a valid command for this document kind.
    pub fn dispatch<
        L: StructureLens,
        D: DiagnosticSource,
        const DOC_CAP: usize,
        const HIST_CAP: usize,
    >(
        self,
        session: &mut EditorSession<L, D, DOC_CAP, HIST_CAP>,
        action_id: u16,
    ) -> bool {
        let Some(action) = self.action_for(action_id) else {
            return false;
        };
        let _ = session.apply(action);
        true
    }
}
