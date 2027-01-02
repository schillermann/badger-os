//! First-Boot Device Owner Setup immutable scene model, layout geometry, and input controls.
//!
//! Shown strictly once when persistent `badger-store` Partition 4 is still unformatted / empty.
//! Collects Device Owner Name + Password (+ Confirmation), keeping raw password bytes strictly
//! inside the trusted desktop gate (only masked bullet lengths enter [`FirstBootScene`]).
//!
//! Shares the exact same top-left Status Pill (`HH:MM | EN/DE | ⏻`) and centered Trusted-Path
//! Power modal chrome ([`InstallerChrome`], [`InstallerStatusBar`], [`InstallerPillGeometry`])
//! as the System Installer so visual and interaction changes apply uniformly across both screens.

use badger_abi::LanguageTag;

use crate::scene::{
    InputEvent, InstallerChrome, InstallerLanguage, InstallerPillGeometry, InstallerPillLayout,
    InstallerPowerAction, InstallerStatusBar, InstallerStrings, KeyCode, KeyHint, KeyStroke,
    NavDirection, PowerModalCopy, PowerModalGeometry, VerticalDirection,
};
use crate::surface::Rect;
use crate::theme::{DesktopTheme, UiScale};

/// Active keyboard focus target inside the centered First-Boot Setup card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SetupFocus {
    /// Device owner display name input box (default).
    #[default]
    OwnerName,
    /// Primary password input box.
    Passphrase,
    /// Password confirmation input box.
    ConfirmPassphrase,
    /// Primary `CREATE OWNER & FORMAT` action button.
    CreateButton,
}

impl SetupFocus {
    /// Advances focus cyclically across the First-Boot Setup form controls.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::OwnerName => Self::Passphrase,
            Self::Passphrase => Self::ConfirmPassphrase,
            Self::ConfirmPassphrase => Self::CreateButton,
            Self::CreateButton => Self::OwnerName,
        }
    }

    /// Returns `true` when this focus target accepts text/password characters.
    #[must_use]
    pub const fn is_text_field(self) -> bool {
        matches!(
            self,
            Self::OwnerName | Self::Passphrase | Self::ConfirmPassphrase
        )
    }
}

/// Encapsulated First-Boot Setup chrome state pairing active card focus with the shared
/// pre-session [`InstallerChrome`] (top-left Status Pill & centered Trusted-Path Power modal).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SetupChrome {
    focus: SetupFocus,
    bar: InstallerChrome,
}

impl SetupChrome {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(focus: SetupFocus, bar: InstallerChrome) -> Self {
        Self { focus, bar }
    }

    /// Active card form focus target.
    #[must_use]
    pub const fn focus(self) -> SetupFocus {
        self.focus
    }

    /// Shared top-left Status Pill & Power modal chrome state.
    #[must_use]
    pub const fn bar(self) -> InstallerChrome {
        self.bar
    }

    /// Returns a copy advancing form focus cyclically on the card.
    #[must_use]
    pub const fn next_focus(self) -> Self {
        Self::new(self.focus.next(), InstallerChrome::Card)
    }

    /// Returns a copy focusing `target` on the card.
    #[must_use]
    pub const fn with_focus(self, target: SetupFocus) -> Self {
        Self::new(target, InstallerChrome::Card)
    }

    /// Returns a copy updating only the shared Status Pill / Power modal chrome state.
    #[must_use]
    pub const fn with_bar(self, bar: InstallerChrome) -> Self {
        Self::new(self.focus, bar)
    }
}

/// Validation & provisioning feedback status displayed inside the First-Boot Setup card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SetupStatus {
    /// Ready for Device Owner name and password entry.
    #[default]
    Ready,
    /// Submitted with an empty or invalid owner name.
    EmptyName,
    /// Submitted with an empty password.
    EmptyPassphrase,
    /// Confirmation password did not match primary password.
    PassphraseMismatch,
    /// Formatting `badger-store` or persisting the owner account failed.
    StorageError,
}

