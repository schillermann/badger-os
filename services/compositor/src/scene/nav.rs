//! Keyboard navigation focus, horizontal/vertical stepping contracts & decorators, search
//! visibility, and Trusted-Path Power modal state.

use badger_intent::{ContentTag, MAX_RECORD_TAGS};
use badger_workspace::{RailMode, SplitSlot, WorkspaceLayout};

use super::strings::DesktopStrings;

/// Active keyboard navigation region under Badger OS's unified `Alt+...` + `WASD` model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NavFocus {
    /// Normal typing mode inside the focused app.
    Typing,
    /// Navigation mode focused on the top-left Status Pill (`Alt+S`).
    NavStatus,
    /// Navigation mode focused on the Central Intent Surface (`Alt+Space`).
    NavSearch,
    /// Navigation mode focused on the active workspace app card (`Alt+A`).
    NavApp,
    /// Navigation mode focused on the right-side Live Task Status Rail (`Alt+R`).
    NavTasks,
    /// Navigation mode focused on the active saved card's interactive title/tag header (`Alt+I`).
    NavHeader,
}

impl NavFocus {
    /// Returns `true` when `CapsLock` Navigation / Command Mode is active.
    #[must_use]
    pub const fn is_nav_mode(self) -> bool {
        !matches!(self, Self::Typing)
    }

    /// Returns the complete [`ShortcutSheet`] for this desktop navigation region in `strings`.
    #[must_use]
    pub const fn shortcut_sheet_in(self, strings: DesktopStrings) -> ShortcutSheet {
        strings.shortcut_sheet(self)
    }

    /// Returns the complete [`ShortcutSheet`] for this desktop navigation region (English default).
    #[must_use]
    pub const fn shortcut_sheet(self) -> ShortcutSheet {
        self.shortcut_sheet_in(DesktopStrings::english())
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
            NavFocus::Typing | NavFocus::NavApp | NavFocus::NavHeader => Self::App,
            NavFocus::NavTasks => Self::Rail,
        }
    }

    /// Keycap and label describing this region tab in `strings`.
    #[must_use]
    pub const fn hint_in(self, strings: DesktopStrings) -> KeyHint {
        strings.region_tab(self)
    }

    /// Keycap and label describing this region tab (English default).
    #[must_use]
    pub const fn hint(self) -> KeyHint {
        self.hint_in(DesktopStrings::english())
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
    trailing: Option<KeyHint>,
}

impl<'a> CommandBarContent<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn from_parts(
        regions: RegionStrip,
        actions: &'a [KeyHint],
        trailing: Option<KeyHint>,
    ) -> Self {
        Self {
            regions,
            actions,
            trailing,
        }
    }

    /// Secondary constructor without a trailing shortcut hint.
    #[must_use]
    pub const fn new(regions: RegionStrip, actions: &'a [KeyHint]) -> Self {
        Self::from_parts(regions, actions, None)
    }

    /// Secondary constructor for focus-locked Trusted-Path modals (hides region tabs).
    #[must_use]
    pub const fn modal(actions: &'a [KeyHint]) -> Self {
        Self::from_parts(RegionStrip::Hidden, actions, None)
    }

    /// Returns a copy carrying `trailing` at the end of all contextual shortcut hints.
    #[must_use]
    pub const fn with_trailing(self, trailing: Option<KeyHint>) -> Self {
        Self::from_parts(self.regions, self.actions, trailing)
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

    /// Optional trailing shortcut hint rendered after all contextual [`Self::actions`] (e.g.
    /// `ALT+? ALL` / `ALT+? ALLE`).
    #[must_use]
    pub const fn trailing(self) -> Option<KeyHint> {
        self.trailing
    }
}

/// Minimal 1-method contract resolving the structured bottom command-bar content.
pub trait CommandHints {
    /// Returns the region-strip state and contextual [`KeyHint`]s for the bottom bar.
    #[must_use]
    fn content(&self) -> CommandBarContent<'_>;
}

impl<H: CommandHints + ?Sized> CommandHints for &H {
    fn content(&self) -> CommandBarContent<'_> {
        (**self).content()
    }
}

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

/// Typed domain error surfaced to the user via the trusted compositor [`ErrorModalState`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorNoticeKind {
    /// Persistent disk / log store has no writable space left.
    StorageFull,
    /// Document catalog or version registry reached its capacity ceiling.
    RegistryFull,
    /// Storage device did not finish writing or flushing within its wait budget.
    DiskTimeout,
    /// Storage device reported a hardware I/O error.
    DiskIoError,
    /// Document save failed.
    SaveFailed,
    /// Document rename command failed to persist.
    RenameFailed,
    /// Document tag command failed to persist.
    TagFailed,
    /// Opening a saved document from the catalog failed.
    OpenFailed,
}

