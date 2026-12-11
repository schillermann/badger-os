//! Immutable [`DesktopScene`] snapshot, hardware-blind [`InputEvent`] / [`NavFocus`] models,
//! and pure deterministic [`DesktopLayoutMetrics`] geometry for any framebuffer resolution.

use badger_intent::ProposalList;
use badger_workspace::{
    RailMode, SplitSlot, TaskId, Workspace, WorkspaceLayout, MAX_WORKSPACE_TASKS,
};

use crate::surface::Rect;
use crate::theme::DesktopTheme;
use crate::ui::{MediaSurfaceSource, UiFault, UiTree};

/// Active keyboard navigation region under Badger OS's unified `CapsLock` + `WASD` model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NavFocus {
    /// Normal typing mode (`CapsLock` off).
    Typing,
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
            Self::Typing => "[CAPSLOCK] NAV MODE   [SPACE] SEARCH   [ESC] EXIT",
            Self::NavSearch => "NAV SEARCH  [W/S] PICK  [ENTER] RUN  [A/D] REGION  [1-9] TASK",
            Self::NavApp => "NAV APP  [F] FULL  [T] SPLIT  [Q] CLOSE  [R] RAIL  [E] ALERT",
            Self::NavTasks => "NAV TASKS  [W/S] PICK  [ENTER] OPEN  [Q] CLOSE  [A/D] REGION",
        }
    }
}

/// Horizontal navigation direction under `CapsLock` + `A`/`D`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NavDirection {
    /// Step left (`A`).
    Left,
    /// Step right (`D`).
    Right,
}

/// Immutable navigation cursor combining active desktop region and optional 2-Slot Split pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NavState {
    focus: NavFocus,
    split_slot: Option<SplitSlot>,
}

impl NavState {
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

/// Minimal 1-method contract resolving a horizontal navigation step (`A`/`D`).
pub trait NavStep {
    /// Computes the next immutable [`NavState`] from `current` in `direction`.
    #[must_use]
    fn step(&self, current: NavState, direction: NavDirection) -> NavState;
}

/// Base horizontal navigation ring cycling `NavSearch ↔ NavApp ↔ NavTasks`.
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
    fn step(&self, current: NavState, direction: NavDirection) -> NavState {
        let next_focus = match (direction, current.focus()) {
            (NavDirection::Right, NavFocus::NavSearch) => NavFocus::NavApp,
            (NavDirection::Right, NavFocus::NavApp) => NavFocus::NavTasks,
            (NavDirection::Right, NavFocus::NavTasks | NavFocus::Typing) => NavFocus::NavSearch,
            (NavDirection::Left, NavFocus::NavSearch) => NavFocus::NavTasks,
            (NavDirection::Left, NavFocus::NavApp) => NavFocus::NavSearch,
            (NavDirection::Left, NavFocus::NavTasks | NavFocus::Typing) => NavFocus::NavApp,
        };
        NavState::new(next_focus, current.split_slot())
    }
}

/// [`NavStep`] decorator inserting `SplitSlot::Left ↔ SplitSlot::Right` into horizontal
/// navigation whenever `layout` is [`WorkspaceLayout::Split`].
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
    fn step(&self, current: NavState, direction: NavDirection) -> NavState {
        let Some(active_slot) = self.layout.active_split_slot() else {
            return self.origin.step(current, direction);
        };
        let slot = current.split_slot().unwrap_or(active_slot);
        match (direction, current.focus(), slot) {
            (NavDirection::Right, NavFocus::NavApp, SplitSlot::Left) => {
                NavState::new(NavFocus::NavApp, Some(SplitSlot::Right))
            }
            (NavDirection::Left, NavFocus::NavApp, SplitSlot::Right) => {
                NavState::new(NavFocus::NavApp, Some(SplitSlot::Left))
            }
            _ => {
                let next = self.origin.step(current, direction);
                if next.focus() == NavFocus::NavApp && current.focus() != NavFocus::NavApp {
                    let entry_slot = match direction {
                        NavDirection::Right => SplitSlot::Left,
                        NavDirection::Left => SplitSlot::Right,
                    };
                    NavState::new(NavFocus::NavApp, Some(entry_slot))
                } else {
                    NavState::new(next.focus(), Some(slot))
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
    fn step(&self, current: NavState, direction: NavDirection) -> NavState {
        let next = self.origin.step(current, direction);
        if self.rail_mode == RailMode::Hidden && next.focus() == NavFocus::NavTasks {
            self.origin.step(next, direction)
        } else {
            next
        }
    }
}

/// Vertical navigation direction under `CapsLock` + `W`/`S` (or `ArrowUp`/`ArrowDown`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VerticalDirection {
    /// Step upward (`W` / `ArrowUp`).
    Up,
    /// Step downward (`S` / `ArrowDown`).
    Down,
}

/// Minimal 1-method contract resolving a vertical selection step (`W`/`S`) within a list of `len`.
pub trait VerticalStep {
    /// Computes the next highlighted index from `current` in `direction`, or `None` when `len == 0`.
    #[must_use]
    fn step(&self, current: usize, direction: VerticalDirection, len: usize) -> Option<usize>;
}

/// Base [`VerticalStep`] clamping movement within `0..len`.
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
        let next = match direction {
            VerticalDirection::Up => clamped.saturating_sub(1),
            VerticalDirection::Down => (clamped + 1).min(len - 1),
        };
        Some(next)
    }
}

/// [`VerticalStep`] decorator wrapping boundary steps (`0 + Up -> len - 1`, `last + Down -> 0`)
/// while delegating interior and empty-list steps to its wrapped `origin`.
#[derive(Clone, Copy, Debug)]
pub struct WrappingListNav<V> {
    origin: V,
}

impl<V> WrappingListNav<V> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: V) -> Self {
        Self { origin }
    }
}

