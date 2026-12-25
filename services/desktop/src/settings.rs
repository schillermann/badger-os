//! Hardware-blind System Settings state, physical [`KeyboardLayout`] selection, localized
//! host UI strings, and declarative [`AccessibilitySettingsUi`] (`TaskKind::Settings`).

use core::cell::Cell;

use badger_abi::{DefaultLocalized, LanguageEntry, LanguageTag};
use badger_compositor::{
    ClampedListNav, CyclicListNav, KeyHint, ShortcutSheet, UiFault, UiNode, UiTree, UiTreeSource,
    VerticalDirection, VerticalStep, VisualPreferences,
};
use badger_intent::SystemLanguagePack;

/// Hardware-blind physical keyboard layout selected independently from the OS UI language.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum KeyboardLayout {
    /// Standard US-QWERTY physical layout.
    #[default]
    UsQwerty,
    /// German DE-QWERTZ physical layout.
    DeQwertz,
}

impl KeyboardLayout {
    /// Short human-readable label rendered inside System Settings.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::UsQwerty => "US-QWERTY",
            Self::DeQwertz => "DE-QWERTZ",
        }
    }

    /// Compact status-bar code (`"US"` / `"DE"`).
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::UsQwerty => "US",
            Self::DeQwertz => "DE",
        }
    }

    /// Cycles to the next supported physical keyboard layout.
    #[must_use]
    pub const fn cycle(self) -> Self {
        match self {
            Self::UsQwerty => Self::DeQwertz,
            Self::DeQwertz => Self::UsQwerty,
        }
    }

    /// Default physical keyboard layout paired with `language` when switching OS language.
    #[must_use]
    pub fn for_language(language: LanguageTag) -> Self {
        DefaultLocalized::new(
            LanguageEntry::new(LanguageTag::DE, Self::DeQwertz),
            Self::UsQwerty,
        )
        .resolve(language)
    }
}

/// Selectable setting row inside the live System Settings card (`Theme`, `TextSize`, `Language`,
/// `Keyboard`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsItem {
    /// Visual color theme (`Calm Light -> Calm Dark -> High Contrast`).
    Theme,
    /// Semantic readability text & focus-ring scale.
    TextSize,
    /// Active OS UI language (`EN` / `DE`).
    Language,
    /// Independent physical keyboard layout (`US-QWERTY` / `DE-QWERTZ`).
    Keyboard,
}

impl SettingsItem {
    const ALL: [Self; 4] = [Self::Theme, Self::TextSize, Self::Language, Self::Keyboard];

    const fn index(self) -> usize {
        match self {
            Self::Theme => 0,
            Self::TextSize => 1,
            Self::Language => 2,
            Self::Keyboard => 3,
        }
    }

    const fn from_index(idx: usize) -> Self {
        match idx {
            0 => Self::Theme,
            1 => Self::TextSize,
            2 => Self::Language,
            _ => Self::Keyboard,
        }
    }

    /// Steps selection vertically with wrap-around.
    #[must_use]
    pub fn step(self, direction: VerticalDirection) -> Self {
        let nav = CyclicListNav::new(ClampedListNav::new());
        let next = nav
            .step(self.index(), direction, Self::ALL.len())
            .unwrap_or(self.index());
        Self::from_index(next)
    }
}

/// Immutable localized strings for the System Settings card and hosted app shortcut sheets,
/// resolved once at the language boundary.
#[derive(Clone, Copy)]
pub(crate) struct HostUiStrings {
    pub(crate) settings_heading: &'static str,
    pub(crate) theme_prefix: &'static str,
    pub(crate) scale_prefix: &'static str,
    pub(crate) language_prefix: &'static str,
    pub(crate) language_value: &'static str,
    pub(crate) keyboard_layout_prefix: &'static str,
    pub(crate) keyboard_heading: &'static str,
    pub(crate) key_select: &'static str,
    pub(crate) key_change: &'static str,
    pub(crate) key_shortcuts: &'static str,
    pub(crate) calc_sheet: ShortcutSheet,
    pub(crate) settings_sheet: ShortcutSheet,
}

