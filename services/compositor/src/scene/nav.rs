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

    /// Returns the complete [`ShortcutSheet`] for this desktop navigation region.
    #[must_use]
    pub const fn shortcut_sheet(self) -> ShortcutSheet {
        match self {
            Self::Typing | Self::NavApp => ShortcutSheet::new("DESKTOP", &DESKTOP_TYPING_SHEET),
            Self::NavStatus => ShortcutSheet::new("STATUS PILL", &DESKTOP_STATUS_SHEET),
            Self::NavSearch => ShortcutSheet::new("INTENT SEARCH", &DESKTOP_SEARCH_SHEET),
            Self::NavTasks => ShortcutSheet::new("ACTIVE TASKS", &DESKTOP_RAIL_SHEET),
        }
    }
}

/// Immutable `(key, action)` shortcut pair rendered as a keycap badge plus muted label in the
/// bottom command bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KeyHint {
    key: &'static str,
    action: &'static str,
}

impl KeyHint {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(key: &'static str, action: &'static str) -> Self {
        Self { key, action }
    }

    /// Keycap legend (e.g. `"ALT+S"`, `"A/D"`, `"ESC"`).
    #[must_use]
    pub const fn key(self) -> &'static str {
        self.key
    }

    /// Short human-readable action label (e.g. `"STATUS"`, `"PICK"`, `"NAVI"`).
    #[must_use]
    pub const fn action(self) -> &'static str {
        self.action
    }
}

/// One of the 4 top-level desktop regions pinned on the left side of the bottom command bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RegionTab {
    /// Top-left Status Pill (`Alt+S`).
    Status,
    /// Central Intent Search (`Alt+Space`).
    Search,
    /// Active workspace application (`Alt+A`).
    App,
    /// Right-side Active Tasks Rail (`Alt+R`).
    Rail,
}

impl RegionTab {
    /// Canonical left-to-right order of the desktop region tabs.
    pub const ALL: [Self; 4] = [Self::Status, Self::Search, Self::App, Self::Rail];

    /// Resolves which region tab is active under `focus`.
    #[must_use]
    pub const fn for_focus(focus: NavFocus) -> Self {
        match focus {
            NavFocus::NavStatus => Self::Status,
            NavFocus::NavSearch => Self::Search,
            NavFocus::Typing | NavFocus::NavApp => Self::App,
            NavFocus::NavTasks => Self::Rail,
        }
    }

    /// Keycap and label describing this region tab.
    #[must_use]
    pub const fn hint(self) -> KeyHint {
        match self {
            Self::Status => KeyHint::new("ALT+S", "STATUS"),
            Self::Search => KeyHint::new("ALT+SPACE", "SEARCH"),
            Self::App => KeyHint::new("ALT+A", "APP"),
            Self::Rail => KeyHint::new("ALT+R", "RAIL"),
        }
    }
}

/// Visibility and active-tab state of the left-hand region switcher strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RegionStrip {
    /// Region switcher hidden under exclusive Trusted-Path modal focus lock.
    Hidden,
    /// Region switcher visible with the active [`RegionTab`] highlighted.
    Visible(RegionTab),
}

/// Immutable structured content rendered by the bottom command bar for one frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandBarContent<'a> {
    regions: RegionStrip,
    actions: &'a [KeyHint],
}

impl<'a> CommandBarContent<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(regions: RegionStrip, actions: &'a [KeyHint]) -> Self {
        Self { regions, actions }
    }

    /// Secondary constructor for focus-locked Trusted-Path modals (hides region tabs).
    #[must_use]
    pub const fn modal(actions: &'a [KeyHint]) -> Self {
        Self::new(RegionStrip::Hidden, actions)
    }

    /// Left-hand region switcher state.
    #[must_use]
    pub const fn regions(self) -> RegionStrip {
        self.regions
    }

    /// Right-hand contextual shortcut hints for the active region or modal.
    #[must_use]
    pub const fn actions(self) -> &'a [KeyHint] {
        self.actions
    }
}

/// Minimal 1-method contract resolving the structured bottom command-bar content.
pub trait CommandHints {
    /// Returns the region-strip state and contextual [`KeyHint`]s for the bottom bar.
    #[must_use]
    fn content(&self) -> CommandBarContent<'_>;
}

const TYPING_HINTS: [KeyHint; 3] = [
    KeyHint::new("ALT+T", "SPLIT"),
    KeyHint::new("ALT+F", "FULL"),
    KeyHint::new("ALT+Q", "CLOSE"),
];
const STATUS_HINTS: [KeyHint; 5] = [
    KeyHint::new("A/D", "PICK"),
    KeyHint::new("ENTER", "OPEN"),
    KeyHint::new("H", "THEME"),
    KeyHint::new("+", "TEXT"),
    KeyHint::new("P", "POWER"),
];
const SEARCH_HINTS: [KeyHint; 3] = [
    KeyHint::new("W/S", "PICK"),
    KeyHint::new("ENTER", "RUN"),
    KeyHint::new("ESC", "CLOSE"),
];
const APP_NAV_HINTS: [KeyHint; 3] = [
    KeyHint::new("F", "FULL"),
    KeyHint::new("T", "SPLIT"),
    KeyHint::new("Q", "CLOSE"),
];
const RAIL_HINTS: [KeyHint; 3] = [
    KeyHint::new("W/S", "PREVIEW"),
    KeyHint::new("ENTER", "FOCUS"),
    KeyHint::new("Q", "CLOSE"),
];
const POWER_MODAL_HINTS: [KeyHint; 3] = [
    KeyHint::new("W/S", "PICK"),
    KeyHint::new("ENTER", "CONFIRM"),
    KeyHint::new("ESC", "CANCEL"),
];
const SHORTCUT_POPUP_HINTS: [KeyHint; 1] = [KeyHint::new("ESC / ALT+?", "CLOSE")];

