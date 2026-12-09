//! Immutable [`DesktopScene`] snapshot, hardware-blind [`InputEvent`] / [`NavFocus`] models,
//! and pure deterministic [`DesktopLayoutMetrics`] geometry for any framebuffer resolution.

use badger_intent::ProposalList;
use badger_workspace::{RailMode, TaskId, Workspace, WorkspaceLayout};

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
            Self::NavApp => "NAV APP  [W/S] CTRL  [F] FULL  [T] SPLIT  [R] RAIL  [E] ALERT",
            Self::NavTasks => "NAV TASKS  [W/S] PICK  [ENTER] OPEN  [Q] CLOSE  [A/D] REGION",
        }
    }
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

/// Immutable frame snapshot consumed by [`crate::layer::RenderLayer`] decorators.
#[derive(Clone, Copy)]
pub struct DesktopScene<'a> {
    workspace: &'a Workspace,
    proposals: ProposalList,
    query: &'a str,
    intent_open: bool,
    selected_proposal: usize,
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
            nav_focus,
            theme,
            status_pill,
            ui: None,
        }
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