/// Immutable visibility state of the centered compositor Error modal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ErrorModalState {
    /// Error modal is hidden.
    #[default]
    Closed,
    /// Error modal is visible and explains `kind` in the active desktop language.
    Open(ErrorNoticeKind),
}

impl ErrorModalState {
    /// Secondary constructor opening the modal for `kind`.
    #[must_use]
    pub const fn open(kind: ErrorNoticeKind) -> Self {
        Self::Open(kind)
    }

    /// Returns `true` while the error modal is visible.
    #[must_use]
    pub const fn is_open(self) -> bool {
        matches!(self, Self::Open(_))
    }

    /// Returns the displayed [`ErrorNoticeKind`] when open.
    #[must_use]
    pub const fn kind(self) -> Option<ErrorNoticeKind> {
        match self {
            Self::Closed => None,
            Self::Open(kind) => Some(kind),
        }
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
/// and localized [`KeyHint`] slice supplied by [`DesktopStrings`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NavFocusHints {
    focus: NavFocus,
    strings: DesktopStrings,
}

impl NavFocusHints {
    /// Code-free primary constructor binding `focus` and `strings`.
    #[must_use]
    pub const fn with_strings(focus: NavFocus, strings: DesktopStrings) -> Self {
        Self { focus, strings }
    }

    /// Secondary constructor using the deterministic English default strings.
    #[must_use]
    pub const fn new(focus: NavFocus) -> Self {
        Self::with_strings(focus, DesktopStrings::english())
    }
}

impl CommandHints for NavFocusHints {
    fn content(&self) -> CommandBarContent<'_> {
        CommandBarContent::new(
            RegionStrip::Visible(RegionTab::for_focus(self.focus)),
            self.strings.nav_hints(self.focus),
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
        CommandBarContent::from_parts(base.regions(), &actions[..limit], base.trailing())
    }
}

/// [`CommandHints`] decorator activating the [`RegionTab::Search`] tab and Search action hints
/// whenever the Central Intent Search overlay is [`SearchVisibility::Open`] (including while
/// typing queries in [`NavFocus::Typing`]); delegates to `origin` otherwise.
#[derive(Clone, Copy, Debug)]
pub struct SearchOpenHints<H> {
    origin: H,
    visibility: SearchVisibility,
    strings: DesktopStrings,
}

impl<H> SearchOpenHints<H> {
    /// Code-free primary constructor decorating `origin` with localized `strings`.
    #[must_use]
    pub const fn with_strings(
        origin: H,
        visibility: SearchVisibility,
        strings: DesktopStrings,
    ) -> Self {
        Self {
            origin,
            visibility,
            strings,
        }
    }

    /// Secondary constructor decorating `origin` with English default strings.
    #[must_use]
    pub const fn new(origin: H, visibility: SearchVisibility) -> Self {
        Self::with_strings(origin, visibility, DesktopStrings::english())
    }
}

impl<H: CommandHints> CommandHints for SearchOpenHints<H> {
    fn content(&self) -> CommandBarContent<'_> {
        match self.visibility {
            SearchVisibility::Open => CommandBarContent::new(
                RegionStrip::Visible(RegionTab::Search),
                self.strings.search_hints(),
            ),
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
    strings: DesktopStrings,
}

impl<H> PowerModalHints<H> {
    /// Code-free primary constructor decorating `origin` with localized `strings`.
    #[must_use]
    pub const fn with_strings(
        origin: H,
        power_modal: PowerModalState,
        strings: DesktopStrings,
    ) -> Self {
        Self {
            origin,
            power_modal,
            strings,
        }
    }

    /// Secondary constructor decorating `origin` with English default strings.
    #[must_use]
    pub const fn new(origin: H, power_modal: PowerModalState) -> Self {
        Self::with_strings(origin, power_modal, DesktopStrings::english())
    }
}

impl<H: CommandHints> CommandHints for PowerModalHints<H> {
    fn content(&self) -> CommandBarContent<'_> {
        if self.power_modal.is_open() {
            CommandBarContent::modal(self.strings.power_modal_hints())
        } else {
            self.origin.content()
        }
    }
}

/// [`CommandHints`] decorator owning the `Alt+?` shortcut reference entry in the bottom bar:
/// - When `popup` is open: overrides the bar with the modal `ESC / ALT+?` dismiss hint.
/// - When `popup` is closed: appends the localized `ALT+? ALL` / `ALT+? ALLE` hint at the very
///   end of all contextual shortcuts whenever the non-modal region strip is visible.
#[derive(Clone, Copy, Debug)]
pub struct ShortcutPopupHints<H> {
    origin: H,
    popup: ShortcutPopupState,
    strings: DesktopStrings,
}

impl<H> ShortcutPopupHints<H> {
    /// Code-free primary constructor decorating `origin` with localized `strings`.
    #[must_use]
    pub const fn with_strings(
        origin: H,
        popup: ShortcutPopupState,
        strings: DesktopStrings,
    ) -> Self {
        Self {
            origin,
            popup,
            strings,
        }
    }

