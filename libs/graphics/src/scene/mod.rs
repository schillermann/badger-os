//! Immutable [`DesktopScene`] snapshot composed from small cohesive value objects
//! ([`IntentOverlay`], [`Chrome`], [`StatusTelemetry`], [`RailView`], [`UiFrame`],
//! [`RailPeek`]), plus navigation, controls, and layout metrics submodules.

pub mod controls;
pub mod gate;
pub mod installer;
pub mod metrics;
pub mod nav;
pub mod setup;
pub mod strings;

pub use controls::{
    AbsentControls, AltShortcutControls, CardHeaderControls, CardHeaderPointerControls,
    ControlsChain, DesktopCommand, DesktopControls, DesktopKeyControls, DirectRegionControls,
    ErrorModalControls, GamepadState, GlobalNavControls, InputEvent, IntentPointerControls,
    IntentPointerMode, KeyCap, KeyCode, KeyStroke, Modifiers, PointerControls, PowerModalControls,
    PowerModalPointerControls, RailPointerControls, ResizeControls, SearchControls,
    ShortcutPopupControls, SplitFocusControls, StatusPillControls, StatusPillKeyAction,
    TaskRailControls, MAX_GAMEPADS,
};
pub use gate::{
    AbsentGateControls, GateAuthInput, GateChrome, GateControls, GateFocus, GateGeometry,
    GateKeyControls, GatePassphraseControls, GatePointerControls, GatePowerMenuControls,
    GatePowerMenuState, GatePowerOption, GateRegionControls, GateTriggerControls, GateUserHeader,
    RealmGateCommand, RealmGateScene, RealmGateStatus,
};
pub use installer::{
    AbsentInstallerControls, BannerCopy, BusyLockControls, DiskSizeLabel, FixedText,
    InstallerCardControls, InstallerChrome, InstallerCommand, InstallerControls, InstallerDetail,
    InstallerFooter, InstallerGeometry, InstallerInputControls, InstallerIssue, InstallerLanguage,
    InstallerMode, InstallerPhase, InstallerPillAction, InstallerPillGeometry, InstallerPillLayout,
    InstallerPowerAction, InstallerPowerModalControls, InstallerProgress, InstallerScene,
    InstallerStatusBar, InstallerStatusPillControls, InstallerStep, InstallerStrings,
    InstallerTarget, InstallerVersion, InstallerView, LanguageFocus, LanguageOptionCopy,
    LanguageStepCopy, OutcomeActions, OutcomeFocus, PartitionBarCopy, PreFlightErrorFocus,
    ReviewFieldLabels, ReviewFocus, ReviewPresentation, SlotVisualRole, StepBadgeState,
    INSTALLER_DETAIL_MAX_BYTES,
};
pub use metrics::{
    DesktopLayoutMetrics, HeaderLayout, HeaderSlot, HitRegion, LeftFlushedSearchTopBar,
    LeftFlushedStatusTopBar, OverlayGeometry, PillGeometry, PowerModalGeometry, ResponsiveTopBar,
    SizedStageLayout, SlotStageLayout, StackedTopBar, StageCardLayout, StageGeometry,
    TopBarGeometry, TopBarLayout, MAX_HEADER_SLOTS, RESIZE_GRIP_SIZE,
};
pub use nav::{
    AppScopedHints, CappedHints, CardTags, ClampedListNav, CommandBarContent, CommandHints,
    CyclicListNav, ErrorModalHints, ErrorModalState, ErrorNoticeKind, FullscreenHints, HeaderItem,
    KeyHint, NavDirection, NavFocus, NavFocusHints, PowerAction, PowerModalHints, PowerModalState,
    RegionStrip, RegionTab, SearchOpenHints, SearchVisibility, ShortcutPopupHints,
    ShortcutPopupState, ShortcutSheet, StatusPillAction, VerticalDirection, VerticalStep,
};
pub use setup::{
    FirstBootScene, SetupChrome, SetupCommand, SetupFields, SetupFocus, SetupGeometry,
    SetupInputControls, SetupStatus,
};
pub use strings::{DesktopStrings, ErrorModalText, PowerModalCopy};

use badger_intent::{IntentPrompt, ProposalList};
use badger_workspace::{RailMode, TaskId, Workspace, MAX_WORKSPACE_TASKS};

use crate::theme::DesktopTheme;
use crate::ui::{MediaSurfaceSource, UiFault, UiTree};

/// Immutable audio output telemetry rendered graphically inside the top-left frosted status pill.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AudioTelemetry {
    /// Audio indicator omitted (e.g. narrow/minimal or legacy telemetry snapshots).
    #[default]
    Hidden,
    /// Active master audio output at `0..=100%`.
    Active(u8),
    /// Muted master audio output preserving the underlying volume percentage (`0..=100%`).
    Muted(u8),
}

impl AudioTelemetry {
    /// Clamps `percent` into `0..=100` and tags active vs. muted state.
    #[must_use]
    pub const fn new(percent: u8, muted: bool) -> Self {
        let clamped = if percent > 100 { 100 } else { percent };
        if muted {
            Self::Muted(clamped)
        } else {
            Self::Active(clamped)
        }
    }

    /// Returns `true` when this telemetry carries a visible audio indicator.
    #[must_use]
    pub const fn is_visible(self) -> bool {
        !matches!(self, Self::Hidden)
    }

    /// Volume percentage (`0..=100`), or `0` when [`Self::Hidden`].
    #[must_use]
    pub const fn percent(self) -> u8 {
        match self {
            Self::Hidden => 0,
            Self::Active(p) | Self::Muted(p) => p,
        }
    }

    /// Returns `true` when explicitly muted.
    #[must_use]
    pub const fn is_muted(self) -> bool {
        matches!(self, Self::Muted(_))
    }
}

/// Immutable telemetry displayed inside the floating top-left frosted status pill (5 attributes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatusTelemetry<'a> {
    clock: &'a str,
    date: &'a str,
    wifi_connected: bool,
    battery_percent: u8,
    audio: AudioTelemetry,
}

impl<'a> StatusTelemetry<'a> {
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
            audio: AudioTelemetry::Hidden,
        }
    }

    /// Secondary constructor displaying only the clock without a secondary label next to it.
    #[must_use]
    pub const fn without_date(clock: &'a str, wifi_connected: bool, battery_percent: u8) -> Self {
        Self::new(clock, "", wifi_connected, battery_percent)
    }

    /// Returns a copy carrying live master audio telemetry (`percent: 0..=100`, `muted`).
    #[must_use]
    pub const fn with_audio(self, percent: u8, muted: bool) -> Self {
        Self {
            clock: self.clock,
            date: self.date,
            wifi_connected: self.wifi_connected,
            battery_percent: self.battery_percent,
            audio: AudioTelemetry::new(percent, muted),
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

    /// Live master audio telemetry (`Hidden`, `Active(percent)`, or `Muted(percent)`).
    #[must_use]
    pub const fn audio(self) -> AudioTelemetry {
        self.audio
    }
}

/// Immutable snapshot of the in-place Central Intent Surface (structured [`IntentPrompt`],
/// proposals, visibility, and highlighted row).
#[derive(Clone, Copy)]
pub struct IntentOverlay<'a> {
    proposals: ProposalList,
    prompt: IntentPrompt<'a>,
    visibility: SearchVisibility,
    selected: usize,
}

impl<'a> IntentOverlay<'a> {
    /// Code-free primary constructor accepting a structured [`IntentPrompt`].
    #[must_use]
    pub const fn with_prompt(
        proposals: ProposalList,
        prompt: IntentPrompt<'a>,
        visibility: SearchVisibility,
        selected: usize,
    ) -> Self {
        Self {
            proposals,
            prompt,
            visibility,
            selected,
        }
    }

    /// Secondary constructor for a plain-text Intent query without active command tokens.
    #[must_use]
    pub const fn new(
        proposals: ProposalList,
        query: &'a str,
        visibility: SearchVisibility,
        selected: usize,
    ) -> Self {
        Self::with_prompt(proposals, IntentPrompt::Plain(query), visibility, selected)
    }

