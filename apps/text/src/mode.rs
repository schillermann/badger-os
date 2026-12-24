//! Dual-mode state (`Write` / `Navigate`), document kind, semantic zoom levels, and actions.

use badger_compositor::{DefaultLocalized, KeyHint, LanguageEntry, LanguageTag, ShortcutSheet};

const EN_WRITE_COMMAND_HINTS: [KeyHint; 5] = [
    KeyHint::new("ESC", "NAVIGATE"),
    KeyHint::new("ARROWS", "MOVE"),
    KeyHint::new("HOME/END", "LINE"),
    KeyHint::new("ENTER", "NEW LINE"),
    KeyHint::new("BACKSPACE/DEL", "DELETE"),
];

const EN_NAVIGATE_IDLE_HINTS: [KeyHint; 11] = [
    KeyHint::new("WASD", "MOVE"),
    KeyHint::new("E", "SELECT"),
    KeyHint::new("SHIFT+Q/E A/D G", "JUMP"),
    KeyHint::new("ESC", "WRITE"),
    KeyHint::new("B/K/H/L", "FORMAT"),
    KeyHint::new("C/X", "COPY/CUT"),
    KeyHint::new("R", "REPLACE"),
    KeyHint::new("U/SHIFT+U", "UNDO/REDO"),
    KeyHint::new("SHIFT+W/S", "LINE"),
    KeyHint::new("-/+", "ZOOM"),
    KeyHint::new("F", "SAVE"),
];

const EN_NAVIGATE_UNSAVED_HINTS: [KeyHint; 11] = [
    KeyHint::new("WASD", "MOVE"),
    KeyHint::new("E", "SELECT"),
    KeyHint::new("F", "SAVE"),
    KeyHint::new("SHIFT+Q/E A/D G", "JUMP"),
    KeyHint::new("ESC", "WRITE"),
    KeyHint::new("B/K/H/L", "FORMAT"),
    KeyHint::new("C/X", "COPY/CUT"),
    KeyHint::new("R", "REPLACE"),
    KeyHint::new("U/SHIFT+U", "UNDO/REDO"),
    KeyHint::new("SHIFT+W/S", "LINE"),
    KeyHint::new("-/+", "ZOOM"),
];

const EN_WRITE_ALL_SHORTCUTS: [KeyHint; 6] = [
    KeyHint::new("ESC", "NAVIGATE MODE"),
    KeyHint::new("ARROWS", "MOVE CURSOR"),
    KeyHint::new("HOME / END", "LINE START / END"),
    KeyHint::new("ENTER", "NEW LINE"),
    KeyHint::new("BACKSPACE", "DELETE BACK"),
    KeyHint::new("DELETE", "DELETE FORWARD"),
];

const EN_NAVIGATE_PROSE_SHORTCUTS: [KeyHint; 14] = [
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
    KeyHint::new("F", "SAVE DOCUMENT"),
    KeyHint::new("ESC", "WRITE MODE"),
];

const EN_NAVIGATE_CODE_SHORTCUTS: [KeyHint; 13] = [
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
    KeyHint::new("F", "SAVE DOCUMENT"),
    KeyHint::new("ESC", "WRITE MODE"),
];

const EN_NAVIGATE_CLIPBOARD_HINTS: [KeyHint; 12] = [
    KeyHint::new("WASD", "MOVE"),
    KeyHint::new("E", "SELECT"),
    KeyHint::new("V", "PASTE"),
    KeyHint::new("ESC", "WRITE"),
    KeyHint::new("SHIFT+Q/E A/D G", "JUMP"),
    KeyHint::new("B/K/H/L", "FORMAT"),
    KeyHint::new("C/X", "COPY/CUT"),
    KeyHint::new("R", "REPLACE"),
    KeyHint::new("U/SHIFT+U", "UNDO/REDO"),
    KeyHint::new("SHIFT+W/S", "LINE"),
    KeyHint::new("-/+", "ZOOM"),
    KeyHint::new("F", "SAVE"),
];

