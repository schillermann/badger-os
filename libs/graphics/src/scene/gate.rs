//! Sign-In / Realm Gate immutable scene model, layout geometry, and composable input controls.
//!
//! Authentication lives in the centered Sign-In card (`USER`, password box, primary `SIGN IN`
//! button), while machine power actions (`RESTART`, `SHUT DOWN`, `CANCEL`) live separately behind
//! a calm top-left `⏻ POWER` corner trigger and popover menu — matching the desktop Status Pill
//! corner for consistent muscle memory without cluttering the login card.

use crate::scene::{
    ClampedListNav, CyclicListNav, InputEvent, KeyCode, VerticalDirection, VerticalStep,
};
use crate::surface::Rect;
use crate::theme::{DesktopTheme, UiScale};

/// Option presented inside the Sign-In corner Power menu popover (separate from login).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GatePowerOption {
    /// Reboot the machine cleanly.
    Restart,
    /// Power off the machine cleanly.
    ShutDown,
    /// Dismiss the Power menu without changing machine state.
    Cancel,
}

impl GatePowerOption {
    /// Canonical vertical order inside the Sign-In Power menu popover.
    pub const ALL: [Self; 3] = [Self::Restart, Self::ShutDown, Self::Cancel];

    /// Human-readable label rendered inside the Power menu popover.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Restart => "RESTART",
            Self::ShutDown => "SHUT DOWN",
            Self::Cancel => "CANCEL",
        }
    }

    /// Returns `true` when confirming this option powers down the machine.
    #[must_use]
    pub const fn is_destructive(self) -> bool {
        matches!(self, Self::ShutDown)
    }

    /// Maps a 0-based vertical list index to its [`GatePowerOption`].
    #[must_use]
    pub const fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::Restart),
            1 => Some(Self::ShutDown),
            2 => Some(Self::Cancel),
            _ => None,
        }
    }
}

/// Immutable state of the Sign-In corner Power menu popover.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GatePowerMenuState {
    /// Power menu is closed; Sign-In card controls are active.
    #[default]
    Closed,
    /// Power menu is open with `selected` highlighting an entry in [`GatePowerOption::ALL`].
    Open {
        /// Highlighted index in `0..GatePowerOption::ALL.len()`.
        selected: usize,
    },
}

impl GatePowerMenuState {
    /// Opens the Power menu with the first option (`Restart`) highlighted.
    #[must_use]
    pub const fn open() -> Self {
        Self::Open { selected: 0 }
    }

    /// Returns `true` while the corner Power menu holds exclusive focus.
    #[must_use]
    pub const fn is_open(self) -> bool {
        matches!(self, Self::Open { .. })
    }

    /// Highlighted [`GatePowerOption`] while open.
    #[must_use]
    pub const fn selected_option(self) -> Option<GatePowerOption> {
        match self {
            Self::Closed => None,
            Self::Open { selected } => GatePowerOption::from_index(selected),
        }
    }

    /// Steps the highlighted option vertically with wrap-around when open.
    #[must_use]
    pub fn step(self, direction: VerticalDirection) -> Self {
        match self {
            Self::Closed => Self::Closed,
            Self::Open { selected } => {
                let nav = CyclicListNav::new(ClampedListNav::new());
                let next = nav
                    .step(selected, direction, GatePowerOption::ALL.len())
                    .unwrap_or(selected);
                Self::Open { selected: next }
            }
        }
    }
}

/// Active keyboard focus target on the Sign-In screen when the Power menu is closed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GateFocus {
    /// Password entry box (default).
    #[default]
    Passphrase,
    /// Primary `SIGN IN` button inside the centered card.
    SignIn,
    /// Top-left `⏻ POWER` corner trigger (separate from the Sign-In card).
    PowerTrigger,
}

impl GateFocus {
    /// Advances focus cyclically: `Passphrase -> SignIn -> PowerTrigger -> Passphrase`.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Passphrase => Self::SignIn,
            Self::SignIn => Self::PowerTrigger,
            Self::PowerTrigger => Self::Passphrase,
        }
    }
}

/// Encapsulated Sign-In chrome state combining keyboard focus and the corner Power menu popover.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct GateChrome {
    focus: GateFocus,
    power_menu: GatePowerMenuState,
}

impl GateChrome {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(focus: GateFocus, power_menu: GatePowerMenuState) -> Self {
        Self { focus, power_menu }
    }