impl<V: VerticalStep> VerticalStep for WrappingListNav<V> {
    fn step(&self, current: usize, direction: VerticalDirection, len: usize) -> Option<usize> {
        if len == 0 {
            return self.origin.step(current, direction, len);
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

/// Hardware-blind input events consumed by the desktop compositor & shell.
///
/// Identical across host simulation, QEMU `virtio-input`, and USB/PS2/touch hardware.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputEvent {
    /// Printable character typed by the user.
    KeyChar(char),
    /// Uniform `CapsLock` navigation mode toggle.
    CapsLockToggle,
    /// Enter / Confirm.
    Enter,
    /// Escape / Cancel / Exit Fullscreen.
    Escape,
    /// Backspace.
    Backspace,
    /// Tab.
    Tab,
    /// Up arrow.
    ArrowUp,
    /// Down arrow.
    ArrowDown,
    /// Left arrow.
    ArrowLeft,
    /// Right arrow.
    ArrowRight,
    /// Pointer or touch tap at framebuffer coordinates `(x, y)`.
    PointerClick { x: u32, y: u32 },
}

/// Semantic desktop command decoded from a raw [`InputEvent`] under the active [`NavFocus`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopCommand {
    /// Toggle `CapsLock` Navigation / Command Mode.
    ToggleNavMode,
    /// Step horizontally across desktop regions (`A`/`D`).
    StepRegion(NavDirection),
    /// Step vertically inside the Active Tasks rail (`W`/`S` or `ArrowUp`/`ArrowDown`).
    StepTaskRail(VerticalDirection),
    /// Open / focus the currently highlighted task in the Active Tasks rail (`Enter`).
    OpenPickedTask,
    /// Close the currently highlighted task in the Active Tasks rail (`Q` in `NavTasks`).
    ClosePickedTask,
    /// Close the currently focused task in the active app stage (`Q` in `NavApp`).
    CloseFocusedTask,
    /// Step vertically inside Intent Search proposals (`W`/`S` or `ArrowUp`/`ArrowDown`).
    StepProposal(VerticalDirection),
    /// Open the Central Intent Search surface (`Space`).
    OpenSearch,
    /// Append a typed character to the Intent Search query.
    TypeSearchChar(char),
    /// Remove the last character from the Intent Search query (`Backspace`).
    BackspaceSearch,
    /// Confirm / execute the highlighted Intent Search proposal (`Enter`).
    ConfirmSearch,
    /// Dismiss search overlay or exit fullscreen (`Escape`).
    Dismiss,
    /// Toggle Fullscreen mode (`F`).
    ToggleFullscreen,
    /// Toggle 2-Slot Split mode (`T`).
    ToggleSplit,
    /// Cycle the Active Tasks rail mode (`R`).
    CycleRailMode,
    /// Jump to the next task needing attention (`E`).
    JumpAttention,
    /// Jump directly to task slot `0..9` (`1`–`9`).
    JumpTaskIndex(usize),
    /// Jump focus directly to the Active Tasks rail (`Tab`).
    FocusTaskRail,
    /// Return focus from the Active Tasks rail to the active app card (`Tab` in `NavTasks`).
    FocusApp,
}

/// Minimal 1-method contract routing a raw [`InputEvent`] to a semantic [`DesktopCommand`].
pub trait InputRouter {
    /// Decodes `event` under `focus`, returning `Some(DesktopCommand)` when handled.
    #[must_use]
    fn route(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand>;
}

/// Terminal [`InputRouter`] returning `None` for every event.
#[derive(Clone, Copy, Debug, Default)]
pub struct NullInputRouter;

impl NullInputRouter {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl InputRouter for NullInputRouter {
    fn route(&self, _focus: NavFocus, _event: InputEvent) -> Option<DesktopCommand> {
        None
    }
}

/// [`InputRouter`] decorator decoding global navigation & mode-toggle bindings (`CapsLock`,
/// `Escape`, `A`/`D`, `F`, `T`, `R`, `E`, `1`–`9`, and `Space` in Nav Mode).
#[derive(Clone, Copy, Debug)]
pub struct GlobalNavRouter<R> {
    origin: R,
}

impl<R> GlobalNavRouter<R> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: R) -> Self {
        Self { origin }
    }
}

impl<R: InputRouter> InputRouter for GlobalNavRouter<R> {
    fn route(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        match event {
            InputEvent::CapsLockToggle => Some(DesktopCommand::ToggleNavMode),
            InputEvent::Escape => Some(DesktopCommand::Dismiss),
            InputEvent::Tab if focus.is_nav_mode() => Some(DesktopCommand::FocusTaskRail),
            InputEvent::KeyChar(ch) if focus.is_nav_mode() => match ch.to_ascii_lowercase() {
                'a' => Some(DesktopCommand::StepRegion(NavDirection::Left)),
                'd' => Some(DesktopCommand::StepRegion(NavDirection::Right)),
                'f' => Some(DesktopCommand::ToggleFullscreen),
                't' => Some(DesktopCommand::ToggleSplit),
                'r' => Some(DesktopCommand::CycleRailMode),
                'e' => Some(DesktopCommand::JumpAttention),
                '1'..='9' => Some(DesktopCommand::JumpTaskIndex((ch as u8 - b'1') as usize)),
                ' ' => Some(DesktopCommand::OpenSearch),
                _ => self.origin.route(focus, event),
            },
            _ => self.origin.route(focus, event),
        }
    }
}

/// [`InputRouter`] decorator decoding Central Intent Search bindings (`W`/`S`, `ArrowUp`/`ArrowDown`,
/// `Enter`, `Backspace`, typing when open, and `Space` to open from Typing mode).
#[derive(Clone, Copy, Debug)]
pub struct SearchInputRouter<R> {
    origin: R,
    visibility: SearchVisibility,
}

impl<R> SearchInputRouter<R> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: R, visibility: SearchVisibility) -> Self {
        Self { origin, visibility }
    }
}

