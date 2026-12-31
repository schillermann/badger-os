//! Hardware-blind System Settings state, physical [`KeyboardLayout`] selection, localized
//! host UI strings, and declarative [`AccessibilitySettingsUi`] (`TaskKind::Settings`).

use core::cell::Cell;

use badger_abi::{AudioVolume, DefaultLocalized, LanguageEntry, LanguageTag};
use badger_compositor::{
    ClampedListNav, CyclicListNav, DisplayScale, KeyHint, ShortcutSheet, TextScale, ThemeMode,
    UiFault, UiNode, UiTree, UiTreeSource, VerticalDirection, VerticalStep, VisualPreferences,
};
use badger_intent::SystemLanguagePack;
use badger_storage::{DeviceRoot, DeviceRootStore, ObjectStore, RootId};

/// Per-user encrypted realm `RootId` storing versioned [`SettingsState`] preferences (ADR-004).
pub const USER_SETTINGS_ROOT: RootId = RootId::new(0x0002_0003);

/// Non-sensitive device metadata root storing the last-used visual accessibility preference
/// (`ThemeMode` + `TextScale`) so the multi-user Login Screen starts readable on HiDPI/low-vision
/// hardware before any user logs in (bit 63 = 0; never holds private user data).
pub const DEVICE_PREFS_ROOT: DeviceRoot = match DeviceRoot::new(RootId::new(0x0001_0002)) {
    Some(root) => root,
    None => panic!("DEVICE_PREFS_ROOT must have bit 63 cleared"),
};