    /// Secondary constructor for a closed, empty Intent Surface.
    #[must_use]
    pub const fn closed(proposals: ProposalList) -> Self {
        Self::with_prompt(
            proposals,
            IntentPrompt::Plain(""),
            SearchVisibility::Closed,
            0,
        )
    }

    /// Live ranked proposals.
    #[must_use]
    pub const fn proposals(&self) -> ProposalList {
        self.proposals
    }

    /// Structured prompt rendered inside the Central Intent Surface.
    #[must_use]
    pub const fn prompt(&self) -> IntentPrompt<'a> {
        self.prompt
    }

    /// Typed visibility of the Central Intent Surface.
    #[must_use]
    pub const fn visibility(&self) -> SearchVisibility {
        self.visibility
    }

    /// Whether the Central Intent Surface is open.
    #[must_use]
    pub const fn is_open(&self) -> bool {
        matches!(self.visibility, SearchVisibility::Open)
    }

    /// Highlighted proposal index.
    #[must_use]
    pub const fn selected(&self) -> usize {
        self.selected
    }
}

/// Immutable view state of the right-side Active Tasks rail (picked task index & temporary peek).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RailView {
    selected_task: Option<usize>,
    peek_percent: u8,
}

impl RailView {
    /// Code-free primary constructor specifying the peek progress percentage (`0..=100`).
    #[must_use]
    pub const fn with_peek_percent(selected_task: Option<usize>, peek_percent: u8) -> Self {
        Self {
            selected_task,
            peek_percent,
        }
    }

    /// Secondary constructor toggling full peek (`100`) or idle (`0`).
    #[must_use]
    pub const fn new(selected_task: Option<usize>, peeking: bool) -> Self {
        Self::with_peek_percent(selected_task, if peeking { 100 } else { 0 })
    }

    /// Highlighted task index in the Active Tasks rail, if any.
    #[must_use]
    pub const fn selected_task(self) -> Option<usize> {
        self.selected_task
    }

    /// Current subtle peek progress (`0` = off-screen to the right, `100` = maximum peek depth).
    #[must_use]
    pub const fn peek_percent(self) -> u8 {
        if self.peek_percent > 100 {
            100
        } else {
            self.peek_percent
        }
    }

    /// Whether a hidden Active Tasks rail should temporarily peek into view.
    #[must_use]
    pub const fn is_peeking(self) -> bool {
        self.peek_percent > 0
    }
}

/// Default 2-letter keyboard layout badge rendered in the top-left Status Pill when not overridden.
const DEFAULT_KEYBOARD_CODE: &str = "US";

/// Cohesive modal overlay and chrome text presentation carried by [`Chrome`], keeping [`Chrome`]
/// within ≤ 6 attributes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ChromePresentation {
    power: PowerModalState,
    shortcuts: ShortcutPopupState,
    error_modal: ErrorModalState,
    strings: DesktopStrings,
    header_item: HeaderItem,
    keyboard_code: &'static str,
}

impl ChromePresentation {
    const fn new(
        power: PowerModalState,
        shortcuts: ShortcutPopupState,
        error_modal: ErrorModalState,
        strings: DesktopStrings,
        header_item: HeaderItem,
        keyboard_code: &'static str,
    ) -> Self {
        Self {
            power,
            shortcuts,
            error_modal,
            strings,
            header_item,
            keyboard_code,
        }
    }
}

/// Immutable snapshot of desktop chrome state (navigation focus, top-left telemetry, rail view,
/// and centered overlay modals).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chrome<'a> {
    nav_focus: NavFocus,
    telemetry: StatusTelemetry<'a>,
    rail: RailView,
    presentation: ChromePresentation,
    pill_action: StatusPillAction,
    app_hints: &'a [KeyHint],
}

impl<'a> Chrome<'a> {
    /// Code-free primary constructor accepting all chrome fields.
    #[must_use]
    pub const fn from_parts(
        nav_focus: NavFocus,
        telemetry: StatusTelemetry<'a>,
        rail: RailView,
        power_modal: PowerModalState,
        pill_action: StatusPillAction,
        app_hints: &'a [KeyHint],
    ) -> Self {
        Self {
            nav_focus,
            telemetry,
            rail,
            presentation: ChromePresentation::new(
                power_modal,
                ShortcutPopupState::Closed,
                ErrorModalState::Closed,
                DesktopStrings::english(),
                HeaderItem::initial(),
                DEFAULT_KEYBOARD_CODE,
            ),
            pill_action,
            app_hints,
        }
    }

    /// Secondary constructor defaulting the Status Pill highlight to [`StatusPillAction::initial`]
    /// and leaving the app-specific bottom-bar hints empty.
    #[must_use]
    pub const fn new(
        nav_focus: NavFocus,
        telemetry: StatusTelemetry<'a>,
        rail: RailView,
        power_modal: PowerModalState,
    ) -> Self {
        Self::from_parts(
            nav_focus,
            telemetry,
            rail,
            power_modal,
            StatusPillAction::initial(),
            &[],
        )
    }

    /// Secondary constructor for default idle rail & closed Power modal.
    #[must_use]
    pub const fn basic(nav_focus: NavFocus, telemetry: StatusTelemetry<'a>) -> Self {
        Self::new(
            nav_focus,
            telemetry,
            RailView::new(None, false),
            PowerModalState::Closed,
        )
    }

    /// Returns a copy with `pill_action` highlighted inside the Status Pill when [`NavFocus::NavStatus`] is active.
    #[must_use]
    pub const fn with_pill_action(self, pill_action: StatusPillAction) -> Self {
        Self {
            pill_action,
            ..self
        }
    }

    /// Returns a copy highlighting `header_item` inside the focused card's title/tag header when
    /// [`NavFocus::NavHeader`] is active.
    #[must_use]
    pub const fn with_header_item(self, header_item: HeaderItem) -> Self {
        Self {
            presentation: ChromePresentation {
                header_item,
                ..self.presentation
            },
            ..self
        }
    }

    /// Returns a copy carrying app-specific shortcut hints rendered in the bottom command bar
    /// whenever [`NavFocus::Typing`] is active.
    #[must_use]
    pub const fn with_app_hints(self, app_hints: &'a [KeyHint]) -> Self {
        Self { app_hints, ..self }
    }

    /// Returns a copy carrying the centered `Alt+?` shortcut popup state.
    #[must_use]
    pub const fn with_shortcut_popup(self, shortcut_popup: ShortcutPopupState) -> Self {
        Self {
            presentation: ChromePresentation {
                shortcuts: shortcut_popup,
                ..self.presentation
            },
            ..self
        }
    }

    /// Returns a copy carrying the centered compositor Error modal state.
    #[must_use]
    pub const fn with_error_modal(self, error_modal: ErrorModalState) -> Self {
        Self {
            presentation: ChromePresentation {
                error_modal,
                ..self.presentation
            },
            ..self
        }
    }

    /// Returns a copy carrying localized desktop UI chrome strings ([`DesktopStrings`]).
    #[must_use]
    pub const fn with_strings(self, strings: DesktopStrings) -> Self {
        Self {
            presentation: ChromePresentation {
                strings,
                ..self.presentation
            },
            ..self
        }
    }

    /// Returns a copy carrying the short 2-letter keyboard layout badge (`"US"` / `"DE"`) rendered
    /// inside the top-left Status Pill independently of the UI language.
    #[must_use]
    pub const fn with_keyboard_code(self, keyboard_code: &'static str) -> Self {
        Self {
            presentation: ChromePresentation {
                keyboard_code,
                ..self.presentation
            },
            ..self
        }
    }

    /// Active desktop navigation region.
    #[must_use]
    pub const fn nav_focus(self) -> NavFocus {
        self.nav_focus
    }

