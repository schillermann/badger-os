//! Immutable localized desktop UI chrome strings ([`DesktopStrings`]) resolved once at the
//! OS language boundary so compositor layers and hint decorators remain 100% language-agnostic
//! (zero `match locale` inside `badger-compositor` rendering or navigation code).

use badger_abi::{DefaultLocalized, LanguageEntry, LanguageTag};
use badger_intent::SystemLanguagePack;

use crate::scene::nav::{
    ErrorNoticeKind, KeyHint, NavFocus, PowerAction, RegionTab, ShortcutSheet,
};

/// Immutable localized text bundle rendered inside the shared centered Trusted-Path Power modal
/// (4 cohesive fields, code-free primary constructor).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PowerModalCopy {
    tag: &'static str,
    title: &'static str,
    actions: [&'static str; 4],
    footer: &'static str,
}

impl PowerModalCopy {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        tag: &'static str,
        title: &'static str,
        actions: [&'static str; 4],
        footer: &'static str,
    ) -> Self {
        Self {
            tag,
            title,
            actions,
            footer,
        }
    }

    /// Upper badge line rendered in `theme.accent` (`"TRUSTED PATH"`).
    #[must_use]
    pub const fn tag(self) -> &'static str {
        self.tag
    }

    /// Main heading rendered in the modal header (`"POWER & SESSION"` / `"POWER"`).
    #[must_use]
    pub const fn title(self) -> &'static str {
        self.title
    }

    /// Localized label for one [`PowerAction`] option row.
    #[must_use]
    pub const fn action_label(self, action: PowerAction) -> &'static str {
        match action {
            PowerAction::LogOut => self.actions[0],
            PowerAction::Restart => self.actions[1],
            PowerAction::ShutDown => self.actions[2],
            PowerAction::Cancel => self.actions[3],
        }
    }

    /// Footer legend rendered at the bottom of the Power modal.
    #[must_use]
    pub const fn footer(self) -> &'static str {
        self.footer
    }

    /// Returns a copy overriding the modal heading (e.g. `"POWER"` / `"ENERGIE"` in the installer).
    #[must_use]
    pub const fn with_title(self, title: &'static str) -> Self {
        Self::new(self.tag, title, self.actions, self.footer)
    }
}

/// Immutable localized text bundle rendered inside the centered [`crate::layer::ErrorModalLayer`]
/// (4 cohesive fields, code-free primary constructor).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ErrorModalText {
    tag: &'static str,
    title: &'static str,
    detail: &'static str,
    footer: &'static str,
}

impl ErrorModalText {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        tag: &'static str,
        title: &'static str,
        detail: &'static str,
        footer: &'static str,
    ) -> Self {
        Self {
            tag,
            title,
            detail,
            footer,
        }
    }

    /// Upper category tag rendered in `theme.err` (e.g. `"ERROR"` / `"FEHLER"`).
    #[must_use]
    pub const fn tag(self) -> &'static str {
        self.tag
    }

    /// Primary error heading.
    #[must_use]
    pub const fn title(self) -> &'static str {
        self.title
    }

    /// Concise human-readable explanation of why the action failed.
    #[must_use]
    pub const fn detail(self) -> &'static str {
        self.detail
    }

    /// Dismissal legend rendered in the modal footer.
    #[must_use]
    pub const fn footer(self) -> &'static str {
        self.footer
    }
}

/// Static catalog of localized command-bar hints and desktop shortcut sheets for one language.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DesktopHintCatalog {
    region_tabs: [KeyHint; 4],
    typing_hints: &'static [KeyHint],
    status_hints: &'static [KeyHint],
    search_hints: &'static [KeyHint],
    rail_hints: &'static [KeyHint],
    header_hints: &'static [KeyHint],
    power_modal_hints: &'static [KeyHint],
    shortcut_popup_hints: &'static [KeyHint],
    error_modal_hints: &'static [KeyHint],
    all_shortcuts_hint: KeyHint,
    fullscreen_exit_hint: KeyHint,
    typing_sheet: ShortcutSheet,
    status_sheet: ShortcutSheet,
    search_sheet: ShortcutSheet,
    rail_sheet: ShortcutSheet,
    header_sheet: ShortcutSheet,
}