    /// Active keyboard focus target while the Power menu is closed.
    #[must_use]
    pub const fn focus(self) -> GateFocus {
        self.focus
    }

    /// Corner Power menu popover state.
    #[must_use]
    pub const fn power_menu(self) -> GatePowerMenuState {
        self.power_menu
    }

    /// Returns a copy advancing focus cyclically (`Passphrase -> SignIn -> PowerTrigger`) with
    /// the corner Power menu closed.
    #[must_use]
    pub const fn next_focus(self) -> Self {
        Self::new(self.focus.next(), GatePowerMenuState::Closed)
    }

    /// Returns a copy toggling between the Sign-In card (`Passphrase`) and the top-left
    /// `⏻ POWER` corner (`PowerTrigger`) with the Power menu closed.
    #[must_use]
    pub const fn toggle_region(self) -> Self {
        let next = match self.focus {
            GateFocus::PowerTrigger => GateFocus::Passphrase,
            GateFocus::Passphrase | GateFocus::SignIn => GateFocus::PowerTrigger,
        };
        Self::new(next, GatePowerMenuState::Closed)
    }

    /// Returns a copy focusing the password box with the Power menu closed.
    #[must_use]
    pub const fn focus_passphrase(self) -> Self {
        Self::new(GateFocus::Passphrase, GatePowerMenuState::Closed)
    }

    /// Returns a copy focusing the primary interactive control for `auth` (`Passphrase` when a
    /// password is required, or `SignIn` when resuming a passwordless ephemeral session).
    #[must_use]
    pub const fn focus_primary_for(self, auth: GateAuthInput) -> Self {
        let target = match auth {
            GateAuthInput::Passphrase { .. } => GateFocus::Passphrase,
            GateAuthInput::EphemeralResume => GateFocus::SignIn,
        };
        Self::new(target, GatePowerMenuState::Closed)
    }

    /// Returns a copy advancing focus cyclically for `auth`, skipping the nonexistent password
    /// box when [`GateAuthInput::EphemeralResume`] is active.
    #[must_use]
    pub const fn advance_focus_for(self, auth: GateAuthInput) -> Self {
        match auth {
            GateAuthInput::Passphrase { .. } => self.next_focus(),
            GateAuthInput::EphemeralResume => self.toggle_region_for(auth),
        }
    }

    /// Returns a copy toggling between the card's primary control for `auth` and the top-left
    /// `⏻ POWER` corner trigger (`PowerTrigger`).
    #[must_use]
    pub const fn toggle_region_for(self, auth: GateAuthInput) -> Self {
        let next = match self.focus {
            GateFocus::PowerTrigger => match auth {
                GateAuthInput::Passphrase { .. } => GateFocus::Passphrase,
                GateAuthInput::EphemeralResume => GateFocus::SignIn,
            },
            GateFocus::Passphrase | GateFocus::SignIn => GateFocus::PowerTrigger,
        };
        Self::new(next, GatePowerMenuState::Closed)
    }

    /// Returns a copy focusing the corner trigger with the Power menu opened.
    #[must_use]
    pub const fn open_power_menu(self) -> Self {
        Self::new(GateFocus::PowerTrigger, GatePowerMenuState::open())
    }

    /// Returns a copy stepping the open Power menu highlight vertically.
    #[must_use]
    pub fn step_power_menu(self, direction: VerticalDirection) -> Self {
        Self::new(self.focus, self.power_menu.step(direction))
    }

    /// Returns a copy keeping focus while closing the Power menu.
    #[must_use]
    pub const fn close_power_menu(self) -> Self {
        Self::new(self.focus, GatePowerMenuState::Closed)
    }
}

/// Feedback status displayed inside the Sign-In card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RealmGateStatus {
    /// Awaiting password entry.
    #[default]
    Ready,
    /// Previous sign-in attempt was rejected by `SessionAuthority`.
    Rejected,
    /// Authentication is temporarily locked out after repeated failures.
    LockedOut,
}

impl RealmGateStatus {
    /// Human-readable status line rendered inside the Sign-In card.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Ready => "ENTER PASSWORD TO SIGN IN",
            Self::Rejected => "WRONG PASSWORD - TRY AGAIN",
            Self::LockedOut => "LOCKED OUT - TOO MANY ATTEMPTS",
        }
    }

    /// Returns `true` when this status indicates an authentication error or lockout.
    #[must_use]
    pub const fn is_error(self) -> bool {
        matches!(self, Self::Rejected | Self::LockedOut)
    }
}