    /// Status pill clock/date/hardware telemetry.
    #[must_use]
    pub const fn telemetry(self) -> StatusTelemetry<'a> {
        self.telemetry
    }

    /// Right-side Active Tasks rail view state.
    #[must_use]
    pub const fn rail(self) -> RailView {
        self.rail
    }

    /// Centered Trusted-Path Power modal state.
    #[must_use]
    pub const fn power_modal(self) -> PowerModalState {
        self.presentation.power
    }

    /// Currently highlighted trigger inside the top-left Status Pill.
    #[must_use]
    pub const fn pill_action(self) -> StatusPillAction {
        self.pill_action
    }

    /// Currently highlighted interactive slot inside the focused card's title/tag header.
    #[must_use]
    pub const fn header_item(self) -> HeaderItem {
        self.presentation.header_item
    }

    /// Focused-app shortcut hints for the bottom command bar (empty when none are published).
    #[must_use]
    pub const fn app_hints(self) -> &'a [KeyHint] {
        self.app_hints
    }

    /// Centered `Alt+?` shortcut reference popup state.
    #[must_use]
    pub const fn shortcut_popup(self) -> ShortcutPopupState {
        self.presentation.shortcuts
    }

    /// Centered compositor Error modal state.
    #[must_use]
    pub const fn error_modal(self) -> ErrorModalState {
        self.presentation.error_modal
    }

    /// Localized desktop chrome strings injected at the OS language boundary.
    #[must_use]
    pub const fn strings(self) -> DesktopStrings {
        self.presentation.strings
    }

    /// Short 2-letter keyboard layout badge (`"US"` / `"DE"`) rendered in the top-left Status Pill.
    #[must_use]
    pub const fn keyboard_code(self) -> &'static str {
        self.presentation.keyboard_code
    }
}

/// Immutable per-frame binding of one task's declarative UI (ADR-001) and compositor-owned
/// [`CardTags`] for [`crate::layer::UiTreeLayer`].
#[derive(Clone, Copy)]
pub struct UiFrame<'a> {
    task: TaskId,
    content: Result<&'a UiTree, UiFault>,
    media: Option<&'a dyn MediaSurfaceSource>,
    tags: CardTags,
}

impl<'a> UiFrame<'a> {
    /// Code-free primary constructor (no media pixels, [`CardTags::Transient`]).
    #[must_use]
    pub const fn new(task: TaskId, content: Result<&'a UiTree, UiFault>) -> Self {
        Self {
            task,
            content,
            media: None,
            tags: CardTags::Transient,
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
            media: Some(media),
            ..self
        }
    }

    /// Returns a copy attaching compositor-owned [`CardTags`] rendered as interactive header chips.
    #[must_use]
    pub const fn with_tags(self, tags: CardTags) -> Self {
        Self { tags, ..self }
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

    /// Compositor-owned [`CardTags`] rendered as interactive chips in the trusted card header.
    #[must_use]
    pub const fn tags(&self) -> CardTags {
        self.tags
    }
}

/// Immutable ease-out-in curve (`0..=100`) that gently slides in over the first 38% of
/// `duration_ms` and immediately slides back out to `0` over the remaining 62%.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PeekCurve {
    elapsed_ms: u64,
    duration_ms: u64,
}

impl PeekCurve {
    const fn new(elapsed_ms: u64, duration_ms: u64) -> Self {
        Self {
            elapsed_ms,
            duration_ms,
        }
    }

    const fn percent(&self) -> u8 {
        if self.duration_ms == 0 || self.elapsed_ms >= self.duration_ms {
            return 0;
        }
        let peak_ms = (self.duration_ms * 38) / 100;
        let peak_ms = if peak_ms == 0 { 1 } else { peak_ms };
        let pct = if self.elapsed_ms <= peak_ms {
            let t = (self.elapsed_ms * 100) / peak_ms;
            let inv = 100 - t;
            100 - (inv * inv) / 100
        } else {
            let retreat = self.elapsed_ms - peak_ms;
            let retreat_dur = self.duration_ms - peak_ms;
            let u = (retreat * 100) / retreat_dur;
            let inv = 100 - u;
            (inv * inv) / 100
        };
        if pct == 0 {
            1
        } else if pct > 100 {
            100
        } else {
            pct as u8
        }
    }
}

/// Default duration (in milliseconds) for a collapsed Active Tasks rail to gently peek in from
/// the right edge and immediately slide back out off-screen when a task newly reports a problem.
pub const DEFAULT_RAIL_PEEK_MS: u64 = 1_100;

/// Immutable, zero-allocation value object representing the brief slide-in / slide-out peek
/// animation of a collapsed Active Tasks rail when a task newly enters `Error` or `PendingInput`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RailPeek {
    duration_ms: u64,
    known_attention: [Option<TaskId>; MAX_WORKSPACE_TASKS],
    started_at_ms: Option<u64>,
    peek_percent: u8,
}

impl RailPeek {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        duration_ms: u64,
        known_attention: [Option<TaskId>; MAX_WORKSPACE_TASKS],
        started_at_ms: Option<u64>,
        peek_percent: u8,
    ) -> Self {
        Self {
            duration_ms,
            known_attention,
            started_at_ms,
            peek_percent,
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
        Self::new(duration_ms, known, None, 0)
    }

    /// Returns `true` while the collapsed Active Tasks rail is performing its problem peek.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.peek_percent > 0
    }

    /// Current subtle peek progress (`0` = off-screen to the right, `100` = maximum peek depth).
    #[must_use]
    pub const fn peek_percent(&self) -> u8 {
        self.peek_percent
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

        let (next_started, next_percent) = if workspace.rail_mode() != RailMode::Hidden
            || workspace.is_fullscreen()
            || count == 0
            || self.duration_ms == 0
        {
            (None, 0)
        } else if has_new_problem {
            let pct = PeekCurve::new(0, self.duration_ms).percent();
            (Some(now_ms), pct)
        } else if let Some(start) = self.started_at_ms {
            let pct = PeekCurve::new(now_ms.saturating_sub(start), self.duration_ms).percent();
            if pct == 0 {
                (None, 0)
            } else {
                (Some(start), pct)
            }
        } else {
            (None, 0)
        };

        Self::new(self.duration_ms, next_attention, next_started, next_percent)
    }
}

/// Immutable frame snapshot consumed by [`crate::layer::RenderLayer`] decorators (strictly ≤ 5
/// cohesive attributes).
#[derive(Clone, Copy)]
pub struct DesktopScene<'a> {
    workspace: &'a Workspace,
    intent: IntentOverlay<'a>,
    chrome: Chrome<'a>,
    theme: DesktopTheme,
    ui: [Option<UiFrame<'a>>; 2],
}

impl<'a> DesktopScene<'a> {
    /// Code-free primary constructor binding all 5 cohesive scene components.
    #[must_use]
    pub const fn new(
        workspace: &'a Workspace,
        intent: IntentOverlay<'a>,
        chrome: Chrome<'a>,
        theme: DesktopTheme,
        ui: Option<UiFrame<'a>>,
    ) -> Self {
        Self {
            workspace,
            intent,
            chrome,
            theme,
            ui: [ui, None],
        }
    }

    /// Returns a copy attaching a primary task's declarative [`UiFrame`].
    #[must_use]
    pub const fn with_ui(self, frame: UiFrame<'a>) -> Self {
        Self {
            ui: [Some(frame), self.ui[1]],
            ..self
        }
    }

    /// Returns a copy attaching a second visible task's declarative [`UiFrame`] (for 2-slot split).
    #[must_use]
    pub const fn with_secondary_ui(self, frame: UiFrame<'a>) -> Self {
        Self {
            ui: [self.ui[0], Some(frame)],
            ..self
        }
    }