const EN_CALC_SHEET: [KeyHint; 5] = [
    KeyHint::new("0 - 9 / .", "ENTER NUMBER"),
    KeyHint::new("+ - * / ( )", "OPERATORS"),
    KeyHint::new("ENTER / =", "EVALUATE"),
    KeyHint::new("BACKSPACE", "DELETE CHAR"),
    KeyHint::new("C", "CLEAR ALL"),
];
const EN_SETTINGS_SHEET: [KeyHint; 3] = [
    KeyHint::new("W / S", "SELECT SETTING"),
    KeyHint::new("A / D / ENTER", "CYCLE VALUE"),
    KeyHint::new("ALT+A / R / S", "SWITCH REGION"),
];
const DE_CALC_SHEET: [KeyHint; 5] = [
    KeyHint::new("0 - 9 / .", "ZAHL EINGEBEN"),
    KeyHint::new("+ - * / ( )", "OPERATOREN"),
    KeyHint::new("ENTER / =", "BERECHNEN"),
    KeyHint::new("BACKSPACE", "ZEICHEN LÖSCHEN"),
    KeyHint::new("C", "ALLES LÖSCHEN"),
];
const DE_SETTINGS_SHEET: [KeyHint; 3] = [
    KeyHint::new("W / S", "EINSTELLUNG WÄHLEN"),
    KeyHint::new("A / D / ENTER", "WERT WECHSELN"),
    KeyHint::new("ALT+A / R / S", "BEREICH WECHSELN"),
];

impl HostUiStrings {
    const EN: Self = Self {
        settings_heading: "ACCESSIBILITY & DISPLAY",
        theme_prefix: "THEME: ",
        scale_prefix: "TEXT SIZE: ",
        language_prefix: "LANGUAGE: ",
        language_value: "ENGLISH (US)",
        keyboard_layout_prefix: "KEYBOARD: ",
        keyboard_heading: "SHORTCUTS",
        key_select: "W/S OR ARROWS: SELECT",
        key_change: "ENTER OR A/D: CHANGE",
        key_shortcuts: "CTRL+H: THEME | CTRL+=: SIZE",
        calc_sheet: ShortcutSheet::new("CALCULATOR", &EN_CALC_SHEET),
        settings_sheet: ShortcutSheet::new("SETTINGS", &EN_SETTINGS_SHEET),
    };

    const DE: Self = Self {
        settings_heading: "BARRIEREFREIHEIT & ANZEIGE",
        theme_prefix: "DESIGN: ",
        scale_prefix: "TEXTGRÖSSE: ",
        language_prefix: "SPRACHE: ",
        language_value: "DEUTSCH (DE)",
        keyboard_layout_prefix: "TASTATUR: ",
        keyboard_heading: "TASTENKÜRZEL",
        key_select: "W/S ODER PFEILE: WÄHLEN",
        key_change: "ENTER ODER A/D: ÄNDERN",
        key_shortcuts: "CTRL+H: DESIGN | CTRL++: GRÖSSE",
        calc_sheet: ShortcutSheet::new("RECHNER", &DE_CALC_SHEET),
        settings_sheet: ShortcutSheet::new("EINSTELLUNGEN", &DE_SETTINGS_SHEET),
    };

    pub(crate) fn for_language(language: LanguageTag) -> Self {
        DefaultLocalized::new(LanguageEntry::new(LanguageTag::DE, Self::DE), Self::EN)
            .resolve(language)
    }
}

