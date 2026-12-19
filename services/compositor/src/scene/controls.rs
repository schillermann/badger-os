//! Hardware-blind input events, semantic desktop commands, and composable [`DesktopControls`]
//! decorators (no `-er` naming; strict Trusted-Path focus lock for the centered Power modal).

use badger_workspace::APP_RESIZE_STEP_PERCENT;

use super::metrics::{DesktopLayoutMetrics, HitRegion};
use super::nav::{
    NavDirection, NavFocus, PowerAction, PowerModalState, SearchVisibility, StatusPillAction,
    VerticalDirection,
};

/// Hardware-blind input events consumed by the desktop compositor & shell.
///
/// Identical across host simulation, QEMU `virtio-input`, and USB/PS2/touch hardware.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputEvent {
    /// Printable character typed by the user.
    KeyChar(char),
    /// Character pressed while `Ctrl` is held (e.g. `Ctrl+W/A/S/D` app resize).
    CtrlChar(char),
    /// Character pressed while `Alt` is held (e.g. `Alt+A`/`Alt+D` desktop region switching).
    AltChar(char),
    /// Uniform `CapsLock` navigation mode toggle.
    CapsLockToggle,
    /// Enter / Confirm.
    Enter,
    /// Escape / Cancel / Exit Fullscreen.
    Escape,
    /// Backspace.
    Backspace,
    /// Tab (without `Alt`).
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
    /// Step horizontally across desktop regions (`Alt+A`/`Alt+D`).
    StepRegion(NavDirection),
    /// Step vertically inside the Active Tasks rail (`W`/`S` or `ArrowUp`/`ArrowDown`),
    /// live-previewing the picked task on the active stage/split slot without leaving `NavTasks`.
    StepTaskRail(VerticalDirection),
    /// Focus the currently previewed task card in `NavApp` (`Enter` in `NavTasks`).
    OpenPickedTask,
    /// Revert any live rail preview back to the pre-browse task and exit `NavTasks` (`Escape`).
    CancelTaskRailPreview,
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
    /// Focus the active app card (`Alt+A`, or `Tab` in `NavTasks`).
    FocusApp,
    /// Switch focus to the opposite half of an active 2-Slot Split (`Alt+A` when already focused
    /// in an app).
    ToggleSplitFocus,
    /// Focus the top-left Status Pill directly (`Alt+S` outside `NavTasks`).
    FocusStatusPill,
    /// Open or focus the replaceable System Settings app (`TaskKind::Settings`).
    OpenSettings,
    /// Move the active selection inside the System Settings card (`W`/`S` or `ArrowUp`/`ArrowDown`).
    StepSettings(VerticalDirection),
    /// Toggle/cycle the currently selected System Settings entry (`Enter` or `A`/`D`/`ArrowLeft`/`ArrowRight`).
    ToggleSelectedSetting,
    /// Cycle the visual color theme (`Calm Light -> Calm Dark -> High Contrast`).
    CycleTheme,
    /// Cycle the semantic readability text & focus-ring scale (`Standard -> Large -> Extra Large`).
    CycleTextScale,
    /// Step horizontally between triggers inside the Status Pill (`A`/`D` or `ArrowLeft`/`ArrowRight`).
    StepStatusPill(NavDirection),
    /// Activate the currently highlighted trigger inside the Status Pill (`Enter`).
    ConfirmStatusPill,
    /// Open the centered, focus-locked Trusted-Path Power modal.
    OpenPowerModal,
    /// Step vertically inside the centered Trusted-Path Power modal (`W`/`S` or arrows).
    StepPowerModal(VerticalDirection),
    /// Confirm the currently highlighted entry inside the Trusted-Path Power modal (`Enter`).
    ConfirmPowerModal,
    /// Dismiss the Trusted-Path Power modal without changing power/session state (`Escape`).
    DismissPowerModal,
    /// Execute a specific [`PowerAction`] directly (e.g. pointer click on a modal option).
    SelectPowerAction(PowerAction),
    /// Open the centered `?` shortcut reference popup for the active desktop or app mode.
    OpenShortcutPopup,
    /// Dismiss the centered `?` shortcut reference popup (`Escape` or `?`).
    DismissShortcutPopup,
    /// Adjust the focused app card's width/height percentage (`Ctrl + W/A/S/D`).
    ResizeFocused {
        /// Width percentage delta (`-` narrower, `+` wider).
        dw: i8,
        /// Height percentage delta (`-` shorter, `+` taller).
        dh: i8,
    },
}