impl<R: InputRouter> InputRouter for SearchInputRouter<R> {
    fn route(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        match (self.visibility, focus, event) {
            (SearchVisibility::Open, NavFocus::NavSearch, InputEvent::KeyChar('w' | 'W'))
            | (
                SearchVisibility::Open,
                NavFocus::NavSearch | NavFocus::Typing,
                InputEvent::ArrowUp,
            ) => Some(DesktopCommand::StepProposal(VerticalDirection::Up)),
            (SearchVisibility::Open, NavFocus::NavSearch, InputEvent::KeyChar('s' | 'S'))
            | (
                SearchVisibility::Open,
                NavFocus::NavSearch | NavFocus::Typing,
                InputEvent::ArrowDown,
            ) => Some(DesktopCommand::StepProposal(VerticalDirection::Down)),
            (SearchVisibility::Open, NavFocus::NavSearch | NavFocus::Typing, InputEvent::Enter) => {
                Some(DesktopCommand::ConfirmSearch)
            }
            (
                SearchVisibility::Open,
                NavFocus::NavSearch | NavFocus::Typing,
                InputEvent::Backspace,
            ) => Some(DesktopCommand::BackspaceSearch),
            (SearchVisibility::Open, NavFocus::Typing, InputEvent::KeyChar(ch)) => {
                Some(DesktopCommand::TypeSearchChar(ch))
            }
            (SearchVisibility::Closed, NavFocus::Typing, InputEvent::KeyChar(' ')) => {
                Some(DesktopCommand::OpenSearch)
            }
            _ => self.origin.route(focus, event),
        }
    }
}

/// [`InputRouter`] decorator decoding Active Tasks rail bindings (`W`/`S`, `ArrowUp`/`ArrowDown`,
/// `Enter` to open picked task, and `Q` to close picked task) when [`NavFocus::NavTasks`] is active.
#[derive(Clone, Copy, Debug)]
pub struct TaskRailInputRouter<R> {
    origin: R,
}

impl<R> TaskRailInputRouter<R> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: R) -> Self {
        Self { origin }
    }
}

impl<R: InputRouter> InputRouter for TaskRailInputRouter<R> {
    fn route(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        if focus != NavFocus::NavTasks {
            return self.origin.route(focus, event);
        }
        match event {
            InputEvent::KeyChar('w' | 'W') | InputEvent::ArrowUp => {
                Some(DesktopCommand::StepTaskRail(VerticalDirection::Up))
            }
            InputEvent::KeyChar('s' | 'S') | InputEvent::ArrowDown => {
                Some(DesktopCommand::StepTaskRail(VerticalDirection::Down))
            }
            InputEvent::Enter => Some(DesktopCommand::OpenPickedTask),
            InputEvent::KeyChar('q' | 'Q') => Some(DesktopCommand::ClosePickedTask),
            InputEvent::Tab => Some(DesktopCommand::FocusApp),
            _ => self.origin.route(focus, event),
        }
    }
}

/// [`InputRouter`] decorator decoding focused app-stage bindings (`Q` to close the focused task)
/// when [`NavFocus::NavApp`] is active.
#[derive(Clone, Copy, Debug)]
pub struct AppInputRouter<R> {
    origin: R,
}

impl<R> AppInputRouter<R> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: R) -> Self {
        Self { origin }
    }
}

impl<R: InputRouter> InputRouter for AppInputRouter<R> {
    fn route(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        match (focus, event) {
            (NavFocus::NavApp, InputEvent::KeyChar('q' | 'Q')) => {
                Some(DesktopCommand::CloseFocusedTask)
            }
            _ => self.origin.route(focus, event),
        }
    }
}

/// Immutable facade composing the default Badger OS [`InputRouter`] decorator stack:
/// `TaskRailInputRouter -> AppInputRouter -> SearchInputRouter -> GlobalNavRouter -> NullInputRouter`.
#[derive(Clone, Copy, Debug)]
pub struct DesktopInputRouter {
    inner: TaskRailInputRouter<AppInputRouter<SearchInputRouter<GlobalNavRouter<NullInputRouter>>>>,
}

impl DesktopInputRouter {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(visibility: SearchVisibility) -> Self {
        Self {
            inner: TaskRailInputRouter::new(AppInputRouter::new(SearchInputRouter::new(
                GlobalNavRouter::new(NullInputRouter::new()),
                visibility,
            ))),
        }
    }
}

impl InputRouter for DesktopInputRouter {
    fn route(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        self.inner.route(focus, event)
    }
}

/// Immutable telemetry displayed inside the floating top-left frosted status pill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatusPillData<'a> {
    clock: &'a str,
    date: &'a str,
    wifi_connected: bool,
    battery_percent: u8,
}

impl<'a> StatusPillData<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        clock: &'a str,
        date: &'a str,
        wifi_connected: bool,
        battery_percent: u8,
    ) -> Self {
        Self {
            clock,
            date,
            wifi_connected,
            battery_percent,
        }
    }

    /// Formatted clock label (e.g. `"14:32"`).
    #[must_use]
    pub const fn clock(self) -> &'a str {
        self.clock
    }

    /// Formatted date label (e.g. `"TUE 08 DEC"`).
    #[must_use]
    pub const fn date(self) -> &'a str {
        self.date
    }

    /// Whether network connectivity is active.
    #[must_use]
    pub const fn wifi_connected(self) -> bool {
        self.wifi_connected
    }

    /// Battery percentage (`0..=100`).
    #[must_use]
    pub const fn battery_percent(self) -> u8 {
        self.battery_percent
    }
}

/// Immutable per-frame binding of one task's declarative UI (ADR-001) for
/// [`crate::layer::UiTreeLayer`]: either a validated [`UiTree`] or the [`UiFault`] explaining
/// why the trusted compositor refused to render it, plus an optional isolated pixel provider
/// for granted `MediaSurface` regions.
#[derive(Clone, Copy)]
pub struct UiFrame<'a> {
    task: TaskId,
    content: Result<&'a UiTree, UiFault>,
    media: Option<&'a dyn MediaSurfaceSource>,
}

impl<'a> UiFrame<'a> {
    /// Code-free primary constructor (no media pixels attached).
    #[must_use]
    pub const fn new(task: TaskId, content: Result<&'a UiTree, UiFault>) -> Self {
        Self {
            task,
            content,
            media: None,
        }
    }