const EN_NAVIGATE_CLIPBOARD_UNSAVED_HINTS: [KeyHint; 12] = [
    KeyHint::new("WASD", "MOVE"),
    KeyHint::new("E", "SELECT"),
    KeyHint::new("V", "PASTE"),
    KeyHint::new("F", "SAVE"),
    KeyHint::new("ESC", "WRITE"),
    KeyHint::new("SHIFT+Q/E A/D G", "JUMP"),
    KeyHint::new("B/K/H/L", "FORMAT"),
    KeyHint::new("C/X", "COPY/CUT"),
    KeyHint::new("R", "REPLACE"),
    KeyHint::new("U/SHIFT+U", "UNDO/REDO"),
    KeyHint::new("SHIFT+W/S", "LINE"),
    KeyHint::new("-/+", "ZOOM"),
];

const EN_NAVIGATE_SELECTION_HINTS: [KeyHint; 9] = [
    KeyHint::new("E/Q", "EXPAND/SHRINK"),
    KeyHint::new("B/K/H/L", "BOLD/ITALIC/HEAD/LIST"),
    KeyHint::new("C/X/V", "COPY/CUT/PASTE"),
    KeyHint::new("R", "REPLACE"),
    KeyHint::new("ESC", "WRITE"),
    KeyHint::new("SHIFT+W/S", "LINE"),
    KeyHint::new("U/SHIFT+U", "UNDO/REDO"),
    KeyHint::new("-/+", "ZOOM"),
    KeyHint::new("F", "SAVE"),
];

const DE_WRITE_COMMAND_HINTS: [KeyHint; 5] = [
    KeyHint::new("ESC", "NAVIGIEREN"),
    KeyHint::new("PFEILE", "BEWEGEN"),
    KeyHint::new("POS1/ENDE", "ZEILE"),
    KeyHint::new("ENTER", "NEUE ZEILE"),
    KeyHint::new("BACKSPACE/ENTF", "LÖSCHEN"),
];

const DE_NAVIGATE_IDLE_HINTS: [KeyHint; 11] = [
    KeyHint::new("WASD", "BEWEGEN"),
    KeyHint::new("E", "MARKIEREN"),
    KeyHint::new("SHIFT+Q/E A/D G", "SPRINGEN"),
    KeyHint::new("ESC", "SCHREIBEN"),
    KeyHint::new("B/K/H/L", "FORMAT"),
    KeyHint::new("C/X", "KOP./AUSSCHN."),
    KeyHint::new("R", "ERSETZEN"),
    KeyHint::new("U/SHIFT+U", "RÜCKG./WIEDERH."),
    KeyHint::new("SHIFT+W/S", "ZEILE"),
    KeyHint::new("-/+", "ZOOM"),
    KeyHint::new("F", "SPEICHERN"),
];

const DE_NAVIGATE_UNSAVED_HINTS: [KeyHint; 11] = [
    KeyHint::new("WASD", "BEWEGEN"),
    KeyHint::new("E", "MARKIEREN"),
    KeyHint::new("F", "SPEICHERN"),
    KeyHint::new("SHIFT+Q/E A/D G", "SPRINGEN"),
    KeyHint::new("ESC", "SCHREIBEN"),
    KeyHint::new("B/K/H/L", "FORMAT"),
    KeyHint::new("C/X", "KOP./AUSSCHN."),
    KeyHint::new("R", "ERSETZEN"),
    KeyHint::new("U/SHIFT+U", "RÜCKG./WIEDERH."),
    KeyHint::new("SHIFT+W/S", "ZEILE"),
    KeyHint::new("-/+", "ZOOM"),
];

const DE_WRITE_ALL_SHORTCUTS: [KeyHint; 6] = [
    KeyHint::new("ESC", "NAVIGATIONSMODUS"),
    KeyHint::new("PFEILE", "CURSOR BEWEGEN"),
    KeyHint::new("POS1 / ENDE", "ZEILENANFANG / -ENDE"),
    KeyHint::new("ENTER", "NEUE ZEILE"),
    KeyHint::new("BACKSPACE", "RÜCKWÄRTS LÖSCHEN"),
    KeyHint::new("ENTF", "VORWÄRTS LÖSCHEN"),
];