/// Deterministic, shared layout geometry for the centered Sign-In card and the separate top-left
/// `⏻ POWER` corner pill + popover (strictly 6 cohesive fields) so rendering and pointer
/// hit-testing stay in lockstep across `1×` and native HiDPI [`UiScale`]s.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GateGeometry {
    card: Rect,
    input_rect: Rect,
    signin_button: Rect,
    power_trigger: Rect,
    power_menu: Rect,
    ui_scale: UiScale,
}

impl GateGeometry {
    /// Code-free primary constructor specifying the effective native [`UiScale`].
    #[must_use]
    pub const fn with_ui_scale(
        card: Rect,
        input_rect: Rect,
        signin_button: Rect,
        power_trigger: Rect,
        power_menu: Rect,
        ui_scale: UiScale,
    ) -> Self {
        Self {
            card,
            input_rect,
            signin_button,
            power_trigger,
            power_menu,
            ui_scale,
        }
    }

    /// Secondary constructor defaulting to [`UiScale::standard`].
    #[must_use]
    pub const fn new(
        card: Rect,
        input_rect: Rect,
        signin_button: Rect,
        power_trigger: Rect,
        power_menu: Rect,
    ) -> Self {
        Self::with_ui_scale(
            card,
            input_rect,
            signin_button,
            power_trigger,
            power_menu,
            UiScale::standard(),
        )
    }

    /// Secondary constructor computing centered Sign-In card and top-left Power pill bounds
    /// natively at `ui_scale` above the persistent bottom shortcuts bar.
    #[must_use]
    pub const fn compute_with_scale(screen: Rect, ui_scale: UiScale) -> Self {
        let s = ui_scale.factor();
        let bar_h = match ui_scale.command_bar_rect(screen) {
            Some(bar) => bar.height(),
            None => 0,
        };
        let stage_h = screen.height().saturating_sub(bar_h);
        let pref_w = 360u32.saturating_mul(s);
        let pref_h = 184u32.saturating_mul(s);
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
        let input_rect = Rect::new(
            inner_x,
            card.y().saturating_add(72u32.saturating_mul(s)),
            inner_w,
            28u32.saturating_mul(s),
        );
        let signin_button = Rect::new(
            inner_x,
            card.y().saturating_add(110u32.saturating_mul(s)),
            inner_w,
            30u32.saturating_mul(s),
        );

        // Top-left flush corner trigger matching the desktop Status Pill anchor.
        let trigger_w = 88u32.saturating_mul(s);
        let trigger_h = 28u32.saturating_mul(s);
        let power_trigger = Rect::new(
            screen.x(),
            screen.y().saturating_add(10),
            trigger_w,
            trigger_h,
        );
        let menu_w = 152u32.saturating_mul(s);
        let menu_h = 104u32.saturating_mul(s);
        let power_menu = Rect::new(
            screen.x().saturating_add(8),
            power_trigger.bottom().saturating_add(6),
            menu_w,
            menu_h,
        );

        Self::with_ui_scale(
            card,
            input_rect,
            signin_button,
            power_trigger,
            power_menu,
            ui_scale,
        )
    }

    /// Secondary constructor computing centered Sign-In card and top-left Power pill bounds at
    /// [`UiScale::standard`].
    #[must_use]
    pub const fn compute(screen: Rect) -> Self {
        Self::compute_with_scale(screen, UiScale::standard())
    }

    /// Centered Sign-In card rectangle.
    #[must_use]
    pub const fn card(self) -> Rect {
        self.card
    }

    /// Interactive user selector row inside [`Self::card`] (clickable to switch users when
    /// multiple accounts exist).
    #[must_use]
    pub const fn user_rect(self) -> Rect {
        let s = self.ui_scale.factor();
        let pad_x = 16u32.saturating_mul(s);
        Rect::new(
            self.card.x().saturating_add(pad_x),
            self.card.y().saturating_add(44u32.saturating_mul(s)),
            self.card.width().saturating_sub(pad_x.saturating_mul(2)),
            22u32.saturating_mul(s),
        )
    }

    /// Masked password input box rectangle inside [`Self::card`].
    #[must_use]
    pub const fn input_rect(self) -> Rect {
        self.input_rect
    }

