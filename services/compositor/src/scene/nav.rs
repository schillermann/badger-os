//! Keyboard navigation focus, horizontal/vertical stepping contracts & decorators, search
//! visibility, and Trusted-Path Power modal state.

use badger_workspace::{RailMode, SplitSlot, WorkspaceLayout};

/// Active keyboard navigation region under Badger OS's unified `CapsLock` + `WASD` model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NavFocus {
    /// Normal typing mode (`CapsLock` off).
    Typing,
    /// Navigation mode focused on the top-left Status Pill (`NAV · Status`).
    NavStatus,
    /// Navigation mode focused on the Central Intent Surface (`NAV · Search`).
    NavSearch,
    /// Navigation mode focused on the active workspace app card (`NAV · App`).
    NavApp,
    /// Navigation mode focused on the right-side Live Task Status Rail (`NAV · Tasks`).
    NavTasks,
}

impl NavFocus {
    /// Returns `true` when `CapsLock` Navigation / Command Mode is active.
    #[must_use]
    pub const fn is_nav_mode(self) -> bool {
        !matches!(self, Self::Typing)
    }

    /// Context-aware command hint line rendered in the bottom bar.
    #[must_use]
    pub const fn hint_text(self) -> &'static str {
        match self {
            Self::Typing => {
                "APP  [ALT+S] STATUS  [ALT+A] APP  [ALT+R] RAIL  [ALT+SPACE] SEARCH  [ALT+TAB] SWITCH"
            }
            Self::NavStatus => {
                "STATUS  [A/D] PICK  [ENTER] OPEN  [H] THEME  [+] TEXT  [P] POWER  |  [ALT+A] APP  [ALT+R] RAIL"
            }
            Self::NavSearch => {
                "SEARCH  [W/S] PICK  [ENTER] RUN  [ESC] CLOSE  |  [ALT+S] STATUS  [ALT+A] APP  [ALT+R] RAIL"
            }
            Self::NavApp => {
                "APP  [F] FULL  [T] SPLIT  [Q] CLOSE  |  [ALT+S] STATUS  [ALT+A] APP  [ALT+R] RAIL"
            }
            Self::NavTasks => {
                "RAIL  [W/S] PREVIEW  [ENTER] FOCUS  [Q] CLOSE  |  [ALT+S] STATUS  [ALT+A] APP"
            }
        }
    }
}

/// Minimal 1-method contract resolving the context-aware bottom command-bar hint text.
pub trait CommandHint {
    /// Returns the single-line command hint shown in the desktop bottom bar.
    #[must_use]
    fn text(&self) -> &str;
}

/// Base [`CommandHint`] projecting the active desktop [`NavFocus`] into its region hint line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NavFocusHint {
    focus: NavFocus,
}

impl NavFocusHint {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(focus: NavFocus) -> Self {
        Self { focus }
    }
}

impl CommandHint for NavFocusHint {
    fn text(&self) -> &str {
        self.focus.hint_text()
    }
}

/// [`CommandHint`] decorator surfacing the focused app's live shortcut hint whenever
/// [`NavFocus::Typing`] is active and the app published a hint; delegates to `origin` otherwise.
#[derive(Clone, Copy, Debug)]
pub struct AppScopedHint<'a, H> {
    origin: H,
    focus: NavFocus,
    app_hint: Option<&'a str>,
}

impl<'a, H> AppScopedHint<'a, H> {
    /// Code-free primary constructor decorating `origin`.
    #[must_use]
    pub const fn new(origin: H, focus: NavFocus, app_hint: Option<&'a str>) -> Self {
        Self {
            origin,
            focus,
            app_hint,
        }
    }
}

impl<H: CommandHint> CommandHint for AppScopedHint<'_, H> {
    fn text(&self) -> &str {
        if self.focus == NavFocus::Typing {
            if let Some(hint) = self.app_hint {
                return hint;
            }
        }
        self.origin.text()
    }
}

/// [`CommandHint`] decorator overriding the bottom bar with the Trusted-Path Power modal hint
/// whenever `power_modal` is open; delegates to `origin` otherwise.
#[derive(Clone, Copy, Debug)]
pub struct PowerModalHint<H> {
    origin: H,
    power_modal: PowerModalState,
}