const DE_NAVIGATE_PROSE_SHORTCUTS: [KeyHint; 14] = [
    KeyHint::new("WASD / PFEILE", "CURSOR BEWEGEN"),
    KeyHint::new("SHIFT+Q / E", "VORH. / NÄCHSTES WORT"),
    KeyHint::new("SHIFT+A / D", "ZEILENANFANG / -ENDE"),
    KeyHint::new("G / SHIFT+G", "DOK.-ANFANG / -ENDE"),
    KeyHint::new("SHIFT+W / S", "ZEILE HOCH / RUNTER"),
    KeyHint::new("E / Q", "AUSWAHL GRÖSSER / KLEINER"),
    KeyHint::new("B / K", "FETT / KURSIV"),
    KeyHint::new("H / L", "ÜBERSCHRIFT / LISTE"),
    KeyHint::new("C / X / V", "KOPIEREN / AUSSCHN. / EINF."),
    KeyHint::new("R / BACKSPACE", "ERSETZEN / LÖSCHEN"),
    KeyHint::new("U / SHIFT+U", "RÜCKGÄNGIG / WIEDERHERST."),
    KeyHint::new("- / +", "SEMANTISCHER ZOOM"),
    KeyHint::new("F", "DOKUMENT SPEICHERN"),
    KeyHint::new("ESC", "SCHREIBMODUS"),
];

const DE_NAVIGATE_CODE_SHORTCUTS: [KeyHint; 13] = [
    KeyHint::new("WASD / PFEILE", "CURSOR BEWEGEN"),
    KeyHint::new("SHIFT+Q / E", "VORH. / NÄCHSTES WORT"),
    KeyHint::new("SHIFT+A / D", "ZEILENANFANG / -ENDE"),
    KeyHint::new("G / SHIFT+G", "DOK.-ANFANG / -ENDE"),
    KeyHint::new("SHIFT+W / S", "ZEILE HOCH / RUNTER"),
    KeyHint::new("E / Q", "AUSWAHL GRÖSSER / KLEINER"),
    KeyHint::new("C / X / V", "KOPIEREN / AUSSCHN. / EINF."),
    KeyHint::new("R / BACKSPACE", "ERSETZEN / LÖSCHEN"),
    KeyHint::new("U / SHIFT+U", "RÜCKGÄNGIG / WIEDERHERST."),
    KeyHint::new("- / +", "SEMANTISCHER ZOOM"),
    KeyHint::new("N", "NÄCHSTE DIAGNOSE"),
    KeyHint::new("F", "DOKUMENT SPEICHERN"),
    KeyHint::new("ESC", "SCHREIBMODUS"),
];

const DE_NAVIGATE_CLIPBOARD_HINTS: [KeyHint; 12] = [
    KeyHint::new("WASD", "BEWEGEN"),
    KeyHint::new("E", "MARKIEREN"),
    KeyHint::new("V", "EINFÜGEN"),
    KeyHint::new("ESC", "SCHREIBEN"),
    KeyHint::new("SHIFT+Q/E A/D G", "SPRINGEN"),
    KeyHint::new("B/K/H/L", "FORMAT"),
    KeyHint::new("C/X", "KOP./AUSSCHN."),
    KeyHint::new("R", "ERSETZEN"),
    KeyHint::new("U/SHIFT+U", "RÜCKG./WIEDERH."),
    KeyHint::new("SHIFT+W/S", "ZEILE"),
    KeyHint::new("-/+", "ZOOM"),
    KeyHint::new("F", "SPEICHERN"),
];

const DE_NAVIGATE_CLIPBOARD_UNSAVED_HINTS: [KeyHint; 12] = [
    KeyHint::new("WASD", "BEWEGEN"),
    KeyHint::new("E", "MARKIEREN"),
    KeyHint::new("V", "EINFÜGEN"),
    KeyHint::new("F", "SPEICHERN"),
    KeyHint::new("ESC", "SCHREIBEN"),
    KeyHint::new("SHIFT+Q/E A/D G", "SPRINGEN"),
    KeyHint::new("B/K/H/L", "FORMAT"),
    KeyHint::new("C/X", "KOP./AUSSCHN."),
    KeyHint::new("R", "ERSETZEN"),
    KeyHint::new("U/SHIFT+U", "RÜCKG./WIEDERH."),
    KeyHint::new("SHIFT+W/S", "ZEILE"),
    KeyHint::new("-/+", "ZOOM"),
];

