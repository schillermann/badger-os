//! Dual-mode state (`Write` / `Navigate`), document kind, semantic zoom levels, and actions.

use badger_compositor::{KeyHint, ShortcutSheet};

const WRITE_COMMAND_HINTS: [KeyHint; 3] = [
    KeyHint::new("ESC", "NAVIGATE"),
    KeyHint::new("ARROWS", "MOVE"),
    KeyHint::new("ALT+?", "ALL"),
];

const NAVIGATE_IDLE_HINTS: [KeyHint; 5] = [
    KeyHint::new("WASD", "MOVE"),
    KeyHint::new("E", "SELECT"),
    KeyHint::new("SHIFT+Q/E A/D G", "JUMP"),
    KeyHint::new("ALT+?", "ALL"),
    KeyHint::new("ESC", "WRITE"),
];

const WRITE_ALL_SHORTCUTS: [KeyHint; 4] = [
    KeyHint::new("ESC", "NAVIGATE MODE"),
    KeyHint::new("ARROWS", "MOVE CURSOR"),
    KeyHint::new("ENTER", "NEW LINE"),
    KeyHint::new("BACKSPACE", "DELETE CHAR"),
];

const NAVIGATE_PROSE_SHORTCUTS: [KeyHint; 13] = [
    KeyHint::new("WASD / ARROWS", "MOVE CURSOR"),
    KeyHint::new("SHIFT+Q / E", "PREV / NEXT WORD"),
    KeyHint::new("SHIFT+A / D", "LINE START / END"),
    KeyHint::new("G / SHIFT+G", "DOC START / END"),
    KeyHint::new("SHIFT+W / S", "MOVE LINE UP / DOWN"),
    KeyHint::new("E / Q", "EXPAND / SHRINK SEL"),
    KeyHint::new("B / K", "BOLD / ITALIC"),
    KeyHint::new("H / L", "HEADING / LIST"),
    KeyHint::new("C / X / V", "COPY / CUT / PASTE"),
    KeyHint::new("R / BACKSPACE", "REPLACE / DELETE"),
    KeyHint::new("U / SHIFT+U", "UNDO / REDO"),
    KeyHint::new("- / +", "SEMANTIC ZOOM"),
    KeyHint::new("ESC", "WRITE MODE"),
];

const NAVIGATE_CODE_SHORTCUTS: [KeyHint; 12] = [
    KeyHint::new("WASD / ARROWS", "MOVE CURSOR"),
    KeyHint::new("SHIFT+Q / E", "PREV / NEXT WORD"),
    KeyHint::new("SHIFT+A / D", "LINE START / END"),
    KeyHint::new("G / SHIFT+G", "DOC START / END"),
    KeyHint::new("SHIFT+W / S", "MOVE LINE UP / DOWN"),
    KeyHint::new("E / Q", "EXPAND / SHRINK SEL"),
    KeyHint::new("C / X / V", "COPY / CUT / PASTE"),
    KeyHint::new("R / BACKSPACE", "REPLACE / DELETE"),
    KeyHint::new("U / SHIFT+U", "UNDO / REDO"),
    KeyHint::new("- / +", "SEMANTIC ZOOM"),
    KeyHint::new("N", "NEXT DIAGNOSTIC"),
    KeyHint::new("ESC", "WRITE MODE"),
];

const NAVIGATE_CLIPBOARD_HINTS: [KeyHint; 5] = [
    KeyHint::new("WASD", "MOVE"),
    KeyHint::new("E", "SELECT"),
    KeyHint::new("V", "PASTE"),
    KeyHint::new("-/+", "ZOOM"),
    KeyHint::new("ESC", "WRITE"),
];

const NAVIGATE_SELECTION_HINTS: [KeyHint; 5] = [
    KeyHint::new("E/Q", "EXPAND/SHRINK"),
    KeyHint::new("B/K/H/L", "BOLD/ITALIC/HEAD/LIST"),
    KeyHint::new("C/X/V", "COPY/CUT/PASTE"),
    KeyHint::new("R", "REPLACE"),
    KeyHint::new("ESC", "WRITE"),
];

/// Active interaction mode of the editor (decoupled from any physical toggle key).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EditorMode {
    /// Direct text entry with a thin caret.
    #[default]
    Write,
    /// Selection-first structural navigation, formatting, and semantic zoom.
    Navigate,
}

