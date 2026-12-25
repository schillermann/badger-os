//! Single closed algebraic desktop focus state machine ([`DesktopFocus`], [`NavCursor`])
//! making invalid focus/overlay combinations (e.g. open Search + SplitPicker) unrepresentable.

use badger_compositor::{
    ClampedListNav, CyclicListNav, HeaderItem, NavDirection, NavFocus, PowerAction,
    PowerModalState, RailPeek, RailView, SearchVisibility, StatusPillAction, VerticalDirection,
    VerticalStep,
};
use badger_workspace::{SplitSlot, TaskId, Workspace, WorkspaceLayout};

/// Immutable snapshot of the [`WorkspaceLayout`] captured before live-previewing tasks inside
/// `NavTasks`, so browsing never corrupts the partner split half and `Escape` reverts cleanly.
#[derive(Clone, Copy)]
pub(crate) struct RailPreviewOrigin {
    layout: WorkspaceLayout,
}

impl RailPreviewOrigin {
    pub(crate) const fn capture(layout: WorkspaceLayout) -> Option<Self> {
        match layout {
            WorkspaceLayout::Empty => None,
            _ => Some(Self { layout }),
        }
    }

    pub(crate) fn contains(self, id: TaskId) -> bool {
        match self.layout {
            WorkspaceLayout::SingleFocus(t) | WorkspaceLayout::Fullscreen(t) => t == id,
            WorkspaceLayout::Split { left, right, .. } => left == id || right == id,
            WorkspaceLayout::Empty => false,
        }
    }

    pub(crate) fn preview(self, workspace: &mut Workspace, target: TaskId) {
        match self.layout {
            WorkspaceLayout::Split {
                left,
                right,
                active,
            } => {
                if target == left {
                    let _ = workspace.focus_pair(left, right, SplitSlot::Left);
                } else if target == right {
                    let _ = workspace.focus_pair(left, right, SplitSlot::Right);
                } else {
                    match active {
                        SplitSlot::Left => {
                            let _ = workspace.focus_pair(target, right, SplitSlot::Left);
                        }
                        SplitSlot::Right => {
                            let _ = workspace.focus_pair(left, target, SplitSlot::Right);
                        }
                    }
                }
            }
            WorkspaceLayout::SingleFocus(_)
            | WorkspaceLayout::Fullscreen(_)
            | WorkspaceLayout::Empty => {
                let _ = workspace.focus_task(target);
            }
        }
    }

    pub(crate) fn restore(self, workspace: &mut Workspace) {
        match self.layout {
            WorkspaceLayout::Split {
                left,
                right,
                active,
            } => {
                let _ = workspace.focus_pair(left, right, active);
            }
            WorkspaceLayout::SingleFocus(id) => {
                let _ = workspace.focus_single(id);
            }
            WorkspaceLayout::Fullscreen(id) => {
                let _ = workspace.focus_task(id);
            }
            WorkspaceLayout::Empty => {}
        }
    }
}

/// Snapshot of an active Live-Split-Picker session (`Alt+T` on a single task in Typing mode):
/// keeps `anchor_id` pinned on the left while `W`/`S` or `1`–`9` live-preview any partner on the
/// right until `Enter`/`T` commits or `Escape` cancels.
#[derive(Clone, Copy)]
pub(crate) struct SplitPickerState {
    pub(crate) anchor_id: TaskId,
    pub(crate) rail_was_hidden: bool,
}

/// Mutually exclusive transient session active inside the right-side Active Tasks rail,
/// preventing impossible combinations of live preview and Live-Split-Picker.
#[derive(Clone, Copy)]
pub(crate) enum RailSession {
    Idle,
    Preview(RailPreviewOrigin),
    SplitPicker(SplitPickerState),
}

/// Non-modal region focus restored when dismissing the Trusted-Path Power modal or `Alt+?` popup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReturnFocus {
    App,
    Search,
    StatusPill(StatusPillAction),
    CardHeader(HeaderItem),
    TaskRail,
}

impl ReturnFocus {
    pub(crate) const fn into_focus(self) -> DesktopFocus {
        match self {
            Self::App => DesktopFocus::App,
            Self::Search => DesktopFocus::Search,
            Self::StatusPill(action) => DesktopFocus::StatusPill(action),
            Self::CardHeader(item) => DesktopFocus::CardHeader(item),
            Self::TaskRail => DesktopFocus::TaskRail(RailSession::Idle),
        }
    }
}