const DESKTOP_TYPING_SHEET: [KeyHint; 7] = [
    KeyHint::new("ALT+SPACE", "INTENT SEARCH"),
    KeyHint::new("ALT+S", "STATUS PILL"),
    KeyHint::new("ALT+A", "APP / SPLIT FOCUS"),
    KeyHint::new("ALT+R", "ACTIVE TASKS RAIL"),
    KeyHint::new("ALT+T", "SPLIT VIEW"),
    KeyHint::new("ALT+F", "FULLSCREEN"),
    KeyHint::new("ALT+Q", "CLOSE TASK"),
];
const DESKTOP_STATUS_SHEET: [KeyHint; 6] = [
    KeyHint::new("A / D", "PICK TRIGGER"),
    KeyHint::new("ENTER", "ACTIVATE TRIGGER"),
    KeyHint::new("H", "CYCLE THEME"),
    KeyHint::new("+", "CYCLE TEXT SIZE"),
    KeyHint::new("P", "POWER MENU"),
    KeyHint::new("ESC", "RETURN TO APP"),
];
const DESKTOP_RAIL_SHEET: [KeyHint; 6] = [
    KeyHint::new("W / S", "PREVIEW TASK"),
    KeyHint::new("1 - 9", "JUMP TO TASK"),
    KeyHint::new("ENTER", "FOCUS TASK"),
    KeyHint::new("Q", "CLOSE PICKED TASK"),
    KeyHint::new("TAB", "RETURN TO APP"),
    KeyHint::new("ESC", "CANCEL PREVIEW"),
];
const DESKTOP_SEARCH_SHEET: [KeyHint; 4] = [
    KeyHint::new("TYPE", "FILTER INTENTS"),
    KeyHint::new("W / S", "PICK PROPOSAL"),
    KeyHint::new("ENTER", "EXECUTE INTENT"),
    KeyHint::new("ESC", "CLOSE SEARCH"),
];

/// Immutable shortcut reference sheet shown inside the centered `?` popup for the active mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShortcutSheet {
    title: &'static str,
    entries: &'static [KeyHint],
}

impl ShortcutSheet {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(title: &'static str, entries: &'static [KeyHint]) -> Self {
        Self { title, entries }
    }

    /// Secondary constructor for an empty sheet.
    #[must_use]
    pub const fn empty() -> Self {
        Self::new("", &[])
    }

    /// Mode heading rendered in the popup title bar (e.g. `"TEXT · NAVI"`).
    #[must_use]
    pub const fn title(self) -> &'static str {
        self.title
    }

    /// Complete list of shortcuts available in the active mode.
    #[must_use]
    pub const fn entries(self) -> &'static [KeyHint] {
        self.entries
    }

    /// Returns `true` when the sheet contains no shortcut entries.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.entries.is_empty()
    }
}

/// Immutable visibility state of the centered `?` shortcut reference popup.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShortcutPopupState {
    /// Popup is hidden.
    #[default]
    Closed,
    /// Popup is open and displays `sheet` for the active mode.
    Open(ShortcutSheet),
}

impl ShortcutPopupState {
    /// Secondary constructor opening the popup with `sheet`.
    #[must_use]
    pub const fn open(sheet: ShortcutSheet) -> Self {
        Self::Open(sheet)
    }

    /// Returns `true` while the shortcut popup is visible.
    #[must_use]
    pub const fn is_open(self) -> bool {
        matches!(self, Self::Open(_))
    }

    /// Returns the displayed [`ShortcutSheet`] when open.
    #[must_use]
    pub const fn sheet(self) -> Option<ShortcutSheet> {
        match self {
            Self::Closed => None,
            Self::Open(sheet) => Some(sheet),
        }
    }
}

/// Base [`CommandHints`] projecting the active desktop [`NavFocus`] into its region tab highlight
/// and contextual [`KeyHint`] slice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NavFocusHints {
    focus: NavFocus,
}

impl NavFocusHints {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(focus: NavFocus) -> Self {
        Self { focus }
    }
}