impl StatusPillAction {
    /// Resolves this trigger into the semantic [`DesktopCommand`] executed on confirmation.
    #[must_use]
    pub const fn command(self) -> DesktopCommand {
        match self {
            Self::Settings => DesktopCommand::OpenSettings,
            Self::Power => DesktopCommand::OpenPowerModal,
        }
    }
}

/// Minimal 1-method contract translating a raw [`InputEvent`] to a semantic [`DesktopCommand`].
pub trait DesktopControls {
    /// Decodes `event` under `focus`, returning `Some(DesktopCommand)` when handled.
    #[must_use]
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand>;
}

/// Terminal [`DesktopControls`] returning `None` for every event.
#[derive(Clone, Copy, Debug, Default)]
pub struct AbsentControls;

impl AbsentControls {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl DesktopControls for AbsentControls {
    fn command(&self, _focus: NavFocus, _event: InputEvent) -> Option<DesktopCommand> {
        None
    }
}

/// [`DesktopControls`] decorator mapping the 3 direct desktop-region shortcuts from any
/// [`NavFocus`] with zero back-and-forth stepping:
/// - `Alt+S` -> Status Pill ([`DesktopCommand::FocusStatusPill`])
/// - `Alt+A` -> Active App ([`DesktopCommand::FocusApp`])
/// - `Alt+R` -> Active Tasks Rail ([`DesktopCommand::FocusTaskRail`])
#[derive(Clone, Copy, Debug)]
pub struct DirectRegionControls<C> {
    origin: C,
}

impl<C> DirectRegionControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self { origin }
    }
}

impl<C: DesktopControls> DesktopControls for DirectRegionControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        match event {
            InputEvent::AltChar(ch) => match ch.to_ascii_lowercase() {
                's' => Some(DesktopCommand::FocusStatusPill),
                'a' => Some(DesktopCommand::FocusApp),
                'r' => Some(DesktopCommand::FocusTaskRail),
                _ => self.origin.command(focus, event),
            },
            _ => self.origin.command(focus, event),
        }
    }
}

/// [`DesktopControls`] decorator decoding modeless `Alt+...` desktop shortcuts (`Alt+Space`,
/// `Alt+T`, `Alt+F`, `Alt+Q`, `Alt+E`, `Alt+1`–`9`, `Alt+,`, `Alt+H`, `Alt++`, `Alt+P`) from any
/// [`NavFocus`].
#[derive(Clone, Copy, Debug)]
pub struct AltShortcutControls<C> {
    origin: C,
}

impl<C> AltShortcutControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self { origin }
    }
}

impl<C: DesktopControls> DesktopControls for AltShortcutControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        match event {
            InputEvent::AltChar(ch) => match ch.to_ascii_lowercase() {
                ' ' => Some(DesktopCommand::OpenSearch),
                'f' => Some(DesktopCommand::ToggleFullscreen),
                't' => Some(DesktopCommand::ToggleSplit),
                'q' => Some(DesktopCommand::CloseFocusedTask),
                'e' => Some(DesktopCommand::JumpAttention),
                ',' => Some(DesktopCommand::OpenSettings),
                'h' => Some(DesktopCommand::CycleTheme),
                '+' | '=' => Some(DesktopCommand::CycleTextScale),
                'p' => Some(DesktopCommand::OpenPowerModal),
                '1'..='9' => Some(DesktopCommand::JumpTaskIndex((ch as u8 - b'1') as usize)),
                _ => self.origin.command(focus, event),
            },
            _ => self.origin.command(focus, event),
        }
    }
}

/// [`DesktopControls`] decorator decoding global navigation-mode & `Ctrl` bindings (`CapsLock`,
/// `Escape`, `Ctrl+K/,/H/+`, and Nav-Mode single-key actions).
#[derive(Clone, Copy, Debug)]
pub struct GlobalNavControls<C> {
    origin: C,
}

impl<C> GlobalNavControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self { origin }
    }
}