const DE_NAVIGATE_SELECTION_HINTS: [KeyHint; 9] = [
    KeyHint::new("E/Q", "GRÖSSER/KLEINER"),
    KeyHint::new("B/K/H/L", "FETT/KURSIV/TITEL/LISTE"),
    KeyHint::new("C/X/V", "KOP./AUSSCHN./EINF."),
    KeyHint::new("R", "ERSETZEN"),
    KeyHint::new("ESC", "SCHREIBEN"),
    KeyHint::new("SHIFT+W/S", "ZEILE"),
    KeyHint::new("U/SHIFT+U", "RÜCKG./WIEDERH."),
    KeyHint::new("-/+", "ZOOM"),
    KeyHint::new("F", "SPEICHERN"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EditorCatalog {
    write_hints: &'static [KeyHint],
    navigate_idle_hints: &'static [KeyHint],
    navigate_unsaved_hints: &'static [KeyHint],
    navigate_clipboard_hints: &'static [KeyHint],
    navigate_clipboard_unsaved_hints: &'static [KeyHint],
    navigate_selection_hints: &'static [KeyHint],
    write_sheet: ShortcutSheet,
    navigate_prose_sheet: ShortcutSheet,
    navigate_code_sheet: ShortcutSheet,
    mode_write: &'static str,
    mode_navigate: &'static str,
    zoom_blocks: &'static str,
    zoom_outline: &'static str,
    line_singular: &'static str,
    line_plural: &'static str,
    word_singular: &'static str,
    word_plural: &'static str,
    err_label: &'static str,
    empty_placeholder: &'static str,
    status_unsaved: &'static str,
    status_saved: &'static str,
    status_save_error: &'static str,
    status_read_only: &'static str,
    status_too_large: &'static str,
    status_storage_full: &'static str,
    status_catalog_full: &'static str,
    status_disk_timeout: &'static str,
    status_io_error: &'static str,
    default_note_title: &'static str,
}

const EN_CATALOG: EditorCatalog = EditorCatalog {
    write_hints: &EN_WRITE_COMMAND_HINTS,
    navigate_idle_hints: &EN_NAVIGATE_IDLE_HINTS,
    navigate_unsaved_hints: &EN_NAVIGATE_UNSAVED_HINTS,
    navigate_clipboard_hints: &EN_NAVIGATE_CLIPBOARD_HINTS,
    navigate_clipboard_unsaved_hints: &EN_NAVIGATE_CLIPBOARD_UNSAVED_HINTS,
    navigate_selection_hints: &EN_NAVIGATE_SELECTION_HINTS,
    write_sheet: ShortcutSheet::new("TEXT · WRITE", &EN_WRITE_ALL_SHORTCUTS),
    navigate_prose_sheet: ShortcutSheet::new("TEXT · NAVI", &EN_NAVIGATE_PROSE_SHORTCUTS),
    navigate_code_sheet: ShortcutSheet::new("CODE · NAVI", &EN_NAVIGATE_CODE_SHORTCUTS),
    mode_write: "WRITE",
    mode_navigate: "NAVI",
    zoom_blocks: "Blocks",
    zoom_outline: "Outline",
    line_singular: "line",
    line_plural: "lines",
    word_singular: "word",
    word_plural: "words",
    err_label: "err",
    empty_placeholder: "(empty)",
    status_unsaved: "unsaved",
    status_saved: "saved",
    status_save_error: "save error",
    status_read_only: "read-only",
    status_too_large: "too large",
    status_storage_full: "storage full",
    status_catalog_full: "catalog full",
    status_disk_timeout: "disk timeout",
    status_io_error: "disk I/O error",
    default_note_title: "Note",
};

const DE_CATALOG: EditorCatalog = EditorCatalog {
    write_hints: &DE_WRITE_COMMAND_HINTS,
    navigate_idle_hints: &DE_NAVIGATE_IDLE_HINTS,
    navigate_unsaved_hints: &DE_NAVIGATE_UNSAVED_HINTS,
    navigate_clipboard_hints: &DE_NAVIGATE_CLIPBOARD_HINTS,
    navigate_clipboard_unsaved_hints: &DE_NAVIGATE_CLIPBOARD_UNSAVED_HINTS,
    navigate_selection_hints: &DE_NAVIGATE_SELECTION_HINTS,
    write_sheet: ShortcutSheet::new("TEXT · SCHREIBEN", &DE_WRITE_ALL_SHORTCUTS),
    navigate_prose_sheet: ShortcutSheet::new("TEXT · NAVI", &DE_NAVIGATE_PROSE_SHORTCUTS),
    navigate_code_sheet: ShortcutSheet::new("CODE · NAVI", &DE_NAVIGATE_CODE_SHORTCUTS),
    mode_write: "SCHREIBEN",
    mode_navigate: "NAVI",
    zoom_blocks: "Blöcke",
    zoom_outline: "Gliederung",
    line_singular: "Zeile",
    line_plural: "Zeilen",
    word_singular: "Wort",
    word_plural: "Wörter",
    err_label: "Fehler",
    empty_placeholder: "(leer)",
    status_unsaved: "ungespeichert",
    status_saved: "gespeichert",
    status_save_error: "Speicherfehler",
    status_read_only: "schreibgeschützt",
    status_too_large: "zu groß",
    status_storage_full: "Speicher voll",
    status_catalog_full: "Katalog voll",
    status_disk_timeout: "Laufwerk-Timeout",
    status_io_error: "Laufwerksfehler",
    default_note_title: "Notiz",
};

/// Immutable localized UI string catalog for `badger-text`, resolved once per [`LanguageTag`]
/// through the deterministic fallback chain (`exact → base → EN`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditorStrings {
    language: LanguageTag,
    catalog: &'static EditorCatalog,
}

impl EditorStrings {
    const fn from_parts(language: LanguageTag, catalog: &'static EditorCatalog) -> Self {
        Self { language, catalog }
    }

    /// Deterministic English editor strings.
    #[must_use]
    pub const fn english() -> Self {
        Self::from_parts(LanguageTag::EN, &EN_CATALOG)
    }

    /// Built-in German editor strings.
    #[must_use]
    pub const fn german() -> Self {
        Self::from_parts(LanguageTag::DE, &DE_CATALOG)
    }

    /// Resolves `tag` through the open [`DefaultLocalized`] decorator chain (`exact → base → EN`).
    #[must_use]
    pub fn for_language(tag: LanguageTag) -> Self {
        DefaultLocalized::new(
            LanguageEntry::new(LanguageTag::DE, Self::german()),
            Self::english(),
        )
        .resolve(tag)
    }

    /// Active canonical [`LanguageTag`].
    #[must_use]
    pub const fn language(self) -> LanguageTag {
        self.language
    }

    /// Singular or plural unit word for document line counts.
    #[must_use]
    pub const fn line_unit(self, count: usize) -> &'static str {
        if count == 1 {
            self.catalog.line_singular
        } else {
            self.catalog.line_plural
        }
    }

    /// Singular or plural unit word for document word counts.
    #[must_use]
    pub const fn word_unit(self, count: usize) -> &'static str {
        if count == 1 {
            self.catalog.word_singular
        } else {
            self.catalog.word_plural
        }
    }

    /// Diagnostic count suffix label (e.g. `"err"` / `"Fehler"`).
    #[must_use]
    pub const fn err_label(self) -> &'static str {
        self.catalog.err_label
    }

    /// Placeholder emitted when a zoomed viewport has zero visible lines.
    #[must_use]
    pub const fn empty_placeholder(self) -> &'static str {
        self.catalog.empty_placeholder
    }

    /// Localized label for an unsaved / dirty document (e.g. `"unsaved"` / `"ungespeichert"`).
    #[must_use]
    pub const fn status_unsaved(self) -> &'static str {
        self.catalog.status_unsaved
    }

    /// Localized label for a persisted document (e.g. `"saved"` / `"gespeichert"`).
    #[must_use]
    pub const fn status_saved(self) -> &'static str {
        self.catalog.status_saved
    }

    /// Localized label for a generic save failure (e.g. `"save error"` / `"Speicherfehler"`).
    #[must_use]
    pub const fn status_save_error(self) -> &'static str {
        self.catalog.status_save_error
    }

    /// Localized label when saving to a read-only store is rejected.
    #[must_use]
    pub const fn status_read_only(self) -> &'static str {
        self.catalog.status_read_only
    }

    /// Localized label when saving exceeds the configured byte budget.
    #[must_use]
    pub const fn status_too_large(self) -> &'static str {
        self.catalog.status_too_large
    }

    /// Localized label when persistent storage has no writable space left.
    #[must_use]
    pub const fn status_storage_full(self) -> &'static str {
        self.catalog.status_storage_full
    }

    /// Localized label when the document catalog or version registry is full.
    #[must_use]
    pub const fn status_catalog_full(self) -> &'static str {
        self.catalog.status_catalog_full
    }

    /// Localized label when the storage device timed out during write or flush.
    #[must_use]
    pub const fn status_disk_timeout(self) -> &'static str {
        self.catalog.status_disk_timeout
    }

    /// Localized label when the storage device reported a hardware I/O error.
    #[must_use]
    pub const fn status_io_error(self) -> &'static str {
        self.catalog.status_io_error
    }

    /// Localized fallback title for a blank note (e.g. `"Note"` / `"Notiz"`).
    #[must_use]
    pub const fn default_note_title(self) -> &'static str {
        self.catalog.default_note_title
    }
}