/// Static catalog of localized overlay chrome strings for one language.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OverlayText {
    search_placeholder: &'static str,
    add_tag_label: &'static str,
    power_header_tag: &'static str,
    power_header_title: &'static str,
    power_actions: [&'static str; 4],
    power_footer: &'static str,
    shortcuts_header: &'static str,
    shortcuts_footer: &'static str,
    error_notices: [ErrorModalText; 8],
}

const EN_TYPING_HINTS: [KeyHint; 9] = [
    KeyHint::new("ALT+I", "TAGS"),
    KeyHint::new("ALT+T", "SPLIT"),
    KeyHint::new("ALT+F", "FULL"),
    KeyHint::new("ALT+Q", "CLOSE"),
    KeyHint::new("ALT+1-9", "JUMP"),
    KeyHint::new("ALT+H", "THEME"),
    KeyHint::new("ALT++", "TEXT"),
    KeyHint::new("ALT+P", "POWER"),
    KeyHint::new("CTRL+WASD", "RESIZE"),
];
const EN_STATUS_HINTS: [KeyHint; 6] = [
    KeyHint::new("A/D/TAB", "PICK"),
    KeyHint::new("ENTER", "OPEN"),
    KeyHint::new("H", "THEME"),
    KeyHint::new("+", "TEXT"),
    KeyHint::new("P", "POWER"),
    KeyHint::new("ESC", "APP"),
];
const EN_SEARCH_HINTS: [KeyHint; 4] = [
    KeyHint::new("UP/DOWN", "PICK"),
    KeyHint::new("ENTER", "RUN"),
    KeyHint::new("ESC", "CLOSE"),
    KeyHint::new("TYPE", "FILTER"),
];
const EN_RAIL_HINTS: [KeyHint; 6] = [
    KeyHint::new("W/S/TAB", "PREVIEW"),
    KeyHint::new("ENTER", "FOCUS"),
    KeyHint::new("Q", "CLOSE"),
    KeyHint::new("1-9", "JUMP"),
    KeyHint::new("ALT+A", "APP"),
    KeyHint::new("ESC", "CANCEL"),
];
const EN_HEADER_HINTS: [KeyHint; 3] = [
    KeyHint::new("A/D/TAB", "PICK"),
    KeyHint::new("ENTER", "EDIT"),
    KeyHint::new("ESC", "APP"),
];
const EN_POWER_MODAL_HINTS: [KeyHint; 3] = [
    KeyHint::new("W/S/TAB", "PICK"),
    KeyHint::new("ENTER", "CONFIRM"),
    KeyHint::new("ESC", "CANCEL"),
];
const EN_SHORTCUT_POPUP_HINTS: [KeyHint; 1] = [KeyHint::new("ESC / ALT+?", "CLOSE")];
const EN_ERROR_MODAL_HINTS: [KeyHint; 1] = [KeyHint::new("ENTER / ESC", "CLOSE")];

const EN_TYPING_SHEET: [KeyHint; 9] = [
    KeyHint::new("ALT+SPACE", "INTENT SEARCH"),
    KeyHint::new("ALT+I", "TITLE & TAGS"),
    KeyHint::new("ALT+S", "STATUS PILL"),
    KeyHint::new("ALT+A", "ACTIVE APP"),
    KeyHint::new("ALT+R", "ACTIVE TASKS RAIL"),
    KeyHint::new("ALT+T", "SPLIT VIEW"),
    KeyHint::new("ALT+TAB", "SWITCH SPLIT"),
    KeyHint::new("ALT+F", "FULLSCREEN"),
    KeyHint::new("ALT+Q", "CLOSE TASK"),
];
const EN_STATUS_SHEET: [KeyHint; 7] = [
    KeyHint::new("A / D / TAB", "PICK TRIGGER"),
    KeyHint::new("ENTER", "ACTIVATE TRIGGER"),
    KeyHint::new("L", "KEYBOARD US / DE"),
    KeyHint::new("H", "CYCLE THEME"),
    KeyHint::new("+", "CYCLE TEXT SIZE"),
    KeyHint::new("P", "POWER MENU"),
    KeyHint::new("ESC", "RETURN TO APP"),
];
const EN_RAIL_SHEET: [KeyHint; 6] = [
    KeyHint::new("W / S / TAB", "PREVIEW TASK"),
    KeyHint::new("1 - 9", "JUMP TO TASK"),
    KeyHint::new("ENTER", "FOCUS TASK"),
    KeyHint::new("Q", "CLOSE PICKED TASK"),
    KeyHint::new("ALT+A", "RETURN TO APP"),
    KeyHint::new("ESC", "CANCEL PREVIEW"),
];
const EN_HEADER_SHEET: [KeyHint; 3] = [
    KeyHint::new("A / D / TAB", "PICK TITLE OR TAG"),
    KeyHint::new("ENTER", "EDIT IN SEARCH"),
    KeyHint::new("ESC", "RETURN TO APP"),
];
const EN_SEARCH_SHEET: [KeyHint; 6] = [
    KeyHint::new("SEARCH <TEXT>", "FIND IN FILES"),
    KeyHint::new("WEB <TEXT>", "SEARCH THE WEB"),
    KeyHint::new("CALC <EXPR>", "CALCULATE"),
    KeyHint::new("TAG / TITLE", "EDIT FILE META"),
    KeyHint::new("UP / DOWN", "PICK PROPOSAL"),
    KeyHint::new("ENTER / ESC", "RUN / CLOSE"),
];