/// Immutable zero-heap stack label joining a static `prefix` and `value`.
#[derive(Clone, Copy)]
struct PrefixedLabel<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> PrefixedLabel<N> {
    fn new(prefix: &str, value: &str) -> Self {
        let mut bytes = [0u8; N];
        let mut len = 0usize;
        for &b in prefix.as_bytes().iter().chain(value.as_bytes()) {
            if len >= N {
                break;
            }
            bytes[len] = b;
            len += 1;
        }
        Self { bytes, len }
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

/// Immutable System Settings state pairing active [`VisualPreferences`], UI [`LanguageTag`],
/// independent physical [`KeyboardLayout`], and the highlighted [`SettingsItem`] (strictly 4
/// cohesive attributes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettingsState {
    visual: VisualPreferences,
    language: LanguageTag,
    keyboard: KeyboardLayout,
    selected: SettingsItem,
}

impl SettingsState {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn from_parts(
        visual: VisualPreferences,
        language: LanguageTag,
        keyboard: KeyboardLayout,
        selected: SettingsItem,
    ) -> Self {
        Self {
            visual,
            language,
            keyboard,
            selected,
        }
    }

    /// Standard Calm Light, English, US-QWERTY defaults.
    #[must_use]
    pub const fn standard() -> Self {
        Self::from_parts(
            VisualPreferences::standard(),
            LanguageTag::EN,
            KeyboardLayout::UsQwerty,
            SettingsItem::Theme,
        )
    }

    /// Active visual color theme & text scale.
    #[must_use]
    pub const fn visual(self) -> VisualPreferences {
        self.visual
    }

    /// Active UI language.
    #[must_use]
    pub const fn language(self) -> LanguageTag {
        self.language
    }

    /// Active physical keyboard layout.
    #[must_use]
    pub const fn keyboard(self) -> KeyboardLayout {
        self.keyboard
    }

    /// Currently highlighted setting row.
    #[must_use]
    pub const fn selected(self) -> SettingsItem {
        self.selected
    }

    /// Returns a copy with updated [`VisualPreferences`].
    #[must_use]
    pub const fn with_visual(self, visual: VisualPreferences) -> Self {
        Self::from_parts(visual, self.language, self.keyboard, self.selected)
    }

    /// Returns a copy with updated [`LanguageTag`].
    #[must_use]
    pub const fn with_language(self, language: LanguageTag) -> Self {
        Self::from_parts(self.visual, language, self.keyboard, self.selected)
    }

    /// Returns a copy with updated [`KeyboardLayout`].
    #[must_use]
    pub const fn with_keyboard(self, keyboard: KeyboardLayout) -> Self {
        Self::from_parts(self.visual, self.language, keyboard, self.selected)
    }

    /// Moves the highlighted row vertically.
    #[must_use]
    pub fn step(self, direction: VerticalDirection) -> Self {
        Self::from_parts(
            self.visual,
            self.language,
            self.keyboard,
            self.selected.step(direction),
        )
    }

    /// Cycles color theme (`Light -> Dark -> HighContrast`).
    #[must_use]
    pub const fn cycle_theme(self) -> Self {
        Self::from_parts(
            self.visual.cycle_theme(),
            self.language,
            self.keyboard,
            self.selected,
        )
    }

    /// Cycles semantic readability text scale.
    #[must_use]
    pub const fn cycle_text_scale(self) -> Self {
        Self::from_parts(
            self.visual.cycle_text_scale(),
            self.language,
            self.keyboard,
            self.selected,
        )
    }

    /// Cycles active UI language and pairs its default physical keyboard layout.
    #[must_use]
    pub fn cycle_language(self) -> Self {
        let supported = SystemLanguagePack::SUPPORTED;
        let current = supported
            .iter()
            .position(|tag| tag.matches_base(self.language))
            .unwrap_or(0);
        let nav = CyclicListNav::new(ClampedListNav::new());
        let next_idx = nav
            .step(current, VerticalDirection::Down, supported.len())
            .unwrap_or(0);
        let next_lang = supported[next_idx];
        Self::from_parts(
            self.visual,
            next_lang,
            KeyboardLayout::for_language(next_lang),
            self.selected,
        )
    }