impl SetupStatus {
    /// Human-readable uppercase English status line (convenience fallback).
    #[must_use]
    pub const fn label(self) -> &'static str {
        SetupStrings::ENGLISH.status_label(self)
    }

    /// Returns `true` when this status indicates a validation or storage error.
    #[must_use]
    pub const fn is_error(self) -> bool {
        !matches!(self, Self::Ready)
    }
}

/// Localized static copy for the First-Boot Setup screen (strictly 4 cohesive fields, resolved
/// at the scene boundary so [`crate::FirstBootCompositor`] stays 100% language-agnostic).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SetupStrings {
    labels: [&'static str; 5],
    statuses: [&'static str; 5],
    card_hints: &'static [KeyHint],
    status_pill_hints: &'static [KeyHint],
}

impl SetupStrings {
    const EN_CARD_HINTS: [KeyHint; 4] = [
        KeyHint::new("TAB", "NEXT"),
        KeyHint::new("ENTER", "CONFIRM"),
        KeyHint::new("ALT+S", "STATUS"),
        KeyHint::new("ALT+P", "POWER"),
    ];
    const DE_CARD_HINTS: [KeyHint; 4] = [
        KeyHint::new("TAB", "WEITER"),
        KeyHint::new("ENTER", "BESTÄTIGEN"),
        KeyHint::new("ALT+S", "STATUS"),
        KeyHint::new("ALT+P", "ENERGIE"),
    ];
    const EN_STATUS_PILL_HINTS: [KeyHint; 5] = [
        KeyHint::new("A/D/TAB", "SELECT"),
        KeyHint::new("ENTER", "OPEN"),
        KeyHint::new("L", "LANG"),
        KeyHint::new("H", "THEME"),
        KeyHint::new("ESC", "BACK"),
    ];
    const DE_STATUS_PILL_HINTS: [KeyHint; 5] = [
        KeyHint::new("A/D/TAB", "WÄHLEN"),
        KeyHint::new("ENTER", "ÖFFNEN"),
        KeyHint::new("L", "SPRACHE"),
        KeyHint::new("H", "DESIGN"),
        KeyHint::new("ESC", "ZURÜCK"),
    ];

    /// Canonical English First-Boot Setup copy.
    pub const ENGLISH: Self = Self {
        labels: [
            "BADGER OS - FIRST-BOOT SETUP",
            "DEVICE OWNER NAME:",
            "PASSWORD:",
            "CONFIRM PASSWORD:",
            "CREATE OWNER & FORMAT",
        ],
        statuses: [
            "CREATE DEVICE OWNER TO FORMAT STORAGE",
            "ENTER A VALID OWNER NAME",
            "ENTER A PASSWORD FOR DEVICE OWNER",
            "PASSWORDS DO NOT MATCH - TRY AGAIN",
            "STORAGE FORMAT FAILED - CHECK DISK",
        ],
        card_hints: &Self::EN_CARD_HINTS,
        status_pill_hints: &Self::EN_STATUS_PILL_HINTS,
    };

    /// Canonical German First-Boot Setup copy.
    pub const GERMAN: Self = Self {
        labels: [
            "BADGER OS - ERSTEINRICHTUNG",
            "GERÄTEEIGENTÜMER (NAME):",
            "PASSWORT:",
            "PASSWORT BESTÄTIGEN:",
            "EIGENTÜMER ANLEGEN & FORMATIEREN",
        ],
        statuses: [
            "EIGENTÜMER ANLEGEN, UM SPEICHER ZU FORMATIEREN",
            "BITTE EINEN GÜLTIGEN NAMEN EINGEBEN",
            "BITTE EIN PASSWORT EINGEBEN",
            "PASSWÖRTER STIMMEN NICHT ÜBEREIN",
            "SPEICHERFORMATIERUNG FEHLGESCHLAGEN",
        ],
        card_hints: &Self::DE_CARD_HINTS,
        status_pill_hints: &Self::DE_STATUS_PILL_HINTS,
    };

    /// Resolves localized First-Boot Setup strings for `language` (falling back to English).
    #[must_use]
    pub fn for_language(language: LanguageTag) -> Self {
        if language == LanguageTag::DE {
            Self::GERMAN
        } else {
            Self::ENGLISH
        }
    }

    /// Card header title.
    #[must_use]
    pub const fn title(self) -> &'static str {
        self.labels[0]
    }

    /// Owner name input label.
    #[must_use]
    pub const fn owner_label(self) -> &'static str {
        self.labels[1]
    }

    /// Password input label.
    #[must_use]
    pub const fn password_label(self) -> &'static str {
        self.labels[2]
    }

    /// Password confirmation input label.
    #[must_use]
    pub const fn confirm_label(self) -> &'static str {
        self.labels[3]
    }

    /// Primary submit button label.
    #[must_use]
    pub const fn create_button(self) -> &'static str {
        self.labels[4]
    }

    /// Localized feedback line for `status`.
    #[must_use]
    pub const fn status_label(self, status: SetupStatus) -> &'static str {
        match status {
            SetupStatus::Ready => self.statuses[0],
            SetupStatus::EmptyName => self.statuses[1],
            SetupStatus::EmptyPassphrase => self.statuses[2],
            SetupStatus::PassphraseMismatch => self.statuses[3],
            SetupStatus::StorageError => self.statuses[4],
        }
    }

    /// Bottom shortcut bar hints for the active chrome region (`None` while Power modal is open).
    #[must_use]
    pub const fn footer_hints(self, chrome: InstallerChrome) -> Option<&'static [KeyHint]> {
        match chrome {
            InstallerChrome::Card => Some(self.card_hints),
            InstallerChrome::StatusPill(_) => Some(self.status_pill_hints),
            InstallerChrome::PowerModal(_) => None,
        }
    }
}