impl EditorMode {
    /// Returns the opposite mode.
    #[must_use]
    pub const fn toggled(self) -> Self {
        match self {
            Self::Write => Self::Navigate,
            Self::Navigate => Self::Write,
        }
    }

    /// Short uppercase label for the one-line HUD.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Write => "WRITE",
            Self::Navigate => "NAVI",
        }
    }

    /// Default shortcut hints for this mode with no contextual decorator overrides.
    #[must_use]
    pub const fn command_hints(self) -> &'static [KeyHint] {
        match self {
            Self::Write => &WRITE_COMMAND_HINTS,
            Self::Navigate => &NAVIGATE_IDLE_HINTS,
        }
    }

    /// Complete shortcut reference sheet for the `?` popup in this mode and `doc_kind`.
    #[must_use]
    pub const fn shortcut_sheet(self, doc_kind: DocumentKind) -> ShortcutSheet {
        match (self, doc_kind) {
            (Self::Write, _) => ShortcutSheet::new("TEXT · WRITE", &WRITE_ALL_SHORTCUTS),
            (Self::Navigate, DocumentKind::Prose) => {
                ShortcutSheet::new("TEXT · NAVI", &NAVIGATE_PROSE_SHORTCUTS)
            }
            (Self::Navigate, DocumentKind::Code) => {
                ShortcutSheet::new("CODE · NAVI", &NAVIGATE_CODE_SHORTCUTS)
            }
        }
    }
}

/// Small polymorphic contract resolving progressive-disclosure [`KeyHint`]s for the desktop
/// bottom command bar.
pub trait EditorHints {
    /// Returns the active shortcut hints for the current editor context.
    fn hints(&self) -> &'static [KeyHint];
}

/// Base [`EditorHints`] implementation returning the default hints for an [`EditorMode`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModeHints {
    mode: EditorMode,
}

impl ModeHints {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(mode: EditorMode) -> Self {
        Self { mode }
    }
}

impl EditorHints for ModeHints {
    fn hints(&self) -> &'static [KeyHint] {
        self.mode.command_hints()
    }
}

/// [`EditorHints`] decorator surfacing `V PASTE` in `Navigate` mode whenever the clipboard holds
/// text, otherwise delegating to `origin`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipboardHints<H> {
    origin: H,
    mode: EditorMode,
    has_clipboard: bool,
}

impl<H> ClipboardHints<H> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: H, mode: EditorMode, has_clipboard: bool) -> Self {
        Self {
            origin,
            mode,
            has_clipboard,
        }
    }
}

impl<H: EditorHints> EditorHints for ClipboardHints<H> {
    fn hints(&self) -> &'static [KeyHint] {
        if self.mode == EditorMode::Navigate && self.has_clipboard {
            &NAVIGATE_CLIPBOARD_HINTS
        } else {
            self.origin.hints()
        }
    }
}

/// [`EditorHints`] decorator surfacing selection-first editing hints in `Navigate` mode whenever
/// an expanded selection is active, otherwise delegating to `origin`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelectionHints<H> {
    origin: H,
    mode: EditorMode,
    has_selection: bool,
}

impl<H> SelectionHints<H> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: H, mode: EditorMode, has_selection: bool) -> Self {
        Self {
            origin,
            mode,
            has_selection,
        }
    }
}

impl<H: EditorHints> EditorHints for SelectionHints<H> {
    fn hints(&self) -> &'static [KeyHint] {
        if self.mode == EditorMode::Navigate && self.has_selection {
            &NAVIGATE_SELECTION_HINTS
        } else {
            self.origin.hints()
        }
    }
}

/// Structural profile of the UTF-8 document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DocumentKind {
    /// Markdown-formatted prose (headings, paragraphs, sentences, lists).
    #[default]
    Prose,
    /// Plain-text source code (indentation blocks, brackets, diagnostics).
    Code,
}

/// Cardinal cursor movement direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

/// Structural anchor target for direct cursor jumps in `Navigate` mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JumpTarget {
    /// Start of the previous word (or start of the current word if inside one).
    PrevWord,
    /// Start of the next word (or EOF after the last word).
    NextWord,
    /// Start of the current line.
    LineStart,
    /// End of the current line (before `'\n'` or at EOF).
    LineEnd,
    /// Start of the document (offset `0`).
    DocStart,
    /// End of the document (EOF, ready to append).
    DocEnd,
}