    /// Cycles physical keyboard layout independently from the UI language.
    #[must_use]
    pub const fn cycle_keyboard(self) -> Self {
        self.with_keyboard(self.keyboard.cycle())
    }

    /// Cycles the currently highlighted setting row's value.
    #[must_use]
    pub fn toggle_selected(self) -> Self {
        match self.selected {
            SettingsItem::Theme => self.cycle_theme(),
            SettingsItem::TextSize => self.cycle_text_scale(),
            SettingsItem::Language => self.cycle_language(),
            SettingsItem::Keyboard => self.cycle_keyboard(),
        }
    }
}

/// Interior-mutable shared [`SettingsState`] injected into app hosts, sessions, and gated
/// runtimes so layers never dig through nested decorator `.inner()` chains.
pub struct SharedSettings {
    state: Cell<SettingsState>,
}

impl SharedSettings {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(initial: SettingsState) -> Self {
        Self {
            state: Cell::new(initial),
        }
    }

    /// Standard Calm Light / English / US-QWERTY defaults.
    #[must_use]
    pub const fn standard() -> Self {
        Self::new(SettingsState::standard())
    }

    /// Current immutable [`SettingsState`] snapshot.
    #[must_use]
    pub fn get(&self) -> SettingsState {
        self.state.get()
    }

    /// Replaces the shared [`SettingsState`].
    pub fn set(&self, next: SettingsState) {
        self.state.set(next);
    }

    /// Resets back to [`SettingsState::standard`] (used on residue-free logout).
    pub fn reset(&self) {
        self.state.set(SettingsState::standard());
    }
}

/// Immutable ADR-001 [`UiTreeSource`] presenting live visual, accessibility, language, and
/// physical keyboard preferences inside the System Settings card (`TaskKind::Settings`).
#[derive(Clone, Copy)]
pub(crate) struct AccessibilitySettingsUi {
    settings: SettingsState,
}

impl AccessibilitySettingsUi {
    pub(crate) const fn new(settings: SettingsState) -> Self {
        Self { settings }
    }

    fn row_node(&self, item: SettingsItem, label: &str, id: u16) -> Result<UiNode, UiFault> {
        if self.settings.selected() == item {
            UiNode::action(label, id)
        } else {
            UiNode::text(label)
        }
    }
}

impl UiTreeSource for AccessibilitySettingsUi {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        let visual = self.settings.visual();
        let strings = HostUiStrings::for_language(self.settings.language());
        let theme_label = PrefixedLabel::<48>::new(strings.theme_prefix, visual.theme().label());
        let scale_label =
            PrefixedLabel::<48>::new(strings.scale_prefix, visual.text_scale().label());
        let lang_label = PrefixedLabel::<48>::new(strings.language_prefix, strings.language_value);
        let kb_label = PrefixedLabel::<48>::new(
            strings.keyboard_layout_prefix,
            self.settings.keyboard().label(),
        );
        let entries = [
            (0, UiNode::heading(strings.settings_heading)?),
            (
                0,
                self.row_node(SettingsItem::Theme, theme_label.as_str(), 1)?,
            ),
            (
                0,
                self.row_node(SettingsItem::TextSize, scale_label.as_str(), 2)?,
            ),
            (
                0,
                self.row_node(SettingsItem::Language, lang_label.as_str(), 3)?,
            ),
            (
                0,
                self.row_node(SettingsItem::Keyboard, kb_label.as_str(), 4)?,
            ),
            (0, UiNode::list(strings.keyboard_heading)?),
            (1, UiNode::text(strings.key_select)?),
            (1, UiNode::text(strings.key_change)?),
            (1, UiNode::text(strings.key_shortcuts)?),
        ];
        let mut tree = UiTree::empty();
        for (depth, node) in entries {
            tree = tree.with(depth, node)?;
        }
        Ok(tree)
    }
}