impl Default for EditorStrings {
    fn default() -> Self {
        Self::english()
    }
}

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

    /// Short uppercase label for the one-line HUD in `strings`.
    #[must_use]
    pub const fn label_in(self, strings: EditorStrings) -> &'static str {
        match self {
            Self::Write => strings.catalog.mode_write,
            Self::Navigate => strings.catalog.mode_navigate,
        }
    }

    /// Short uppercase label for the one-line HUD (English default).
    #[must_use]
    pub const fn label(self) -> &'static str {
        self.label_in(EditorStrings::english())
    }

    /// Default shortcut hints for this mode in `strings` with no contextual decorator overrides.
    #[must_use]
    pub const fn command_hints_in(self, strings: EditorStrings) -> &'static [KeyHint] {
        match self {
            Self::Write => strings.catalog.write_hints,
            Self::Navigate => strings.catalog.navigate_idle_hints,
        }
    }

    /// Default shortcut hints for this mode with no contextual decorator overrides (English default).
    #[must_use]
    pub const fn command_hints(self) -> &'static [KeyHint] {
        self.command_hints_in(EditorStrings::english())
    }

    /// Complete shortcut reference sheet for the `?` popup in `strings`.
    #[must_use]
    pub const fn shortcut_sheet_in(
        self,
        doc_kind: DocumentKind,
        strings: EditorStrings,
    ) -> ShortcutSheet {
        match (self, doc_kind) {
            (Self::Write, _) => strings.catalog.write_sheet,
            (Self::Navigate, DocumentKind::Prose) => strings.catalog.navigate_prose_sheet,
            (Self::Navigate, DocumentKind::Code) => strings.catalog.navigate_code_sheet,
        }
    }

    /// Complete shortcut reference sheet for the `?` popup in this mode and `doc_kind` (English default).
    #[must_use]
    pub const fn shortcut_sheet(self, doc_kind: DocumentKind) -> ShortcutSheet {
        self.shortcut_sheet_in(doc_kind, EditorStrings::english())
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
    strings: EditorStrings,
}