    /// Borrowed workspace state machine.
    #[must_use]
    pub const fn workspace(&self) -> &'a Workspace {
        self.workspace
    }

    /// In-place Intent Surface state.
    #[must_use]
    pub const fn intent(&self) -> &IntentOverlay<'a> {
        &self.intent
    }

    /// Desktop chrome state (nav focus, status telemetry, rail view, Power modal).
    #[must_use]
    pub const fn chrome(&self) -> Chrome<'a> {
        self.chrome
    }

    /// Returns `true` when the Central Intent Search surface is open.
    #[must_use]
    pub const fn is_search_active(&self) -> bool {
        self.intent.is_open()
    }

    /// Active color palette (`Calm Light` or `Calm Dark`).
    #[must_use]
    pub const fn theme(&self) -> DesktopTheme {
        self.theme
    }

    /// Primary declarative UI bound to this frame, if any.
    #[must_use]
    pub const fn ui_frame(&self) -> Option<UiFrame<'a>> {
        self.ui[0]
    }

    /// All declarative UI frames bound to visible stage cards (up to 2 in 2-slot split).
    #[must_use]
    pub const fn ui_frames(&self) -> [Option<UiFrame<'a>>; 2] {
        self.ui
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use badger_abi::TaskStatus;
    use badger_workspace::TaskKind;

    struct FakeControls {
        command: DesktopCommand,
    }

    impl FakeControls {
        const fn new(command: DesktopCommand) -> Self {
            Self { command }
        }
    }

    impl DesktopControls for FakeControls {
        fn command(&self, _focus: NavFocus, _event: InputEvent) -> Option<DesktopCommand> {
            Some(self.command)
        }
    }

    #[test]
    fn open_search_routes_all_plain_characters_including_h_w_s_to_query_input() {
        let open = DesktopKeyControls::new(SearchVisibility::Open);
        for focus in [
            NavFocus::Typing,
            NavFocus::NavStatus,
            NavFocus::NavTasks,
            NavFocus::NavHeader,
        ] {
            for ch in ['h', 'H', 'w', 's', 'f', 't', 'p', 'q', ' ', '1', ',', '+'] {
                assert_eq!(
                    open.command(focus, InputEvent::typed(ch)),
                    Some(DesktopCommand::TypeSearchChar(ch)),
                    "open search must type `{ch}` under focus {focus:?} instead of triggering nav shortcuts"
                );
            }
            assert_eq!(
                open.command(focus, InputEvent::plain(KeyCode::ArrowUp)),
                Some(DesktopCommand::StepProposal(VerticalDirection::Up))
            );
            assert_eq!(
                open.command(focus, InputEvent::plain(KeyCode::ArrowDown)),
                Some(DesktopCommand::StepProposal(VerticalDirection::Down))
            );
            assert_eq!(
                open.command(focus, InputEvent::plain(KeyCode::Enter)),
                Some(DesktopCommand::ConfirmSearch)
            );
            assert_eq!(
                open.command(focus, InputEvent::plain(KeyCode::Backspace)),
                Some(DesktopCommand::BackspaceSearch)
            );
            assert_eq!(
                open.command(focus, InputEvent::plain(KeyCode::Escape)),
                Some(DesktopCommand::Dismiss)
            );
            // Modeless Alt shortcuts remain reachable even while Search is open.
            assert_eq!(
                open.command(focus, InputEvent::alt('h')),
                Some(DesktopCommand::CycleTheme)
            );
            assert_eq!(
                open.command(focus, InputEvent::alt('a')),
                Some(DesktopCommand::FocusApp)
            );
            // Tab cycles proposals while Search is open (never leaking to background nav controls).
            assert_eq!(
                open.command(focus, InputEvent::plain(KeyCode::Tab)),
                Some(DesktopCommand::StepProposal(VerticalDirection::Down))
            );
            assert_eq!(
                open.command(
                    focus,
                    InputEvent::Key(KeyStroke::new(KeyCode::Tab, Modifiers::SHIFT, None))
                ),
                Some(DesktopCommand::StepProposal(VerticalDirection::Up))
            );
            // Other non-text plain keys (e.g. Home) never leak to background nav controls.
            assert_eq!(open.command(focus, InputEvent::plain(KeyCode::Home)), None);
        }
    }

    #[test]
    fn status_pill_controls_use_ad_for_icons_and_alt_ad_for_regions_only_in_nav_status() {
        let controls = DesktopKeyControls::new(SearchVisibility::Closed);
        assert_eq!(
            controls.command(NavFocus::NavStatus, InputEvent::typed('a')),
            Some(DesktopCommand::StepStatusPill(NavDirection::Left))
        );
        assert_eq!(
            controls.command(NavFocus::NavStatus, InputEvent::typed('d')),
            Some(DesktopCommand::StepStatusPill(NavDirection::Right))
        );
        assert_eq!(
            controls.command(NavFocus::NavStatus, InputEvent::plain(KeyCode::ArrowLeft)),
            Some(DesktopCommand::StepStatusPill(NavDirection::Left))
        );
        assert_eq!(
            controls.command(NavFocus::NavStatus, InputEvent::plain(KeyCode::ArrowRight)),
            Some(DesktopCommand::StepStatusPill(NavDirection::Right))
        );
        assert_eq!(
            controls.command(NavFocus::NavStatus, InputEvent::plain(KeyCode::Enter)),
            Some(DesktopCommand::ConfirmStatusPill)
        );
        assert_eq!(
            controls.command(NavFocus::NavStatus, InputEvent::alt('a')),
            Some(DesktopCommand::FocusApp)
        );
        assert_eq!(
            controls.command(NavFocus::NavStatus, InputEvent::alt('r')),
            Some(DesktopCommand::FocusTaskRail)
        );
        assert_eq!(
            controls.command(NavFocus::NavStatus, InputEvent::alt('s')),
            Some(DesktopCommand::FocusStatusPill)
        );
        assert_eq!(
            controls.command(NavFocus::NavStatus, InputEvent::alt('d')),
            None
        );
        assert_eq!(
            controls.command(NavFocus::NavStatus, InputEvent::typed('w')),
            None
        );
        assert_eq!(
            controls.command(NavFocus::NavStatus, InputEvent::typed('s')),
            None
        );
        assert_eq!(
            controls.command(NavFocus::NavStatus, InputEvent::plain(KeyCode::ArrowUp)),
            None
        );
        assert_eq!(
            controls.command(NavFocus::NavStatus, InputEvent::plain(KeyCode::ArrowDown)),
            None
        );
        assert_eq!(
            controls.command(NavFocus::Typing, InputEvent::plain(KeyCode::Enter)),
            None
        );
        assert_eq!(StatusPillAction::default(), StatusPillAction::Power);
        assert_eq!(
            StatusPillAction::Keyboard.step(NavDirection::Right),
            StatusPillAction::Settings
        );
        assert_eq!(
            StatusPillAction::Settings.step(NavDirection::Right),
            StatusPillAction::Power
        );
        assert_eq!(
            StatusPillAction::Power.step(NavDirection::Right),
            StatusPillAction::Keyboard
        );
        assert_eq!(
            StatusPillAction::Settings.step(NavDirection::Left),
            StatusPillAction::Keyboard
        );
        assert_eq!(
            StatusPillAction::Keyboard.step(NavDirection::Left),
            StatusPillAction::Power
        );
        assert_eq!(
            StatusPillAction::Keyboard.command(),
            DesktopCommand::CycleKeyboard
        );

        let ws = Workspace::new();
        let metrics = DesktopLayoutMetrics::compute(1280, 720, &ws);
        let kbd_btn = metrics
            .pill()
            .and_then(|p| p.keyboard_button())
            .expect("keyboard button laid out inside status pill");
        assert_eq!(
            metrics.hit_region(kbd_btn.x() + 2, kbd_btn.y() + 2, false),
            HitRegion::KeyboardButton
        );
        let pointer = PointerControls::new(AbsentControls::new(), metrics, false);
        assert_eq!(
            pointer.command(
                NavFocus::Typing,
                InputEvent::click(kbd_btn.x() + 2, kbd_btn.y() + 2)
            ),
            Some(DesktopCommand::CycleKeyboard)
        );
    }

    #[test]
    fn responsive_top_bar_places_pill_and_search_side_by_side_when_wide_and_stacks_when_narrow() {
        let ws = Workspace::new();

        let wide = DesktopLayoutMetrics::compute(1280, 720, &ws);
        let wide_bar = wide.top_bar().expect("top bar visible");
        let wide_pill = wide_bar.pill().expect("pill visible").bounds();
        let wide_search = wide_bar.search_bar();
        assert!(!wide_bar.is_stacked());
        assert_eq!(wide_pill.x(), 0);
        assert_eq!(wide_pill.y(), wide_search.y());
        assert!(wide_pill.right() < wide_search.x());
        assert!(wide_search.bottom() < wide.stage().primary_card().y());
        assert_eq!(
            wide.hit_region(0, wide_pill.y() + 6, false),
            HitRegion::StatusPill
        );
        assert_eq!(
            wide.hit_region(wide_search.x() + 10, wide_search.y() + 6, false),
            HitRegion::SearchBar
        );

        let narrow = DesktopLayoutMetrics::compute(640, 480, &ws);
        let narrow_bar = narrow.top_bar().expect("top bar visible");
        let narrow_pill = narrow_bar.pill().expect("pill visible").bounds();
        let narrow_search = narrow_bar.search_bar();
        assert!(narrow_bar.is_stacked());
        assert_eq!(narrow_pill.x(), 0);
        assert_eq!(narrow_search.x(), 0);
        assert!(narrow_pill.bottom() < narrow_search.y());
        assert!(narrow_search.bottom() < narrow.stage().primary_card().y());
        assert_eq!(
            narrow.hit_region(0, narrow_pill.y() + 6, false),
            HitRegion::StatusPill
        );
        assert_eq!(
            narrow.hit_region(0, narrow_search.y() + 6, false),
            HitRegion::SearchBar
        );

        let canvas = crate::surface::Rect::new(0, 0, 480, 360);
        let centered = StackedTopBar::new().resolve(canvas);
        let flushed = LeftFlushedSearchTopBar::new(StackedTopBar::new()).resolve(canvas);
        assert!(centered.search_bar().x() > 0);
        assert_eq!(flushed.search_bar().x(), canvas.x());
        assert_eq!(flushed.search_bar().right(), centered.search_bar().right());
        assert_eq!(flushed.search_bar().y(), centered.search_bar().y());
        assert_eq!(
            flushed.search_bar().height(),
            centered.search_bar().height()
        );
        assert_eq!(flushed.pill(), centered.pill());
        assert_eq!(flushed.content_top(), centered.content_top());
        assert_eq!(flushed.is_stacked(), centered.is_stacked());

        let flushed_status = LeftFlushedStatusTopBar::new(StackedTopBar::new()).resolve(canvas);
        let origin_pill = centered.pill().expect("origin pill");
        let extended_pill = flushed_status.pill().expect("extended pill");
        assert!(origin_pill.bounds().x() > 0);
        assert_eq!(extended_pill.bounds().x(), canvas.x());
        assert_eq!(extended_pill.bounds().right(), origin_pill.bounds().right());
        assert_eq!(extended_pill.bounds().y(), origin_pill.bounds().y());
        assert_eq!(
            extended_pill.bounds().height(),
            origin_pill.bounds().height()
        );
        assert_eq!(
            extended_pill.settings_button(),
            origin_pill.settings_button()
        );
        assert_eq!(extended_pill.power_button(), origin_pill.power_button());
        assert_eq!(flushed_status.search_bar(), centered.search_bar());
        assert_eq!(flushed_status.content_top(), centered.content_top());
        assert_eq!(flushed_status.is_stacked(), centered.is_stacked());
    }

    #[test]
    fn power_modal_controls_enforce_exclusive_focus_lock_and_delegate_when_closed() {
        let closed = PowerModalControls::new(
            FakeControls::new(DesktopCommand::ToggleSplit),
            PowerModalState::Closed,
        );
        assert_eq!(
            closed.command(NavFocus::Typing, InputEvent::typed('t')),
            Some(DesktopCommand::ToggleSplit)
        );

        let locked = PowerModalControls::new(
            FakeControls::new(DesktopCommand::ToggleSplit),
            PowerModalState::open(),
        );
        assert_eq!(
            locked.command(NavFocus::Typing, InputEvent::typed('s')),
            Some(DesktopCommand::StepPowerModal(VerticalDirection::Down))
        );
        assert_eq!(
            locked.command(NavFocus::Typing, InputEvent::typed('W')),
            Some(DesktopCommand::StepPowerModal(VerticalDirection::Up))
        );
        assert_eq!(
            locked.command(NavFocus::Typing, InputEvent::plain(KeyCode::Tab)),
            Some(DesktopCommand::StepPowerModal(VerticalDirection::Down))
        );
        assert_eq!(
            locked.command(
                NavFocus::Typing,
                InputEvent::Key(KeyStroke::new(KeyCode::Tab, Modifiers::SHIFT, None))
            ),
            Some(DesktopCommand::StepPowerModal(VerticalDirection::Up))
        );
        assert_eq!(
            locked.command(NavFocus::Typing, InputEvent::plain(KeyCode::Enter)),
            Some(DesktopCommand::ConfirmPowerModal)
        );
        assert_eq!(
            locked.command(NavFocus::Typing, InputEvent::plain(KeyCode::Escape)),
            Some(DesktopCommand::DismissPowerModal)
        );
        for blocked in [
            InputEvent::alt('?'),
            InputEvent::typed('1'),
            InputEvent::typed('a'),
            InputEvent::typed('d'),
            InputEvent::typed('f'),
            InputEvent::typed('q'),
            InputEvent::typed(' '),
        ] {
            assert_eq!(locked.command(NavFocus::Typing, blocked), None);
        }
    }

    #[test]
    fn pointer_controls_dispatch_pill_buttons_and_modals_lock_clicks_without_state_duplication() {
        let ws = Workspace::new();
        let metrics = DesktopLayoutMetrics::compute(640, 480, &ws);
        let pill = metrics.pill().expect("pill visible");
        let settings_btn = pill.settings_button().expect("settings button visible");
        let power_btn = pill.power_button().expect("power button visible");

        let base = DesktopKeyControls::new(SearchVisibility::Closed);
        let pointer = PointerControls::new(&base as &dyn DesktopControls, metrics, false);
        let closed_popup = ShortcutPopupControls::new(&pointer as &dyn DesktopControls, false);
        let closed_modal = PowerModalControls::new(
            &closed_popup as &dyn DesktopControls,
            PowerModalState::Closed,
        );
        let closed_controls = PowerModalPointerControls::new(
            &closed_modal as &dyn DesktopControls,
            PowerModalState::Closed,
            metrics,
        );
        assert_eq!(
            closed_controls.command(
                NavFocus::Typing,
                InputEvent::click(settings_btn.x() + 4, settings_btn.y() + 4),
            ),
            Some(DesktopCommand::OpenSettings)
        );
        assert_eq!(
            closed_controls.command(
                NavFocus::Typing,
                InputEvent::click(power_btn.x() + 4, power_btn.y() + 4),
            ),
            Some(DesktopCommand::OpenPowerModal)
        );

        // Shortcut popup blocks pointer clicks to chrome underneath.
        let open_popup = ShortcutPopupControls::new(&pointer as &dyn DesktopControls, true);
        let popup_modal =
            PowerModalControls::new(&open_popup as &dyn DesktopControls, PowerModalState::Closed);
        let popup_locked = PowerModalPointerControls::new(
            &popup_modal as &dyn DesktopControls,
            PowerModalState::Closed,
            metrics,
        );
        assert_eq!(
            popup_locked.command(
                NavFocus::Typing,
                InputEvent::click(settings_btn.x() + 4, settings_btn.y() + 4),
            ),
            None
        );

        // Power modal locks clicks exclusively to its own options.
        let open_modal = PowerModalControls::new(
            &closed_popup as &dyn DesktopControls,
            PowerModalState::open(),
        );
        let open_controls = PowerModalPointerControls::new(
            &open_modal as &dyn DesktopControls,
            PowerModalState::open(),
            metrics,
        );
        assert_eq!(
            open_controls.command(
                NavFocus::Typing,
                InputEvent::click(settings_btn.x() + 4, settings_btn.y() + 4),
            ),
            None
        );
        for (idx, expected) in PowerAction::ALL.iter().copied().enumerate() {
            let rect = metrics.power_modal_option_rect(idx).expect("option rect");
            assert_eq!(
                open_controls.command(
                    NavFocus::Typing,
                    InputEvent::click(rect.x() + 6, rect.y() + 6),
                ),
                Some(DesktopCommand::SelectPowerAction(expected))
            );
        }
    }

    #[test]
    fn standard_controls_decode_q_e_alt_ad_and_tab_by_active_nav_focus() {
        let closed = DesktopKeyControls::new(SearchVisibility::Closed);
        assert_eq!(
            closed.command(NavFocus::Typing, InputEvent::typed('q')),
            None
        );
        assert_eq!(
            closed.command(NavFocus::Typing, InputEvent::typed('h')),
            None
        );
        assert_eq!(
            closed.command(NavFocus::NavStatus, InputEvent::typed('h')),
            Some(DesktopCommand::CycleTheme)
        );
        assert_eq!(
            closed.command(NavFocus::NavTasks, InputEvent::typed('q')),
            Some(DesktopCommand::ClosePickedTask)
        );
        assert_eq!(
            closed.command(NavFocus::NavTasks, InputEvent::typed('e')),
            Some(DesktopCommand::JumpAttention)
        );
        assert_eq!(
            closed.command(NavFocus::Typing, InputEvent::alt('s')),
            Some(DesktopCommand::FocusStatusPill)
        );
        assert_eq!(
            closed.command(NavFocus::Typing, InputEvent::alt('a')),
            Some(DesktopCommand::FocusApp)
        );
        assert_eq!(
            closed.command(NavFocus::Typing, InputEvent::alt('r')),
            Some(DesktopCommand::FocusTaskRail)
        );
        assert_eq!(closed.command(NavFocus::Typing, InputEvent::alt('d')), None);
        assert_eq!(
            closed.command(NavFocus::NavStatus, InputEvent::plain(KeyCode::Tab)),
            Some(DesktopCommand::StepStatusPill(NavDirection::Right))
        );
        assert_eq!(
            closed.command(
                NavFocus::NavStatus,
                InputEvent::Key(KeyStroke::new(KeyCode::Tab, Modifiers::SHIFT, None))
            ),
            Some(DesktopCommand::StepStatusPill(NavDirection::Left))
        );
        assert_eq!(
            closed.command(NavFocus::NavTasks, InputEvent::plain(KeyCode::Tab)),
            Some(DesktopCommand::StepTaskRail(VerticalDirection::Down))
        );
        assert_eq!(
            closed.command(
                NavFocus::NavTasks,
                InputEvent::Key(KeyStroke::new(KeyCode::Tab, Modifiers::SHIFT, None))
            ),
            Some(DesktopCommand::StepTaskRail(VerticalDirection::Up))
        );
        assert_eq!(
            closed.command(NavFocus::NavHeader, InputEvent::plain(KeyCode::Tab)),
            Some(DesktopCommand::StepCardHeader(NavDirection::Right))
        );
        assert_eq!(
            closed.command(
                NavFocus::NavHeader,
                InputEvent::Key(KeyStroke::new(KeyCode::Tab, Modifiers::SHIFT, None))
            ),
            Some(DesktopCommand::StepCardHeader(NavDirection::Left))
        );
        assert_eq!(
            closed.command(NavFocus::Typing, InputEvent::plain(KeyCode::Tab)),
            None
        );
        assert_eq!(
            closed.command(NavFocus::NavTasks, InputEvent::plain(KeyCode::Escape)),
            Some(DesktopCommand::CancelTaskRailPreview)
        );
        // Bare Space and Ctrl+K must never open Intent Search (only Alt+Space).
        assert_eq!(
            closed.command(NavFocus::Typing, InputEvent::typed(' ')),
            None
        );
        assert_eq!(
            closed.command(NavFocus::Typing, InputEvent::ctrl('k')),
            None
        );
        assert_eq!(
            closed.command(NavFocus::NavTasks, InputEvent::ctrl('k')),
            None
        );
        // Modeless Alt OS shortcuts work directly from Typing mode.
        assert_eq!(
            closed.command(NavFocus::Typing, InputEvent::alt(' ')),
            Some(DesktopCommand::OpenSearch)
        );
        assert_eq!(
            closed.command(NavFocus::Typing, InputEvent::alt('t')),
            Some(DesktopCommand::ToggleSplit)
        );
        assert_eq!(
            closed.command(NavFocus::Typing, InputEvent::alt('q')),
            Some(DesktopCommand::CloseFocusedTask)
        );
        assert_eq!(
            closed.command(NavFocus::Typing, InputEvent::alt('3')),
            Some(DesktopCommand::JumpTaskIndex(2))
        );
        // Layout-aware Ctrl+= / Ctrl++ works across US ('=', '+') and DE ('+', '*') / Shift+('0', '='),
        // without misfiring on unshifted Ctrl+0.
        let us_equal = KeyCap::new('=', '+');
        let de_plus = KeyCap::new('+', '*');
        let de_zero = KeyCap::new('0', '=');
        assert_eq!(
            closed.command(NavFocus::Typing, InputEvent::ctrl_keycap(us_equal, false)),
            Some(DesktopCommand::CycleTextScale)
        );
        assert_eq!(
            closed.command(NavFocus::Typing, InputEvent::ctrl_keycap(de_plus, false)),
            Some(DesktopCommand::CycleTextScale)
        );
        assert_eq!(
            closed.command(NavFocus::Typing, InputEvent::ctrl_keycap(de_zero, true)),
            Some(DesktopCommand::CycleTextScale)
        );
        assert_eq!(
            closed.command(NavFocus::Typing, InputEvent::ctrl_keycap(de_zero, false)),
            None
        );
    }

    #[test]
    fn direct_region_controls_and_command_hint_decorators_are_region_scoped() {
        let controls = DirectRegionControls::new(AbsentControls::new());
        for focus in [
            NavFocus::Typing,
            NavFocus::NavStatus,
            NavFocus::NavTasks,
            NavFocus::NavHeader,
        ] {
            assert_eq!(
                controls.command(focus, InputEvent::alt('s')),
                Some(DesktopCommand::FocusStatusPill)
            );
            assert_eq!(
                controls.command(focus, InputEvent::alt('a')),
                Some(DesktopCommand::FocusApp)
            );
            assert_eq!(
                controls.command(focus, InputEvent::alt('r')),
                Some(DesktopCommand::FocusTaskRail)
            );
            assert_eq!(controls.command(focus, InputEvent::alt('d')), None);
            let base = NavFocusHints::new(focus);
            let content = base.content();
            assert_eq!(
                content.regions(),
                RegionStrip::Visible(RegionTab::for_focus(focus))
            );
            assert!(!content.actions().is_empty());
        }

        let app_hints = [
            KeyHint::new("ESC", "NAVI"),
            KeyHint::new("ARROWS", "MOVE"),
            KeyHint::new("B", "BOLD"),
        ];
        let typing_hints = NavFocusHints::new(NavFocus::Typing);
        let scoped_typing = AppScopedHints::new(
            &typing_hints as &dyn CommandHints,
            NavFocus::Typing,
            &app_hints,
        );
        let capped_typing = CappedHints::new(&scoped_typing as &dyn CommandHints, 2);
        let in_app_hints =
            PowerModalHints::new(&capped_typing as &dyn CommandHints, PowerModalState::Closed);
        let in_app = in_app_hints.content();
        assert_eq!(in_app.regions(), RegionStrip::Visible(RegionTab::App));
        assert_eq!(in_app.actions(), &app_hints[..2]);

        let search_open =
            SearchOpenHints::new(&scoped_typing as &dyn CommandHints, SearchVisibility::Open);
        let in_search_hints =
            PowerModalHints::new(&search_open as &dyn CommandHints, PowerModalState::Closed);
        let in_search = in_search_hints.content();
        assert_eq!(in_search.regions(), RegionStrip::Visible(RegionTab::Search));
        assert_eq!(
            in_search.actions(),
            DesktopStrings::english().search_hints()
        );

        let in_status_hints = PowerModalHints::new(
            AppScopedHints::new(
                NavFocusHints::new(NavFocus::NavStatus),
                NavFocus::NavStatus,
                &app_hints,
            ),
            PowerModalState::Closed,
        );
        let in_status = in_status_hints.content();
        assert_eq!(in_status.regions(), RegionStrip::Visible(RegionTab::Status));
        assert_eq!(
            in_status.actions(),
            NavFocusHints::new(NavFocus::NavStatus).content().actions()
        );

        let power_open_hints = PowerModalHints::new(
            AppScopedHints::new(
                NavFocusHints::new(NavFocus::Typing),
                NavFocus::Typing,
                &app_hints,
            ),
            PowerModalState::Open { selected: 0 },
        );
        let power_open = power_open_hints.content();
        assert_eq!(power_open.regions(), RegionStrip::Hidden);
        assert_eq!(power_open.actions()[0], KeyHint::new("W/S/TAB", "PICK"));
    }

    #[test]
    fn rail_peek_peeks_hidden_rail_on_new_problem_and_retracts_after_timeout() {
        let mut ws = Workspace::new();
        ws.open_task(TaskKind::Note, "Notes", "Idle", TaskStatus::Idle, true)
            .unwrap();
        ws.set_rail_mode(RailMode::Hidden);

        let peek = RailPeek::seeded(&ws, 1_100);
        assert!(!peek.is_active());
        assert_eq!(peek.peek_percent(), 0);

        ws.open_task(
            TaskKind::BackgroundJob,
            "Backup",
            "Disk full",
            TaskStatus::Error,
            false,
        )
        .unwrap();
        let peek = peek.next(&ws, 1_000);
        assert!(peek.is_active());
        assert!(peek.peek_percent() > 0);
        let at_peak = peek.next(&ws, 1_418);
        assert!(at_peak.is_active());
        assert_eq!(at_peak.peek_percent(), 100);
        let retreating = at_peak.next(&ws, 1_800);
        assert!(retreating.is_active());
        assert!(retreating.peek_percent() < 100);
        let done = retreating.next(&ws, 2_100);
        assert!(!done.is_active());
        assert_eq!(done.peek_percent(), 0);
    }

    #[test]
    fn standard_controls_decode_ctrl_wasd_into_resize_focused_unless_modal_open() {
        let closed = DesktopKeyControls::new(SearchVisibility::Closed);
        assert_eq!(
            closed.command(NavFocus::Typing, InputEvent::ctrl('a')),
            Some(DesktopCommand::ResizeFocused { dw: -5, dh: 0 })
        );
        assert_eq!(
            closed.command(NavFocus::Typing, InputEvent::ctrl('d')),
            Some(DesktopCommand::ResizeFocused { dw: 5, dh: 0 })
        );
        assert_eq!(
            closed.command(NavFocus::Typing, InputEvent::ctrl('w')),
            Some(DesktopCommand::ResizeFocused { dw: 0, dh: -5 })
        );
        assert_eq!(
            closed.command(NavFocus::Typing, InputEvent::ctrl('s')),
            Some(DesktopCommand::ResizeFocused { dw: 0, dh: 5 })
        );
        // Non-app regions and open Search must not silently resize the background app.
        assert_eq!(
            closed.command(NavFocus::NavTasks, InputEvent::ctrl('w')),
            None
        );
        assert_eq!(
            closed.command(NavFocus::NavStatus, InputEvent::ctrl('a')),
            None
        );
        assert_eq!(
            closed.command(NavFocus::NavHeader, InputEvent::ctrl('s')),
            None
        );
        let open_search = DesktopKeyControls::new(SearchVisibility::Open);
        assert_eq!(
            open_search.command(NavFocus::Typing, InputEvent::ctrl('d')),
            None
        );

        let locked = PowerModalControls::new(closed, PowerModalState::open());
        assert_eq!(
            locked.command(NavFocus::Typing, InputEvent::ctrl('d')),
            None
        );
    }

    #[test]
    fn layout_metrics_scales_resized_card_and_hits_bottom_right_resize_grip() {
        let mut ws = Workspace::new();
        let t1 = ws
            .open_task(TaskKind::Note, "Notes", "Idle", TaskStatus::Idle, true)
            .unwrap();
        let full = DesktopLayoutMetrics::compute(640, 360, &ws);
        let full_card = full.stage().primary_card();

        assert!(ws.resize_focused(-20, -25));
        assert_eq!(ws.task(t1).unwrap().size().width_percent(), 80);
        assert_eq!(ws.task(t1).unwrap().size().height_percent(), 75);

        let resized = DesktopLayoutMetrics::compute(640, 360, &ws);
        let card = resized.stage().primary_card();
        assert!(card.width() < full_card.width());
        assert!(card.height() < full_card.height());
        assert_eq!(card.y(), full_card.y());

        assert_eq!(
            resized.hit_region(card.right() - 2, card.bottom() - 2, false),
            HitRegion::PrimaryResizeGrip
        );
        assert_eq!(
            resized.hit_region(card.x() + 10, card.y() + 10, false),
            HitRegion::PrimaryCard
        );
    }

    #[test]
    fn split_focus_controls_toggles_only_with_alt_tab_when_active_and_app_focused() {
        let active =
            SplitFocusControls::new(DesktopKeyControls::new(SearchVisibility::Closed), true);
        assert_eq!(
            active.command(NavFocus::Typing, InputEvent::alt_code(KeyCode::Tab)),
            Some(DesktopCommand::ToggleSplitFocus)
        );
        // `Alt+A` stays pure `FocusApp` (never hijacked as a split toggle).
        assert_eq!(
            active.command(NavFocus::Typing, InputEvent::alt('a')),
            Some(DesktopCommand::FocusApp)
        );
        assert_eq!(
            active.command(NavFocus::Typing, InputEvent::alt('r')),
            Some(DesktopCommand::FocusTaskRail)
        );
        for focus in [NavFocus::NavTasks, NavFocus::NavStatus, NavFocus::NavHeader] {
            assert_eq!(
                active.command(focus, InputEvent::alt_code(KeyCode::Tab)),
                None
            );
            assert_eq!(
                active.command(focus, InputEvent::alt('a')),
                Some(DesktopCommand::FocusApp)
            );
        }

        let inactive =
            SplitFocusControls::new(DesktopKeyControls::new(SearchVisibility::Open), false);
        assert_eq!(
            inactive.command(NavFocus::Typing, InputEvent::alt_code(KeyCode::Tab)),
            None
        );
    }

    #[test]
    fn shortcut_popup_controls_and_hints_open_lock_and_dismiss_layout_independently() {
        let us_question = KeyCap::new('/', '?');
        let de_question = KeyCap::new('ß', '?');
        let fr_question = KeyCap::new(',', '?');

        let closed =
            ShortcutPopupControls::new(DesktopKeyControls::new(SearchVisibility::Closed), false);
        for (cap, shifted) in [
            (us_question, true),
            (us_question, false),
            (de_question, true),
            (de_question, false),
            (fr_question, false),
        ] {
            assert_eq!(
                closed.command(NavFocus::Typing, InputEvent::alt_keycap(cap, shifted)),
                Some(DesktopCommand::OpenShortcutPopup)
            );
        }
        assert_eq!(
            closed.command(NavFocus::NavStatus, InputEvent::alt('?')),
            Some(DesktopCommand::OpenShortcutPopup)
        );
        assert_eq!(
            closed.command(NavFocus::Typing, InputEvent::typed('?')),
            None
        );

        let search_open =
            ShortcutPopupControls::new(DesktopKeyControls::new(SearchVisibility::Open), false);
        assert_eq!(
            search_open.command(NavFocus::Typing, InputEvent::typed('?')),
            Some(DesktopCommand::TypeSearchChar('?'))
        );
        assert_eq!(
            search_open.command(NavFocus::Typing, InputEvent::alt_keycap(de_question, false)),
            Some(DesktopCommand::OpenShortcutPopup)
        );

        let open =
            ShortcutPopupControls::new(DesktopKeyControls::new(SearchVisibility::Closed), true);
        assert_eq!(
            open.command(NavFocus::Typing, InputEvent::plain(KeyCode::Escape)),
            Some(DesktopCommand::DismissShortcutPopup)
        );
        assert_eq!(
            open.command(NavFocus::Typing, InputEvent::alt_keycap(us_question, false)),
            Some(DesktopCommand::DismissShortcutPopup)
        );
        assert_eq!(
            open.command(NavFocus::Typing, InputEvent::alt_keycap(de_question, true)),
            Some(DesktopCommand::DismissShortcutPopup)
        );
        assert_eq!(open.command(NavFocus::Typing, InputEvent::typed('w')), None);
        assert_eq!(
            open.command(NavFocus::Typing, InputEvent::click(20, 20)),
            None
        );

        let sheet = NavFocus::NavStatus.shortcut_sheet();
        assert!(!sheet.is_empty());
        let closed_hints = ShortcutPopupHints::new(
            NavFocusHints::new(NavFocus::NavStatus),
            ShortcutPopupState::Closed,
        );
        assert_eq!(
            closed_hints.content().trailing(),
            Some(KeyHint::new("ALT+?", "ALL"))
        );
        let closed_de_hints = ShortcutPopupHints::with_strings(
            NavFocusHints::with_strings(NavFocus::NavTasks, DesktopStrings::german()),
            ShortcutPopupState::Closed,
            DesktopStrings::german(),
        );
        assert_eq!(
            closed_de_hints.content().trailing(),
            Some(KeyHint::new("ALT+?", "ALLE"))
        );
        let popup_hints = ShortcutPopupHints::new(
            NavFocusHints::new(NavFocus::NavStatus),
            ShortcutPopupState::open(sheet),
        );
        assert_eq!(
            popup_hints.content().actions(),
            &[KeyHint::new("ESC / ALT+?", "CLOSE")]
        );
        assert_eq!(popup_hints.content().trailing(), None);
        let power_hints = PowerModalHints::new(closed_hints, PowerModalState::Open { selected: 0 });
        assert_eq!(power_hints.content().trailing(), None);
    }

    #[test]
    fn card_header_layout_and_controls_keep_keyboard_and_pointer_in_sync() {
        use badger_intent::ContentTag;

        let font = DesktopTheme::calm_light().body_font();
        let header = crate::Rect::new(0, 0, 520, 30);

        // Transient card exposes zero interactive slots.
        let transient =
            HeaderLayout::compute(header, "Draft", CardTags::transient(), 0, "+ Tag", font);
        assert!(transient.is_empty());

        // Saved card with 0 tags exposes [Title, + Tag].
        let saved_empty = HeaderLayout::compute(
            header,
            "Einkaufsliste",
            CardTags::saved(core::iter::empty()),
            100,
            "+ Tag",
            font,
        );
        assert_eq!(saved_empty.len(), 2);
        let add_rect = saved_empty.rect_of(HeaderItem::AddTag).unwrap();
        assert_eq!(
            saved_empty.item_at(add_rect.x() + 2, add_rect.y() + 2),
            Some(HeaderItem::AddTag)
        );

        // Saved card with 2 tags exposes [Title, #arbeit, #urlaub, +] with exact hit-testing.
        let arbeit = ContentTag::parse("arbeit").unwrap();
        let urlaub = ContentTag::parse("urlaub").unwrap();
        let tags = CardTags::saved([arbeit, urlaub]);
        let layout = HeaderLayout::compute(header, "Plan", tags, 80, "+ Tag", font);
        assert_eq!(layout.len(), 4);
        for slot in layout.slots() {
            let cx = slot.rect().x() + slot.rect().width() / 2;
            let cy = slot.rect().y() + slot.rect().height() / 2;
            assert_eq!(layout.item_at(cx, cy), Some(slot.item()));
        }

        // Cyclic keyboard stepping across [Title, Tag(0), Tag(1), AddTag].
        let i0 = HeaderItem::initial();
        let i1 = i0.step(NavDirection::Right, 2);
        let i2 = i1.step(NavDirection::Right, 2);
        let i3 = i2.step(NavDirection::Right, 2);
        let i4 = i3.step(NavDirection::Right, 2);
        assert_eq!(i0, HeaderItem::Title);
        assert_eq!(i1, HeaderItem::Tag(0));
        assert_eq!(i2, HeaderItem::Tag(1));
        assert_eq!(i3, HeaderItem::AddTag);
        assert_eq!(i4, HeaderItem::Title);
        assert_eq!(i0.step(NavDirection::Left, 2), HeaderItem::AddTag);
        assert_eq!(HeaderItem::Tag(2).clamped(1), HeaderItem::AddTag);

        // CardHeaderControls decodes Alt+I, A/D, Enter, and Escape.
        let keys = DesktopKeyControls::new(SearchVisibility::Closed);
        assert_eq!(
            keys.command(NavFocus::Typing, InputEvent::alt('i')),
            Some(DesktopCommand::FocusCardHeader)
        );
        assert_eq!(
            keys.command(NavFocus::NavHeader, InputEvent::typed('d')),
            Some(DesktopCommand::StepCardHeader(NavDirection::Right))
        );
        assert_eq!(
            keys.command(NavFocus::NavHeader, InputEvent::plain(KeyCode::ArrowLeft)),
            Some(DesktopCommand::StepCardHeader(NavDirection::Left))
        );
        assert_eq!(
            keys.command(NavFocus::NavHeader, InputEvent::plain(KeyCode::Enter)),
            Some(DesktopCommand::ConfirmCardHeader)
        );
        assert_eq!(
            keys.command(NavFocus::NavHeader, InputEvent::plain(KeyCode::Escape)),
            Some(DesktopCommand::Dismiss)
        );

        // CardHeaderPointerControls activates clicked tag chip when Search is closed, not when open.
        let tag_rect = layout.rect_of(HeaderItem::Tag(1)).unwrap();
        let click = InputEvent::click(tag_rect.x() + 2, tag_rect.y() + 2);
        let ptr_closed = CardHeaderPointerControls::new(keys, layout, false);
        assert_eq!(
            ptr_closed.command(NavFocus::Typing, click),
            Some(DesktopCommand::ActivateHeaderItem(HeaderItem::Tag(1)))
        );
        let ptr_open = CardHeaderPointerControls::new(keys, layout, true);
        assert_eq!(ptr_open.command(NavFocus::Typing, click), None);
    }

    #[test]
    fn error_modal_controls_and_hints_lock_input_and_dismiss_on_enter_esc_or_click() {
        let base = DesktopKeyControls::new(SearchVisibility::Closed);
        let closed = ErrorModalControls::new(base, ErrorModalState::Closed);
        assert_eq!(
            closed.command(NavFocus::Typing, InputEvent::alt('r')),
            Some(DesktopCommand::FocusTaskRail)
        );

        let open =
            ErrorModalControls::new(base, ErrorModalState::open(ErrorNoticeKind::StorageFull));
        // Blocks unrelated shortcuts/typing behind the modal while allowing Enter/Escape/Click.
        assert_eq!(open.command(NavFocus::Typing, InputEvent::alt('r')), None);
        assert_eq!(open.command(NavFocus::Typing, InputEvent::typed('x')), None);
        assert_eq!(
            open.command(NavFocus::Typing, InputEvent::plain(KeyCode::Enter)),
            Some(DesktopCommand::DismissErrorModal)
        );
        assert_eq!(
            open.command(NavFocus::Typing, InputEvent::plain(KeyCode::Escape)),
            Some(DesktopCommand::DismissErrorModal)
        );
        assert_eq!(
            open.command(NavFocus::Typing, InputEvent::click(100, 100)),
            Some(DesktopCommand::DismissErrorModal)
        );

        // PowerModalControls wrapped outside still takes top Trusted-Path priority.
        let power_over_error = PowerModalControls::new(open, PowerModalState::open());
        assert_eq!(
            power_over_error.command(NavFocus::Typing, InputEvent::plain(KeyCode::Escape)),
            Some(DesktopCommand::DismissPowerModal)
        );

        // ErrorModalHints switches bottom bar to modal dismissal hints in EN & DE.
        let nav_hints = NavFocusHints::with_strings(NavFocus::Typing, DesktopStrings::german());
        let modal_hints = ErrorModalHints::with_strings(
            nav_hints,
            ErrorModalState::open(ErrorNoticeKind::RegistryFull),
            DesktopStrings::german(),
        );
        let content = modal_hints.content();
        assert_eq!(content.regions(), RegionStrip::Hidden);
        assert_eq!(content.actions()[0].action(), "SCHLIESSEN");

        // Specific disk timeout & I/O notices localize cleanly in EN and DE.
        assert_eq!(
            DesktopStrings::english()
                .error_modal_text(ErrorNoticeKind::DiskTimeout)
                .title(),
            "DISK TIMEOUT"
        );
        assert_eq!(
            DesktopStrings::german()
                .error_modal_text(ErrorNoticeKind::DiskTimeout)
                .title(),
            "LAUFWERK-TIMEOUT"
        );
        assert_eq!(
            DesktopStrings::english()
                .error_modal_text(ErrorNoticeKind::DiskIoError)
                .title(),
            "DISK I/O ERROR"
        );
        assert_eq!(
            DesktopStrings::german()
                .error_modal_text(ErrorNoticeKind::DiskIoError)
                .title(),
            "LAUFWERKSFEHLER"
        );
    }
}