    /// Secondary constructor binding the outcome of a [`crate::ui::UiTreeSource`] pull.
    #[must_use]
    pub fn from_outcome(task: TaskId, outcome: &'a Result<UiTree, UiFault>) -> Self {
        Self::new(task, outcome.as_ref().map_err(|fault| *fault))
    }

    /// Returns a copy attaching an isolated [`MediaSurfaceSource`].
    #[must_use]
    pub const fn with_media(self, media: &'a dyn MediaSurfaceSource) -> Self {
        Self {
            task: self.task,
            content: self.content,
            media: Some(media),
        }
    }

    /// Task whose card body is replaced by this UI.
    #[must_use]
    pub const fn task(&self) -> TaskId {
        self.task
    }

    /// Validated tree, or the rejection reason.
    pub const fn content(&self) -> Result<&'a UiTree, UiFault> {
        self.content
    }

    /// Isolated pixel provider for granted media regions.
    #[must_use]
    pub const fn media(&self) -> Option<&'a dyn MediaSurfaceSource> {
        self.media
    }
}

/// Default duration (in milliseconds) that a hidden Active Tasks rail gently peeks in when a task
/// newly enters `Error` or `PendingInput`.
pub const DEFAULT_RAIL_PEEK_MS: u64 = 2_800;

/// Immutable, zero-allocation value object representing the temporary peek state of a hidden
/// Active Tasks rail when a task newly enters `Error` or `PendingInput`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RailPeek {
    duration_ms: u64,
    known_attention: [Option<TaskId>; MAX_WORKSPACE_TASKS],
    peek_until_ms: Option<u64>,
}

impl RailPeek {
    /// Code-free primary constructor binding duration, known attention tasks, and peek deadline.
    #[must_use]
    pub const fn new(
        duration_ms: u64,
        known_attention: [Option<TaskId>; MAX_WORKSPACE_TASKS],
        peek_until_ms: Option<u64>,
    ) -> Self {
        Self {
            duration_ms,
            known_attention,
            peek_until_ms,
        }
    }

    /// Secondary constructor capturing the initial attention tasks of `workspace` without peeking.
    #[must_use]
    pub fn seeded(workspace: &Workspace, duration_ms: u64) -> Self {
        let mut known = [None; MAX_WORKSPACE_TASKS];
        let mut idx = 0usize;
        for task in workspace.tasks() {
            if task.status().needs_attention() && idx < MAX_WORKSPACE_TASKS {
                known[idx] = Some(task.id());
                idx += 1;
            }
        }
        Self::new(duration_ms, known, None)
    }

    /// Returns `true` while the hidden Active Tasks rail should be temporarily shown.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.peek_until_ms.is_some()
    }

    /// Computes the next immutable [`RailPeek`] snapshot for `workspace` at monotonic `now_ms`.
    #[must_use]
    pub fn next(&self, workspace: &Workspace, now_ms: u64) -> Self {
        let mut next_attention = [None; MAX_WORKSPACE_TASKS];
        let mut count = 0usize;
        let mut has_new_problem = false;

        for task in workspace.tasks() {
            if !task.status().needs_attention() {
                continue;
            }
            let id = task.id();
            if count < MAX_WORKSPACE_TASKS {
                next_attention[count] = Some(id);
                count += 1;
            }
            if !self.known_attention.contains(&Some(id)) {
                has_new_problem = true;
            }
        }

        let next_until =
            if workspace.rail_mode() != RailMode::Hidden || workspace.is_fullscreen() || count == 0
            {
                None
            } else if has_new_problem {
                Some(now_ms.saturating_add(self.duration_ms))
            } else {
                self.peek_until_ms.filter(|&until| now_ms < until)
            };

        Self::new(self.duration_ms, next_attention, next_until)
    }
}

/// Immutable frame snapshot consumed by [`crate::layer::RenderLayer`] decorators.
#[derive(Clone, Copy)]
pub struct DesktopScene<'a> {
    workspace: &'a Workspace,
    proposals: ProposalList,
    query: &'a str,
    intent_open: bool,
    selected_proposal: usize,
    selected_task: Option<usize>,
    rail_peek: bool,
    nav_focus: NavFocus,
    theme: DesktopTheme,
    status_pill: StatusPillData<'a>,
    ui: Option<UiFrame<'a>>,
}

impl<'a> DesktopScene<'a> {
    /// Code-free primary constructor binding all immutable frame inputs.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub const fn new(
        workspace: &'a Workspace,
        proposals: ProposalList,
        query: &'a str,
        intent_open: bool,
        selected_proposal: usize,
        nav_focus: NavFocus,
        theme: DesktopTheme,
        status_pill: StatusPillData<'a>,
    ) -> Self {
        Self {
            workspace,
            proposals,
            query,
            intent_open,
            selected_proposal,
            selected_task: None,
            rail_peek: false,
            nav_focus,
            theme,
            status_pill,
            ui: None,
        }
    }

    /// Returns a copy binding the highlighted task index in the Active Tasks rail.
    #[must_use]
    pub const fn with_selected_task(self, idx: usize) -> Self {
        Self {
            selected_task: Some(idx),
            ..self
        }
    }

    /// Highlighted task index in the Active Tasks rail, if any.
    #[must_use]
    pub const fn selected_task(&self) -> Option<usize> {
        self.selected_task
    }

    /// Returns a copy binding whether a hidden Active Tasks rail should temporarily peek in.
    #[must_use]
    pub const fn with_rail_peek(self, rail_peek: bool) -> Self {
        Self { rail_peek, ..self }
    }

    /// Whether a hidden Active Tasks rail should temporarily peek into view for this frame.
    #[must_use]
    pub const fn is_rail_peeking(&self) -> bool {
        self.rail_peek
    }

    /// Returns a copy binding a task's declarative [`UiFrame`].
    #[must_use]
    pub const fn with_ui(self, frame: UiFrame<'a>) -> Self {
        Self {
            ui: Some(frame),
            ..self
        }
    }

    /// Declarative UI bound to this frame, if any.
    #[must_use]
    pub const fn ui_frame(&self) -> Option<UiFrame<'a>> {
        self.ui
    }

    /// Borrowed workspace state machine.
    #[must_use]
    pub const fn workspace(&self) -> &'a Workspace {
        self.workspace
    }

    /// Live ranked proposals (open-task switches + probabilistic intents).
    #[must_use]
    pub const fn proposals(&self) -> ProposalList {
        self.proposals
    }

    /// Live query string typed into the Intent Surface.
    #[must_use]
    pub const fn query(&self) -> &'a str {
        self.query
    }

    /// Whether the Central Intent Surface is open.
    #[must_use]
    pub const fn is_intent_open(&self) -> bool {
        self.intent_open
    }

    /// Highlighted proposal index.
    #[must_use]
    pub const fn selected_proposal(&self) -> usize {
        self.selected_proposal
    }

    /// Active `CapsLock` + `WASD` navigation region.
    #[must_use]
    pub const fn nav_focus(&self) -> NavFocus {
        self.nav_focus
    }

    /// Active color palette (`Calm Light` or `Calm Dark`).
    #[must_use]
    pub const fn theme(&self) -> DesktopTheme {
        self.theme
    }

    /// Status pill clock/date/hardware telemetry.
    #[must_use]
    pub const fn status_pill(&self) -> StatusPillData<'a> {
        self.status_pill
    }
}