const EN_HINTS: DesktopHintCatalog = DesktopHintCatalog {
    region_tabs: [
        KeyHint::new("ALT+S", "STATUS"),
        KeyHint::new("ALT+SPACE", "SEARCH"),
        KeyHint::new("ALT+A", "APP"),
        KeyHint::new("ALT+R", "RAIL"),
    ],
    typing_hints: &EN_TYPING_HINTS,
    status_hints: &EN_STATUS_HINTS,
    search_hints: &EN_SEARCH_HINTS,
    rail_hints: &EN_RAIL_HINTS,
    header_hints: &EN_HEADER_HINTS,
    power_modal_hints: &EN_POWER_MODAL_HINTS,
    shortcut_popup_hints: &EN_SHORTCUT_POPUP_HINTS,
    error_modal_hints: &EN_ERROR_MODAL_HINTS,
    all_shortcuts_hint: KeyHint::new("ALT+?", "ALL"),
    fullscreen_exit_hint: KeyHint::new("ALT+F", "EXIT FULL"),
    typing_sheet: ShortcutSheet::new("DESKTOP", &EN_TYPING_SHEET),
    status_sheet: ShortcutSheet::new("STATUS PILL", &EN_STATUS_SHEET),
    search_sheet: ShortcutSheet::new("INTENT SEARCH", &EN_SEARCH_SHEET),
    rail_sheet: ShortcutSheet::new("ACTIVE TASKS", &EN_RAIL_SHEET),
    header_sheet: ShortcutSheet::new("TITLE & TAGS", &EN_HEADER_SHEET),
};

const EN_OVERLAY: OverlayText = OverlayText {
    search_placeholder: "WHAT WOULD YOU LIKE TO DO?",
    add_tag_label: "+ Tag",
    power_header_tag: "TRUSTED PATH",
    power_header_title: "POWER & SESSION",
    power_actions: ["LOG OUT", "RESTART", "SHUT DOWN", "CANCEL"],
    power_footer: "[W/S] PICK [ENTER] OK [ESC]",
    shortcuts_header: "SHORTCUTS",
    shortcuts_footer: "[ESC / ALT+?] CLOSE",
    error_notices: [
        ErrorModalText::new(
            "STORAGE ERROR",
            "STORAGE FULL",
            "No free blocks remain on the disk volume.",
            "[ENTER / ESC] CLOSE",
        ),
        ErrorModalText::new(
            "STORAGE ERROR",
            "CATALOG LIMIT REACHED",
            "Maximum number of stored documents reached.",
            "[ENTER / ESC] CLOSE",
        ),
        ErrorModalText::new(
            "STORAGE ERROR",
            "SAVE FAILED",
            "The document could not be written to storage.",
            "[ENTER / ESC] CLOSE",
        ),
        ErrorModalText::new(
            "INTENT ERROR",
            "RENAME FAILED",
            "The new document title could not be saved.",
            "[ENTER / ESC] CLOSE",
        ),
        ErrorModalText::new(
            "INTENT ERROR",
            "TAG UPDATE FAILED",
            "The document tag change could not be saved.",
            "[ENTER / ESC] CLOSE",
        ),
        ErrorModalText::new(
            "STORAGE ERROR",
            "OPEN FAILED",
            "The selected document could not be loaded.",
            "[ENTER / ESC] CLOSE",
        ),
        ErrorModalText::new(
            "STORAGE ERROR",
            "DISK TIMEOUT",
            "The storage device did not finish writing in time.",
            "[ENTER / ESC] CLOSE",
        ),
        ErrorModalText::new(
            "STORAGE ERROR",
            "DISK I/O ERROR",
            "The storage device reported a hardware I/O error.",
            "[ENTER / ESC] CLOSE",
        ),
    ],
};