    /// Primary `SIGN IN` button rectangle inside [`Self::card`].
    #[must_use]
    pub const fn signin_button(self) -> Rect {
        self.signin_button
    }

    /// Top-left `⏻ POWER` corner trigger rectangle (separate from the Sign-In card).
    #[must_use]
    pub const fn power_trigger(self) -> Rect {
        self.power_trigger
    }

    /// Corner Power menu popover rectangle below [`Self::power_trigger`].
    #[must_use]
    pub const fn power_menu(self) -> Rect {
        self.power_menu
    }

    /// Active native [`UiScale`] used to compute this geometry.
    #[must_use]
    pub const fn ui_scale(self) -> UiScale {
        self.ui_scale
    }

    /// Deterministic option row rectangle for index `0..GatePowerOption::ALL.len()` inside
    /// [`Self::power_menu`].
    #[must_use]
    pub const fn power_option_rect(self, index: usize) -> Option<Rect> {
        if index >= GatePowerOption::ALL.len() {
            return None;
        }
        let s = self.ui_scale.factor();
        let pad = 8u32.saturating_mul(s);
        let row_h = 26u32.saturating_mul(s);
        let gap = 5u32.saturating_mul(s);
        let w = self.power_menu.width().saturating_sub(pad * 2);
        let y = self
            .power_menu
            .y()
            .saturating_add(pad)
            .saturating_add((index as u32).saturating_mul(row_h + gap));
        Some(Rect::new(
            self.power_menu.x().saturating_add(pad),
            y,
            w,
            row_h,
        ))
    }

    /// Maps a pointer coordinate `(x, y)` inside the open Power menu to its [`GatePowerOption`].
    #[must_use]
    pub const fn power_option_at(self, x: u32, y: u32) -> Option<GatePowerOption> {
        let mut idx = 0usize;
        while idx < GatePowerOption::ALL.len() {
            if let Some(rect) = self.power_option_rect(idx) {
                if rect.contains(x, y) {
                    return GatePowerOption::from_index(idx);
                }
            }
            idx += 1;
        }
        None
    }
}

/// Immutable user header descriptor rendered on the Sign-In screen (supports single- and
/// multi-user account cycling without expanding [`RealmGateScene`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GateUserHeader<'a> {
    label: &'a str,
    index: usize,
    total: usize,
}

impl<'a> GateUserHeader<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(label: &'a str, index: usize, total: usize) -> Self {
        Self {
            label,
            index,
            total,
        }
    }

    /// Single-account descriptor (`index = 0, total = 1`).
    #[must_use]
    pub const fn single(label: &'a str) -> Self {
        Self::new(label, 0, 1)
    }

    /// Display label of the selected user account.
    #[must_use]
    pub const fn label(self) -> &'a str {
        self.label
    }

    /// Zero-based index of the selected user account.
    #[must_use]
    pub const fn index(self) -> usize {
        self.index
    }

    /// Total number of registered user accounts.
    #[must_use]
    pub const fn total(self) -> usize {
        self.total
    }
}

/// Authentication input model rendered inside the Sign-In card (`R14`, `G5`).
///
/// Separates genuine passphrase authentication from an ephemeral passwordless session resume so
/// the UI never renders a fake password box or prints a secret next to the prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GateAuthInput {
    /// Masked passphrase entry carrying only the entered character count (never raw bytes).
    Passphrase {
        /// Number of entered passphrase characters rendered as masked bullets.
        masked_len: usize,
    },
    /// Ephemeral passwordless session (e.g. volatile RAM Live-Demo) resumed in one action.
    EphemeralResume,
}

impl GateAuthInput {
    /// Number of entered password characters (`0` for ephemeral passwordless sessions).
    #[must_use]
    pub const fn masked_len(self) -> usize {
        match self {
            Self::Passphrase { masked_len } => masked_len,
            Self::EphemeralResume => 0,
        }
    }
}

/// Immutable per-frame snapshot of the Sign-In / Realm Gate (strictly 5 cohesive fields).
///
/// Raw password bytes never enter this scene; only [`GateAuthInput`] is exposed for rendering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RealmGateScene<'a> {
    user: GateUserHeader<'a>,
    auth_input: GateAuthInput,
    status: RealmGateStatus,
    chrome: GateChrome,
    theme: DesktopTheme,
}