/// Deterministic layout geometry for the centered First-Boot Setup card (strictly 5 fields;
/// top-left Status Pill reuses [`InstallerPillGeometry`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SetupGeometry {
    card: Rect,
    name_rect: Rect,
    passphrase_rect: Rect,
    confirm_rect: Rect,
    create_button: Rect,
}

impl SetupGeometry {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        card: Rect,
        name_rect: Rect,
        passphrase_rect: Rect,
        confirm_rect: Rect,
        create_button: Rect,
    ) -> Self {
        Self {
            card,
            name_rect,
            passphrase_rect,
            confirm_rect,
            create_button,
        }
    }

    /// Secondary constructor computing centered First-Boot Setup bounds for `screen` at native
    /// `ui_scale` above the persistent bottom shortcuts bar and below the top-left Status Pill.
    #[must_use]
    pub const fn compute_with_scale(screen: Rect, ui_scale: UiScale) -> Self {
        let s = ui_scale.factor();
        let bar_h = match ui_scale.command_bar_rect(screen) {
            Some(bar) => bar.height(),
            None => 0,
        };
        let stage_h = screen.height().saturating_sub(bar_h);
        let pref_w = 410u32.saturating_mul(s);
        let pref_h = 272u32.saturating_mul(s);
        let card_w = if screen.width() > 40 {
            let avail = screen.width() - 40;
            if avail < pref_w {
                avail
            } else {
                pref_w
            }
        } else {
            screen.width()
        };
        let min_top = InstallerPillGeometry::TOP_CLEARANCE;
        let max_h = stage_h.saturating_sub(min_top.saturating_add(12));
        let card_h = if max_h > 0 && max_h < pref_h {
            max_h
        } else if stage_h > 40 {
            let avail = stage_h - 40;
            if avail < pref_h {
                avail
            } else {
                pref_h
            }
        } else {
            stage_h
        };
        let card_x = screen
            .x()
            .saturating_add(screen.width().saturating_sub(card_w) / 2);
        let centered_y = screen
            .y()
            .saturating_add(stage_h.saturating_sub(card_h) / 2);
        let floor_y = screen.y().saturating_add(min_top);
        let card_y = if centered_y < floor_y && floor_y.saturating_add(card_h) <= stage_h {
            floor_y
        } else {
            centered_y
        };
        let card = Rect::new(card_x, card_y, card_w, card_h);

        let pad_x = 16u32.saturating_mul(s);
        let inner_x = card.x().saturating_add(pad_x);
        let inner_w = card.width().saturating_sub(pad_x.saturating_mul(2));
        let field_h = 26u32.saturating_mul(s);
        let name_rect = Rect::new(
            inner_x,
            card.y().saturating_add(74u32.saturating_mul(s)),
            inner_w,
            field_h,
        );
        let passphrase_rect = Rect::new(
            inner_x,
            card.y().saturating_add(118u32.saturating_mul(s)),
            inner_w,
            field_h,
        );
        let confirm_rect = Rect::new(
            inner_x,
            card.y().saturating_add(162u32.saturating_mul(s)),
            inner_w,
            field_h,
        );
        let create_button = Rect::new(
            inner_x,
            card.y().saturating_add(202u32.saturating_mul(s)),
            inner_w,
            30u32.saturating_mul(s),
        );

        Self::new(
            card,
            name_rect,
            passphrase_rect,
            confirm_rect,
            create_button,
        )
    }

    /// Secondary constructor computing centered First-Boot Setup bounds for `screen` at
    /// [`UiScale::standard`].
    #[must_use]
    pub const fn compute(screen: Rect) -> Self {
        Self::compute_with_scale(screen, UiScale::standard())
    }

    /// Centered First-Boot Setup card rectangle.
    #[must_use]
    pub const fn card(self) -> Rect {
        self.card
    }

    /// Device Owner name text input rectangle.
    #[must_use]
    pub const fn name_rect(self) -> Rect {
        self.name_rect
    }

    /// Masked primary password input rectangle.
    #[must_use]
    pub const fn passphrase_rect(self) -> Rect {
        self.passphrase_rect
    }

    /// Masked confirmation password input rectangle.
    #[must_use]
    pub const fn confirm_rect(self) -> Rect {
        self.confirm_rect
    }

    /// Primary `CREATE OWNER & FORMAT` button rectangle.
    #[must_use]
    pub const fn create_button(self) -> Rect {
        self.create_button
    }
}