/// Pure deterministic layout geometry derived from framebuffer dimensions and workspace state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DesktopLayoutMetrics {
    /// Full display bounds.
    pub screen: Rect,
    /// Left/center calm desktop canvas (excluding right status rail).
    pub canvas: Rect,
    /// Floating top-left status pill (`None` in Fullscreen).
    pub status_pill: Option<Rect>,
    /// Right-side Live Task Status Rail (`None` when Hidden or Fullscreen).
    pub rail: Option<Rect>,
    /// Primary workspace card (SingleFocus, Home, or Fullscreen edge-to-edge).
    pub primary_card: Rect,
    /// Secondary split companion card (`Some` only in 2-Slot Split).
    pub split_right_card: Option<Rect>,
    /// In-place Intent Search overlay panel.
    pub intent_panel: Rect,
    /// Bottom context-aware `CapsLock` + `WASD` hint bar (`None` in Fullscreen).
    pub command_bar: Option<Rect>,
}

/// Logical desktop region identified by pointer/touch hit-testing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HitRegion {
    /// Floating top-left status pill.
    StatusPill,
    /// In-place Intent Search overlay panel.
    IntentPanel,
    /// Right-side Live Task Status Rail.
    Rail,
    /// Primary workspace card (`SingleFocus`, `Home`, `Fullscreen`, or left `Split` slot).
    PrimaryCard,
    /// Secondary right-side `Split` card.
    SplitRightCard,
    /// Bottom context-aware `CapsLock` + `WASD` command bar.
    CommandBar,
    /// Open background canvas.
    Canvas,
}

impl DesktopLayoutMetrics {
    /// Maps a pointer/touch coordinate `(x, y)` to the top-most [`HitRegion`].
    #[must_use]
    pub const fn hit_region(&self, x: u32, y: u32, intent_open: bool) -> HitRegion {
        if intent_open && self.intent_panel.contains(x, y) {
            return HitRegion::IntentPanel;
        }
        if let Some(pill) = self.status_pill {
            if pill.contains(x, y) {
                return HitRegion::StatusPill;
            }
        }
        if let Some(bar) = self.command_bar {
            if bar.contains(x, y) {
                return HitRegion::CommandBar;
            }
        }
        if let Some(rail) = self.rail {
            if rail.contains(x, y) {
                return HitRegion::Rail;
            }
        }
        if let Some(right) = self.split_right_card {
            if right.contains(x, y) {
                return HitRegion::SplitRightCard;
            }
        }
        if self.primary_card.contains(x, y) {
            return HitRegion::PrimaryCard;
        }
        HitRegion::Canvas
    }