/// Active Trusted-Path Power modal paired with the region focus to restore on dismiss.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PowerModalSession {
    pub(crate) state: PowerModalState,
    pub(crate) return_to: ReturnFocus,
}

impl PowerModalSession {
    pub(crate) const fn open(return_to: ReturnFocus) -> Self {
        Self {
            state: PowerModalState::open(),
            return_to,
        }
    }
}

/// Single closed state machine for desktop keyboard & overlay focus, making impossible
/// combinations (e.g. open Search + active SplitPicker) unrepresentable.
#[derive(Clone, Copy)]
pub(crate) enum DesktopFocus {
    /// Active workspace app has direct modeless keyboard focus (`NavFocus::Typing`).
    App,
    /// Central Intent Search bar is open and owns direct keyboard typing focus.
    Search,
    /// Top-left Status Pill is focused with its highlighted trigger.
    StatusPill(StatusPillAction),
    /// Active saved card's interactive title/tag header is focused (`Alt+I`).
    CardHeader(HeaderItem),
    /// Right-side Active Tasks Rail is focused with its mutually exclusive session.
    TaskRail(RailSession),
    /// Centered, focus-locked Trusted-Path Power modal is open.
    PowerModal(PowerModalSession),
    /// Centered `Alt+?` shortcut reference popup is open for the active mode.
    ShortcutPopup(ReturnFocus),
}

impl DesktopFocus {
    pub(crate) const fn nav_focus(self) -> NavFocus {
        match self {
            Self::App | Self::Search | Self::PowerModal(_) | Self::ShortcutPopup(_) => {
                NavFocus::Typing
            }
            Self::StatusPill(_) => NavFocus::NavStatus,
            Self::CardHeader(_) => NavFocus::NavHeader,
            Self::TaskRail(_) => NavFocus::NavTasks,
        }
    }

    pub(crate) const fn search_visibility(self) -> SearchVisibility {
        match self {
            Self::Search => SearchVisibility::Open,
            Self::App
            | Self::StatusPill(_)
            | Self::CardHeader(_)
            | Self::TaskRail(_)
            | Self::PowerModal(_)
            | Self::ShortcutPopup(_) => SearchVisibility::Closed,
        }
    }

    pub(crate) const fn power_modal_state(self) -> PowerModalState {
        match self {
            Self::PowerModal(session) => session.state,
            Self::App
            | Self::Search
            | Self::StatusPill(_)
            | Self::CardHeader(_)
            | Self::TaskRail(_)
            | Self::ShortcutPopup(_) => PowerModalState::Closed,
        }
    }

    pub(crate) const fn pill_action(self) -> StatusPillAction {
        match self {
            Self::StatusPill(action) => action,
            Self::App
            | Self::Search
            | Self::CardHeader(_)
            | Self::TaskRail(_)
            | Self::PowerModal(_)
            | Self::ShortcutPopup(_) => StatusPillAction::initial(),
        }
    }

    pub(crate) const fn header_item(self) -> HeaderItem {
        match self {
            Self::CardHeader(item) => item,
            Self::App
            | Self::Search
            | Self::StatusPill(_)
            | Self::TaskRail(_)
            | Self::PowerModal(_)
            | Self::ShortcutPopup(_) => HeaderItem::initial(),
        }
    }

    pub(crate) const fn return_target(self) -> ReturnFocus {
        match self {
            Self::StatusPill(action) => ReturnFocus::StatusPill(action),
            Self::CardHeader(item) => ReturnFocus::CardHeader(item),
            Self::TaskRail(_) => ReturnFocus::TaskRail,
            Self::PowerModal(session) => session.return_to,
            Self::ShortcutPopup(return_to) => return_to,
            Self::Search => ReturnFocus::Search,
            Self::App => ReturnFocus::App,
        }
    }
}

/// Encapsulated navigation cursor combining the single [`DesktopFocus`] state machine, picked
/// rail slot, and hidden-rail peek timer (strictly 3 orthogonal attributes).
pub(crate) struct NavCursor {
    focus: DesktopFocus,
    rail_selected: usize,
    rail_peek: RailPeek,
}