impl<H> PowerModalHint<H> {
    /// Code-free primary constructor decorating `origin`.
    #[must_use]
    pub const fn new(origin: H, power_modal: PowerModalState) -> Self {
        Self {
            origin,
            power_modal,
        }
    }
}

impl<H: CommandHint> CommandHint for PowerModalHint<H> {
    fn text(&self) -> &str {
        if self.power_modal.is_open() {
            "TRUSTED PATH  [W/S] PICK  [ENTER] CONFIRM  [ESC] CANCEL"
        } else {
            self.origin.text()
        }
    }
}

/// Horizontal navigation direction under `CapsLock` + `Alt+A`/`Alt+D`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NavDirection {
    /// Step left (`Alt+A`).
    Left,
    /// Step right (`Alt+D`).
    Right,
}

/// Immutable navigation cursor combining active desktop region and optional 2-Slot Split pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Navigation {
    focus: NavFocus,
    split_slot: Option<SplitSlot>,
}

impl Navigation {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(focus: NavFocus, split_slot: Option<SplitSlot>) -> Self {
        Self { focus, split_slot }
    }

    /// Active [`NavFocus`] region.
    #[must_use]
    pub const fn focus(self) -> NavFocus {
        self.focus
    }

    /// Active [`SplitSlot`] when in 2-Slot Split mode.
    #[must_use]
    pub const fn split_slot(self) -> Option<SplitSlot> {
        self.split_slot
    }
}

/// Minimal 1-method contract resolving a horizontal navigation step (`Alt+A`/`Alt+D`).
pub trait NavStep {
    /// Computes the next immutable [`Navigation`] from `current` in `direction`.
    #[must_use]
    fn step(&self, current: Navigation, direction: NavDirection) -> Navigation;
}

/// Base horizontal navigation ring cycling `NavStatus ↔ NavSearch ↔ NavApp ↔ NavTasks`.
#[derive(Clone, Copy, Debug, Default)]
pub struct RegionRingNav;

impl RegionRingNav {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl NavStep for RegionRingNav {
    fn step(&self, current: Navigation, direction: NavDirection) -> Navigation {
        let next_focus = match (direction, current.focus()) {
            (NavDirection::Right, NavFocus::NavStatus) => NavFocus::NavSearch,
            (NavDirection::Right, NavFocus::NavSearch) => NavFocus::NavApp,
            (NavDirection::Right, NavFocus::NavApp) => NavFocus::NavTasks,
            (NavDirection::Right, NavFocus::NavTasks | NavFocus::Typing) => NavFocus::NavStatus,
            (NavDirection::Left, NavFocus::NavStatus) => NavFocus::NavTasks,
            (NavDirection::Left, NavFocus::NavSearch) => NavFocus::NavStatus,
            (NavDirection::Left, NavFocus::NavApp) => NavFocus::NavSearch,
            (NavDirection::Left, NavFocus::NavTasks | NavFocus::Typing) => NavFocus::NavApp,
        };
        Navigation::new(next_focus, current.split_slot())
    }
}

/// [`NavStep`] decorator inserting the 2-Slot Split panes (`Left ↔ Right`) into the horizontal
/// `Alt+A`/`Alt+D` navigation ring whenever `layout` is [`WorkspaceLayout::Split`].
#[derive(Clone, Copy, Debug)]
pub struct SplitAwareNav<N> {
    origin: N,
    layout: WorkspaceLayout,
}

impl<N> SplitAwareNav<N> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: N, layout: WorkspaceLayout) -> Self {
        Self { origin, layout }
    }
}

impl<N: NavStep> NavStep for SplitAwareNav<N> {
    fn step(&self, current: Navigation, direction: NavDirection) -> Navigation {
        let Some(active_slot) = self.layout.active_split_slot() else {
            return self.origin.step(current, direction);
        };
        let slot = current.split_slot().unwrap_or(active_slot);
        match (direction, current.focus(), slot) {
            (NavDirection::Right, NavFocus::NavApp, SplitSlot::Left) => {
                Navigation::new(NavFocus::NavApp, Some(SplitSlot::Right))
            }
            (NavDirection::Left, NavFocus::NavApp, SplitSlot::Right) => {
                Navigation::new(NavFocus::NavApp, Some(SplitSlot::Left))
            }
            _ => {
                let next = self.origin.step(current, direction);
                if next.focus() == NavFocus::NavApp && current.focus() != NavFocus::NavApp {
                    let entry_slot = match direction {
                        NavDirection::Right => SplitSlot::Left,
                        NavDirection::Left => SplitSlot::Right,
                    };
                    Navigation::new(NavFocus::NavApp, Some(entry_slot))
                } else {
                    next
                }
            }
        }
    }
}