impl ModeHints {
    /// Code-free primary constructor binding `mode` and localized `strings`.
    #[must_use]
    pub const fn with_strings(mode: EditorMode, strings: EditorStrings) -> Self {
        Self { mode, strings }
    }

    /// Secondary constructor using the deterministic English default strings.
    #[must_use]
    pub const fn new(mode: EditorMode) -> Self {
        Self::with_strings(mode, EditorStrings::english())
    }
}

impl EditorHints for ModeHints {
    fn hints(&self) -> &'static [KeyHint] {
        self.mode.command_hints_in(self.strings)
    }
}

/// [`EditorHints`] decorator surfacing `V PASTE` in `Navigate` mode whenever the clipboard holds
/// text, otherwise delegating to `origin`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipboardHints<H> {
    origin: H,
    mode: EditorMode,
    has_clipboard: bool,
    strings: EditorStrings,
}

impl<H> ClipboardHints<H> {
    /// Code-free primary constructor wrapping `origin` with localized `strings`.
    #[must_use]
    pub const fn with_strings(
        origin: H,
        mode: EditorMode,
        has_clipboard: bool,
        strings: EditorStrings,
    ) -> Self {
        Self {
            origin,
            mode,
            has_clipboard,
            strings,
        }
    }

    /// Secondary constructor wrapping `origin` with English default strings.
    #[must_use]
    pub const fn new(origin: H, mode: EditorMode, has_clipboard: bool) -> Self {
        Self::with_strings(origin, mode, has_clipboard, EditorStrings::english())
    }
}