impl CommandHints for NavFocusHints {
    fn content(&self) -> CommandBarContent<'_> {
        let actions: &'static [KeyHint] = match self.focus {
            NavFocus::Typing => &TYPING_HINTS,
            NavFocus::NavStatus => &STATUS_HINTS,
            NavFocus::NavSearch => &SEARCH_HINTS,
            NavFocus::NavApp => &APP_NAV_HINTS,
            NavFocus::NavTasks => &RAIL_HINTS,
        };
        CommandBarContent::new(
            RegionStrip::Visible(RegionTab::for_focus(self.focus)),
            actions,
        )
    }
}

/// [`CommandHints`] decorator surfacing the focused app's live [`KeyHint`]s whenever
/// [`NavFocus::Typing`] is active and `app_hints` is non-empty; preserves `origin`'s region strip
/// and delegates otherwise.
#[derive(Clone, Copy, Debug)]
pub struct AppScopedHints<'a, H> {
    origin: H,
    focus: NavFocus,
    app_hints: &'a [KeyHint],
}

impl<'a, H> AppScopedHints<'a, H> {
    /// Code-free primary constructor decorating `origin`.
    #[must_use]
    pub const fn new(origin: H, focus: NavFocus, app_hints: &'a [KeyHint]) -> Self {
        Self {
            origin,
            focus,
            app_hints,
        }
    }
}

impl<H: CommandHints> CommandHints for AppScopedHints<'_, H> {
    fn content(&self) -> CommandBarContent<'_> {
        let base = self.origin.content();
        if self.focus == NavFocus::Typing && !self.app_hints.is_empty() {
            CommandBarContent::new(base.regions(), self.app_hints)
        } else {
            base
        }
    }
}

/// [`CommandHints`] decorator enforcing progressive disclosure by capping the number of
/// contextual action hints displayed to at most `max_actions`.
#[derive(Clone, Copy, Debug)]
pub struct CappedHints<H> {
    origin: H,
    max_actions: usize,
}

impl<H> CappedHints<H> {
    /// Code-free primary constructor decorating `origin`.
    #[must_use]
    pub const fn new(origin: H, max_actions: usize) -> Self {
        Self {
            origin,
            max_actions,
        }
    }
}

impl<H: CommandHints> CommandHints for CappedHints<H> {
    fn content(&self) -> CommandBarContent<'_> {
        let base = self.origin.content();
        let actions = base.actions();
        let limit = self.max_actions.min(actions.len());
        CommandBarContent::new(base.regions(), &actions[..limit])
    }
}

/// [`CommandHints`] decorator activating the [`RegionTab::Search`] tab and Search action hints
/// whenever the Central Intent Search overlay is [`SearchVisibility::Open`] (including while
/// typing queries in [`NavFocus::Typing`]); delegates to `origin` otherwise.
#[derive(Clone, Copy, Debug)]
pub struct SearchOpenHints<H> {
    origin: H,
    visibility: SearchVisibility,
}

impl<H> SearchOpenHints<H> {
    /// Code-free primary constructor decorating `origin`.
    #[must_use]
    pub const fn new(origin: H, visibility: SearchVisibility) -> Self {
        Self { origin, visibility }
    }
}

impl<H: CommandHints> CommandHints for SearchOpenHints<H> {
    fn content(&self) -> CommandBarContent<'_> {
        match self.visibility {
            SearchVisibility::Open => {
                CommandBarContent::new(RegionStrip::Visible(RegionTab::Search), &SEARCH_HINTS)
            }
            SearchVisibility::Closed => self.origin.content(),
        }
    }
}

/// [`CommandHints`] decorator overriding the bottom bar with the Trusted-Path Power modal hints
/// (hiding the desktop region strip under exclusive focus lock) whenever `power_modal` is open;
/// delegates to `origin` otherwise.
#[derive(Clone, Copy, Debug)]
pub struct PowerModalHints<H> {
    origin: H,
    power_modal: PowerModalState,
}

impl<H> PowerModalHints<H> {
    /// Code-free primary constructor decorating `origin`.
    #[must_use]
    pub const fn new(origin: H, power_modal: PowerModalState) -> Self {
        Self {
            origin,
            power_modal,
        }
    }
}

impl<H: CommandHints> CommandHints for PowerModalHints<H> {
    fn content(&self) -> CommandBarContent<'_> {
        if self.power_modal.is_open() {
            CommandBarContent::modal(&POWER_MODAL_HINTS)
        } else {
            self.origin.content()
        }
    }
}

/// [`CommandHints`] decorator overriding the bottom bar with the `?` shortcut popup dismiss hint
/// whenever `popup` is open; delegates to `origin` otherwise.
#[derive(Clone, Copy, Debug)]
pub struct ShortcutPopupHints<H> {
    origin: H,
    popup: ShortcutPopupState,
}

impl<H> ShortcutPopupHints<H> {
    /// Code-free primary constructor decorating `origin`.
    #[must_use]
    pub const fn new(origin: H, popup: ShortcutPopupState) -> Self {
        Self { origin, popup }
    }
}

impl<H: CommandHints> CommandHints for ShortcutPopupHints<H> {
    fn content(&self) -> CommandBarContent<'_> {
        if self.popup.is_open() {
            CommandBarContent::modal(&SHORTCUT_POPUP_HINTS)
        } else {
            self.origin.content()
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