/// Immutable per-frame field summary for [`FirstBootScene`] (strictly masked lengths for secrets).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SetupFields<'a> {
    owner_name: &'a str,
    passphrase_len: usize,
    confirm_len: usize,
    storage_label: &'a str,
}

impl<'a> SetupFields<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        owner_name: &'a str,
        passphrase_len: usize,
        confirm_len: usize,
        storage_label: &'a str,
    ) -> Self {
        Self {
            owner_name,
            passphrase_len,
            confirm_len,
            storage_label,
        }
    }

    /// Currently entered Device Owner display name.
    #[must_use]
    pub const fn owner_name(self) -> &'a str {
        self.owner_name
    }

    /// Masked character length of the primary password buffer.
    #[must_use]
    pub const fn passphrase_len(self) -> usize {
        self.passphrase_len
    }

    /// Masked character length of the confirmation password buffer.
    #[must_use]
    pub const fn confirm_len(self) -> usize {
        self.confirm_len
    }

    /// Target storage device label (e.g. `"SATA AHCI PARTITION 4"`).
    #[must_use]
    pub const fn storage_label(self) -> &'a str {
        self.storage_label
    }
}

/// Immutable per-frame snapshot of the First-Boot Setup screen (strictly 5 cohesive fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FirstBootScene<'a> {
    fields: SetupFields<'a>,
    status: SetupStatus,
    focus: SetupFocus,
    bar: InstallerStatusBar,
    theme: DesktopTheme,
}