const DE_TYPING_HINTS: [KeyHint; 9] = [
    KeyHint::new("ALT+I", "TAGS"),
    KeyHint::new("ALT+T", "TEILEN"),
    KeyHint::new("ALT+F", "VOLLBILD"),
    KeyHint::new("ALT+Q", "SCHLIESSEN"),
    KeyHint::new("ALT+1-9", "SPRINGEN"),
    KeyHint::new("ALT+H", "DESIGN"),
    KeyHint::new("ALT++", "TEXT"),
    KeyHint::new("ALT+P", "ENERGIE"),
    KeyHint::new("CTRL+WASD", "GRÖSSE"),
];
const DE_STATUS_HINTS: [KeyHint; 6] = [
    KeyHint::new("A/D/TAB", "WÄHLEN"),
    KeyHint::new("ENTER", "ÖFFNEN"),
    KeyHint::new("H", "DESIGN"),
    KeyHint::new("+", "TEXT"),
    KeyHint::new("P", "ENERGIE"),
    KeyHint::new("ESC", "APP"),
];
const DE_SEARCH_HINTS: [KeyHint; 4] = [
    KeyHint::new("PFEILE", "WÄHLEN"),
    KeyHint::new("ENTER", "STARTEN"),
    KeyHint::new("ESC", "SCHLIESSEN"),
    KeyHint::new("TIPPEN", "FILTERN"),
];
const DE_RAIL_HINTS: [KeyHint; 6] = [
    KeyHint::new("W/S/TAB", "VORSCHAU"),
    KeyHint::new("ENTER", "FOKUS"),
    KeyHint::new("Q", "SCHLIESSEN"),
    KeyHint::new("1-9", "SPRINGEN"),
    KeyHint::new("ALT+A", "APP"),
    KeyHint::new("ESC", "ABBRUCH"),
];
const DE_HEADER_HINTS: [KeyHint; 3] = [
    KeyHint::new("A/D/TAB", "WÄHLEN"),
    KeyHint::new("ENTER", "ÄNDERN"),
    KeyHint::new("ESC", "APP"),
];
const DE_POWER_MODAL_HINTS: [KeyHint; 3] = [
    KeyHint::new("W/S/TAB", "WÄHLEN"),
    KeyHint::new("ENTER", "BESTÄTIGEN"),
    KeyHint::new("ESC", "ABBRECHEN"),
];
const DE_SHORTCUT_POPUP_HINTS: [KeyHint; 1] = [KeyHint::new("ESC / ALT+?", "SCHLIESSEN")];
const DE_ERROR_MODAL_HINTS: [KeyHint; 1] = [KeyHint::new("ENTER / ESC", "SCHLIESSEN")];