impl<'a> RealmGateScene<'a> {
    /// Code-free primary constructor accepting all fields.
    #[must_use]
    pub const fn from_parts(
        user_label: &'a str,
        masked_len: usize,
        status: RealmGateStatus,
        chrome: GateChrome,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            user: GateUserHeader::single(user_label),
            auth_input: GateAuthInput::Passphrase { masked_len },
            status,
            chrome,
            theme,
        }
    }

    /// Secondary constructor for an ephemeral passwordless session (e.g. volatile RAM Live-Demo)
    /// resumed with a single primary action instead of a password prompt.
    #[must_use]
    pub const fn ephemeral_resume(
        user_label: &'a str,
        chrome: GateChrome,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            user: GateUserHeader::single(user_label),
            auth_input: GateAuthInput::EphemeralResume,
            status: RealmGateStatus::Ready,
            chrome,
            theme,
        }
    }

    /// Secondary constructor defaulting to password focus and closed corner Power menu.
    #[must_use]
    pub const fn new(
        user_label: &'a str,
        masked_len: usize,
        status: RealmGateStatus,
        theme: DesktopTheme,
    ) -> Self {
        Self::from_parts(
            user_label,
            masked_len,
            status,
            GateChrome::new(GateFocus::Passphrase, GatePowerMenuState::Closed),
            theme,
        )
    }

    /// Returns a copy carrying multi-user position metadata (`index` out of `total`).
    #[must_use]
    pub const fn with_user_position(mut self, index: usize, total: usize) -> Self {
        self.user = GateUserHeader::new(self.user.label(), index, total);
        self
    }

    /// Display label of the target user account (e.g. `"MARIO"`).
    #[must_use]
    pub const fn user_label(&self) -> &'a str {
        self.user.label()
    }

    /// Full user header descriptor (label + multi-user selection index/total).
    #[must_use]
    pub const fn user_header(&self) -> GateUserHeader<'a> {
        self.user
    }

    /// Active authentication input mode (`Passphrase` vs. `EphemeralResume`).
    #[must_use]
    pub const fn auth_input(&self) -> GateAuthInput {
        self.auth_input
    }

    /// Number of entered password characters rendered as masked bullets.
    #[must_use]
    pub const fn masked_len(&self) -> usize {
        self.auth_input.masked_len()
    }

    /// Current authentication feedback status.
    #[must_use]
    pub const fn status(&self) -> RealmGateStatus {
        self.status
    }

    /// Sign-In chrome state (keyboard focus and corner Power menu popover).
    #[must_use]
    pub const fn chrome(&self) -> GateChrome {
        self.chrome
    }

    /// Active Calm Light / Calm Dark color palette.
    #[must_use]
    pub const fn theme(&self) -> DesktopTheme {
        self.theme
    }
}

/// Semantic command decoded exclusively while the Sign-In / Realm Gate holds focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RealmGateCommand {
    /// Append one printable ASCII character to the masked password buffer.
    TypeChar(char),
    /// Delete the last character from the password buffer.
    Backspace,
    /// Submit the buffered password to the injected `SessionAuthority`.
    Submit,
    /// Zeroize and clear the buffered password.
    Clear,
    /// Select the previous registered user account (when multiple accounts exist).
    PrevUser,
    /// Select the next registered user account (when multiple accounts exist).
    NextUser,
    /// Advance keyboard focus across `Passphrase -> SignIn -> PowerTrigger`.
    CycleFocus,
    /// Toggle between the Sign-In card and the top-left `⏻ POWER` corner (`Alt+A` / `Alt+D`).
    ToggleRegion,
    /// Move keyboard focus directly to the password input box.
    FocusPassphrase,
    /// Open the corner Power menu popover (`Restart`, `Shut Down`, `Cancel`).
    OpenPowerMenu,
    /// Move the highlight vertically inside the open corner Power menu.
    StepPowerMenu(VerticalDirection),
    /// Execute the highlighted [`GatePowerOption`] inside the open corner Power menu.
    ConfirmPowerMenu,
    /// Dismiss the open corner Power menu without changing machine state.
    DismissPowerMenu,
    /// Execute a specific [`GatePowerOption`] directly (e.g. pointer click).
    SelectPowerOption(GatePowerOption),
}