/// 8-byte wire magic identifying a serialized [`SettingsState`] (`v1`).
pub const SETTINGS_MAGIC: [u8; 8] = *b"BDGRSET1";
/// Supported binary wire format version for persisted [`SettingsState`].
pub const SETTINGS_FORMAT_VERSION: u16 = 1;
/// Exact encoded byte length of one [`SettingsState`] record (`8 + 2 + 4 = 14` bytes).
pub const SETTINGS_WIRE_BYTES: usize = 14;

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
    /// Visual color theme ([`ThemeMode`]).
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

    /// Returns a copy with updated physical panel [`DisplayScale`].
    #[must_use]
    pub const fn with_display_scale(self, display_scale: DisplayScale) -> Self {
        Self::from_parts(
            self.visual.with_display_scale(display_scale),
            self.language,
            self.keyboard,
            self.selected,
        )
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

    /// Returns a copy highlighting `selected`.
    #[must_use]
    pub const fn with_selected(self, selected: SettingsItem) -> Self {
        Self::from_parts(self.visual, self.language, self.keyboard, selected)
    }

    /// Returns `true` when the persistable user preferences (`theme`, `text_scale`, `language`,
    /// `keyboard`) match `other` (ignoring transient cursor selection and hardware DPI).
    #[must_use]
    pub fn persisted_eq(self, other: Self) -> bool {
        self.visual.theme() == other.visual.theme()
            && self.visual.text_scale() == other.visual.text_scale()
            && self.language == other.language
            && self.keyboard == other.keyboard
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

    /// Advances the color theme via [`ThemeMode::next`].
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

/// Master volume step size (percentage points) for keyboard and Intent Search volume adjustments.
pub const AUDIO_VOLUME_STEP: u8 = 10;

/// Immutable master desktop audio gain & mute state (zero naked `bool` flag).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioControl {
    /// Output active at [`AudioVolume`].
    Active(AudioVolume),
    /// Output muted while preserving the prior [`AudioVolume`] for unmuting.
    Muted(AudioVolume),
}

impl AudioControl {
    /// Default active master volume (`AudioVolume::DEFAULT`, unmuted).
    #[must_use]
    pub const fn default_active() -> Self {
        Self::Active(AudioVolume::DEFAULT)
    }

    /// Current master [`AudioVolume`] (preserved across mute/unmute).
    #[must_use]
    pub const fn volume(self) -> AudioVolume {
        match self {
            Self::Active(vol) | Self::Muted(vol) => vol,
        }
    }

    /// Returns `true` when master audio output is muted.
    #[must_use]
    pub const fn is_muted(self) -> bool {
        matches!(self, Self::Muted(_))
    }

    /// Increases volume by [`AUDIO_VOLUME_STEP`] and unmutes if currently muted.
    #[must_use]
    pub const fn step_up(self) -> Self {
        Self::Active(self.volume().step_up(AUDIO_VOLUME_STEP))
    }

    /// Decreases volume by [`AUDIO_VOLUME_STEP`] while preserving mute state.
    #[must_use]
    pub const fn step_down(self) -> Self {
        match self {
            Self::Active(vol) => Self::Active(vol.step_down(AUDIO_VOLUME_STEP)),
            Self::Muted(vol) => Self::Muted(vol.step_down(AUDIO_VOLUME_STEP)),
        }
    }

    /// Toggles between active and muted while preserving [`AudioVolume`].
    #[must_use]
    pub const fn toggle_mute(self) -> Self {
        match self {
            Self::Active(vol) => Self::Muted(vol),
            Self::Muted(vol) => Self::Active(vol),
        }
    }
}

/// Interior-mutable shared [`SettingsState`] & master [`AudioControl`] injected into app hosts,
/// sessions, and gated runtimes so layers never dig through nested decorator `.inner()` chains.
pub struct SharedSettings {
    state: Cell<SettingsState>,
    audio: Cell<AudioControl>,
}

impl SharedSettings {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(initial: SettingsState) -> Self {
        Self {
            state: Cell::new(initial),
            audio: Cell::new(AudioControl::default_active()),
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

    /// Current master [`AudioControl`] snapshot.
    #[must_use]
    pub fn audio(&self) -> AudioControl {
        self.audio.get()
    }

    /// Increases master volume by [`AUDIO_VOLUME_STEP`] (unmuting if muted), returning `true` if
    /// the audio state changed.
    pub fn volume_up(&self) -> bool {
        let before = self.audio.get();
        let after = before.step_up();
        self.audio.set(after);
        after != before
    }

    /// Decreases master volume by [`AUDIO_VOLUME_STEP`], returning `true` if the audio state
    /// changed.
    pub fn volume_down(&self) -> bool {
        let before = self.audio.get();
        let after = before.step_down();
        self.audio.set(after);
        after != before
    }

    /// Toggles master mute state, returning `true`.
    pub fn toggle_mute(&self) -> bool {
        self.audio.set(self.audio.get().toggle_mute());
        true
    }

    /// Updates the physical panel [`DisplayScale`] without altering user preferences.
    pub fn set_display_scale(&self, display_scale: DisplayScale) {
        self.state
            .set(self.state.get().with_display_scale(display_scale));
    }

    /// Resets user preferences back to [`SettingsState::standard`] while preserving the hardware
    /// panel [`DisplayScale`] (used on residue-free logout).
    pub fn reset(&self) {
        let display_scale = self.state.get().visual().display_scale();
        self.state
            .set(SettingsState::standard().with_display_scale(display_scale));
    }
}

/// Typed failure returned while encoding, decoding, loading, or saving persisted settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsStoreFault {
    /// Wire record failed magic, version, length, or canonical discriminant validation.
    CorruptRecord,
    /// Underlying persistent store returned a read/write fault.
    Storage,
}

/// Pure, versioned binary codec for [`SettingsState`] (`BDGRSET1`, v1, 14 bytes fixed).
/// Immutable validated 14-byte canonical wire record for [`SettingsState`] (`magic(8) |
/// version(2) | theme(1) | text_scale(1) | language(1) | keyboard(1)`).
///
/// Validates magic, version, length, and every discriminant strictly at the boundary ([`Self::parse`])
/// so an instance always represents a valid persisted record (zero static utility classes, `R14`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettingsRecord {
    bytes: [u8; SETTINGS_WIRE_BYTES],
}

impl SettingsRecord {
    /// Code-free primary constructor from already-validated canonical wire bytes.
    const fn from_validated(bytes: [u8; SETTINGS_WIRE_BYTES]) -> Self {
        Self { bytes }
    }

    const fn encode_theme(theme: ThemeMode) -> u8 {
        match theme {
            ThemeMode::Light => 0,
            ThemeMode::Dark => 1,
            ThemeMode::HighContrast => 2,
            ThemeMode::Commodore64 => 3,
        }
    }

    const fn decode_theme(byte: u8) -> Option<ThemeMode> {
        match byte {
            0 => Some(ThemeMode::Light),
            1 => Some(ThemeMode::Dark),
            2 => Some(ThemeMode::HighContrast),
            3 => Some(ThemeMode::Commodore64),
            _ => None,
        }
    }

    /// Secondary constructor encoding `settings` into a canonical 14-byte wire record.
    #[must_use]
    pub const fn of(settings: SettingsState) -> Self {
        let mut out = [0u8; SETTINGS_WIRE_BYTES];
        let mut i = 0usize;
        while i < SETTINGS_MAGIC.len() {
            out[i] = SETTINGS_MAGIC[i];
            i += 1;
        }
        let ver = SETTINGS_FORMAT_VERSION.to_le_bytes();
        out[8] = ver[0];
        out[9] = ver[1];
        out[10] = Self::encode_theme(settings.visual().theme());
        out[11] = match settings.visual().text_scale() {
            TextScale::Standard => 0,
            TextScale::Large => 1,
            TextScale::ExtraLarge => 2,
        };
        out[12] = if settings.language().matches_base(LanguageTag::DE) {
            1
        } else {
            0
        };
        out[13] = match settings.keyboard() {
            KeyboardLayout::UsQwerty => 0,
            KeyboardLayout::DeQwertz => 1,
        };
        Self::from_validated(out)
    }

    /// Boundary constructor strictly validating `raw` and rejecting unknown magic, unsupported
    /// versions, trailing bytes, or out-of-range discriminants.
    pub const fn parse(raw: &[u8]) -> Result<Self, SettingsStoreFault> {
        if raw.len() != SETTINGS_WIRE_BYTES {
            return Err(SettingsStoreFault::CorruptRecord);
        }
        let mut i = 0usize;
        while i < SETTINGS_MAGIC.len() {
            if raw[i] != SETTINGS_MAGIC[i] {
                return Err(SettingsStoreFault::CorruptRecord);
            }
            i += 1;
        }
        let version = u16::from_le_bytes([raw[8], raw[9]]);
        if version != SETTINGS_FORMAT_VERSION {
            return Err(SettingsStoreFault::CorruptRecord);
        }
        if Self::decode_theme(raw[10]).is_none() || raw[11] > 2 || raw[12] > 1 || raw[13] > 1 {
            return Err(SettingsStoreFault::CorruptRecord);
        }
        let mut bytes = [0u8; SETTINGS_WIRE_BYTES];
        let mut idx = 0usize;
        while idx < SETTINGS_WIRE_BYTES {
            bytes[idx] = raw[idx];
            idx += 1;
        }
        Ok(Self::from_validated(bytes))
    }

    /// Canonical 14-byte wire representation.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; SETTINGS_WIRE_BYTES] {
        &self.bytes
    }

    /// Materializes the validated wire record into a [`SettingsState`].
    #[must_use]
    pub const fn to_settings(self) -> SettingsState {
        let theme = match Self::decode_theme(self.bytes[10]) {
            Some(theme) => theme,
            None => ThemeMode::Light,
        };
        let text_scale = match self.bytes[11] {
            1 => TextScale::Large,
            2 => TextScale::ExtraLarge,
            _ => TextScale::Standard,
        };
        let language = match self.bytes[12] {
            1 => LanguageTag::DE,
            _ => LanguageTag::EN,
        };
        let keyboard = match self.bytes[13] {
            1 => KeyboardLayout::DeQwertz,
            _ => KeyboardLayout::UsQwerty,
        };
        SettingsState::from_parts(
            VisualPreferences::new(theme, text_scale),
            language,
            keyboard,
            SettingsItem::Theme,
        )
    }
}