impl<C: DesktopControls> DesktopControls for GlobalNavControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        match event {
            InputEvent::CapsLockToggle => Some(DesktopCommand::ToggleNavMode),
            InputEvent::Escape => Some(DesktopCommand::Dismiss),
            InputEvent::Tab if focus.is_nav_mode() => Some(DesktopCommand::FocusTaskRail),
            InputEvent::CtrlChar(ch) => match ch.to_ascii_lowercase() {
                'k' => Some(DesktopCommand::OpenSearch),
                ',' => Some(DesktopCommand::OpenSettings),
                'h' => Some(DesktopCommand::CycleTheme),
                '+' | '=' => Some(DesktopCommand::CycleTextScale),
                _ => self.origin.command(focus, event),
            },
            InputEvent::KeyChar(ch) if focus.is_nav_mode() => match ch.to_ascii_lowercase() {
                'f' => Some(DesktopCommand::ToggleFullscreen),
                't' => Some(DesktopCommand::ToggleSplit),
                'r' => Some(DesktopCommand::CycleRailMode),
                'e' => Some(DesktopCommand::JumpAttention),
                ',' => Some(DesktopCommand::OpenSettings),
                'h' => Some(DesktopCommand::CycleTheme),
                '+' | '=' => Some(DesktopCommand::CycleTextScale),
                'p' => Some(DesktopCommand::OpenPowerModal),
                '1'..='9' => Some(DesktopCommand::JumpTaskIndex((ch as u8 - b'1') as usize)),
                ' ' => Some(DesktopCommand::OpenSearch),
                _ => self.origin.command(focus, event),
            },
            _ => self.origin.command(focus, event),
        }
    }
}

/// [`DesktopControls`] decorator decoding Central Intent Search bindings (`W`/`S`, arrows,
/// `Enter`, `Backspace`, and typing when open; opening Search is handled modelessly via
/// `Alt+Space` / `Ctrl+K` so bare `Space` never leaks out of focused apps).
#[derive(Clone, Copy, Debug)]
pub struct SearchControls<C> {
    origin: C,
    visibility: SearchVisibility,
}

impl<C> SearchControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C, visibility: SearchVisibility) -> Self {
        Self { origin, visibility }
    }
}

impl<C: DesktopControls> DesktopControls for SearchControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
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
            _ => self.origin.command(focus, event),
        }
    }
}

/// [`DesktopControls`] decorator decoding Active Tasks rail bindings (`W`/`S`, arrows, `Enter`,
/// `Q`, `Tab`) when [`NavFocus::NavTasks`] is active.
#[derive(Clone, Copy, Debug)]
pub struct TaskRailControls<C> {
    origin: C,
}

impl<C> TaskRailControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self { origin }
    }
}

impl<C: DesktopControls> DesktopControls for TaskRailControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        if focus != NavFocus::NavTasks {
            return self.origin.command(focus, event);
        }
        match event {
            InputEvent::KeyChar('w' | 'W') | InputEvent::ArrowUp => {
                Some(DesktopCommand::StepTaskRail(VerticalDirection::Up))
            }
            InputEvent::KeyChar('s' | 'S') | InputEvent::ArrowDown => {
                Some(DesktopCommand::StepTaskRail(VerticalDirection::Down))
            }
            InputEvent::Enter => Some(DesktopCommand::OpenPickedTask),
            InputEvent::Escape => Some(DesktopCommand::CancelTaskRailPreview),
            InputEvent::KeyChar('q' | 'Q') => Some(DesktopCommand::ClosePickedTask),
            InputEvent::Tab => Some(DesktopCommand::FocusApp),
            _ => self.origin.command(focus, event),
        }
    }
}

/// [`DesktopControls`] decorator decoding focused app-stage bindings (`Q` to close focused task)
/// when [`NavFocus::NavApp`] is active.
#[derive(Clone, Copy, Debug)]
pub struct AppControls<C> {
    origin: C,
}

impl<C> AppControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self { origin }
    }
}

impl<C: DesktopControls> DesktopControls for AppControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        match (focus, event) {
            (NavFocus::NavApp, InputEvent::KeyChar('q' | 'Q')) => {
                Some(DesktopCommand::CloseFocusedTask)
            }
            _ => self.origin.command(focus, event),
        }
    }
}

/// [`DesktopControls`] decorator re-routing `Alt+A` to [`DesktopCommand::ToggleSplitFocus`]
/// whenever `active` is `true` (a 2-Slot Split is active with Intent Search closed) and an app
/// stage is already focused (`Typing` or `NavApp`), while delegating all other events to `origin`.
#[derive(Clone, Copy, Debug)]
pub struct SplitFocusControls<C> {
    origin: C,
    active: bool,
}

impl<C> SplitFocusControls<C> {
    /// Code-free primary constructor enabling split-half toggling when `active` is `true`.
    #[must_use]
    pub const fn new(origin: C, active: bool) -> Self {
        Self { origin, active }
    }
}

impl<C: DesktopControls> DesktopControls for SplitFocusControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        if self.active
            && matches!(focus, NavFocus::Typing | NavFocus::NavApp)
            && matches!(event, InputEvent::AltChar('a' | 'A'))
        {
            return Some(DesktopCommand::ToggleSplitFocus);
        }
        self.origin.command(focus, event)
    }
}