impl NavCursor {
    pub(crate) const fn new(
        focus: DesktopFocus,
        rail_selected: usize,
        rail_peek: RailPeek,
    ) -> Self {
        Self {
            focus,
            rail_selected,
            rail_peek,
        }
    }

    pub(crate) const fn nav_focus(&self) -> NavFocus {
        self.focus.nav_focus()
    }

    pub(crate) const fn search_visibility(&self) -> SearchVisibility {
        self.focus.search_visibility()
    }

    pub(crate) const fn power_modal_state(&self) -> PowerModalState {
        self.focus.power_modal_state()
    }

    pub(crate) const fn pill_action(&self) -> StatusPillAction {
        self.focus.pill_action()
    }

    pub(crate) const fn header_item(&self) -> HeaderItem {
        self.focus.header_item()
    }

    pub(crate) const fn is_app_focused(&self) -> bool {
        matches!(self.focus, DesktopFocus::App)
    }

    pub(crate) const fn is_status_pill(&self) -> bool {
        matches!(self.focus, DesktopFocus::StatusPill(_))
    }

    pub(crate) const fn is_card_header(&self) -> bool {
        matches!(self.focus, DesktopFocus::CardHeader(_))
    }

    pub(crate) const fn is_task_rail(&self) -> bool {
        matches!(self.focus, DesktopFocus::TaskRail(_))
    }

    pub(crate) const fn rail_selected(&self) -> usize {
        self.rail_selected
    }

    pub(crate) const fn view_state(&self) -> RailView {
        RailView::with_peek_percent(Some(self.rail_selected), self.rail_peek.peek_percent())
    }

    pub(crate) fn focus_app(&mut self) {
        self.focus = DesktopFocus::App;
    }

    pub(crate) fn focus_search(&mut self) {
        self.focus = DesktopFocus::Search;
    }

    pub(crate) fn focus_status_pill(&mut self) {
        self.focus = DesktopFocus::StatusPill(StatusPillAction::initial());
    }

    pub(crate) fn focus_card_header(&mut self) {
        self.focus = DesktopFocus::CardHeader(HeaderItem::initial());
    }

    pub(crate) fn step_card_header(&mut self, direction: NavDirection, tag_count: usize) -> bool {
        let DesktopFocus::CardHeader(current) = self.focus else {
            return false;
        };
        let next = current.clamped(tag_count).step(direction, tag_count);
        if next == current {
            return false;
        }
        self.focus = DesktopFocus::CardHeader(next);
        true
    }

    pub(crate) fn focus_task_rail(&mut self, workspace: &Workspace) {
        let session = match RailPreviewOrigin::capture(workspace.layout()) {
            Some(origin) => RailSession::Preview(origin),
            None => RailSession::Idle,
        };
        self.focus = DesktopFocus::TaskRail(session);
        self.sync_rail(workspace);
    }

    pub(crate) fn set_rail_selected(&mut self, idx: usize) {
        self.rail_selected = idx;
    }

    pub(crate) fn step_pill(&mut self, direction: NavDirection) -> bool {
        let DesktopFocus::StatusPill(current) = self.focus else {
            return false;
        };
        let next = current.step(direction);
        if next == current {
            return false;
        }
        self.focus = DesktopFocus::StatusPill(next);
        true
    }

    pub(crate) fn open_power_modal(&mut self) -> bool {
        let return_to = self.focus.return_target();
        self.focus = DesktopFocus::PowerModal(PowerModalSession::open(return_to));
        true
    }

    pub(crate) fn step_power_modal(&mut self, direction: VerticalDirection) -> bool {
        let DesktopFocus::PowerModal(mut session) = self.focus else {
            return false;
        };
        let next = session.state.step(direction);
        if next == session.state {
            return false;
        }
        session.state = next;
        self.focus = DesktopFocus::PowerModal(session);
        true
    }

    pub(crate) fn confirm_power_modal(&mut self) -> Option<PowerAction> {
        let DesktopFocus::PowerModal(session) = self.focus else {
            return None;
        };
        let action = session.state.selected_action()?;
        self.focus = session.return_to.into_focus();
        Some(action)
    }