impl<H: EditorHints> EditorHints for ClipboardHints<H> {
    fn hints(&self) -> &'static [KeyHint] {
        if self.mode == EditorMode::Navigate && self.has_clipboard {
            self.strings.catalog.navigate_clipboard_hints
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
    strings: EditorStrings,
}

impl<H> SelectionHints<H> {
    /// Code-free primary constructor wrapping `origin` with localized `strings`.
    #[must_use]
    pub const fn with_strings(
        origin: H,
        mode: EditorMode,
        has_selection: bool,
        strings: EditorStrings,
    ) -> Self {
        Self {
            origin,
            mode,
            has_selection,
            strings,
        }
    }

    /// Secondary constructor wrapping `origin` with English default strings.
    #[must_use]
    pub const fn new(origin: H, mode: EditorMode, has_selection: bool) -> Self {
        Self::with_strings(origin, mode, has_selection, EditorStrings::english())
    }
}

impl<H: EditorHints> EditorHints for SelectionHints<H> {
    fn hints(&self) -> &'static [KeyHint] {
        if self.mode == EditorMode::Navigate && self.has_selection {
            self.strings.catalog.navigate_selection_hints
        } else {
            self.origin.hints()
        }
    }
}

/// Base [`EditorHints`] adapter exposing a precomputed `&'static [KeyHint]` slice for decorator
/// composition across crate or host boundaries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticHints {
    entries: &'static [KeyHint],
}

impl StaticHints {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(entries: &'static [KeyHint]) -> Self {
        Self { entries }
    }
}

impl EditorHints for StaticHints {
    fn hints(&self) -> &'static [KeyHint] {
        self.entries
    }
}

/// [`EditorHints`] decorator surfacing `F SAVE` / `F SPEICHERN` in `Navigate` mode whenever the
/// document has unsaved edits (while preserving active selection hints), otherwise delegating
/// cleanly to `origin`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SaveHints<H> {
    origin: H,
    mode: EditorMode,
    unsaved: bool,
    strings: EditorStrings,
}

impl<H> SaveHints<H> {
    /// Code-free primary constructor wrapping `origin` with localized `strings`.
    #[must_use]
    pub const fn with_strings(
        origin: H,
        mode: EditorMode,
        unsaved: bool,
        strings: EditorStrings,
    ) -> Self {
        Self {
            origin,
            mode,
            unsaved,
            strings,
        }
    }

    /// Secondary constructor wrapping `origin` with English default strings.
    #[must_use]
    pub const fn new(origin: H, mode: EditorMode, unsaved: bool) -> Self {
        Self::with_strings(origin, mode, unsaved, EditorStrings::english())
    }
}

impl<H: EditorHints> EditorHints for SaveHints<H> {
    fn hints(&self) -> &'static [KeyHint] {
        let base = self.origin.hints();
        if self.mode != EditorMode::Navigate || !self.unsaved {
            return base;
        }
        if base == self.strings.catalog.navigate_selection_hints {
            base
        } else if base == self.strings.catalog.navigate_clipboard_hints {
            self.strings.catalog.navigate_clipboard_unsaved_hints
        } else {
            self.strings.catalog.navigate_unsaved_hints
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

    /// Localized zoom label (`None` at full detail so normal editing stays clutter-free).
    #[must_use]
    pub const fn label_in(self, strings: EditorStrings) -> Option<&'static str> {
        match self.level {
            0 => None,
            1 => Some(strings.catalog.zoom_blocks),
            _ => Some(strings.catalog.zoom_outline),
        }
    }

    /// Human-readable zoom label (`None` at full detail so normal editing stays clutter-free).
    #[must_use]
    pub const fn label(self) -> Option<&'static str> {
        self.label_in(EditorStrings::english())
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
    /// Request an explicit checkpoint save from the hosting persistence layer (`F` in Navigate mode).
    Save,
}