/// Narrow 2-method polymorphic contract persisting [`SettingsState`] across sessions (`R14`).
pub trait SettingsStore {
    /// Loads the persisted [`SettingsState`], returning `Ok(None)` when none has been saved yet.
    fn load(&mut self) -> Result<Option<SettingsState>, SettingsStoreFault>;

    /// Atomically persists `settings`.
    fn save(&mut self, settings: SettingsState) -> Result<(), SettingsStoreFault>;
}

/// Null Object [`SettingsStore`] ignoring saves and returning `Ok(None)` on load (used in
/// volatile Live-Demo sessions so no `if !live_demo` conditionals leak into persistence logic).
#[derive(Clone, Copy, Debug, Default)]
pub struct NullSettingsStore;

impl NullSettingsStore {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl SettingsStore for NullSettingsStore {
    fn load(&mut self) -> Result<Option<SettingsState>, SettingsStoreFault> {
        Ok(None)
    }

    fn save(&mut self, _settings: SettingsState) -> Result<(), SettingsStoreFault> {
        Ok(())
    }
}

/// [`SettingsStore`] decorator preserving live hardware [`DisplayScale`] across [`SettingsStore::load`]
/// via `&mut dyn SettingsStore` (zero generic decorator towers, `R15`).
pub struct DisplayPreservingSettings<'a> {
    origin: &'a mut dyn SettingsStore,
    display_scale: DisplayScale,
}