/// Minimal 1-method contract decoding raw [`InputEvent`]s while the Sign-In screen is active.
pub trait GateControls {
    /// Translates `event` under `focus` into a [`RealmGateCommand`], rejecting desktop shortcuts.
    fn command(&self, focus: GateFocus, event: InputEvent) -> Option<RealmGateCommand>;
}

/// Terminal [`GateControls`] returning `None` for every event.
#[derive(Clone, Copy, Debug, Default)]
pub struct AbsentGateControls;

impl AbsentGateControls {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl GateControls for AbsentGateControls {
    fn command(&self, _focus: GateFocus, _event: InputEvent) -> Option<RealmGateCommand> {
        None
    }
}

/// [`GateControls`] decorator decoding Sign-In region & focus switching (`Alt+A`/`Alt+D` between
/// Sign-In card and corner `⏻ POWER` trigger, plus `Tab` cycling).
#[derive(Clone, Copy, Debug)]
pub struct GateRegionControls<C> {
    origin: C,
}

impl<C> GateRegionControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self { origin }
    }
}

impl<C: GateControls> GateControls for GateRegionControls<C> {
    fn command(&self, focus: GateFocus, event: InputEvent) -> Option<RealmGateCommand> {
        if let Some(stroke) = event.as_key() {
            if stroke.is_plain_code(KeyCode::Tab) {
                return Some(RealmGateCommand::CycleFocus);
            }
            if stroke.is_alt_symbol('a') || stroke.is_alt_symbol('d') {
                return Some(RealmGateCommand::ToggleRegion);
            }
            if stroke.modifiers().is_alt_shortcut() {
                return None;
            }
        }
        self.origin.command(focus, event)
    }
}

/// [`GateControls`] decorator decoding password input (printable characters, `Backspace`, `Enter`,
/// `Escape`) when [`GateFocus::Passphrase`] is active.
#[derive(Clone, Copy, Debug)]
pub struct GatePassphraseControls<C> {
    origin: C,
}

impl<C> GatePassphraseControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self { origin }
    }
}

impl<C: GateControls> GateControls for GatePassphraseControls<C> {
    fn command(&self, focus: GateFocus, event: InputEvent) -> Option<RealmGateCommand> {
        if focus != GateFocus::Passphrase {
            return self.origin.command(focus, event);
        }
        let Some(stroke) = event.as_key() else {
            return self.origin.command(focus, event);
        };
        if stroke.modifiers().is_plain() {
            if let Some(ch) = stroke.text().filter(|c| c.is_ascii_graphic() || *c == ' ') {
                return Some(RealmGateCommand::TypeChar(ch));
            }
        }
        if stroke.is_plain_code(KeyCode::Backspace) {
            return Some(RealmGateCommand::Backspace);
        }
        if stroke.is_plain_code(KeyCode::Enter) {
            return Some(RealmGateCommand::Submit);
        }
        if stroke.is_plain_code(KeyCode::Escape) {
            return Some(RealmGateCommand::Clear);
        }
        if stroke.is_plain_code(KeyCode::ArrowUp) || stroke.is_plain_code(KeyCode::ArrowLeft) {
            return Some(RealmGateCommand::PrevUser);
        }
        if stroke.is_plain_code(KeyCode::ArrowDown) || stroke.is_plain_code(KeyCode::ArrowRight) {
            return Some(RealmGateCommand::NextUser);
        }
        self.origin.command(focus, event)
    }
}

/// [`GateControls`] decorator decoding button triggers (`SIGN IN` and corner `⏻ POWER`) when
/// [`GateFocus::SignIn`] or [`GateFocus::PowerTrigger`] is active.
#[derive(Clone, Copy, Debug)]
pub struct GateTriggerControls<C> {
    origin: C,
}

impl<C> GateTriggerControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self { origin }
    }
}