/// [`DesktopControls`] decorator decoding keyboard navigation inside a focused System Settings
/// card (`W`/`S`/`ArrowUp`/`ArrowDown` to select a row, `Enter`/`A`/`D`/`ArrowLeft`/`ArrowRight`
/// to cycle the active value) while delegating all global shortcuts to `origin`.
#[derive(Clone, Copy, Debug)]
pub struct SettingsControls<C> {
    origin: C,
    active: bool,
}

impl<C> SettingsControls<C> {
    /// Code-free primary constructor activating Settings navigation when `active` is `true`.
    #[must_use]
    pub const fn new(origin: C, active: bool) -> Self {
        Self { origin, active }
    }
}

impl<C: DesktopControls> DesktopControls for SettingsControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        if self.active && matches!(focus, NavFocus::NavApp | NavFocus::Typing) {
            match event {
                InputEvent::ArrowUp | InputEvent::KeyChar('w' | 'W') => {
                    return Some(DesktopCommand::StepSettings(VerticalDirection::Up));
                }
                InputEvent::ArrowDown | InputEvent::KeyChar('s' | 'S') => {
                    return Some(DesktopCommand::StepSettings(VerticalDirection::Down));
                }
                InputEvent::Enter
                | InputEvent::ArrowLeft
                | InputEvent::ArrowRight
                | InputEvent::KeyChar('a' | 'A' | 'd' | 'D') => {
                    return Some(DesktopCommand::ToggleSelectedSetting);
                }
                _ => {}
            }
        }
        self.origin.command(focus, event)
    }
}

/// [`DesktopControls`] decorator decoding Status Pill bindings (`A`/`D`, `ArrowLeft`/`ArrowRight`,
/// `Enter`) when [`NavFocus::NavStatus`] is active (`Alt+A`/`Alt+D` delegate to [`GlobalNavControls`]
/// for horizontal desktop region stepping).
#[derive(Clone, Copy, Debug)]
pub struct StatusPillControls<C> {
    origin: C,
}

impl<C> StatusPillControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self { origin }
    }
}

impl<C: DesktopControls> DesktopControls for StatusPillControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        if focus != NavFocus::NavStatus {
            return self.origin.command(focus, event);
        }
        match event {
            InputEvent::KeyChar('a' | 'A') | InputEvent::ArrowLeft => {
                Some(DesktopCommand::StepStatusPill(NavDirection::Left))
            }
            InputEvent::KeyChar('d' | 'D') | InputEvent::ArrowRight => {
                Some(DesktopCommand::StepStatusPill(NavDirection::Right))
            }
            InputEvent::Enter => Some(DesktopCommand::ConfirmStatusPill),
            _ => self.origin.command(focus, event),
        }
    }
}

/// [`DesktopControls`] decorator enforcing exclusive Trusted-Path focus lock while the centered
/// Power modal is open: only `W`/`S`/arrows, `Enter`, and `Escape` are accepted.
#[derive(Clone, Copy, Debug)]
pub struct PowerModalControls<C> {
    origin: C,
    modal: PowerModalState,
}

impl<C> PowerModalControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C, modal: PowerModalState) -> Self {
        Self { origin, modal }
    }
}

impl<C: DesktopControls> DesktopControls for PowerModalControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        if !self.modal.is_open() {
            return self.origin.command(focus, event);
        }
        match event {
            InputEvent::KeyChar('w' | 'W') | InputEvent::ArrowUp => {
                Some(DesktopCommand::StepPowerModal(VerticalDirection::Up))
            }
            InputEvent::KeyChar('s' | 'S') | InputEvent::ArrowDown => {
                Some(DesktopCommand::StepPowerModal(VerticalDirection::Down))
            }
            InputEvent::Enter => Some(DesktopCommand::ConfirmPowerModal),
            InputEvent::Escape => Some(DesktopCommand::DismissPowerModal),
            _ => None,
        }
    }
}

/// [`DesktopControls`] decorator handling the centered `Alt+?` shortcut reference popup:
/// - When open (`popup_open == true`): locks focus so only `Escape` or `Alt+?` dismisses it.
/// - When closed: maps `Alt+?` to [`DesktopCommand::OpenShortcutPopup`] from any mode.
#[derive(Clone, Copy, Debug)]
pub struct ShortcutPopupControls<C> {
    origin: C,
    popup_open: bool,
}

impl<C> ShortcutPopupControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C, popup_open: bool) -> Self {
        Self { origin, popup_open }
    }
}