const DE_TYPING_SHEET: [KeyHint; 9] = [
    KeyHint::new("ALT+SPACE", "INTENT-SUCHE"),
    KeyHint::new("ALT+I", "TITEL & TAGS"),
    KeyHint::new("ALT+S", "STATUSLEISTE"),
    KeyHint::new("ALT+A", "AKTIVE APP"),
    KeyHint::new("ALT+R", "AKTIVE AUFGABEN"),
    KeyHint::new("ALT+T", "GETEILTE ANSICHT"),
    KeyHint::new("ALT+TAB", "SPLIT WECHSELN"),
    KeyHint::new("ALT+F", "VOLLBILD"),
    KeyHint::new("ALT+Q", "AUFGABE SCHLIESSEN"),
];
const DE_STATUS_SHEET: [KeyHint; 7] = [
    KeyHint::new("A / D / TAB", "AUSLÖSER WÄHLEN"),
    KeyHint::new("ENTER", "AUSLÖSER ÖFFNEN"),
    KeyHint::new("L", "TASTATUR DE / US"),
    KeyHint::new("H", "DESIGN WECHSELN"),
    KeyHint::new("+", "TEXTGRÖSSE"),
    KeyHint::new("P", "ENERGIEMENÜ"),
    KeyHint::new("ESC", "ZURÜCK ZUR APP"),
];
const DE_RAIL_SHEET: [KeyHint; 6] = [
    KeyHint::new("W / S / TAB", "AUFGABE ANSEHEN"),
    KeyHint::new("1 - 9", "DIREKT SPRINGEN"),
    KeyHint::new("ENTER", "AUFGABE FOKUSSIEREN"),
    KeyHint::new("Q", "AUFGABE SCHLIESSEN"),
    KeyHint::new("ALT+A", "ZURÜCK ZUR APP"),
    KeyHint::new("ESC", "VORSCHAU ABBRECHEN"),
];
const DE_HEADER_SHEET: [KeyHint; 3] = [
    KeyHint::new("A / D / TAB", "TITEL / TAG WÄHLEN"),
    KeyHint::new("ENTER", "IN SUCHE ÄNDERN"),
    KeyHint::new("ESC", "ZURÜCK ZUR APP"),
];
const DE_SEARCH_SHEET: [KeyHint; 6] = [
    KeyHint::new("SUCHE <TEXT>", "IN DATEIEN SUCHEN"),
    KeyHint::new("WEB <TEXT>", "IM WEB SUCHEN"),
    KeyHint::new("RECHNER <...>", "RECHNEN"),
    KeyHint::new("TAG / TITEL", "DATEI-METADATEN"),
    KeyHint::new("PFEILE", "VORSCHLAG WÄHLEN"),
    KeyHint::new("ENTER / ESC", "OK / SCHLIESSEN"),
];

const DE_HINTS: DesktopHintCatalog = DesktopHintCatalog {
    region_tabs: [
        KeyHint::new("ALT+S", "STATUS"),
        KeyHint::new("ALT+SPACE", "SUCHE"),
        KeyHint::new("ALT+A", "APP"),
        KeyHint::new("ALT+R", "TASKS"),
    ],
    typing_hints: &DE_TYPING_HINTS,
    status_hints: &DE_STATUS_HINTS,
    search_hints: &DE_SEARCH_HINTS,
    rail_hints: &DE_RAIL_HINTS,
    header_hints: &DE_HEADER_HINTS,
    power_modal_hints: &DE_POWER_MODAL_HINTS,
    shortcut_popup_hints: &DE_SHORTCUT_POPUP_HINTS,
    error_modal_hints: &DE_ERROR_MODAL_HINTS,
    all_shortcuts_hint: KeyHint::new("ALT+?", "ALLE"),
    fullscreen_exit_hint: KeyHint::new("ALT+F", "VOLLBILD AUS"),
    typing_sheet: ShortcutSheet::new("DESKTOP", &DE_TYPING_SHEET),
    status_sheet: ShortcutSheet::new("STATUSLEISTE", &DE_STATUS_SHEET),
    search_sheet: ShortcutSheet::new("INTENT-SUCHE", &DE_SEARCH_SHEET),
    rail_sheet: ShortcutSheet::new("AKTIVE AUFGABEN", &DE_RAIL_SHEET),
    header_sheet: ShortcutSheet::new("TITEL & TAGS", &DE_HEADER_SHEET),
};