impl<C: GateControls> GateControls for GateTriggerControls<C> {
    fn command(&self, focus: GateFocus, event: InputEvent) -> Option<RealmGateCommand> {
        if let Some(stroke) = event.as_key() {
            if stroke.is_plain_code(KeyCode::Enter) {
                return match focus {
                    GateFocus::SignIn => Some(RealmGateCommand::Submit),
                    GateFocus::PowerTrigger => Some(RealmGateCommand::OpenPowerMenu),
                    GateFocus::Passphrase => self.origin.command(focus, event),
                };
            }
            if stroke.is_plain_code(KeyCode::Escape)
                && matches!(focus, GateFocus::SignIn | GateFocus::PowerTrigger)
            {
                return Some(RealmGateCommand::FocusPassphrase);
            }
            if focus == GateFocus::SignIn {
                if stroke.is_plain_code(KeyCode::ArrowUp)
                    || stroke.is_plain_code(KeyCode::ArrowLeft)
                {
                    return Some(RealmGateCommand::PrevUser);
                }
                if stroke.is_plain_code(KeyCode::ArrowDown)
                    || stroke.is_plain_code(KeyCode::ArrowRight)
                {
                    return Some(RealmGateCommand::NextUser);
                }
            }
        }
        self.origin.command(focus, event)
    }
}

/// Facade envelope composing the Sign-In keyboard [`GateControls`] priority chain over a flat
/// `#![no_std]` slice of `&dyn GateControls` (`R15`, zero generic tower):
/// `GateRegionControls` -> `GatePassphraseControls` -> `GateTriggerControls`.
#[derive(Clone, Copy, Debug, Default)]
pub struct GateKeyControls;

impl GateKeyControls {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl GateControls for GateKeyControls {
    fn command(&self, focus: GateFocus, event: InputEvent) -> Option<RealmGateCommand> {
        let absent = AbsentGateControls::new();
        let region = GateRegionControls::new(absent);
        let pass = GatePassphraseControls::new(absent);
        let trigger = GateTriggerControls::new(absent);
        let chain: [&dyn GateControls; 3] = [&region, &pass, &trigger];
        for control in chain {
            if let Some(cmd) = control.command(focus, event) {
                return Some(cmd);
            }
        }
        None
    }
}

/// [`GateControls`] decorator enforcing exclusive focus lock while the corner Power menu popover
/// is open (`W`/`S`/arrows, `Enter`, `Escape`); delegates to `origin` when closed.
#[derive(Clone, Copy, Debug)]
pub struct GatePowerMenuControls<C> {
    origin: C,
    menu: GatePowerMenuState,
}

impl<C> GatePowerMenuControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C, menu: GatePowerMenuState) -> Self {
        Self { origin, menu }
    }
}

impl<C: GateControls> GateControls for GatePowerMenuControls<C> {
    fn command(&self, focus: GateFocus, event: InputEvent) -> Option<RealmGateCommand> {
        if !self.menu.is_open() {
            return self.origin.command(focus, event);
        }
        let stroke = event.as_key()?;
        if stroke.is_plain_ascii('w') || stroke.is_plain_code(KeyCode::ArrowUp) {
            Some(RealmGateCommand::StepPowerMenu(VerticalDirection::Up))
        } else if stroke.is_plain_ascii('s') || stroke.is_plain_code(KeyCode::ArrowDown) {
            Some(RealmGateCommand::StepPowerMenu(VerticalDirection::Down))
        } else if stroke.is_plain_code(KeyCode::Tab) {
            let dir = if stroke.modifiers().shift() {
                VerticalDirection::Up
            } else {
                VerticalDirection::Down
            };
            Some(RealmGateCommand::StepPowerMenu(dir))
        } else if stroke.is_plain_code(KeyCode::Enter) {
            Some(RealmGateCommand::ConfirmPowerMenu)
        } else if stroke.is_plain_code(KeyCode::Escape) {
            Some(RealmGateCommand::DismissPowerMenu)
        } else {
            None
        }
    }
}

/// [`GateControls`] decorator mapping pointer clicks via [`GateGeometry`] onto the password box,
/// primary `SIGN IN` button, top-left `⏻ POWER` trigger, and open Power menu options while
/// delegating all other events to `origin`.
#[derive(Clone, Copy, Debug)]
pub struct GatePointerControls<C> {
    origin: C,
    geometry: GateGeometry,
    menu: GatePowerMenuState,
}

impl<C> GatePointerControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C, geometry: GateGeometry, menu: GatePowerMenuState) -> Self {
        Self {
            origin,
            geometry,
            menu,
        }
    }
}