impl<'a> FirstBootScene<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn from_parts(
        fields: SetupFields<'a>,
        status: SetupStatus,
        focus: SetupFocus,
        bar: InstallerStatusBar,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            fields,
            status,
            focus,
            bar,
            theme,
        }
    }

    /// Secondary constructor resolving status-bar language and clock for `language`.
    #[must_use]
    pub fn for_language(
        fields: SetupFields<'a>,
        status: SetupStatus,
        chrome: SetupChrome,
        clock: &str,
        language: LanguageTag,
        theme: DesktopTheme,
    ) -> Self {
        let lang = InstallerLanguage::from_tag(language);
        Self::from_parts(
            fields,
            status,
            chrome.focus(),
            InstallerStatusBar::with_clock(chrome.bar(), lang, clock),
            theme,
        )
    }

    /// Convenience constructor defaulting to English with an empty clock string.
    #[must_use]
    pub fn new(
        fields: SetupFields<'a>,
        status: SetupStatus,
        chrome: SetupChrome,
        theme: DesktopTheme,
    ) -> Self {
        Self::for_language(fields, status, chrome, "", LanguageTag::EN, theme)
    }

    /// Entered form fields & storage badge.
    #[must_use]
    pub const fn fields(&self) -> SetupFields<'a> {
        self.fields
    }

    /// Validation/provisioning feedback status.
    #[must_use]
    pub const fn status(&self) -> SetupStatus {
        self.status
    }

    /// Combined form focus & shared Status Pill / Power modal chrome state.
    #[must_use]
    pub const fn chrome(&self) -> SetupChrome {
        SetupChrome::new(self.focus, self.bar.chrome())
    }

    /// Shared top-left Status Pill snapshot (chrome, language, clock).
    #[must_use]
    pub const fn status_bar(&self) -> &InstallerStatusBar {
        &self.bar
    }

    /// Resolved localized card copy for the active status-bar language.
    #[must_use]
    pub fn strings(&self) -> SetupStrings {
        SetupStrings::for_language(self.bar.language().tag())
    }

    /// Resolved localized shared Power modal copy for the active status-bar language.
    #[must_use]
    pub fn power_copy(&self) -> PowerModalCopy {
        InstallerStrings::power_modal_copy_for(self.bar.language().tag())
    }

    /// Active Calm Light / Calm Dark color palette.
    #[must_use]
    pub const fn theme(&self) -> DesktopTheme {
        self.theme
    }
}

/// Semantic command decoded exclusively while the First-Boot Setup screen holds focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SetupCommand {
    /// Append one printable ASCII character to the focused text/password field.
    TypeChar(char),
    /// Delete the last character from the focused field.
    Backspace,
    /// Clear the currently focused field.
    ClearField,
    /// Advance form focus cyclically (`Tab`).
    CycleFocus,
    /// Advance to the next form field or submit when on `ConfirmPassphrase`/`CreateButton`.
    AdvanceOrSubmit,
    /// Explicitly submit the First-Boot Setup form (e.g. clicking `CREATE OWNER & FORMAT`).
    Submit,
    /// Move focus directly to `target` on the card.
    FocusField(SetupFocus),
    /// Toggle active language & keyboard layout (`EN` <-> `DE`).
    CycleLanguage,
    /// Cycle theme (`Light` -> `Dark` -> `HighContrast`) via `Alt+H` or `H` in Status Pill.
    CycleTheme,
    /// Move keyboard focus into the shared top-left Status Pill (`Alt+S`).
    FocusStatusPill,
    /// Return keyboard focus from the Status Pill back to the card (`Alt+A` / `Escape`).
    FocusCard,
    /// Step horizontally between Status Pill actions (`A`/`D` or `Left`/`Right` / `Tab`).
    StepStatusPill(NavDirection),
    /// Activate the highlighted Status Pill action (`Enter` / `Space`).
    ConfirmStatusPill,
    /// Open the shared centered Trusted-Path Power modal (`Alt+P` or clicking `⏻`).
    OpenPowerModal,
    /// Step highlight vertically inside the open Power modal.
    StepPowerModal(VerticalDirection),
    /// Execute the highlighted [`InstallerPowerAction`].
    ConfirmPowerModal,
    /// Dismiss the open Power modal.
    DismissPowerModal,
    /// Execute a specific [`InstallerPowerAction`] directly.
    SelectPowerAction(InstallerPowerAction),
}

