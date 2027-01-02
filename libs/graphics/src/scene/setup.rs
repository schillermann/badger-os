//! First-Boot Device Owner Setup immutable scene model, layout geometry, and input controls.
//!
//! Shown strictly once when persistent `badger-store` Partition 4 is still unformatted / empty.
//! Collects Device Owner Name + Password (+ Confirmation), keeping raw password bytes strictly
//! inside the trusted desktop gate (only masked bullet lengths enter [`FirstBootScene`]).

use crate::scene::{
    GateGeometry, GatePowerMenuState, GatePowerOption, InputEvent, KeyCode, VerticalDirection,
};
use crate::surface::Rect;
use crate::theme::{DesktopTheme, UiScale};

/// Active keyboard focus target on the First-Boot Setup screen when the Power menu is closed.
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
    /// Top-left `⏻ POWER` corner trigger.
    PowerTrigger,
}

impl SetupFocus {
    /// Advances focus cyclically across the First-Boot Setup controls.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::OwnerName => Self::Passphrase,
            Self::Passphrase => Self::ConfirmPassphrase,
            Self::ConfirmPassphrase => Self::CreateButton,
            Self::CreateButton => Self::PowerTrigger,
            Self::PowerTrigger => Self::OwnerName,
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

/// Encapsulated First-Boot Setup chrome state pairing active focus with the corner Power popover.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SetupChrome {
    focus: SetupFocus,
    power_menu: GatePowerMenuState,
}

impl SetupChrome {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(focus: SetupFocus, power_menu: GatePowerMenuState) -> Self {
        Self { focus, power_menu }
    }

    /// Active keyboard focus target.
    #[must_use]
    pub const fn focus(self) -> SetupFocus {
        self.focus
    }

    /// Corner Power menu popover state.
    #[must_use]
    pub const fn power_menu(self) -> GatePowerMenuState {
        self.power_menu
    }

    /// Returns a copy advancing focus cyclically with the Power menu closed.
    #[must_use]
    pub const fn next_focus(self) -> Self {
        Self::new(self.focus.next(), GatePowerMenuState::Closed)
    }

    /// Returns a copy focusing `target` with the Power menu closed.
    #[must_use]
    pub const fn with_focus(self, target: SetupFocus) -> Self {
        Self::new(target, GatePowerMenuState::Closed)
    }

    /// Returns a copy toggling between the Setup card (`OwnerName`) and the top-left `⏻ POWER`
    /// corner (`PowerTrigger`).
    #[must_use]
    pub const fn toggle_region(self) -> Self {
        let next = match self.focus {
            SetupFocus::PowerTrigger => SetupFocus::OwnerName,
            _ => SetupFocus::PowerTrigger,
        };
        Self::new(next, GatePowerMenuState::Closed)
    }

    /// Opens the corner Power menu popover.
    #[must_use]
    pub const fn open_power_menu(self) -> Self {
        Self::new(SetupFocus::PowerTrigger, GatePowerMenuState::open())
    }

    /// Steps the highlighted option vertically inside the open Power menu.
    #[must_use]
    pub fn step_power_menu(self, direction: VerticalDirection) -> Self {
        Self::new(self.focus, self.power_menu.step(direction))
    }

    /// Closes the corner Power menu while preserving focus.
    #[must_use]
    pub const fn close_power_menu(self) -> Self {
        Self::new(self.focus, GatePowerMenuState::Closed)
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
    /// Human-readable uppercase status line rendered inside the First-Boot Setup card.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Ready => "CREATE DEVICE OWNER TO FORMAT STORAGE",
            Self::EmptyName => "ENTER A VALID OWNER NAME",
            Self::EmptyPassphrase => "ENTER A PASSWORD FOR DEVICE OWNER",
            Self::PassphraseMismatch => "PASSWORDS DO NOT MATCH - TRY AGAIN",
            Self::StorageError => "STORAGE FORMAT FAILED - CHECK DISK",
        }
    }

    /// Returns `true` when this status indicates a validation or storage error.
    #[must_use]
    pub const fn is_error(self) -> bool {
        !matches!(self, Self::Ready)
    }
}

/// Deterministic layout geometry for the centered First-Boot Setup card (strictly 5 fields;
/// top-left corner `⏻ POWER` pill reuses [`GateGeometry`]).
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
    /// `ui_scale` above the persistent bottom shortcuts bar.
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
        let card_h = if stage_h > 40 {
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
        let card_y = screen
            .y()
            .saturating_add(stage_h.saturating_sub(card_h) / 2);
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

/// Immutable per-frame snapshot of the First-Boot Setup screen (strictly 4 cohesive fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FirstBootScene<'a> {
    fields: SetupFields<'a>,
    status: SetupStatus,
    chrome: SetupChrome,
    theme: DesktopTheme,
}

impl<'a> FirstBootScene<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        fields: SetupFields<'a>,
        status: SetupStatus,
        chrome: SetupChrome,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            fields,
            status,
            chrome,
            theme,
        }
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

    /// Focus & corner Power popover chrome state.
    #[must_use]
    pub const fn chrome(&self) -> SetupChrome {
        self.chrome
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
    /// Clear the currently focused field (or focus `OwnerName` when on a button).
    ClearField,
    /// Advance focus cyclically (`Tab`).
    CycleFocus,
    /// Advance to the next form field or submit when on `ConfirmPassphrase`/`CreateButton`.
    AdvanceOrSubmit,
    /// Explicitly submit the First-Boot Setup form (e.g. clicking `CREATE OWNER & FORMAT`).
    Submit,
    /// Move focus directly to `target`.
    FocusField(SetupFocus),
    /// Toggle between the Setup card and the top-left `⏻ POWER` trigger (`Alt+A`/`Alt+D`).
    ToggleRegion,
    /// Open the corner Power menu popover.
    OpenPowerMenu,
    /// Move highlight vertically inside the open Power menu.
    StepPowerMenu(VerticalDirection),
    /// Execute the highlighted [`GatePowerOption`].
    ConfirmPowerMenu,
    /// Dismiss the open Power menu.
    DismissPowerMenu,
    /// Execute a specific [`GatePowerOption`] directly.
    SelectPowerOption(GatePowerOption),
}