impl<'a> DisplayPreservingSettings<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub fn new(origin: &'a mut dyn SettingsStore, display_scale: DisplayScale) -> Self {
        Self {
            origin,
            display_scale,
        }
    }
}

impl SettingsStore for DisplayPreservingSettings<'_> {
    fn load(&mut self) -> Result<Option<SettingsState>, SettingsStoreFault> {
        self.origin
            .load()
            .map(|opt| opt.map(|saved| saved.with_display_scale(self.display_scale)))
    }

    fn save(&mut self, settings: SettingsState) -> Result<(), SettingsStoreFault> {
        self.origin.save(settings)
    }
}

/// [`SettingsStore`] decorator fanning saves out to an authoritative `primary` store (encrypted
/// per-user realm) and a secondary `mirror` store (non-sensitive lockscreen prefs) while reading
/// strictly from `primary` (`R15`, zero generic nesting).
pub struct MirroredSettingsStore<'a> {
    primary: &'a mut dyn SettingsStore,
    mirror: &'a mut dyn SettingsStore,
}

impl<'a> MirroredSettingsStore<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub fn new(primary: &'a mut dyn SettingsStore, mirror: &'a mut dyn SettingsStore) -> Self {
        Self { primary, mirror }
    }
}

impl SettingsStore for MirroredSettingsStore<'_> {
    fn load(&mut self) -> Result<Option<SettingsState>, SettingsStoreFault> {
        self.primary.load()
    }

    fn save(&mut self, settings: SettingsState) -> Result<(), SettingsStoreFault> {
        self.primary.save(settings)?;
        self.mirror.save(settings)
    }
}

/// [`SettingsStore`] decorator suppressing redundant writes when persistable preferences have not
/// changed relative to `baseline` (`R15`, zero generic nesting).
pub struct ChangedOnlySettingsStore<'a> {
    origin: &'a mut dyn SettingsStore,
    baseline: SettingsState,
}

impl<'a> ChangedOnlySettingsStore<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub fn new(origin: &'a mut dyn SettingsStore, baseline: SettingsState) -> Self {
        Self { origin, baseline }
    }
}

impl SettingsStore for ChangedOnlySettingsStore<'_> {
    fn load(&mut self) -> Result<Option<SettingsState>, SettingsStoreFault> {
        let loaded = self.origin.load()?;
        if let Some(restored) = loaded {
            self.baseline = restored;
        }
        Ok(loaded)
    }

    fn save(&mut self, settings: SettingsState) -> Result<(), SettingsStoreFault> {
        if self.baseline.persisted_eq(settings) {
            return Ok(());
        }
        self.origin.save(settings)?;
        self.baseline = settings;
        Ok(())
    }
}

/// Encrypted per-user [`SettingsStore`] backed by `badger-storage`'s [`ObjectStore`] under
/// [`USER_SETTINGS_ROOT`].
pub struct RealmSettingsStore<'a> {
    store: &'a mut dyn ObjectStore,
}

impl<'a> RealmSettingsStore<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub fn new(store: &'a mut dyn ObjectStore) -> Self {
        Self { store }
    }
}

impl SettingsStore for RealmSettingsStore<'_> {
    fn load(&mut self) -> Result<Option<SettingsState>, SettingsStoreFault> {
        let Some(hash) = self.store.resolve_root(USER_SETTINGS_ROOT) else {
            return Ok(None);
        };
        let mut buf = [0u8; SETTINGS_WIRE_BYTES];
        let len = self
            .store
            .read_object(hash, &mut buf)
            .map_err(|_| SettingsStoreFault::Storage)?;
        SettingsRecord::parse(&buf[..len]).map(|rec| Some(rec.to_settings()))
    }

    fn save(&mut self, settings: SettingsState) -> Result<(), SettingsStoreFault> {
        let record = SettingsRecord::of(settings);
        let hash = self
            .store
            .put_object(record.as_bytes())
            .map_err(|_| SettingsStoreFault::Storage)?;
        self.store
            .set_root(USER_SETTINGS_ROOT, hash)
            .map_err(|_| SettingsStoreFault::Storage)?;
        self.store
            .commit()
            .map(|_| ())
            .map_err(|_| SettingsStoreFault::Storage)
    }
}