/// [`NavStep`] decorator skipping [`NavFocus::NavTasks`] whenever `rail_mode` is
/// [`RailMode::Hidden`].
#[derive(Clone, Copy, Debug)]
pub struct RailAwareNav<N> {
    origin: N,
    rail_mode: RailMode,
}

impl<N> RailAwareNav<N> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: N, rail_mode: RailMode) -> Self {
        Self { origin, rail_mode }
    }
}

impl<N: NavStep> NavStep for RailAwareNav<N> {
    fn step(&self, current: Navigation, direction: NavDirection) -> Navigation {
        let next = self.origin.step(current, direction);
        if self.rail_mode == RailMode::Hidden && next.focus() == NavFocus::NavTasks {
            self.origin.step(next, direction)
        } else {
            next
        }
    }
}

/// [`NavStep`] decorator skipping [`NavFocus::NavStatus`] whenever `layout` is
/// [`WorkspaceLayout::Fullscreen`] (where the floating top-left status pill is hidden).
#[derive(Clone, Copy, Debug)]
pub struct FullscreenAwareNav<N> {
    origin: N,
    layout: WorkspaceLayout,
}

impl<N> FullscreenAwareNav<N> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: N, layout: WorkspaceLayout) -> Self {
        Self { origin, layout }
    }
}

impl<N: NavStep> NavStep for FullscreenAwareNav<N> {
    fn step(&self, current: Navigation, direction: NavDirection) -> Navigation {
        let next = self.origin.step(current, direction);
        if matches!(self.layout, WorkspaceLayout::Fullscreen(_))
            && next.focus() == NavFocus::NavStatus
        {
            self.origin.step(next, direction)
        } else {
            next
        }
    }
}

/// Vertical navigation direction under `W`/`S` or `ArrowUp`/`ArrowDown`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VerticalDirection {
    /// Step upward (`W` / `ArrowUp`).
    Up,
    /// Step downward (`S` / `ArrowDown`).
    Down,
}

/// Minimal 1-method contract resolving a vertical selection step within a list of `len` items.
pub trait VerticalStep {
    /// Computes the next 0-based index from `current` in `direction`, or `None` when `len == 0`.
    #[must_use]
    fn step(&self, current: usize, direction: VerticalDirection, len: usize) -> Option<usize>;
}

/// Base [`VerticalStep`] clamping selection within `0..len`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ClampedListNav;

impl ClampedListNav {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl VerticalStep for ClampedListNav {
    fn step(&self, current: usize, direction: VerticalDirection, len: usize) -> Option<usize> {
        if len == 0 {
            return None;
        }
        let clamped = current.min(len - 1);
        Some(match direction {
            VerticalDirection::Up => clamped.saturating_sub(1),
            VerticalDirection::Down => (clamped + 1).min(len - 1),
        })
    }
}

/// [`VerticalStep`] decorator wrapping boundary steps (`0 -> len - 1` on `Up`, `len - 1 -> 0` on
/// `Down`) and delegating interior movement to `origin`.
#[derive(Clone, Copy, Debug)]
pub struct CyclicListNav<V> {
    origin: V,
}

impl<V> CyclicListNav<V> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: V) -> Self {
        Self { origin }
    }
}

impl<V: VerticalStep> VerticalStep for CyclicListNav<V> {
    fn step(&self, current: usize, direction: VerticalDirection, len: usize) -> Option<usize> {
        if len == 0 {
            return None;
        }
        let clamped = current.min(len - 1);
        match (direction, clamped) {
            (VerticalDirection::Up, 0) => Some(len - 1),
            (VerticalDirection::Down, idx) if idx + 1 >= len => Some(0),
            _ => self.origin.step(clamped, direction, len),
        }
    }
}

/// Whether the Central Intent Search surface is currently visible.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SearchVisibility {
    /// Search bar is hidden.
    Closed,
    /// Search bar is open and accepting queries/selection.
    Open,
}