/// Lightweight plain-text Markdown formatting toggles (Prose documents).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlineFormat {
    /// Toggle `**...**` around the active selection.
    Bold,
    /// Toggle `*...*` around the active selection.
    Italic,
    /// Cycle `# ` -> `## ` -> `### ` -> plain on the current line.
    HeadingCycle,
    /// Toggle `- ` list prefix on the current line.
    ListToggle,
}

/// Semantic zoom depth in Navigate mode (0 = full detail, 1 = blocks, 2 = top-level outline).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct ZoomLevel {
    level: u8,
}

impl ZoomLevel {
    /// Full document detail (all lines visible).
    pub const DETAIL: Self = Self::new(0);
    /// Intermediate block summary (first paragraph lines / indentation <= 1).
    pub const BLOCKS: Self = Self::new(1);
    /// Top-level outline (headings for prose, indentation 0 for code).
    pub const OUTLINE: Self = Self::new(2);

    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(level: u8) -> Self {
        Self { level }
    }

    /// Numeric zoom level (`0..=2`).
    #[must_use]
    pub const fn level(self) -> u8 {
        self.level
    }

    /// Human-readable zoom label (`None` at full detail so normal editing stays clutter-free).
    #[must_use]
    pub const fn label(self) -> Option<&'static str> {
        match self.level {
            0 => None,
            1 => Some("Blocks"),
            _ => Some("Outline"),
        }
    }

    /// Zooms one step further out, saturating at [`Self::OUTLINE`].
    #[must_use]
    pub const fn zoomed_out(self) -> Self {
        if self.level >= Self::OUTLINE.level {
            Self::OUTLINE
        } else {
            Self::new(self.level + 1)
        }
    }

    /// Zooms one step closer in, saturating at [`Self::DETAIL`].
    #[must_use]
    pub const fn zoomed_in(self) -> Self {
        if self.level == 0 {
            Self::DETAIL
        } else {
            Self::new(self.level - 1)
        }
    }

    /// Returns `true` when a line with structural `line_depth` is visible at this zoom level.
    ///
    /// Convention: `line_depth == 0` is top-level (heading / indent 0), `1` is block-level,
    /// `2` is full detail.
    #[must_use]
    pub const fn shows(self, line_depth: Self) -> bool {
        match self.level {
            0 => true,
            1 => line_depth.level <= 1,
            _ => line_depth.level == 0,
        }
    }
}

/// Abstract editor command independent of hardware scancodes or OS shortcuts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorAction {
    /// Switch between `Write` and `Navigate` modes without moving the cursor.
    ToggleMode,
    /// Delete the current selection and immediately enter `Write` mode.
    ReplaceSelection,
    /// Move caret/selection in a cardinal direction.
    Move(Direction),
    /// Jump cursor directly to a line or document boundary.
    Jump(JumpTarget),
    /// Expand selection one semantic step (`char -> word -> sentence/bracket -> block -> section`).
    ExpandSelection,
    /// Shrink selection one semantic step.
    ShrinkSelection,
    /// Move the lines covered by the selection one line upward.
    MoveSelectionUp,
    /// Move the lines covered by the selection one line downward.
    MoveSelectionDown,
    /// Insert a single UTF-8 scalar at the active selection.
    InsertChar(char),
    /// Insert a newline (`'\n'`).
    InsertNewline,
    /// Delete the selection or the scalar before the caret.
    Backspace,
    /// Delete the selection or the scalar at the caret.
    Delete,
    /// Copy the active selection to the session clipboard.
    Copy,
    /// Cut the active selection to the session clipboard.
    Cut,
    /// Paste clipboard text at the active selection.
    Paste,
    /// Undo the previous edit.
    Undo,
    /// Redo a previously undone edit.
    Redo,
    /// Apply a Markdown formatting toggle.
    Format(InlineFormat),
    /// Zoom one semantic level further out.
    ZoomOut,
    /// Zoom one semantic level closer in (or drill into the active outline item).
    ZoomIn,
    /// Jump selection directly to the next diagnostic (code error or spelling issue).
    JumpToNextDiagnostic,
}