/// Pure, zero-heap decoder translating raw [`InputEvent`]s into [`SetupCommand`]s for the
/// First-Boot Setup screen (card + shared top-left Status Pill + shared centered Power modal).
#[derive(Clone, Copy, Debug)]
pub struct SetupInputControls {
    setup_geom: SetupGeometry,
    pill: Option<InstallerPillGeometry>,
    power_modal: PowerModalGeometry,
    bar: InstallerChrome,
}

impl SetupInputControls {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        setup_geom: SetupGeometry,
        pill: Option<InstallerPillGeometry>,
        power_modal: PowerModalGeometry,
        bar: InstallerChrome,
    ) -> Self {
        Self {
            setup_geom,
            pill,
            power_modal,
            bar,
        }
    }

    /// Secondary constructor computing layout geometries directly from `screen`, `pill_layout`,
    /// `bar`, and `ui_scale`.
    #[must_use]
    pub const fn for_screen_scaled(
        screen: Rect,
        pill_layout: InstallerPillLayout,
        bar: InstallerChrome,
        ui_scale: UiScale,
    ) -> Self {
        Self::new(
            SetupGeometry::compute_with_scale(screen, ui_scale),
            InstallerPillGeometry::compute(screen, pill_layout),
            PowerModalGeometry::compute(screen, InstallerPowerAction::ALL.len()),
            bar,
        )
    }

    /// Secondary constructor computing layout geometries at [`UiScale::standard`].
    #[must_use]
    pub const fn for_screen(
        screen: Rect,
        pill_layout: InstallerPillLayout,
        bar: InstallerChrome,
    ) -> Self {
        Self::for_screen_scaled(screen, pill_layout, bar, UiScale::standard())
    }

    /// Decodes `event` under `focus` into a semantic [`SetupCommand`].
    #[must_use]
    pub fn command(&self, focus: SetupFocus, event: InputEvent) -> Option<SetupCommand> {
        if self.bar.is_power_modal() {
            return self.power_modal_command(event);
        }
        match event {
            InputEvent::PointerClick { x, y } => self.pointer_command(x, y),
            InputEvent::Key(stroke) => self.key_command(focus, stroke),
            InputEvent::Gamepad(_) => None,
        }
    }

    fn power_modal_command(&self, event: InputEvent) -> Option<SetupCommand> {
        match event {
            InputEvent::PointerClick { x, y } => match self
                .power_modal
                .option_index_at(x, y)
                .and_then(InstallerPowerAction::from_index)
            {
                Some(action) => Some(SetupCommand::SelectPowerAction(action)),
                None => Some(SetupCommand::DismissPowerModal),
            },
            InputEvent::Key(stroke) => {
                if stroke.is_plain_ascii('w') || stroke.is_plain_code(KeyCode::ArrowUp) {
                    Some(SetupCommand::StepPowerModal(VerticalDirection::Up))
                } else if stroke.is_plain_ascii('s') || stroke.is_plain_code(KeyCode::ArrowDown) {
                    Some(SetupCommand::StepPowerModal(VerticalDirection::Down))
                } else if let Some(dir) = stroke.tab_vertical() {
                    Some(SetupCommand::StepPowerModal(dir))
                } else if stroke.is_plain_code(KeyCode::Enter) {
                    Some(SetupCommand::ConfirmPowerModal)
                } else if stroke.is_plain_code(KeyCode::Escape) {
                    Some(SetupCommand::DismissPowerModal)
                } else {
                    None
                }
            }
            InputEvent::Gamepad(_) => None,
        }
    }

    fn pill_click(&self, x: u32, y: u32) -> Option<SetupCommand> {
        let pill = self.pill?;
        if pill.language_button().is_some_and(|r| r.contains(x, y)) {
            Some(SetupCommand::CycleLanguage)
        } else if pill.power_button().is_some_and(|r| r.contains(x, y)) {
            Some(SetupCommand::OpenPowerModal)
        } else if pill.bounds().contains(x, y) {
            Some(SetupCommand::FocusStatusPill)
        } else {
            None
        }
    }

    fn pointer_command(&self, x: u32, y: u32) -> Option<SetupCommand> {
        if let Some(cmd) = self.pill_click(x, y) {
            return Some(cmd);
        }
        if self.setup_geom.create_button().contains(x, y) {
            Some(SetupCommand::Submit)
        } else if self.setup_geom.name_rect().contains(x, y) {
            Some(SetupCommand::FocusField(SetupFocus::OwnerName))
        } else if self.setup_geom.passphrase_rect().contains(x, y) {
            Some(SetupCommand::FocusField(SetupFocus::Passphrase))
        } else if self.setup_geom.confirm_rect().contains(x, y) {
            Some(SetupCommand::FocusField(SetupFocus::ConfirmPassphrase))
        } else if self.bar.is_status_pill() {
            Some(SetupCommand::FocusCard)
        } else {
            None
        }
    }

    fn focused_pill_key(stroke: KeyStroke) -> Option<SetupCommand> {
        if let Some(action) = super::controls::StatusPillKeyAction::from_stroke(stroke) {
            return Some(match action {
                super::controls::StatusPillKeyAction::Step(dir) => {
                    SetupCommand::StepStatusPill(dir)
                }
                super::controls::StatusPillKeyAction::Confirm => SetupCommand::ConfirmStatusPill,
            });
        }
        if stroke.is_plain_ascii('l') {
            Some(SetupCommand::CycleLanguage)
        } else if stroke.is_plain_ascii('h') {
            Some(SetupCommand::CycleTheme)
        } else if stroke.is_plain_ascii('p') {
            Some(SetupCommand::OpenPowerModal)
        } else if stroke.is_plain_code(KeyCode::Escape) {
            Some(SetupCommand::FocusCard)
        } else {
            None
        }
    }

    fn key_command(&self, focus: SetupFocus, stroke: KeyStroke) -> Option<SetupCommand> {
        if stroke.is_alt_symbol('s') {
            return Some(SetupCommand::FocusStatusPill);
        }
        if stroke.is_alt_symbol('a') {
            return Some(SetupCommand::FocusCard);
        }
        if stroke.is_alt_symbol('p') {
            return Some(SetupCommand::OpenPowerModal);
        }
        if stroke.is_alt_symbol('h') {
            return Some(SetupCommand::CycleTheme);
        }
        if stroke.modifiers().is_alt_shortcut() {
            return None;
        }
        if self.bar.is_status_pill() {
            return Self::focused_pill_key(stroke);
        }
        if stroke.is_plain_code(KeyCode::Tab) {
            return Some(SetupCommand::CycleFocus);
        }
        if focus.is_text_field() {
            if stroke.modifiers().is_plain() {
                if let Some(ch) = stroke.text().filter(|c| !c.is_control()) {
                    return Some(SetupCommand::TypeChar(ch));
                }
            }
            return match stroke.code() {
                KeyCode::Backspace if stroke.modifiers().is_plain() => {
                    Some(SetupCommand::Backspace)
                }
                KeyCode::Enter if stroke.modifiers().is_plain() => {
                    Some(SetupCommand::AdvanceOrSubmit)
                }
                KeyCode::Escape if stroke.modifiers().is_plain() => Some(SetupCommand::ClearField),
                _ => None,
            };
        }
        if stroke.is_plain_code(KeyCode::Enter) {
            return match focus {
                SetupFocus::CreateButton => Some(SetupCommand::Submit),
                _ => None,
            };
        }
        if stroke.is_plain_code(KeyCode::Escape) {
            return Some(SetupCommand::FocusField(SetupFocus::OwnerName));
        }
        None
    }
}