const DE_OVERLAY: OverlayText = OverlayText {
    search_placeholder: "WAS MÖCHTEST DU TUN?",
    add_tag_label: "+ Tag",
    power_header_tag: "TRUSTED PATH",
    power_header_title: "ENERGIE & SITZUNG",
    power_actions: ["ABMELDEN", "NEU STARTEN", "HERUNTERFAHREN", "ABBRECHEN"],
    power_footer: "[W/S] WÄHLEN [ENTER] OK [ESC]",
    shortcuts_header: "TASTENKÜRZEL",
    shortcuts_footer: "[ESC / ALT+?] SCHLIESSEN",
    error_notices: [
        ErrorModalText::new(
            "SPEICHERFEHLER",
            "SPEICHER VOLL",
            "Kein freier Speicherplatz auf dem Laufwerk.",
            "[ENTER / ESC] SCHLIESSEN",
        ),
        ErrorModalText::new(
            "SPEICHERFEHLER",
            "DOKUMENT-LIMIT ERREICHT",
            "Maximale Anzahl gespeicherter Dokumente erreicht.",
            "[ENTER / ESC] SCHLIESSEN",
        ),
        ErrorModalText::new(
            "SPEICHERFEHLER",
            "SPEICHERN FEHLGESCHLAGEN",
            "Das Dokument konnte nicht gespeichert werden.",
            "[ENTER / ESC] SCHLIESSEN",
        ),
        ErrorModalText::new(
            "INTENT-FEHLER",
            "UMBENENNEN FEHLGESCHLAGEN",
            "Der neue Dateititel konnte nicht gespeichert werden.",
            "[ENTER / ESC] SCHLIESSEN",
        ),
        ErrorModalText::new(
            "INTENT-FEHLER",
            "TAG-ÄNDERUNG FEHLGESCHLAGEN",
            "Das Tag konnte nicht gespeichert werden.",
            "[ENTER / ESC] SCHLIESSEN",
        ),
        ErrorModalText::new(
            "SPEICHERFEHLER",
            "ÖFFNEN FEHLGESCHLAGEN",
            "Das ausgewählte Dokument konnte nicht geladen werden.",
            "[ENTER / ESC] SCHLIESSEN",
        ),
        ErrorModalText::new(
            "SPEICHERFEHLER",
            "LAUFWERK-TIMEOUT",
            "Das Laufwerk hat den Schreibvorgang nicht rechtzeitig beendet.",
            "[ENTER / ESC] SCHLIESSEN",
        ),
        ErrorModalText::new(
            "SPEICHERFEHLER",
            "LAUFWERKSFEHLER",
            "Das Laufwerk hat einen Hardware-I/O-Fehler gemeldet.",
            "[ENTER / ESC] SCHLIESSEN",
        ),
    ],
};

/// Immutable desktop chrome localization value object injected into [`crate::scene::Chrome`].
///
/// Selected once at the language boundary via [`Self::for_language`] so rendering layers and hint
/// decorators remain completely language-agnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DesktopStrings {
    language: LanguageTag,
    hints: &'static DesktopHintCatalog,
    overlay: &'static OverlayText,
}

impl DesktopStrings {
    const fn from_parts(
        language: LanguageTag,
        hints: &'static DesktopHintCatalog,
        overlay: &'static OverlayText,
    ) -> Self {
        Self {
            language,
            hints,
            overlay,
        }
    }

    /// Deterministic English desktop strings.
    #[must_use]
    pub const fn english() -> Self {
        Self::from_parts(LanguageTag::EN, &EN_HINTS, &EN_OVERLAY)
    }

    /// Built-in German desktop strings.
    #[must_use]
    pub const fn german() -> Self {
        Self::from_parts(LanguageTag::DE, &DE_HINTS, &DE_OVERLAY)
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

    /// Compact localized copy bundle for the shared centered Trusted-Path Power modal.
    #[must_use]
    pub const fn power_modal_copy(self) -> PowerModalCopy {
        PowerModalCopy::new(
            self.overlay.power_header_tag,
            self.overlay.power_header_title,
            self.overlay.power_actions,
            self.overlay.power_footer,
        )
    }

    /// Matching OS [`SystemLanguagePack`] for formatting Intent proposals.
    #[must_use]
    pub fn language_pack(self) -> SystemLanguagePack {
        SystemLanguagePack::for_language(self.language)
    }

    /// Localized keycap & label for a desktop [`RegionTab`].
    #[must_use]
    pub const fn region_tab(self, tab: RegionTab) -> KeyHint {
        match tab {
            RegionTab::Status => self.hints.region_tabs[0],
            RegionTab::Search => self.hints.region_tabs[1],
            RegionTab::App => self.hints.region_tabs[2],
            RegionTab::Rail => self.hints.region_tabs[3],
        }
    }

    /// Localized bottom command-bar hints for a [`NavFocus`] region.
    #[must_use]
    pub const fn nav_hints(self, focus: NavFocus) -> &'static [KeyHint] {
        match focus {
            NavFocus::Typing => self.hints.typing_hints,
            NavFocus::NavStatus => self.hints.status_hints,
            NavFocus::NavTasks => self.hints.rail_hints,
            NavFocus::NavHeader => self.hints.header_hints,
        }
    }