/// Pure, zero-heap decoder translating raw [`InputEvent`]s into [`SetupCommand`]s for the
/// First-Boot Setup screen (keyboard + pointer + corner Power popover).
#[derive(Clone, Copy, Debug)]
pub struct SetupInputControls {
    setup_geom: SetupGeometry,
    gate_geom: GateGeometry,
    menu: GatePowerMenuState,
}

impl SetupInputControls {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        setup_geom: SetupGeometry,
        gate_geom: GateGeometry,
        menu: GatePowerMenuState,
    ) -> Self {
        Self {
            setup_geom,
            gate_geom,
            menu,
        }
    }

    /// Secondary constructor computing layout geometries directly from `screen` at native
    /// `ui_scale`.
    #[must_use]
    pub const fn for_screen_scaled(
        screen: Rect,
        menu: GatePowerMenuState,
        ui_scale: UiScale,
    ) -> Self {
        Self::new(
            SetupGeometry::compute_with_scale(screen, ui_scale),
            GateGeometry::compute_with_scale(screen, ui_scale),
            menu,
        )
    }

    /// Secondary constructor computing layout geometries directly from `screen` at
    /// [`UiScale::standard`].
    #[must_use]
    pub const fn for_screen(screen: Rect, menu: GatePowerMenuState) -> Self {
        Self::for_screen_scaled(screen, menu, UiScale::standard())
    }

    /// Decodes `event` under `focus` into a semantic [`SetupCommand`].
    #[must_use]
    pub fn command(&self, focus: SetupFocus, event: InputEvent) -> Option<SetupCommand> {
        match event {
            InputEvent::PointerClick { x, y } => self.pointer_command(x, y),
            InputEvent::Key(stroke) => self.key_command(focus, stroke),
            InputEvent::Gamepad(_) => None,
        }
    }

    fn pointer_command(&self, x: u32, y: u32) -> Option<SetupCommand> {
        if self.menu.is_open() {
            return match self.gate_geom.power_option_at(x, y) {
                Some(opt) => Some(SetupCommand::SelectPowerOption(opt)),
                None => Some(SetupCommand::DismissPowerMenu),
            };
        }
        if self.setup_geom.create_button().contains(x, y) {
            Some(SetupCommand::Submit)
        } else if self.setup_geom.name_rect().contains(x, y) {
            Some(SetupCommand::FocusField(SetupFocus::OwnerName))
        } else if self.setup_geom.passphrase_rect().contains(x, y) {
            Some(SetupCommand::FocusField(SetupFocus::Passphrase))
        } else if self.setup_geom.confirm_rect().contains(x, y) {
            Some(SetupCommand::FocusField(SetupFocus::ConfirmPassphrase))
        } else if self.gate_geom.power_trigger().contains(x, y) {
            Some(SetupCommand::OpenPowerMenu)
        } else {
            None
        }
    }

    fn key_command(
        &self,
        focus: SetupFocus,
        stroke: crate::scene::KeyStroke,
    ) -> Option<SetupCommand> {
        if self.menu.is_open() {
            return if stroke.is_plain_ascii('w') || stroke.is_plain_code(KeyCode::ArrowUp) {
                Some(SetupCommand::StepPowerMenu(VerticalDirection::Up))
            } else if stroke.is_plain_ascii('s') || stroke.is_plain_code(KeyCode::ArrowDown) {
                Some(SetupCommand::StepPowerMenu(VerticalDirection::Down))
            } else if stroke.is_plain_code(KeyCode::Tab) {
                let dir = if stroke.modifiers().shift() {
                    VerticalDirection::Up
                } else {
                    VerticalDirection::Down
                };
                Some(SetupCommand::StepPowerMenu(dir))
            } else if stroke.is_plain_code(KeyCode::Enter) {
                Some(SetupCommand::ConfirmPowerMenu)
            } else if stroke.is_plain_code(KeyCode::Escape) {
                Some(SetupCommand::DismissPowerMenu)
            } else {
                None
            };
        }
        if stroke.is_plain_code(KeyCode::Tab) {
            return Some(SetupCommand::CycleFocus);
        }
        if stroke.is_alt_symbol('a') || stroke.is_alt_symbol('d') {
            return Some(SetupCommand::ToggleRegion);
        }
        if stroke.modifiers().is_alt_shortcut() {
            return None;
        }
        if focus.is_text_field() {
            if stroke.modifiers().is_plain() {
                if let Some(ch) = stroke.text().filter(|c| c.is_ascii_graphic() || *c == ' ') {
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
                SetupFocus::PowerTrigger => Some(SetupCommand::OpenPowerMenu),
                _ => None,
            };
        }
        if stroke.is_plain_code(KeyCode::Escape) {
            return Some(SetupCommand::FocusField(SetupFocus::OwnerName));
        }
        None
    }
}
