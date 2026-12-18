//! Executable [`EditorCommands`] catalog and dispatcher bridging `badger-text` into Badger OS
//! Intent Search (`AppCommandSpec` + `AppInput::Action(u16)`) without leaking editor internals
//! across crate or EL0-IPC boundaries.

use badger_compositor::AppCommandSpec;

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

const SPEC_UNDO: AppCommandSpec =
    AppCommandSpec::new(CMD_UNDO, "Undo", "undo rueckgaengig revert", "U");
const SPEC_REDO: AppCommandSpec =
    AppCommandSpec::new(CMD_REDO, "Redo", "redo wiederherstellen", "SHIFT+U");
const SPEC_COPY: AppCommandSpec = AppCommandSpec::new(CMD_COPY, "Copy", "copy kopieren", "C");
const SPEC_CUT: AppCommandSpec = AppCommandSpec::new(CMD_CUT, "Cut", "cut ausschneiden", "X");
const SPEC_PASTE: AppCommandSpec = AppCommandSpec::new(CMD_PASTE, "Paste", "paste einfuegen", "V");
const SPEC_LINE_START: AppCommandSpec = AppCommandSpec::new(
    CMD_LINE_START,
    "Line Start",
    "line start zeilenanfang anfang",
    "SHIFT+A",
);
const SPEC_LINE_END: AppCommandSpec = AppCommandSpec::new(
    CMD_LINE_END,
    "Line End",
    "line end zeilenende ende",
    "SHIFT+D",
);
const SPEC_DOC_START: AppCommandSpec = AppCommandSpec::new(
    CMD_DOC_START,
    "Document Start",
    "document doc start dokumentanfang top",
    "G",
);
const SPEC_DOC_END: AppCommandSpec = AppCommandSpec::new(
    CMD_DOC_END,
    "Document End",
    "document doc end dokumentende bottom",
    "SHIFT+G",
);
const SPEC_PREV_WORD: AppCommandSpec = AppCommandSpec::new(
    CMD_PREV_WORD,
    "Previous Word",
    "previous prev word vorheriges wort",
    "SHIFT+Q",
);
const SPEC_NEXT_WORD: AppCommandSpec = AppCommandSpec::new(
    CMD_NEXT_WORD,
    "Next Word",
    "next word naechstes wort",
    "SHIFT+E",
);
const SPEC_MOVE_LINE_UP: AppCommandSpec = AppCommandSpec::new(
    CMD_MOVE_LINE_UP,
    "Move Line Up",
    "move line up zeile hoch oben",
    "SHIFT+W",
);
const SPEC_MOVE_LINE_DOWN: AppCommandSpec = AppCommandSpec::new(
    CMD_MOVE_LINE_DOWN,
    "Move Line Down",
    "move line down zeile runter unten",
    "SHIFT+S",
);
const SPEC_ZOOM_OUT: AppCommandSpec =
    AppCommandSpec::new(CMD_ZOOM_OUT, "Zoom Out", "zoom out outline uebersicht", "-");
const SPEC_ZOOM_IN: AppCommandSpec =
    AppCommandSpec::new(CMD_ZOOM_IN, "Zoom In", "zoom in detail", "+");
const SPEC_TOGGLE_MODE: AppCommandSpec = AppCommandSpec::new(
    CMD_TOGGLE_MODE,
    "Toggle Write / Navigate",
    "toggle mode write navigate schreiben navigieren",
    "ESC",
);
const SPEC_BOLD: AppCommandSpec = AppCommandSpec::new(CMD_BOLD, "Bold", "bold fett strong", "B");
const SPEC_ITALIC: AppCommandSpec = AppCommandSpec::new(CMD_ITALIC, "Italic", "italic kursiv", "K");
const SPEC_HEADING: AppCommandSpec =
    AppCommandSpec::new(CMD_HEADING, "Heading", "heading ueberschrift titel", "H");
const SPEC_LIST: AppCommandSpec =
    AppCommandSpec::new(CMD_LIST, "List", "list liste aufzaehlung", "L");
const SPEC_NEXT_DIAGNOSTIC: AppCommandSpec = AppCommandSpec::new(
    CMD_NEXT_DIAGNOSTIC,
    "Next Diagnostic",
    "next diagnostic error fehler warnung",
    "N",
);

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

/// Immutable command catalog and opaque-ID dispatcher for [`EditorSession`] (single source of
/// truth pairing Intent Search [`AppCommandSpec`]s with [`EditorAction`]s).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditorCommands {
    doc_kind: DocumentKind,
}

impl EditorCommands {
    /// Code-free primary constructor scoped to `doc_kind`.
    #[must_use]
    pub const fn new(doc_kind: DocumentKind) -> Self {
        Self { doc_kind }
    }

    /// Returns all executable [`AppCommandSpec`]s available for this document kind.
    #[must_use]
    pub const fn specs(self) -> &'static [AppCommandSpec] {
        match self.doc_kind {
            DocumentKind::Prose => &PROSE_COMMANDS,
            DocumentKind::Code => &CODE_COMMANDS,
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