impl<C: GateControls> GateControls for GatePointerControls<C> {
    fn command(&self, focus: GateFocus, event: InputEvent) -> Option<RealmGateCommand> {
        let InputEvent::PointerClick { x, y } = event else {
            return self.origin.command(focus, event);
        };
        if self.menu.is_open() {
            return match self.geometry.power_option_at(x, y) {
                Some(opt) => Some(RealmGateCommand::SelectPowerOption(opt)),
                None => Some(RealmGateCommand::DismissPowerMenu),
            };
        }
        if self.geometry.signin_button().contains(x, y) {
            Some(RealmGateCommand::Submit)
        } else if self.geometry.input_rect().contains(x, y) {
            Some(RealmGateCommand::FocusPassphrase)
        } else if self.geometry.user_rect().contains(x, y) {
            Some(RealmGateCommand::NextUser)
        } else if self.geometry.power_trigger().contains(x, y) {
            Some(RealmGateCommand::OpenPowerMenu)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gate_controls_stack_routes_signin_corner_power_menu_and_blocks_desktop_shortcuts() {
        let geom = GateGeometry::compute(Rect::new(0, 0, 640, 480));
        let closed = GatePointerControls::new(
            GatePowerMenuControls::new(GateKeyControls::new(), GatePowerMenuState::Closed),
            geom,
            GatePowerMenuState::Closed,
        );

        assert_eq!(
            closed.command(GateFocus::Passphrase, InputEvent::typed('p')),
            Some(RealmGateCommand::TypeChar('p'))
        );
        assert_eq!(
            closed.command(GateFocus::SignIn, InputEvent::plain(KeyCode::Enter)),
            Some(RealmGateCommand::Submit)
        );
        assert_eq!(
            closed.command(GateFocus::PowerTrigger, InputEvent::plain(KeyCode::Enter)),
            Some(RealmGateCommand::OpenPowerMenu)
        );
        // OS-wide Alt+A / Alt+D switches between Sign-In card and top-left POWER pill.
        assert_eq!(
            closed.command(GateFocus::Passphrase, InputEvent::alt('a')),
            Some(RealmGateCommand::ToggleRegion)
        );
        assert_eq!(
            closed.command(GateFocus::PowerTrigger, InputEvent::alt('d')),
            Some(RealmGateCommand::ToggleRegion)
        );
        // Desktop-only shortcuts never leak through.
        assert_eq!(
            closed.command(GateFocus::Passphrase, InputEvent::alt('?')),
            None
        );
        assert_eq!(
            closed.command(GateFocus::Passphrase, InputEvent::ctrl('d')),
            None
        );

        // Pointer click on SIGN IN button submits; click on top-left POWER pill opens menu.
        let signin = geom.signin_button();
        assert_eq!(
            closed.command(
                GateFocus::Passphrase,
                InputEvent::click(signin.x() + 6, signin.y() + 6),
            ),
            Some(RealmGateCommand::Submit)
        );
        let power = geom.power_trigger();
        assert_eq!(
            closed.command(
                GateFocus::Passphrase,
                InputEvent::click(power.x() + 6, power.y() + 6),
            ),
            Some(RealmGateCommand::OpenPowerMenu)
        );

        // While Power menu is open, keyboard & pointer lock to the popover options.
        let open = GatePointerControls::new(
            GatePowerMenuControls::new(GateKeyControls::new(), GatePowerMenuState::open()),
            geom,
            GatePowerMenuState::open(),
        );
        assert_eq!(
            open.command(GateFocus::PowerTrigger, InputEvent::typed('s')),
            Some(RealmGateCommand::StepPowerMenu(VerticalDirection::Down))
        );
        assert_eq!(
            open.command(GateFocus::PowerTrigger, InputEvent::plain(KeyCode::Enter)),
            Some(RealmGateCommand::ConfirmPowerMenu)
        );
        assert_eq!(
            open.command(GateFocus::PowerTrigger, InputEvent::plain(KeyCode::Escape)),
            Some(RealmGateCommand::DismissPowerMenu)
        );
        let shutdown_row = geom.power_option_rect(1).expect("shutdown row");
        assert_eq!(
            open.command(
                GateFocus::PowerTrigger,
                InputEvent::click(shutdown_row.x() + 4, shutdown_row.y() + 4),
            ),
            Some(RealmGateCommand::SelectPowerOption(
                GatePowerOption::ShutDown
            ))
        );
        // Clicking outside dismisses the open Power menu.
        assert_eq!(
            open.command(GateFocus::PowerTrigger, InputEvent::click(600, 400)),
            Some(RealmGateCommand::DismissPowerMenu)
        );
    }
}