/// Non-sensitive lockscreen visual preferences [`SettingsStore`] backed by [`DeviceRootStore`]
/// under [`DEVICE_PREFS_ROOT`] so the Login Screen starts with the preferred theme & readability
/// scale before any user authenticates.
pub struct DevicePrefsStore<'a> {
    store: &'a mut dyn DeviceRootStore,
}

impl<'a> DevicePrefsStore<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub fn new(store: &'a mut dyn DeviceRootStore) -> Self {
        Self { store }
    }
}

impl SettingsStore for DevicePrefsStore<'_> {
    fn load(&mut self) -> Result<Option<SettingsState>, SettingsStoreFault> {
        let mut buf = [0u8; SETTINGS_WIRE_BYTES];
        match self.store.load_device_root(DEVICE_PREFS_ROOT, &mut buf) {
            Ok(Some(len)) => SettingsRecord::parse(&buf[..len]).map(|rec| Some(rec.to_settings())),
            Ok(None) => Ok(None),
            Err(_) => Err(SettingsStoreFault::Storage),
        }
    }

    fn save(&mut self, settings: SettingsState) -> Result<(), SettingsStoreFault> {
        let record = SettingsRecord::of(settings);
        self.store
            .store_device_root(DEVICE_PREFS_ROOT, record.as_bytes())
            .map(|_| ())
            .map_err(|_| SettingsStoreFault::Storage)
    }
}

/// Deterministic zero-heap in-memory [`SettingsStore`] fake for isolated unit testing (`R16`).
#[derive(Clone, Copy, Debug, Default)]
pub struct FakeSettingsStore {
    stored: Option<SettingsRecord>,
    saves: u32,
}

impl FakeSettingsStore {
    /// Code-free primary constructor starting empty.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            stored: None,
            saves: 0,
        }
    }

    /// Number of successful [`SettingsStore::save`] calls recorded.
    #[must_use]
    pub const fn saves(&self) -> u32 {
        self.saves
    }
}

impl SettingsStore for FakeSettingsStore {
    fn load(&mut self) -> Result<Option<SettingsState>, SettingsStoreFault> {
        Ok(self.stored.map(SettingsRecord::to_settings))
    }

    fn save(&mut self, settings: SettingsState) -> Result<(), SettingsStoreFault> {
        self.stored = Some(SettingsRecord::of(settings));
        self.saves = self.saves.saturating_add(1);
        Ok(())
    }
}

/// Immutable ADR-001 [`UiTreeSource`] presenting live visual, accessibility, language, and
/// physical keyboard preferences inside the System Settings card (`TaskKind::Settings`).
///
/// Every setting row is emitted as an interactive [`UiNode::Action`] so touch users can tap any
/// row directly while keyboard navigation (`W`/`S` + `Enter`) highlights the focused row with `> `.
#[derive(Clone, Copy)]
pub(crate) struct AccessibilitySettingsUi {
    settings: SettingsState,
}

impl AccessibilitySettingsUi {
    pub(crate) const fn new(settings: SettingsState) -> Self {
        Self { settings }
    }

    fn row_node(&self, item: SettingsItem, label: &str, id: u16) -> Result<UiNode, UiFault> {
        let prefix = if self.settings.selected() == item {
            "> "
        } else {
            "  "
        };
        let decorated = PrefixedLabel::<56>::new(prefix, label);
        UiNode::action(decorated.as_str(), id)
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
        let nodes = [
            UiNode::heading(strings.settings_heading)?,
            self.row_node(SettingsItem::Theme, theme_label.as_str(), 1)?,
            self.row_node(SettingsItem::TextSize, scale_label.as_str(), 2)?,
            self.row_node(SettingsItem::Language, lang_label.as_str(), 3)?,
            self.row_node(SettingsItem::Keyboard, kb_label.as_str(), 4)?,
        ];
        let mut tree = UiTree::empty();
        for node in nodes {
            tree = tree.with(0, node)?;
        }
        Ok(tree)
    }
}