    pub(crate) fn dismiss_power_modal(&mut self) -> bool {
        let DesktopFocus::PowerModal(session) = self.focus else {
            return false;
        };
        self.focus = session.return_to.into_focus();
        true
    }

    pub(crate) fn close_power_modal(&mut self) {
        if let DesktopFocus::PowerModal(session) = self.focus {
            self.focus = session.return_to.into_focus();
        }
    }

    pub(crate) const fn shortcut_popup_origin(&self) -> Option<ReturnFocus> {
        match self.focus {
            DesktopFocus::ShortcutPopup(return_to) => Some(return_to),
            _ => None,
        }
    }

    pub(crate) fn open_shortcut_popup(&mut self) -> bool {
        let return_to = self.focus.return_target();
        self.focus = DesktopFocus::ShortcutPopup(return_to);
        true
    }

    pub(crate) fn dismiss_shortcut_popup(&mut self) -> bool {
        let DesktopFocus::ShortcutPopup(return_to) = self.focus else {
            return false;
        };
        self.focus = return_to.into_focus();
        true
    }

    pub(crate) fn observe_peek(&mut self, workspace: &Workspace, now_ms: u64) -> bool {
        let next = self.rail_peek.next(workspace, now_ms);
        let changed = next.peek_percent() != self.rail_peek.peek_percent();
        self.rail_peek = next;
        changed
    }

    pub(crate) fn sync_rail(&mut self, workspace: &Workspace) {
        let focused = workspace.focused_id();
        self.rail_selected = workspace
            .tasks()
            .position(|task| Some(task.id()) == focused)
            .unwrap_or(0);
    }

    pub(crate) fn capture_rail_preview(&mut self, workspace: &Workspace) {
        if matches!(self.focus, DesktopFocus::TaskRail(RailSession::Idle)) {
            if let Some(origin) = RailPreviewOrigin::capture(workspace.layout()) {
                self.focus = DesktopFocus::TaskRail(RailSession::Preview(origin));
            }
        }
    }

    pub(crate) fn clear_rail_session(&mut self) {
        if matches!(self.focus, DesktopFocus::TaskRail(_)) {
            self.focus = DesktopFocus::TaskRail(RailSession::Idle);
        }
    }

    pub(crate) fn take_rail_preview(&mut self) -> Option<RailPreviewOrigin> {
        match self.focus {
            DesktopFocus::TaskRail(RailSession::Preview(origin)) => {
                self.focus = DesktopFocus::TaskRail(RailSession::Idle);
                Some(origin)
            }
            _ => None,
        }
    }

    pub(crate) const fn rail_preview_origin(&self) -> Option<RailPreviewOrigin> {
        match self.focus {
            DesktopFocus::TaskRail(RailSession::Preview(origin)) => Some(origin),
            _ => None,
        }
    }

    pub(crate) const fn is_split_picker_active(&self) -> bool {
        matches!(
            self.focus,
            DesktopFocus::TaskRail(RailSession::SplitPicker(_))
        )
    }

    pub(crate) const fn split_picker_anchor(&self) -> Option<TaskId> {
        match self.focus {
            DesktopFocus::TaskRail(RailSession::SplitPicker(state)) => Some(state.anchor_id),
            _ => None,
        }
    }

    pub(crate) fn begin_split_picker(&mut self, anchor_id: TaskId, rail_was_hidden: bool) {
        self.focus = DesktopFocus::TaskRail(RailSession::SplitPicker(SplitPickerState {
            anchor_id,
            rail_was_hidden,
        }));
    }

    pub(crate) fn take_split_picker(&mut self) -> Option<SplitPickerState> {
        match self.focus {
            DesktopFocus::TaskRail(RailSession::SplitPicker(state)) => {
                self.focus = DesktopFocus::TaskRail(RailSession::Idle);
                Some(state)
            }
            _ => None,
        }
    }

    pub(crate) fn step_rail(
        &mut self,
        workspace: &Workspace,
        direction: VerticalDirection,
    ) -> bool {
        let count = workspace.tasks().count();
        let nav = CyclicListNav::new(ClampedListNav::new());
        let Some(next) = nav.step(self.rail_selected, direction, count) else {
            return false;
        };
        if next == self.rail_selected {
            return false;
        }
        self.rail_selected = next;
        true
    }
}