    /// Secondary constructor decorating `origin` with English default strings.
    #[must_use]
    pub const fn new(origin: H, popup: ShortcutPopupState) -> Self {
        Self::with_strings(origin, popup, DesktopStrings::english())
    }
}

impl<H: CommandHints> CommandHints for ShortcutPopupHints<H> {
    fn content(&self) -> CommandBarContent<'_> {
        if self.popup.is_open() {
            CommandBarContent::modal(self.strings.shortcut_popup_hints())
        } else {
            let base = self.origin.content();
            let all_hint = self.strings.all_shortcuts_hint();
            let already_listed = base
                .actions()
                .iter()
                .any(|hint| hint.key() == all_hint.key());
            if matches!(base.regions(), RegionStrip::Visible(_)) && !already_listed {
                base.with_trailing(Some(all_hint))
            } else {
                base
            }
        }
    }
}

/// [`CommandHints`] decorator replacing the bottom bar with modal dismissal hints while the
/// centered [`ErrorModalState`] is open.
#[derive(Clone, Copy, Debug)]
pub struct ErrorModalHints<H> {
    origin: H,
    modal: ErrorModalState,
    strings: DesktopStrings,
}

impl<H> ErrorModalHints<H> {
    /// Code-free primary constructor decorating `origin` with localized `strings`.
    #[must_use]
    pub const fn with_strings(origin: H, modal: ErrorModalState, strings: DesktopStrings) -> Self {
        Self {
            origin,
            modal,
            strings,
        }
    }

    /// Secondary constructor decorating `origin` with English default strings.
    #[must_use]
    pub const fn new(origin: H, modal: ErrorModalState) -> Self {
        Self::with_strings(origin, modal, DesktopStrings::english())
    }
}

impl<H: CommandHints> CommandHints for ErrorModalHints<H> {
    fn content(&self) -> CommandBarContent<'_> {
        if self.modal.is_open() {
            CommandBarContent::modal(self.strings.error_modal_hints())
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
            (NavDirection::Right, NavFocus::NavApp | NavFocus::NavHeader) => NavFocus::NavTasks,
            (NavDirection::Right, NavFocus::NavTasks | NavFocus::Typing) => NavFocus::NavStatus,
            (NavDirection::Left, NavFocus::NavStatus) => NavFocus::NavTasks,
            (NavDirection::Left, NavFocus::NavSearch) => NavFocus::NavStatus,
            (NavDirection::Left, NavFocus::NavApp | NavFocus::NavHeader) => NavFocus::NavSearch,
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

/// Immutable tag-strip state carried by a focused workspace card header (zero `is_saved: bool`
/// flags: unsaved/non-document tasks cannot display tag chips or `+ Tag`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CardTags {
    /// Unsaved or non-document task: header shows title only.
    #[default]
    Transient,
    /// Saved content-addressed object carrying `0..=MAX_RECORD_TAGS` user tags in insertion order.
    Saved {
        tags: [Option<ContentTag>; MAX_RECORD_TAGS],
        len: usize,
    },
}

impl CardTags {
    /// Secondary constructor for a transient (unsaved or non-document) card.
    #[must_use]
    pub const fn transient() -> Self {
        Self::Transient
    }

    /// Secondary constructor for a saved document with `tags` in user insertion order.
    #[must_use]
    pub fn saved<I: IntoIterator<Item = ContentTag>>(tags: I) -> Self {
        let mut slots = [None; MAX_RECORD_TAGS];
        let mut len = 0usize;
        for tag in tags {
            if len >= MAX_RECORD_TAGS {
                break;
            }
            slots[len] = Some(tag);
            len += 1;
        }
        Self::Saved { tags: slots, len }
    }

    /// Returns `true` when this card represents a persisted cataloged object.
    #[must_use]
    pub const fn is_saved(self) -> bool {
        matches!(self, Self::Saved { .. })
    }

    /// Number of user tags attached (`0` for [`Self::Transient`]).
    #[must_use]
    pub const fn len(self) -> usize {
        match self {
            Self::Transient => 0,
            Self::Saved { len, .. } => len,
        }
    }