/// Action selectable horizontally via keyboard (`A`/`D` or `ArrowLeft`/`ArrowRight` + `Enter`)
/// inside the Status Pill.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StatusPillAction {
    /// Open or focus the replaceable System Settings app (`⚙`).
    Settings,
    /// Open the centered Trusted-Path Power modal (`⏻`).
    #[default]
    Power,
}

impl StatusPillAction {
    /// Canonical selection order inside the Status Pill.
    pub const ALL: [Self; 2] = [Self::Settings, Self::Power];

    /// Initial action highlighted upon entering [`NavFocus::NavStatus`] (rightmost Power trigger).
    #[must_use]
    pub const fn initial() -> Self {
        Self::Power
    }

    /// Zero-based index of this action inside [`Self::ALL`].
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::Settings => 0,
            Self::Power => 1,
        }
    }

    /// Maps a 0-based index to its [`StatusPillAction`].
    #[must_use]
    pub const fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::Settings),
            1 => Some(Self::Power),
            _ => None,
        }
    }

    /// Steps horizontally to the next [`StatusPillAction`] with wrap-around.
    #[must_use]
    pub fn step(self, direction: NavDirection) -> Self {
        let step_dir = match direction {
            NavDirection::Left => VerticalDirection::Up,
            NavDirection::Right => VerticalDirection::Down,
        };
        let nav = CyclicListNav::new(ClampedListNav::new());
        let next = nav
            .step(self.index(), step_dir, Self::ALL.len())
            .unwrap_or(self.index());
        Self::from_index(next).unwrap_or(self)
    }
}

/// Trusted-Path system session/power action presented inside the centered Power modal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PowerAction {
    /// Terminate the active user session cleanly.
    LogOut,
    /// Reboot the machine cleanly.
    Restart,
    /// Power off the machine cleanly.
    ShutDown,
    /// Dismiss the Trusted-Path modal without mutating power/session state.
    Cancel,
}

impl PowerAction {
    /// Canonical vertical display order inside the centered Trusted-Path Power modal.
    pub const ALL: [Self; 4] = [Self::LogOut, Self::Restart, Self::ShutDown, Self::Cancel];

    /// Human-readable label rendered for this action.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::LogOut => "LOG OUT",
            Self::Restart => "RESTART",
            Self::ShutDown => "SHUT DOWN",
            Self::Cancel => "CANCEL",
        }
    }

    /// Returns `true` when confirming this action powers down the machine.
    #[must_use]
    pub const fn is_destructive(self) -> bool {
        matches!(self, Self::ShutDown)
    }

    /// Maps a 0-based vertical list index to its [`PowerAction`].
    #[must_use]
    pub const fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::LogOut),
            1 => Some(Self::Restart),
            2 => Some(Self::ShutDown),
            3 => Some(Self::Cancel),
            _ => None,
        }
    }
}

/// Immutable state of the centered, focus-locked Trusted-Path Power modal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PowerModalState {
    /// Power modal is closed; normal workspace input routing applies.
    #[default]
    Closed,
    /// Power modal is open with `selected` highlighting an entry in [`PowerAction::ALL`].
    Open {
        /// Highlighted index in `0..PowerAction::ALL.len()`.
        selected: usize,
    },
}

impl PowerModalState {
    /// Opens the Power modal with the first entry (`Log Out`) highlighted.
    #[must_use]
    pub const fn open() -> Self {
        Self::Open { selected: 0 }
    }

    /// Returns `true` while the Trusted-Path Power modal holds exclusive focus.
    #[must_use]
    pub const fn is_open(self) -> bool {
        matches!(self, Self::Open { .. })
    }

    /// Highlighted option index while open.
    #[must_use]
    pub const fn selected(self) -> Option<usize> {
        match self {
            Self::Closed => None,
            Self::Open { selected } => Some(selected),
        }
    }

    /// Highlighted [`PowerAction`] while open.
    #[must_use]
    pub const fn selected_action(self) -> Option<PowerAction> {
        match self {
            Self::Closed => None,
            Self::Open { selected } => PowerAction::from_index(selected),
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
                    .step(selected, direction, PowerAction::ALL.len())
                    .unwrap_or(selected);
                Self::Open { selected: next }
            }
        }
    }
}