impl<C: DesktopControls> DesktopControls for ShortcutPopupControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        if self.popup_open {
            return match event {
                InputEvent::Escape | InputEvent::AltChar('?') => {
                    Some(DesktopCommand::DismissShortcutPopup)
                }
                _ => None,
            };
        }
        match event {
            InputEvent::AltChar('?') => Some(DesktopCommand::OpenShortcutPopup),
            _ => self.origin.command(focus, event),
        }
    }
}

/// [`DesktopControls`] decorator mapping [`InputEvent::PointerClick`] coordinates via
/// [`DesktopLayoutMetrics`] onto status-pill actions (`⚙` Settings, `⏻` Power) and focus-locked
/// Power modal options while delegating all other events to `origin`.
#[derive(Clone, Copy, Debug)]
pub struct PointerControls<C> {
    origin: C,
    metrics: DesktopLayoutMetrics,
    modal: PowerModalState,
    intent_open: bool,
}

impl<C> PointerControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        origin: C,
        metrics: DesktopLayoutMetrics,
        modal: PowerModalState,
        intent_open: bool,
    ) -> Self {
        Self {
            origin,
            metrics,
            modal,
            intent_open,
        }
    }
}

impl<C: DesktopControls> DesktopControls for PointerControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        let InputEvent::PointerClick { x, y } = event else {
            return self.origin.command(focus, event);
        };
        if self.modal.is_open() {
            return self
                .metrics
                .power_modal_action_at(x, y)
                .map(DesktopCommand::SelectPowerAction);
        }
        match self.metrics.hit_region(x, y, self.intent_open) {
            HitRegion::SettingsButton => Some(DesktopCommand::OpenSettings),
            HitRegion::PowerButton => Some(DesktopCommand::OpenPowerModal),
            HitRegion::SearchBar => Some(DesktopCommand::OpenSearch),
            _ => self.origin.command(focus, event),
        }
    }
}

/// [`DesktopControls`] decorator decoding `Ctrl + W/A/S/D` app-size adjustments only when an
/// app stage is focused (`Typing` or `NavApp`) with Intent Search closed (`A`/`D` = width,
/// `W`/`S` = height).
#[derive(Clone, Copy, Debug)]
pub struct ResizeControls<C> {
    origin: C,
    visibility: SearchVisibility,
}

impl<C> ResizeControls<C> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: C, visibility: SearchVisibility) -> Self {
        Self { origin, visibility }
    }
}

impl<C: DesktopControls> DesktopControls for ResizeControls<C> {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        if self.visibility != SearchVisibility::Closed
            || !matches!(focus, NavFocus::Typing | NavFocus::NavApp)
        {
            return self.origin.command(focus, event);
        }
        let InputEvent::CtrlChar(ch) = event else {
            return self.origin.command(focus, event);
        };
        let step = APP_RESIZE_STEP_PERCENT;
        match ch.to_ascii_lowercase() {
            'a' => Some(DesktopCommand::ResizeFocused { dw: -step, dh: 0 }),
            'd' => Some(DesktopCommand::ResizeFocused { dw: step, dh: 0 }),
            'w' => Some(DesktopCommand::ResizeFocused { dw: 0, dh: -step }),
            's' => Some(DesktopCommand::ResizeFocused { dw: 0, dh: step }),
            _ => self.origin.command(focus, event),
        }
    }
}

type AltControls = DirectRegionControls<AltShortcutControls<GlobalNavControls<AbsentControls>>>;
type CoreControls = AppControls<SearchControls<AltControls>>;
type StandardControlsChain = ResizeControls<StatusPillControls<TaskRailControls<CoreControls>>>;

/// Immutable facade composing the default Badger OS [`DesktopControls`] decorator stack:
/// `ResizeControls -> StatusPillControls -> TaskRailControls -> AppControls -> SearchControls -> DirectRegionControls -> AltShortcutControls -> GlobalNavControls -> AbsentControls`.
#[derive(Clone, Copy, Debug)]
pub struct DesktopKeyControls {
    inner: StandardControlsChain,
}

impl DesktopKeyControls {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(visibility: SearchVisibility) -> Self {
        Self {
            inner: ResizeControls::new(
                StatusPillControls::new(TaskRailControls::new(AppControls::new(
                    SearchControls::new(
                        DirectRegionControls::new(AltShortcutControls::new(
                            GlobalNavControls::new(AbsentControls::new()),
                        )),
                        visibility,
                    ),
                ))),
                visibility,
            ),
        }
    }
}

impl DesktopControls for DesktopKeyControls {
    fn command(&self, focus: NavFocus, event: InputEvent) -> Option<DesktopCommand> {
        self.inner.command(focus, event)
    }
}