    /// Returns `true` when zero tags are attached.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.len() == 0
    }

    /// Returns the `index`-th attached tag in insertion order, if any.
    #[must_use]
    pub const fn get(self, index: usize) -> Option<ContentTag> {
        match self {
            Self::Saved { tags, len } if index < len => tags[index],
            _ => None,
        }
    }

    /// Iterates over attached tags in insertion order.
    pub fn iter(&self) -> impl Iterator<Item = ContentTag> + '_ {
        let slice = match self {
            Self::Transient => &[][..],
            Self::Saved { tags, len } => &tags[..*len],
        };
        slice.iter().flatten().copied()
    }
}

/// Interactive element inside a saved document's trusted card header (`Alt+I` → `A/D` → `Enter`
/// or direct pointer/touch click).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum HeaderItem {
    /// Document display title (`[ Einkaufsliste ]`).
    #[default]
    Title,
    /// Existing user tag chip at insertion index `0..tag_count` (`[ #arbeit ]`).
    Tag(usize),
    /// Add-tag trigger (`[ + Tag ]` when 0 tags, `[ + ]` when ≥ 1 tag).
    AddTag,
}

impl HeaderItem {
    /// Initial item highlighted when entering [`NavFocus::NavHeader`].
    #[must_use]
    pub const fn initial() -> Self {
        Self::Title
    }

    /// Total interactive items for a saved header carrying `tag_count` tags (`Title` + tags + `AddTag`).
    #[must_use]
    pub const fn total(tag_count: usize) -> usize {
        tag_count + 2
    }

    /// Zero-based linear index inside `[Title, Tag(0)..Tag(n-1), AddTag]`.
    #[must_use]
    pub const fn index(self, tag_count: usize) -> usize {
        match self {
            Self::Title => 0,
            Self::Tag(i) if i < tag_count => i + 1,
            Self::Tag(_) | Self::AddTag => tag_count + 1,
        }
    }

    /// Maps a 0-based linear index back to [`HeaderItem`].
    #[must_use]
    pub const fn from_index(index: usize, tag_count: usize) -> Self {
        if index == 0 {
            Self::Title
        } else if index <= tag_count {
            Self::Tag(index - 1)
        } else {
            Self::AddTag
        }
    }

    /// Clamps this item cleanly when the underlying tag count shrinks.
    #[must_use]
    pub const fn clamped(self, tag_count: usize) -> Self {
        match self {
            Self::Tag(i) if i >= tag_count => Self::AddTag,
            other => other,
        }
    }

    /// Steps horizontally across `[Title, Tag(0)..Tag(n-1), AddTag]` with wrap-around.
    #[must_use]
    pub fn step(self, direction: NavDirection, tag_count: usize) -> Self {
        let step_dir = match direction {
            NavDirection::Left => VerticalDirection::Up,
            NavDirection::Right => VerticalDirection::Down,
        };
        let total = Self::total(tag_count);
        let nav = CyclicListNav::new(ClampedListNav::new());
        let current = self.index(tag_count);
        let next = nav.step(current, step_dir, total).unwrap_or(current);
        Self::from_index(next, tag_count)
    }
}

/// Action selectable horizontally via keyboard (`A`/`D` or `ArrowLeft`/`ArrowRight` + `Enter`)
/// inside the Status Pill.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StatusPillAction {
    /// Toggle OS language (`EN` ↔ `DE`) directly inside the Status Pill.
    Language,
    /// Open or focus the replaceable System Settings app (`⚙`).
    Settings,
    /// Open the centered Trusted-Path Power modal (`⏻`).
    #[default]
    Power,
}

impl StatusPillAction {
    /// Canonical left-to-right selection order inside the Status Pill.
    pub const ALL: [Self; 3] = [Self::Language, Self::Settings, Self::Power];

    /// Initial action highlighted upon entering [`NavFocus::NavStatus`] (rightmost Power trigger).
    #[must_use]
    pub const fn initial() -> Self {
        Self::Power
    }

    /// Zero-based index of this action inside [`Self::ALL`].
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::Language => 0,
            Self::Settings => 1,
            Self::Power => 2,
        }
    }

    /// Maps a 0-based index to its [`StatusPillAction`].
    #[must_use]
    pub const fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::Language),
            1 => Some(Self::Settings),
            2 => Some(Self::Power),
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

    /// Localized human-readable label rendered for this action using `strings`.
    #[must_use]
    pub const fn label_in(self, strings: DesktopStrings) -> &'static str {
        strings.power_action_label(self)
    }

    /// Human-readable label rendered for this action (English default).
    #[must_use]
    pub const fn label(self) -> &'static str {
        self.label_in(DesktopStrings::english())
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