    /// Computes responsive layout metrics for `(width, height)` and `workspace`.
    #[must_use]
    pub fn compute(width: u32, height: u32, workspace: &Workspace) -> Self {
        let screen = Rect::new(0, 0, width, height);

        if workspace.is_fullscreen() {
            let intent_w = width.saturating_mul(56) / 100;
            let intent_x = width.saturating_sub(intent_w) / 2;
            let intent_panel =
                Rect::new(intent_x, 24, intent_w.max(160).min(width), 144.min(height));
            return Self {
                screen,
                canvas: screen,
                status_pill: None,
                rail: None,
                primary_card: screen,
                split_right_card: None,
                intent_panel,
                command_bar: None,
            };
        }

        let rail_width = match workspace.rail_mode() {
            RailMode::Expanded => (width / 4).clamp(120, 260).min(width / 2),
            RailMode::Compact => (width / 10).clamp(48, 84).min(width / 3),
            RailMode::Hidden => 0,
        };
        let canvas_w = width.saturating_sub(rail_width);
        let canvas = Rect::new(0, 0, canvas_w, height);
        let rail = if rail_width > 0 {
            Some(Rect::new(canvas_w, 0, rail_width, height))
        } else {
            None
        };

        let pill_w = 210u32.min(canvas_w.saturating_sub(24));
        let status_pill = if pill_w >= 80 && height >= 80 {
            Some(Rect::new(16, 12, pill_w, 30))
        } else {
            None
        };

        let cmd_h = if height >= 160 { 24 } else { 0 };
        let command_bar = if cmd_h > 0 {
            Some(Rect::new(0, height.saturating_sub(cmd_h), canvas_w, cmd_h))
        } else {
            None
        };

        let top_pad = 54u32.min(height / 4);
        let bottom_pad = cmd_h.saturating_add(14);
        let side_pad = (canvas_w / 18).clamp(12, 32);
        let content_w = canvas_w.saturating_sub(side_pad.saturating_mul(2));
        let content_h = height.saturating_sub(top_pad.saturating_add(bottom_pad));

        let (primary_card, split_right_card) = match workspace.layout() {
            WorkspaceLayout::Split { .. } => {
                let gap = 12u32;
                let half_w = content_w.saturating_sub(gap) / 2;
                let left = Rect::new(side_pad, top_pad, half_w, content_h);
                let right = Rect::new(
                    side_pad.saturating_add(half_w).saturating_add(gap),
                    top_pad,
                    content_w.saturating_sub(half_w).saturating_sub(gap),
                    content_h,
                );
                (left, Some(right))
            }
            _ => (Rect::new(side_pad, top_pad, content_w, content_h), None),
        };

        let intent_w = content_w.min(460);
        let intent_x = side_pad.saturating_add(content_w.saturating_sub(intent_w) / 2);
        let intent_h = 148u32.min(content_h);
        let intent_panel = Rect::new(intent_x, top_pad, intent_w, intent_h);

        Self {
            screen,
            canvas,
            status_pill,
            rail,
            primary_card,
            split_right_card,
            intent_panel,
            command_bar,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_aware_nav_steps_between_left_and_right_split_panes() {
        let split = WorkspaceLayout::Split {
            left: TaskId::new(1),
            right: TaskId::new(2),
            active: SplitSlot::Left,
        };
        let nav = SplitAwareNav::new(RegionRingNav::new(), split);

        // Full rightward cycle: Search -> Left -> Right -> Tasks -> Search
        let s0 = NavState::new(NavFocus::NavSearch, Some(SplitSlot::Left));
        let s1 = nav.step(s0, NavDirection::Right);
        assert_eq!(s1, NavState::new(NavFocus::NavApp, Some(SplitSlot::Left)));
        let s2 = nav.step(s1, NavDirection::Right);
        assert_eq!(s2, NavState::new(NavFocus::NavApp, Some(SplitSlot::Right)));
        let s3 = nav.step(s2, NavDirection::Right);
        assert_eq!(
            s3,
            NavState::new(NavFocus::NavTasks, Some(SplitSlot::Right))
        );
        let s4 = nav.step(s3, NavDirection::Right);
        assert_eq!(
            s4,
            NavState::new(NavFocus::NavSearch, Some(SplitSlot::Right))
        );

        // Full leftward cycle: Tasks -> Right -> Left -> Search -> Tasks
        let b1 = nav.step(s3, NavDirection::Left);
        assert_eq!(b1, NavState::new(NavFocus::NavApp, Some(SplitSlot::Right)));
        let b2 = nav.step(b1, NavDirection::Left);
        assert_eq!(b2, NavState::new(NavFocus::NavApp, Some(SplitSlot::Left)));
        let b3 = nav.step(b2, NavDirection::Left);
        assert_eq!(
            b3,
            NavState::new(NavFocus::NavSearch, Some(SplitSlot::Left))
        );
        let b4 = nav.step(b3, NavDirection::Left);
        assert_eq!(b4, NavState::new(NavFocus::NavTasks, Some(SplitSlot::Left)));
    }

    #[test]
    fn split_aware_nav_delegates_to_origin_in_single_focus() {
        let single = WorkspaceLayout::SingleFocus(TaskId::new(1));
        let nav = SplitAwareNav::new(RegionRingNav::new(), single);

        let cur = NavState::new(NavFocus::NavApp, None);
        assert_eq!(
            nav.step(cur, NavDirection::Right),
            NavState::new(NavFocus::NavTasks, None)
        );
        assert_eq!(
            nav.step(cur, NavDirection::Left),
            NavState::new(NavFocus::NavSearch, None)
        );
    }

    #[test]
    fn split_aware_nav_delegates_boundary_transitions_to_wrapped_origin() {
        struct FkNavStep(NavFocus);
        impl NavStep for FkNavStep {
            fn step(&self, current: NavState, _direction: NavDirection) -> NavState {
                NavState::new(self.0, current.split_slot())
            }
        }

        let split = WorkspaceLayout::Split {
            left: TaskId::new(1),
            right: TaskId::new(2),
            active: SplitSlot::Right,
        };
        let nav = SplitAwareNav::new(FkNavStep(NavFocus::NavSearch), split);
        let right_app = NavState::new(NavFocus::NavApp, Some(SplitSlot::Right));

        // Stepping right past the right split pane delegates to the wrapped origin.
        assert_eq!(
            nav.step(right_app, NavDirection::Right),
            NavState::new(NavFocus::NavSearch, Some(SplitSlot::Right))
        );
        // Stepping left stays inside the split and switches to Left without asking origin.
        assert_eq!(
            nav.step(right_app, NavDirection::Left),
            NavState::new(NavFocus::NavApp, Some(SplitSlot::Left))
        );
    }

    #[test]
    fn wrapping_list_nav_cycles_boundaries_and_delegates_interior() {
        struct FkVertical(Option<usize>);
        impl VerticalStep for FkVertical {
            fn step(
                &self,
                _current: usize,
                _direction: VerticalDirection,
                _len: usize,
            ) -> Option<usize> {
                self.0
            }
        }

        let nav = WrappingListNav::new(ClampedListNav::new());
        assert_eq!(nav.step(0, VerticalDirection::Down, 3), Some(1));
        assert_eq!(nav.step(1, VerticalDirection::Down, 3), Some(2));
        assert_eq!(nav.step(2, VerticalDirection::Down, 3), Some(0));
        assert_eq!(nav.step(0, VerticalDirection::Up, 3), Some(2));
        assert_eq!(nav.step(2, VerticalDirection::Up, 3), Some(1));
        assert_eq!(nav.step(1, VerticalDirection::Up, 3), Some(0));
        assert_eq!(nav.step(0, VerticalDirection::Down, 0), None);

        // Interior step delegates to wrapped origin.
        let delegated = WrappingListNav::new(FkVertical(Some(99)));
        assert_eq!(delegated.step(1, VerticalDirection::Down, 3), Some(99));
        // Boundary step wraps without calling origin.
        assert_eq!(delegated.step(2, VerticalDirection::Down, 3), Some(0));
        assert_eq!(delegated.step(0, VerticalDirection::Up, 3), Some(2));
    }

    struct FkInputRouter(DesktopCommand);

    impl FkInputRouter {
        const fn new(command: DesktopCommand) -> Self {
            Self(command)
        }
    }

    impl InputRouter for FkInputRouter {
        fn route(&self, _focus: NavFocus, _event: InputEvent) -> Option<DesktopCommand> {
            Some(self.0)
        }
    }

    #[test]
    fn task_rail_input_router_delegates_unhandled_events_to_origin() {
        let router = TaskRailInputRouter::new(FkInputRouter::new(DesktopCommand::JumpAttention));
        // Handled locally in NavTasks without touching origin.
        assert_eq!(
            router.route(NavFocus::NavTasks, InputEvent::KeyChar('w')),
            Some(DesktopCommand::StepTaskRail(VerticalDirection::Up))
        );
        // Non-rail key in NavTasks delegates to origin.
        assert_eq!(
            router.route(NavFocus::NavTasks, InputEvent::KeyChar('e')),
            Some(DesktopCommand::JumpAttention)
        );
        // Any key outside NavTasks delegates to origin.
        assert_eq!(
            router.route(NavFocus::NavApp, InputEvent::KeyChar('w')),
            Some(DesktopCommand::JumpAttention)
        );
    }

    #[test]
    fn desktop_input_router_decodes_task_rail_ws_enter_q_and_delegates_region_keys() {
        let router = DesktopInputRouter::new(SearchVisibility::Closed);

        assert_eq!(
            router.route(NavFocus::NavTasks, InputEvent::KeyChar('w')),
            Some(DesktopCommand::StepTaskRail(VerticalDirection::Up))
        );
        assert_eq!(
            router.route(NavFocus::NavTasks, InputEvent::KeyChar('S')),
            Some(DesktopCommand::StepTaskRail(VerticalDirection::Down))
        );
        assert_eq!(
            router.route(NavFocus::NavTasks, InputEvent::ArrowUp),
            Some(DesktopCommand::StepTaskRail(VerticalDirection::Up))
        );
        assert_eq!(
            router.route(NavFocus::NavTasks, InputEvent::ArrowDown),
            Some(DesktopCommand::StepTaskRail(VerticalDirection::Down))
        );
        assert_eq!(
            router.route(NavFocus::NavTasks, InputEvent::Enter),
            Some(DesktopCommand::OpenPickedTask)
        );
        assert_eq!(
            router.route(NavFocus::NavTasks, InputEvent::KeyChar('q')),
            Some(DesktopCommand::ClosePickedTask)
        );
        // Region stepping & global commands still delegate through to GlobalNavRouter.
        assert_eq!(
            router.route(NavFocus::NavTasks, InputEvent::KeyChar('a')),
            Some(DesktopCommand::StepRegion(NavDirection::Left))
        );
        assert_eq!(
            router.route(NavFocus::NavTasks, InputEvent::KeyChar('d')),
            Some(DesktopCommand::StepRegion(NavDirection::Right))
        );
        assert_eq!(
            router.route(NavFocus::NavTasks, InputEvent::CapsLockToggle),
            Some(DesktopCommand::ToggleNavMode)
        );
        // In NavApp, 'w'/'s' are NOT hijacked by TaskRailInputRouter.
        assert_eq!(
            router.route(NavFocus::NavApp, InputEvent::KeyChar('w')),
            None
        );
    }

    #[test]
    fn desktop_input_router_decodes_search_ws_and_typing() {
        let open_router = DesktopInputRouter::new(SearchVisibility::Open);
        assert_eq!(
            open_router.route(NavFocus::NavSearch, InputEvent::KeyChar('s')),
            Some(DesktopCommand::StepProposal(VerticalDirection::Down))
        );
        assert_eq!(
            open_router.route(NavFocus::NavSearch, InputEvent::KeyChar('w')),
            Some(DesktopCommand::StepProposal(VerticalDirection::Up))
        );
        assert_eq!(
            open_router.route(NavFocus::Typing, InputEvent::KeyChar('w')),
            Some(DesktopCommand::TypeSearchChar('w'))
        );
        assert_eq!(
            open_router.route(NavFocus::Typing, InputEvent::CapsLockToggle),
            Some(DesktopCommand::ToggleNavMode)
        );

        let closed_router = DesktopInputRouter::new(SearchVisibility::Closed);
        assert_eq!(
            closed_router.route(NavFocus::Typing, InputEvent::KeyChar(' ')),
            Some(DesktopCommand::OpenSearch)
        );
        assert_eq!(
            closed_router.route(NavFocus::Typing, InputEvent::KeyChar('w')),
            None
        );
    }

    #[test]
    fn rail_aware_nav_skips_hidden_task_rail_and_preserves_split_slots() {
        let split = WorkspaceLayout::Split {
            left: TaskId::new(1),
            right: TaskId::new(2),
            active: SplitSlot::Right,
        };
        let hidden = RailAwareNav::new(
            SplitAwareNav::new(RegionRingNav::new(), split),
            RailMode::Hidden,
        );
        let right_app = NavState::new(NavFocus::NavApp, Some(SplitSlot::Right));
        // Right from SplitSlot::Right skips Hidden NavTasks and lands directly on NavSearch.
        let search = hidden.step(right_app, NavDirection::Right);
        assert_eq!(
            search,
            NavState::new(NavFocus::NavSearch, Some(SplitSlot::Right))
        );
        // Left from NavSearch skips Hidden NavTasks and enters SplitSlot::Right.
        assert_eq!(
            hidden.step(search, NavDirection::Left),
            NavState::new(NavFocus::NavApp, Some(SplitSlot::Right))
        );

        let expanded = RailAwareNav::new(
            SplitAwareNav::new(RegionRingNav::new(), split),
            RailMode::Expanded,
        );
        assert_eq!(
            expanded.step(right_app, NavDirection::Right),
            NavState::new(NavFocus::NavTasks, Some(SplitSlot::Right))
        );

        // Verify decorator delegates directly to its wrapped origin.
        struct FkNav;
        impl NavStep for FkNav {
            fn step(&self, current: NavState, _direction: NavDirection) -> NavState {
                match current.focus() {
                    NavFocus::NavTasks => NavState::new(NavFocus::NavSearch, current.split_slot()),
                    _ => NavState::new(NavFocus::NavTasks, current.split_slot()),
                }
            }
        }
        let delegated_hidden = RailAwareNav::new(FkNav, RailMode::Hidden);
        assert_eq!(
            delegated_hidden.step(NavState::new(NavFocus::NavApp, None), NavDirection::Right),
            NavState::new(NavFocus::NavSearch, None)
        );
        let delegated_compact = RailAwareNav::new(FkNav, RailMode::Compact);
        assert_eq!(
            delegated_compact.step(NavState::new(NavFocus::NavApp, None), NavDirection::Right),
            NavState::new(NavFocus::NavTasks, None)
        );
    }

    #[test]
    fn app_input_router_decodes_q_in_nav_app_and_delegates_others_to_origin() {
        let router = AppInputRouter::new(FkInputRouter::new(DesktopCommand::JumpAttention));
        // Handled locally in NavApp without touching origin.
        assert_eq!(
            router.route(NavFocus::NavApp, InputEvent::KeyChar('q')),
            Some(DesktopCommand::CloseFocusedTask)
        );
        assert_eq!(
            router.route(NavFocus::NavApp, InputEvent::KeyChar('Q')),
            Some(DesktopCommand::CloseFocusedTask)
        );
        // Unhandled key in NavApp delegates to origin.
        assert_eq!(
            router.route(NavFocus::NavApp, InputEvent::KeyChar('e')),
            Some(DesktopCommand::JumpAttention)
        );
        // Q outside NavApp delegates to origin.
        assert_eq!(
            router.route(NavFocus::NavTasks, InputEvent::KeyChar('q')),
            Some(DesktopCommand::JumpAttention)
        );
        assert_eq!(
            router.route(NavFocus::NavSearch, InputEvent::KeyChar('q')),
            Some(DesktopCommand::JumpAttention)
        );
        assert_eq!(
            router.route(NavFocus::Typing, InputEvent::KeyChar('q')),
            Some(DesktopCommand::JumpAttention)
        );
    }

    #[test]
    fn desktop_input_router_decodes_q_by_active_nav_focus() {
        let closed = DesktopInputRouter::new(SearchVisibility::Closed);
        assert_eq!(
            closed.route(NavFocus::NavApp, InputEvent::KeyChar('q')),
            Some(DesktopCommand::CloseFocusedTask)
        );
        assert_eq!(
            closed.route(NavFocus::NavApp, InputEvent::KeyChar('Q')),
            Some(DesktopCommand::CloseFocusedTask)
        );
        assert_eq!(
            closed.route(NavFocus::NavTasks, InputEvent::KeyChar('q')),
            Some(DesktopCommand::ClosePickedTask)
        );
        assert_eq!(
            closed.route(NavFocus::NavSearch, InputEvent::KeyChar('q')),
            None
        );
        assert_eq!(
            closed.route(NavFocus::Typing, InputEvent::KeyChar('q')),
            None
        );

        let open = DesktopInputRouter::new(SearchVisibility::Open);
        assert_eq!(
            open.route(NavFocus::Typing, InputEvent::KeyChar('q')),
            Some(DesktopCommand::TypeSearchChar('q'))
        );
        assert_eq!(
            open.route(NavFocus::NavApp, InputEvent::KeyChar('q')),
            Some(DesktopCommand::CloseFocusedTask)
        );
    }

    #[test]
    fn desktop_input_router_toggles_task_rail_with_tab() {
        let router = DesktopInputRouter::new(SearchVisibility::Closed);
        assert_eq!(
            router.route(NavFocus::NavApp, InputEvent::Tab),
            Some(DesktopCommand::FocusTaskRail)
        );
        assert_eq!(
            router.route(NavFocus::NavSearch, InputEvent::Tab),
            Some(DesktopCommand::FocusTaskRail)
        );
        assert_eq!(
            router.route(NavFocus::NavTasks, InputEvent::Tab),
            Some(DesktopCommand::FocusApp)
        );
        assert_eq!(router.route(NavFocus::Typing, InputEvent::Tab), None);
    }

    #[test]
    fn rail_peek_peeks_hidden_rail_on_new_problem_and_retracts_after_timeout() {
        use badger_abi::TaskStatus;
        use badger_workspace::TaskKind;

        let mut ws = Workspace::new();
        ws.open_task(TaskKind::Note, "Notes", "Idle", TaskStatus::Idle, true)
            .unwrap();
        ws.set_rail_mode(RailMode::Hidden);

        let peek = RailPeek::seeded(&ws, 2_800);
        assert!(!peek.is_active());

        // New error task while rail is hidden starts a temporary peek.
        let err_id = ws
            .open_task(
                TaskKind::BackgroundJob,
                "Backup",
                "Disk full",
                TaskStatus::Error,
                false,
            )
            .unwrap();
        let peek = peek.next(&ws, 1_000);
        assert!(peek.is_active());

        // Still peeking before deadline.
        let peek = peek.next(&ws, 3_799);
        assert!(peek.is_active());

        // Retracts once duration elapses.
        let peek = peek.next(&ws, 3_800);
        assert!(!peek.is_active());

        // A second new problem peeks again, and expanding the rail clears it immediately.
        let _ = ws.close_task(err_id);
        let peek = peek.next(&ws, 4_000);
        assert!(!peek.is_active());

        ws.open_task(
            TaskKind::BackgroundJob,
            "Sync",
            "Confirm",
            TaskStatus::PendingInput,
            false,
        )
        .unwrap();
        let peek = peek.next(&ws, 4_100);
        assert!(peek.is_active());

        ws.set_rail_mode(RailMode::Expanded);
        let peek = peek.next(&ws, 4_200);
        assert!(!peek.is_active());
    }
}