    /// Localized command-bar hints while Intent Search is open.
    #[must_use]
    pub const fn search_hints(self) -> &'static [KeyHint] {
        self.hints.search_hints
    }

    /// Localized command-bar hints while the Trusted-Path Power modal is open.
    #[must_use]
    pub const fn power_modal_hints(self) -> &'static [KeyHint] {
        self.hints.power_modal_hints
    }

    /// Localized command-bar hints while the `Alt+?` shortcut popup is open.
    #[must_use]
    pub const fn shortcut_popup_hints(self) -> &'static [KeyHint] {
        self.hints.shortcut_popup_hints
    }

    /// Localized command-bar hints while the centered Error modal is open.
    #[must_use]
    pub const fn error_modal_hints(self) -> &'static [KeyHint] {
        self.hints.error_modal_hints
    }

    /// Localized [`ErrorModalText`] for a typed [`ErrorNoticeKind`].
    #[must_use]
    pub const fn error_modal_text(self, kind: ErrorNoticeKind) -> ErrorModalText {
        match kind {
            ErrorNoticeKind::StorageFull => self.overlay.error_notices[0],
            ErrorNoticeKind::RegistryFull => self.overlay.error_notices[1],
            ErrorNoticeKind::SaveFailed => self.overlay.error_notices[2],
            ErrorNoticeKind::RenameFailed => self.overlay.error_notices[3],
            ErrorNoticeKind::TagFailed => self.overlay.error_notices[4],
            ErrorNoticeKind::OpenFailed => self.overlay.error_notices[5],
            ErrorNoticeKind::DiskTimeout => self.overlay.error_notices[6],
            ErrorNoticeKind::DiskIoError => self.overlay.error_notices[7],
        }
    }

    /// Localized trailing command-bar hint advertising the `Alt+?` shortcut reference popup.
    #[must_use]
    pub const fn all_shortcuts_hint(self) -> KeyHint {
        self.hints.all_shortcuts_hint
    }

    /// Localized left-hand command-bar chip advertising how to leave Fullscreen (`ALT+F`).
    #[must_use]
    pub const fn fullscreen_exit_hint(self) -> KeyHint {
        self.hints.fullscreen_exit_hint
    }

    /// Localized [`ShortcutSheet`] for a desktop [`NavFocus`] region.
    #[must_use]
    pub const fn shortcut_sheet(self, focus: NavFocus) -> ShortcutSheet {
        match focus {
            NavFocus::Typing => self.hints.typing_sheet,
            NavFocus::NavStatus => self.hints.status_sheet,
            NavFocus::NavTasks => self.hints.rail_sheet,
            NavFocus::NavHeader => self.hints.header_sheet,
        }
    }

    /// Localized [`ShortcutSheet`] for Central Intent Search.
    #[must_use]
    pub const fn search_sheet(self) -> ShortcutSheet {
        self.hints.search_sheet
    }

    /// Placeholder text rendered inside an empty Central Intent Search prompt.
    #[must_use]
    pub const fn search_placeholder(self) -> &'static str {
        self.overlay.search_placeholder
    }

    /// Label rendered for the add-tag header chip when a saved document has zero tags (`"+ Tag"`).
    #[must_use]
    pub const fn add_tag_label(self) -> &'static str {
        self.overlay.add_tag_label
    }

    /// Upper badge line rendered in the Trusted-Path Power modal header.
    #[must_use]
    pub const fn power_header_tag(self) -> &'static str {
        self.overlay.power_header_tag
    }

    /// Main heading rendered in the Trusted-Path Power modal header.
    #[must_use]
    pub const fn power_header_title(self) -> &'static str {
        self.overlay.power_header_title
    }

    /// Localized label for one [`PowerAction`] option row.
    #[must_use]
    pub const fn power_action_label(self, action: PowerAction) -> &'static str {
        match action {
            PowerAction::LogOut => self.overlay.power_actions[0],
            PowerAction::Restart => self.overlay.power_actions[1],
            PowerAction::ShutDown => self.overlay.power_actions[2],
            PowerAction::Cancel => self.overlay.power_actions[3],
        }
    }

    /// Footer legend rendered at the bottom of the Power modal.
    #[must_use]
    pub const fn power_footer(self) -> &'static str {
        self.overlay.power_footer
    }

    /// Heading rendered in the `Alt+?` shortcut popup title band.
    #[must_use]
    pub const fn shortcuts_header(self) -> &'static str {
        self.overlay.shortcuts_header
    }

    /// Footer legend rendered at the bottom of the `Alt+?` shortcut popup.
    #[must_use]
    pub const fn shortcuts_footer(self) -> &'static str {
        self.overlay.shortcuts_footer
    }
}

impl Default for DesktopStrings {
    fn default() -> Self {
        Self::english()
    }
}
