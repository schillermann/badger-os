//! # `badger-workspace`
//!
//! Hardware-agnostic, pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap workspace engine
//! for the Badger OS Classic PC desktop:
//! - **Single-Focus by Default + Fullscreen + 1-Key 2-Slot Split** ([`WorkspaceLayout`])—no overlapping windows.
//! - **Right-Side Live Task Status Rail** ([`RailMode`], [`TaskEntry`]) displaying structured
//!   [`TaskStatus`] updates (`Idle`, `InProgress`, `PendingInput`, `Done`, `Error`).
//! - **Keyboard-First Navigation** ([`Workspace::focus_next`], [`Workspace::focus_prev`],
//!   [`Workspace::jump_next_attention`], [`Workspace::toggle_fullscreen`],
//!   [`Workspace::toggle_split`], [`Workspace::toggle_rail`]).

#![no_std]
#![forbid(unsafe_code)]

use core::fmt;

pub use badger_abi::TaskStatus;

/// Maximum number of concurrent tasks tracked in a [`Workspace`].
pub const MAX_WORKSPACE_TASKS: usize = 16;

/// Maximum UTF-8 byte length of a task title stored inline without heap allocation.
pub const MAX_TASK_TITLE_BYTES: usize = 48;

/// Maximum UTF-8 byte length of a short detail/query subtitle stored per task.
pub const MAX_TASK_DETAIL_BYTES: usize = 64;

/// Minimum width/height percentage an app card can be resized to inside its stage slot.
pub const MIN_APP_SIZE_PERCENT: u8 = 30;

/// Maximum width/height percentage an app card can occupy inside its stage slot.
pub const MAX_APP_SIZE_PERCENT: u8 = 100;

/// Default keyboard resize step (`Ctrl + W/A/S/D`) in percentage points.
pub const APP_RESIZE_STEP_PERCENT: i8 = 5;

/// Immutable single-axis percentage clamped to `MIN_APP_SIZE_PERCENT..=MAX_APP_SIZE_PERCENT`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ClampedPercent(u8);

impl ClampedPercent {
    const fn new(raw: u8) -> Self {
        Self(raw)
    }

    const fn full() -> Self {
        Self::new(MAX_APP_SIZE_PERCENT)
    }

    const fn clamped(value: u8) -> Self {
        if value < MIN_APP_SIZE_PERCENT {
            Self::new(MIN_APP_SIZE_PERCENT)
        } else if value > MAX_APP_SIZE_PERCENT {
            Self::new(MAX_APP_SIZE_PERCENT)
        } else {
            Self::new(value)
        }
    }

    const fn value(self) -> u8 {
        self.0
    }

    const fn is_full(self) -> bool {
        self.0 == MAX_APP_SIZE_PERCENT
    }

    const fn shifted_by(self, delta: i8) -> Self {
        let next = (self.0 as i16).saturating_add(delta as i16);
        if next < MIN_APP_SIZE_PERCENT as i16 {
            Self::new(MIN_APP_SIZE_PERCENT)
        } else if next > MAX_APP_SIZE_PERCENT as i16 {
            Self::new(MAX_APP_SIZE_PERCENT)
        } else {
            Self::new(next as u8)
        }
    }
}

/// Immutable per-app card size expressed as percentage of its available stage slot (`30..=100`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AppSize {
    width: ClampedPercent,
    height: ClampedPercent,
}

impl AppSize {
    const fn from_spans(width: ClampedPercent, height: ClampedPercent) -> Self {
        Self { width, height }
    }

    /// Full-slot default size (`100% × 100%`).
    #[must_use]
    pub const fn full() -> Self {
        Self::from_spans(ClampedPercent::full(), ClampedPercent::full())
    }

    /// Creates an [`AppSize`] clamped to `MIN_APP_SIZE_PERCENT..=MAX_APP_SIZE_PERCENT`.
    #[must_use]
    pub const fn clamped(width_percent: u8, height_percent: u8) -> Self {
        Self::from_spans(
            ClampedPercent::clamped(width_percent),
            ClampedPercent::clamped(height_percent),
        )
    }

    /// Width percentage (`30..=100`).
    #[must_use]
    pub const fn width_percent(self) -> u8 {
        self.width.value()
    }

    /// Height percentage (`30..=100`).
    #[must_use]
    pub const fn height_percent(self) -> u8 {
        self.height.value()
    }

    /// Returns `true` when occupying the full stage slot (`100% × 100%`).
    #[must_use]
    pub const fn is_full(self) -> bool {
        self.width.is_full() && self.height.is_full()
    }

    /// Returns a resized copy adjusted by signed percentage deltas `(dw, dh)` and clamped.
    #[must_use]
    pub const fn resized_by(self, dw: i8, dh: i8) -> Self {
        Self::from_spans(self.width.shifted_by(dw), self.height.shifted_by(dh))
    }
}

impl Default for AppSize {
    fn default() -> Self {
        Self::full()
    }
}

/// Opaque identifier for a running task inside a [`Workspace`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TaskId(u16);

impl TaskId {
    /// Creates a [`TaskId`] from its numeric identifier.
    #[must_use]
    pub const fn new(raw: u16) -> Self {
        Self(raw)
    }

    /// Returns the underlying numeric task identifier.
    #[must_use]
    pub const fn raw(self) -> u16 {
        self.0
    }
}

impl fmt::Display for TaskId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "task#{}", self.0)
    }
}

/// High-level semantic category of a workspace task (used for icon/view dispatch).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskKind {
    /// Interactive spreadsheet / table task (`spreadsheet.create`).
    Spreadsheet,
    /// Quick calculator task (`calc.open`).
    Calculator,
    /// Arcade Badger Maze game (`game.badger_maze`).
    BadgerMaze,
    /// 4-player SNES-style Bomber Badger game (`game.bomber_badger`).
    BomberBadger,
    /// 4-player SNES Mode-7 Badger Kart racer (`game.badger_kart`).
    BadgerKart,
    /// Note or document editor (`note.create`).
    Note,
    /// OS-wide content library & category browser (`content.library`).
    Library,
    /// System settings panel (`system.settings`).
    Settings,
    /// Trusted-Path System Operator Console for multi-user administration (`system.operator`).
    OperatorConsole,
    /// Isolated web search results (`web.search`).
    WebResults,
    /// Background / terminal job reporting structured progress.
    BackgroundJob,
}

impl TaskKind {
    /// Short human-readable label for headers and status views.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Spreadsheet => "Spreadsheet",
            Self::Calculator => "Calculator",
            Self::BadgerMaze => "Badger Maze",
            Self::BomberBadger => "Bomber Badger",
            Self::BadgerKart => "Badger Kart",
            Self::Note => "Note",
            Self::Library => "Files & Tags",
            Self::Settings => "Settings",
            Self::OperatorConsole => "Operator Console",
            Self::WebResults => "Web Search",
            Self::BackgroundJob => "Background Task",
        }
    }
}

/// Fixed-capacity UTF-8 text buffer requiring zero heap allocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InlineText<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> InlineText<N> {
    /// Creates an empty [`InlineText`].
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
        }
    }

    /// Copies as many complete UTF-8 characters from `text` as fit within `N` bytes.
    #[must_use]
    pub fn from_str_truncating(text: &str) -> Self {
        let mut out = Self::empty();
        let mut end = text.len().min(N);
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        out.bytes[..end].copy_from_slice(&text.as_bytes()[..end]);
        out.len = end;
        out
    }

    /// Returns the stored UTF-8 string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }

    /// Returns `true` when empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// Immutable inline display caption (title + detail subtitle) for a [`TaskEntry`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TaskCaption {
    title: InlineText<MAX_TASK_TITLE_BYTES>,
    detail: InlineText<MAX_TASK_DETAIL_BYTES>,
}

impl TaskCaption {
    const fn from_inline(
        title: InlineText<MAX_TASK_TITLE_BYTES>,
        detail: InlineText<MAX_TASK_DETAIL_BYTES>,
    ) -> Self {
        Self { title, detail }
    }

    fn from_strs(title: &str, detail: &str) -> Self {
        Self::from_inline(
            InlineText::from_str_truncating(title),
            InlineText::from_str_truncating(detail),
        )
    }

    fn title(&self) -> &str {
        self.title.as_str()
    }

    fn detail(&self) -> &str {
        self.detail.as_str()
    }
}

/// Snapshot of a single open task inside the [`Workspace`] (strictly 5 fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskEntry {
    id: TaskId,
    kind: TaskKind,
    caption: TaskCaption,
    status: TaskStatus,
    size: AppSize,
}

impl TaskEntry {
    /// Creates a new [`TaskEntry`] with full-slot [`AppSize`].
    #[must_use]
    pub fn new(id: TaskId, kind: TaskKind, title: &str, detail: &str, status: TaskStatus) -> Self {
        Self {
            id,
            kind,
            caption: TaskCaption::from_strs(title, detail),
            status,
            size: AppSize::full(),
        }
    }

    /// Unique task identifier.
    #[must_use]
    pub const fn id(&self) -> TaskId {
        self.id
    }

    /// Semantic task kind.
    #[must_use]
    pub const fn kind(&self) -> TaskKind {
        self.kind
    }

    /// Display title shown in headers and the right-side status rail.
    #[must_use]
    pub fn title(&self) -> &str {
        self.caption.title()
    }

    /// Optional subtitle or query payload associated with the task.
    #[must_use]
    pub fn detail(&self) -> &str {
        self.caption.detail()
    }

    /// Current structured [`TaskStatus`].
    #[must_use]
    pub const fn status(&self) -> TaskStatus {
        self.status
    }

    /// Current per-app card [`AppSize`] inside its stage slot.
    #[must_use]
    pub const fn size(&self) -> AppSize {
        self.size
    }

    /// Returns a copy carrying an updated display `title`.
    #[must_use]
    pub fn with_title(self, title: &str) -> Self {
        Self {
            caption: TaskCaption::from_inline(
                InlineText::from_str_truncating(title),
                self.caption.detail,
            ),
            ..self
        }
    }
}

/// Active side in a 50/50 2-Slot Split layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SplitSlot {
    /// Left split pane.
    Left,
    /// Right split pane.
    Right,
}

impl SplitSlot {
    /// Returns the opposite split pane.
    #[must_use]
    pub const fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

/// Active workspace layout—Single-Focus, Fullscreen, or a clean 50/50 2-Slot Split.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceLayout {
    /// No task is currently open (home / intent prompt only).
    Empty,
    /// Single focused task occupying the main workspace card.
    SingleFocus(TaskId),
    /// Focused task expanded edge-to-edge across the entire display for content-dense apps.
    Fullscreen(TaskId),
    /// Two tasks placed cleanly side-by-side (50/50 split) with an explicit active slot.
    Split {
        /// Task pinned to the left split slot.
        left: TaskId,
        /// Task pinned to the right split slot.
        right: TaskId,
        /// Currently focused split slot (`Left` or `Right`).
        active: SplitSlot,
    },
}

impl WorkspaceLayout {
    /// Returns the currently focused [`TaskId`], if any task is active.
    #[must_use]
    pub const fn focused_id(self) -> Option<TaskId> {
        match self {
            Self::Empty => None,
            Self::SingleFocus(id) | Self::Fullscreen(id) => Some(id),
            Self::Split {
                left,
                active: SplitSlot::Left,
                ..
            } => Some(left),
            Self::Split {
                right,
                active: SplitSlot::Right,
                ..
            } => Some(right),
        }
    }

    /// Returns the active [`SplitSlot`] when in 2-Slot Split mode.
    #[must_use]
    pub const fn active_split_slot(self) -> Option<SplitSlot> {
        match self {
            Self::Split { active, .. } => Some(active),
            Self::Empty | Self::SingleFocus(_) | Self::Fullscreen(_) => None,
        }
    }

    /// Returns a copy of this layout with `slot` active when in 2-Slot Split mode.
    #[must_use]
    pub const fn with_split_slot(self, slot: SplitSlot) -> Self {
        match self {
            Self::Split { left, right, .. } => Self::Split {
                left,
                right,
                active: slot,
            },
            other => other,
        }
    }
}

/// Display mode of the right-side Live Task Status Rail (strictly two states:
/// expanded or collapsed/hidden).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RailMode {
    /// Full right-side rail with task titles and structured progress labels.
    Expanded,
    /// Rail collapsed off-screen to the right for full-width focus.
    Hidden,
}

impl RailMode {
    /// Toggles between `Expanded` and `Hidden`.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Expanded => Self::Hidden,
            Self::Hidden => Self::Expanded,
        }
    }
}

/// Faults returned by [`Workspace`] operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceFault {
    /// Workspace reached [`MAX_WORKSPACE_TASKS`] concurrent tasks.
    TaskLimitReached,
    /// Target [`TaskId`] does not exist in the workspace.
    UnknownTask(TaskId),
    /// Cannot enter 2-Slot Split with fewer than 2 open tasks.
    NeedSecondTaskForSplit,
    /// Cannot enter Fullscreen mode without an active task.
    NoActiveTaskForFullscreen,
}

impl fmt::Display for WorkspaceFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TaskLimitReached => f.write_str("workspace task limit reached"),
            Self::UnknownTask(id) => write!(f, "unknown task {id}"),
            Self::NeedSecondTaskForSplit => {
                f.write_str("at least two open tasks are required for split view")
            }
            Self::NoActiveTaskForFullscreen => {
                f.write_str("an active task is required for fullscreen mode")
            }
        }
    }
}

/// Keyboard-first Single-Focus + Fullscreen + 2-Slot Split workspace manager with a right-side status rail.
pub struct Workspace {
    tasks: [Option<TaskEntry>; MAX_WORKSPACE_TASKS],
    len: usize,
    next_id: u16,
    layout: WorkspaceLayout,
    rail_mode: RailMode,
    rail_before_fullscreen: Option<RailMode>,
    layout_before_fullscreen: Option<WorkspaceLayout>,
}

impl Workspace {
    /// Creates an empty [`Workspace`] with the right-side status rail expanded.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            tasks: [None; MAX_WORKSPACE_TASKS],
            len: 0,
            next_id: 1,
            layout: WorkspaceLayout::Empty,
            rail_mode: RailMode::Expanded,
            rail_before_fullscreen: None,
            layout_before_fullscreen: None,
        }
    }

    /// Number of currently open tasks.
    #[must_use]
    pub const fn task_count(&self) -> usize {
        self.len
    }

    /// Current [`WorkspaceLayout`].
    #[must_use]
    pub const fn layout(&self) -> WorkspaceLayout {
        self.layout
    }

    /// Returns `true` when the active task is in edge-to-edge Fullscreen mode.
    #[must_use]
    pub const fn is_fullscreen(&self) -> bool {
        matches!(self.layout, WorkspaceLayout::Fullscreen(_))
    }

    /// Current right-side [`RailMode`].
    #[must_use]
    pub const fn rail_mode(&self) -> RailMode {
        self.rail_mode
    }

    /// Returns the currently focused [`TaskId`], if any task is open.
    #[must_use]
    pub const fn focused_id(&self) -> Option<TaskId> {
        self.layout.focused_id()
    }

    /// Returns the active [`SplitSlot`] when in 2-Slot Split mode.
    #[must_use]
    pub const fn active_split_slot(&self) -> Option<SplitSlot> {
        self.layout.active_split_slot()
    }

    /// Focuses `slot` in 2-Slot Split mode without swapping left/right positions.
    ///
    /// Returns `true` when the workspace is in 2-Slot Split mode.
    pub fn focus_split_slot(&mut self, slot: SplitSlot) -> bool {
        if self.layout.active_split_slot().is_none() {
            return false;
        }
        self.layout = self.layout.with_split_slot(slot);
        true
    }

    /// Looks up a [`TaskEntry`] by [`TaskId`].
    #[must_use]
    pub fn task(&self, id: TaskId) -> Option<&TaskEntry> {
        self.tasks[..self.len]
            .iter()
            .flatten()
            .find(|entry| entry.id == id)
    }

    /// Iterates over all open tasks in stable order (for rendering the right-side status rail).
    pub fn tasks(&self) -> impl Iterator<Item = &TaskEntry> {
        self.tasks[..self.len].iter().flatten()
    }

    /// Counts how many tasks currently require attention (`Error` or `PendingInput`).
    #[must_use]
    pub fn attention_count(&self) -> usize {
        self.tasks()
            .filter(|entry| entry.status.needs_attention())
            .count()
    }

    /// Opens a new task and optionally focuses it immediately.
    pub fn open_task(
        &mut self,
        kind: TaskKind,
        title: &str,
        detail: &str,
        status: TaskStatus,
        focus: bool,
    ) -> Result<TaskId, WorkspaceFault> {
        if self.len >= MAX_WORKSPACE_TASKS {
            return Err(WorkspaceFault::TaskLimitReached);
        }
        let id = TaskId::new(self.next_id);
        self.next_id = self.next_id.wrapping_add(1).max(1);
        self.tasks[self.len] = Some(TaskEntry::new(id, kind, title, detail, status));
        self.len += 1;

        if focus || matches!(self.layout, WorkspaceLayout::Empty) {
            if matches!(self.layout, WorkspaceLayout::Fullscreen(_)) {
                self.restore_rail_after_fullscreen();
            }
            self.layout = match self.layout {
                WorkspaceLayout::Split {
                    right,
                    active: SplitSlot::Left,
                    ..
                } if right != id => WorkspaceLayout::Split {
                    left: id,
                    right,
                    active: SplitSlot::Left,
                },
                WorkspaceLayout::Split {
                    left,
                    active: SplitSlot::Right,
                    ..
                } if left != id => WorkspaceLayout::Split {
                    left,
                    right: id,
                    active: SplitSlot::Right,
                },
                _ => WorkspaceLayout::SingleFocus(id),
            };
        }
        Ok(id)
    }

    /// Updates the structured [`TaskStatus`] for a specific task.
    ///
    /// In Badger OS, each app only holds a capability to update its own `TaskId` slot.
    pub fn update_status(&mut self, id: TaskId, status: TaskStatus) -> Result<(), WorkspaceFault> {
        let entry = self.tasks[..self.len]
            .iter_mut()
            .flatten()
            .find(|entry| entry.id == id)
            .ok_or(WorkspaceFault::UnknownTask(id))?;
        entry.status = status;
        Ok(())
    }

    /// Sets the per-app [`AppSize`] for a specific task, returning `true` if its size changed.
    pub fn set_task_size(&mut self, id: TaskId, size: AppSize) -> Result<bool, WorkspaceFault> {
        let entry = self.tasks[..self.len]
            .iter_mut()
            .flatten()
            .find(|entry| entry.id == id)
            .ok_or(WorkspaceFault::UnknownTask(id))?;
        let clamped = AppSize::clamped(size.width_percent(), size.height_percent());
        if entry.size == clamped {
            return Ok(false);
        }
        entry.size = clamped;
        Ok(true)
    }

    /// Adjusts the currently focused task's [`AppSize`] by signed percentage deltas `(dw, dh)`.
    ///
    /// Returns `true` when a non-fullscreen focused task's size changed.
    pub fn resize_focused(&mut self, dw: i8, dh: i8) -> bool {
        if self.is_fullscreen() {
            return false;
        }
        let Some(id) = self.focused_id() else {
            return false;
        };
        let Some(entry) = self.tasks[..self.len]
            .iter_mut()
            .flatten()
            .find(|entry| entry.id == id)
        else {
            return false;
        };
        let next = entry.size.resized_by(dw, dh);
        if next == entry.size {
            return false;
        }
        entry.size = next;
        true
    }

    /// Resets the currently focused task's [`AppSize`] back to full slot (`100% × 100%`).
    pub fn reset_focused_size(&mut self) -> bool {
        let Some(id) = self.focused_id() else {
            return false;
        };
        self.set_task_size(id, AppSize::full()).unwrap_or(false)
    }

    /// Updates the display title of an open task (shown in the card header and Active Tasks rail),
    /// returning `true` when the title changed.
    pub fn rename_task(&mut self, id: TaskId, title: &str) -> bool {
        let Some(entry) = self.tasks[..self.len]
            .iter_mut()
            .flatten()
            .find(|entry| entry.id == id)
        else {
            return false;
        };
        if entry.title() == title {
            return false;
        }
        *entry = entry.with_title(title);
        true
    }

    /// Focuses the requested task directly without swapping split slot positions.
    pub fn focus_task(&mut self, id: TaskId) -> Result<(), WorkspaceFault> {
        if self.index_of(id).is_none() {
            return Err(WorkspaceFault::UnknownTask(id));
        }
        self.layout = match self.layout {
            WorkspaceLayout::Split { left, right, .. } if id == left => WorkspaceLayout::Split {
                left,
                right,
                active: SplitSlot::Left,
            },
            WorkspaceLayout::Split { left, right, .. } if id == right => WorkspaceLayout::Split {
                left,
                right,
                active: SplitSlot::Right,
            },
            WorkspaceLayout::Split {
                right,
                active: SplitSlot::Left,
                ..
            } => WorkspaceLayout::Split {
                left: id,
                right,
                active: SplitSlot::Left,
            },
            WorkspaceLayout::Split {
                left,
                active: SplitSlot::Right,
                ..
            } => WorkspaceLayout::Split {
                left,
                right: id,
                active: SplitSlot::Right,
            },
            WorkspaceLayout::Fullscreen(_) => WorkspaceLayout::Fullscreen(id),
            WorkspaceLayout::Empty | WorkspaceLayout::SingleFocus(_) => {
                WorkspaceLayout::SingleFocus(id)
            }
        };
        Ok(())
    }

    /// Focuses `id` directly in Single-Focus mode (leaving Split or Fullscreen cleanly).
    pub fn focus_single(&mut self, id: TaskId) -> Result<(), WorkspaceFault> {
        if self.index_of(id).is_none() {
            return Err(WorkspaceFault::UnknownTask(id));
        }
        if matches!(self.layout, WorkspaceLayout::Fullscreen(_)) {
            self.restore_rail_after_fullscreen();
        }
        self.layout = WorkspaceLayout::SingleFocus(id);
        Ok(())
    }

    /// Focuses a paired 2-Slot Split context (`left` | `right`) with `active` focused.
    pub fn focus_pair(
        &mut self,
        left: TaskId,
        right: TaskId,
        active: SplitSlot,
    ) -> Result<(), WorkspaceFault> {
        if self.index_of(left).is_none() {
            return Err(WorkspaceFault::UnknownTask(left));
        }
        if self.index_of(right).is_none() {
            return Err(WorkspaceFault::UnknownTask(right));
        }
        if left == right {
            return Err(WorkspaceFault::NeedSecondTaskForSplit);
        }
        if matches!(self.layout, WorkspaceLayout::Fullscreen(_)) {
            self.restore_rail_after_fullscreen();
        }
        self.layout = WorkspaceLayout::Split {
            left,
            right,
            active,
        };
        Ok(())
    }

    /// Cycles focus forward to the next open task.
    pub fn focus_next(&mut self) -> Option<TaskId> {
        if self.len == 0 {
            return None;
        }
        let next_idx = match self.focused_id().and_then(|id| self.index_of(id)) {
            Some(idx) => (idx + 1) % self.len,
            None => 0,
        };
        let next_id = self.tasks[next_idx]?.id;
        let _ = self.focus_task(next_id);
        Some(next_id)
    }

    /// Cycles focus backward to the previous open task.
    pub fn focus_prev(&mut self) -> Option<TaskId> {
        if self.len == 0 {
            return None;
        }
        let prev_idx = match self.focused_id().and_then(|id| self.index_of(id)) {
            Some(idx) => (idx + self.len - 1) % self.len,
            None => 0,
        };
        let prev_id = self.tasks[prev_idx]?.id;
        let _ = self.focus_task(prev_id);
        Some(prev_id)
    }

    /// Jumps directly to the next task in `Error` or `PendingInput` state.
    pub fn jump_next_attention(&mut self) -> Option<TaskId> {
        if self.len == 0 {
            return None;
        }
        let start = self
            .focused_id()
            .and_then(|id| self.index_of(id))
            .map_or(0, |idx| (idx + 1) % self.len);

        for offset in 0..self.len {
            let idx = (start + offset) % self.len;
            if let Some(entry) = self.tasks[idx] {
                if entry.status.needs_attention() {
                    let _ = self.focus_task(entry.id);
                    return Some(entry.id);
                }
            }
        }
        None
    }

    /// Toggles between Single-Focus and a clean 50/50 2-Slot Split with the next open task.
    ///
    /// Preserves the user's right-side rail mode; the UI hides the rail dynamically when the
    /// viewport is too narrow to comfortably fit two split apps alongside the expanded rail.
    pub fn toggle_split(&mut self) -> Result<WorkspaceLayout, WorkspaceFault> {
        match self.layout {
            WorkspaceLayout::Empty => Err(WorkspaceFault::NeedSecondTaskForSplit),
            WorkspaceLayout::Split { .. } => {
                let focused = self
                    .layout
                    .focused_id()
                    .ok_or(WorkspaceFault::NeedSecondTaskForSplit)?;
                self.layout = WorkspaceLayout::SingleFocus(focused);
                Ok(self.layout)
            }
            WorkspaceLayout::SingleFocus(left) | WorkspaceLayout::Fullscreen(left) => {
                if self.len < 2 {
                    return Err(WorkspaceFault::NeedSecondTaskForSplit);
                }
                let left_idx = self.index_of(left).unwrap_or(0);
                let right_idx = (left_idx + 1) % self.len;
                let right = self.tasks[right_idx]
                    .ok_or(WorkspaceFault::NeedSecondTaskForSplit)?
                    .id;
                let was_fullscreen = matches!(self.layout, WorkspaceLayout::Fullscreen(_));
                if was_fullscreen {
                    self.restore_rail_after_fullscreen();
                }
                self.layout = WorkspaceLayout::Split {
                    left,
                    right,
                    active: SplitSlot::Left,
                };
                Ok(self.layout)
            }
        }
    }

    /// Toggles edge-to-edge Fullscreen mode for the currently focused task.
    ///
    /// Entering Fullscreen automatically hides the right-side status rail so content-dense
    /// apps (such as spreadsheets, documents, or web views) can use the entire display.
    /// Exiting Fullscreen restores the previous layout (Single-Focus or Split) and rail mode.
    pub fn toggle_fullscreen(&mut self) -> Result<WorkspaceLayout, WorkspaceFault> {
        match self.layout {
            WorkspaceLayout::Empty => Err(WorkspaceFault::NoActiveTaskForFullscreen),
            WorkspaceLayout::Fullscreen(id) => {
                self.layout = self.restored_layout_after_fullscreen(id);
                self.restore_rail_after_fullscreen();
                Ok(self.layout)
            }
            WorkspaceLayout::SingleFocus(id) => {
                self.rail_before_fullscreen = Some(self.rail_mode);
                self.layout_before_fullscreen = Some(WorkspaceLayout::SingleFocus(id));
                self.rail_mode = RailMode::Hidden;
                self.layout = WorkspaceLayout::Fullscreen(id);
                Ok(self.layout)
            }
            WorkspaceLayout::Split {
                left,
                right,
                active,
            } => {
                let focused = self
                    .layout
                    .focused_id()
                    .ok_or(WorkspaceFault::NoActiveTaskForFullscreen)?;
                self.rail_before_fullscreen = Some(self.rail_mode);
                self.layout_before_fullscreen = Some(WorkspaceLayout::Split {
                    left,
                    right,
                    active,
                });
                self.rail_mode = RailMode::Hidden;
                self.layout = WorkspaceLayout::Fullscreen(focused);
                Ok(self.layout)
            }
        }
    }

    /// Exits Fullscreen mode back to the previous layout (Single-Focus or Split), restoring the
    /// previous rail mode.
    ///
    /// Returns `true` if Fullscreen mode was active and has now been exited.
    pub fn exit_fullscreen(&mut self) -> bool {
        if let WorkspaceLayout::Fullscreen(id) = self.layout {
            self.layout = self.restored_layout_after_fullscreen(id);
            self.restore_rail_after_fullscreen();
            true
        } else {
            false
        }
    }

    /// Toggles the right-side Live Task Status Rail between `Expanded` and `Hidden`.
    pub fn toggle_rail(&mut self) -> RailMode {
        self.rail_mode = self.rail_mode.next();
        self.rail_mode
    }

    /// Explicitly sets the right-side Live Task Status Rail mode.
    pub fn set_rail_mode(&mut self, mode: RailMode) {
        self.rail_mode = mode;
    }

    /// Closes the currently focused task and updates the layout cleanly.
    pub fn close_focused(&mut self) -> Option<TaskId> {
        let target = self.focused_id()?;
        self.close_task(target).ok().map(|()| target)
    }

    /// Closes a specific task by [`TaskId`] and updates the layout cleanly.
    pub fn close_task(&mut self, target: TaskId) -> Result<(), WorkspaceFault> {
        let idx = self
            .index_of(target)
            .ok_or(WorkspaceFault::UnknownTask(target))?;

        for pos in idx..self.len.saturating_sub(1) {
            self.tasks[pos] = self.tasks[pos + 1];
        }
        self.len -= 1;
        self.tasks[self.len] = None;

        let was_fullscreen_target =
            matches!(self.layout, WorkspaceLayout::Fullscreen(id) if id == target);
        if was_fullscreen_target {
            self.restore_rail_after_fullscreen();
        }

        self.layout = if self.len == 0 {
            self.restore_rail_after_fullscreen();
            WorkspaceLayout::Empty
        } else {
            let fallback_idx = idx.min(self.len - 1);
            let fallback = self.tasks[fallback_idx]
                .ok_or(WorkspaceFault::UnknownTask(target))?
                .id;
            match self.layout {
                WorkspaceLayout::Split { left, right, .. } if left == target => {
                    WorkspaceLayout::SingleFocus(right)
                }
                WorkspaceLayout::Split { left, right, .. } if right == target => {
                    WorkspaceLayout::SingleFocus(left)
                }
                WorkspaceLayout::SingleFocus(id) | WorkspaceLayout::Fullscreen(id)
                    if id == target =>
                {
                    WorkspaceLayout::SingleFocus(fallback)
                }
                other => other,
            }
        };
        Ok(())
    }

    fn restored_layout_after_fullscreen(&mut self, active_id: TaskId) -> WorkspaceLayout {
        if let Some(WorkspaceLayout::Split {
            left,
            right,
            active,
        }) = self.layout_before_fullscreen.take()
        {
            let left_ok = self.index_of(left).is_some();
            let right_ok = self.index_of(right).is_some();
            if left_ok && right_ok {
                if active_id == left {
                    return WorkspaceLayout::Split {
                        left,
                        right,
                        active: SplitSlot::Left,
                    };
                }
                if active_id == right {
                    return WorkspaceLayout::Split {
                        left,
                        right,
                        active: SplitSlot::Right,
                    };
                }
                return match active {
                    SplitSlot::Left => WorkspaceLayout::Split {
                        left: active_id,
                        right,
                        active: SplitSlot::Left,
                    },
                    SplitSlot::Right => WorkspaceLayout::Split {
                        left,
                        right: active_id,
                        active: SplitSlot::Right,
                    },
                };
            }
        }
        WorkspaceLayout::SingleFocus(active_id)
    }

    fn restore_rail_after_fullscreen(&mut self) {
        self.layout_before_fullscreen = None;
        if let Some(prev) = self.rail_before_fullscreen.take() {
            self.rail_mode = prev;
        }
    }

    fn index_of(&self, id: TaskId) -> Option<usize> {
        self.tasks[..self.len]
            .iter()
            .position(|slot| matches!(slot, Some(entry) if entry.id == id))
    }
}

impl Default for Workspace {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_focuses_and_cycles_tasks() {
        let mut ws = Workspace::new();
        let t1 = ws
            .open_task(
                TaskKind::BackgroundJob,
                "Build OS",
                "cargo build",
                TaskStatus::InProgress { done: 3, total: 5 },
                true,
            )
            .unwrap();
        let t2 = ws
            .open_task(
                TaskKind::Spreadsheet,
                "Budget",
                "new spreadsheet",
                TaskStatus::Idle,
                false,
            )
            .unwrap();

        assert_eq!(ws.focused_id(), Some(t1));
        assert_eq!(ws.focus_next(), Some(t2));
        assert_eq!(ws.focus_prev(), Some(t1));
    }

    #[test]
    fn jumps_directly_to_error_and_pending_tasks() {
        let mut ws = Workspace::new();
        let t1 = ws
            .open_task(TaskKind::Note, "Notes", "", TaskStatus::Idle, true)
            .unwrap();
        let t2 = ws
            .open_task(
                TaskKind::BackgroundJob,
                "Backup",
                "",
                TaskStatus::Done,
                false,
            )
            .unwrap();
        let t3 = ws
            .open_task(
                TaskKind::BackgroundJob,
                "Sync",
                "",
                TaskStatus::Error,
                false,
            )
            .unwrap();
        let t4 = ws
            .open_task(
                TaskKind::BackgroundJob,
                "Export",
                "",
                TaskStatus::PendingInput,
                false,
            )
            .unwrap();

        assert_eq!(ws.attention_count(), 2);
        assert_eq!(ws.focused_id(), Some(t1));
        assert_eq!(ws.jump_next_attention(), Some(t3));
        assert_eq!(ws.jump_next_attention(), Some(t4));
        assert_eq!(ws.jump_next_attention(), Some(t3));
        assert_ne!(ws.focused_id(), Some(t2));
    }

    #[test]
    fn toggles_two_slot_split_and_auto_compacts_rail() {
        let mut ws = Workspace::new();
        let t1 = ws
            .open_task(TaskKind::Spreadsheet, "Table", "", TaskStatus::Idle, true)
            .unwrap();
        assert_eq!(
            ws.toggle_split(),
            Err(WorkspaceFault::NeedSecondTaskForSplit)
        );

        let t2 = ws
            .open_task(
                TaskKind::WebResults,
                "Pancake Recipe",
                "Rezept Pfannkuchen",
                TaskStatus::Done,
                false,
            )
            .unwrap();

        assert_eq!(ws.rail_mode(), RailMode::Expanded);
        assert_eq!(
            ws.toggle_split(),
            Ok(WorkspaceLayout::Split {
                left: t1,
                right: t2,
                active: SplitSlot::Left,
            })
        );
        assert_eq!(ws.rail_mode(), RailMode::Expanded);
        assert_eq!(ws.toggle_split(), Ok(WorkspaceLayout::SingleFocus(t1)));
        assert_eq!(ws.rail_mode(), RailMode::Expanded);
    }

    #[test]
    fn updates_status_strictly_for_target_task() {
        let mut ws = Workspace::new();
        let t1 = ws
            .open_task(
                TaskKind::BackgroundJob,
                "Build",
                "",
                TaskStatus::InProgress { done: 1, total: 5 },
                true,
            )
            .unwrap();
        ws.update_status(t1, TaskStatus::Done).unwrap();
        assert_eq!(ws.task(t1).unwrap().status(), TaskStatus::Done);
        assert_eq!(
            ws.update_status(TaskId::new(999), TaskStatus::Error),
            Err(WorkspaceFault::UnknownTask(TaskId::new(999)))
        );
    }

    #[test]
    fn toggles_fullscreen_and_restores_rail_mode() {
        let mut ws = Workspace::new();
        assert_eq!(
            ws.toggle_fullscreen(),
            Err(WorkspaceFault::NoActiveTaskForFullscreen)
        );
        assert!(!ws.is_fullscreen());

        let t1 = ws
            .open_task(TaskKind::Spreadsheet, "Budget", "", TaskStatus::Idle, true)
            .unwrap();
        let t2 = ws
            .open_task(TaskKind::Note, "Notes", "", TaskStatus::Idle, false)
            .unwrap();

        assert_eq!(ws.rail_mode(), RailMode::Expanded);
        assert_eq!(ws.toggle_fullscreen(), Ok(WorkspaceLayout::Fullscreen(t1)));
        assert!(ws.is_fullscreen());
        assert_eq!(ws.focused_id(), Some(t1));
        assert_eq!(ws.rail_mode(), RailMode::Hidden);

        // Switching tasks while fullscreen keeps fullscreen on the newly focused task.
        assert_eq!(ws.focus_next(), Some(t2));
        assert_eq!(ws.layout(), WorkspaceLayout::Fullscreen(t2));

        // Exiting fullscreen restores Single-Focus and the previous rail mode.
        assert!(ws.exit_fullscreen());
        assert!(!ws.is_fullscreen());
        assert_eq!(ws.layout(), WorkspaceLayout::SingleFocus(t2));
        assert_eq!(ws.rail_mode(), RailMode::Expanded);

        // Closing a fullscreened task also restores the rail mode.
        assert_eq!(ws.toggle_fullscreen(), Ok(WorkspaceLayout::Fullscreen(t2)));
        assert_eq!(ws.rail_mode(), RailMode::Hidden);
        assert_eq!(ws.close_focused(), Some(t2));
        assert_eq!(ws.layout(), WorkspaceLayout::SingleFocus(t1));
        assert_eq!(ws.rail_mode(), RailMode::Expanded);
    }

    #[test]
    fn closes_specific_task_in_split_and_restores_rail() {
        let mut ws = Workspace::new();
        let t1 = ws
            .open_task(TaskKind::Spreadsheet, "Sheet", "", TaskStatus::Idle, true)
            .unwrap();
        let t2 = ws
            .open_task(TaskKind::Note, "Note", "", TaskStatus::Idle, false)
            .unwrap();

        assert_eq!(
            ws.toggle_split(),
            Ok(WorkspaceLayout::Split {
                left: t1,
                right: t2,
                active: SplitSlot::Left,
            })
        );
        assert_eq!(ws.rail_mode(), RailMode::Expanded);

        ws.close_task(t2).unwrap();
        assert_eq!(ws.layout(), WorkspaceLayout::SingleFocus(t1));
        assert_eq!(ws.rail_mode(), RailMode::Expanded);
    }

    #[test]
    fn toggle_rail_switches_only_between_expanded_and_hidden() {
        let mut ws = Workspace::new();
        assert_eq!(ws.rail_mode(), RailMode::Expanded);
        assert_eq!(ws.toggle_rail(), RailMode::Hidden);
        assert_eq!(ws.toggle_rail(), RailMode::Expanded);
        assert_eq!(ws.toggle_rail(), RailMode::Hidden);
    }

    #[test]
    fn fullscreen_from_split_restores_split_on_exit() {
        let mut ws = Workspace::new();
        let t1 = ws
            .open_task(TaskKind::Note, "Notes", "", TaskStatus::Idle, true)
            .unwrap();
        let t2 = ws
            .open_task(TaskKind::Calculator, "Calc", "", TaskStatus::Idle, false)
            .unwrap();

        assert_eq!(
            ws.toggle_split(),
            Ok(WorkspaceLayout::Split {
                left: t1,
                right: t2,
                active: SplitSlot::Left,
            })
        );
        assert_eq!(ws.toggle_fullscreen(), Ok(WorkspaceLayout::Fullscreen(t1)));
        assert_eq!(ws.rail_mode(), RailMode::Hidden);

        // Exiting via toggle_fullscreen restores the Split layout and rail mode.
        assert_eq!(
            ws.toggle_fullscreen(),
            Ok(WorkspaceLayout::Split {
                left: t1,
                right: t2,
                active: SplitSlot::Left,
            })
        );
        assert_eq!(ws.rail_mode(), RailMode::Expanded);

        // Entering Fullscreen again and exiting via Esc (exit_fullscreen) also restores Split.
        assert_eq!(ws.toggle_fullscreen(), Ok(WorkspaceLayout::Fullscreen(t1)));
        assert!(ws.exit_fullscreen());
        assert_eq!(
            ws.layout(),
            WorkspaceLayout::Split {
                left: t1,
                right: t2,
                active: SplitSlot::Left,
            }
        );
        assert_eq!(ws.rail_mode(), RailMode::Expanded);
    }

    #[test]
    fn split_slot_focus_preserves_positions_and_targets_active_pane() {
        let mut ws = Workspace::new();
        let t1 = ws
            .open_task(TaskKind::Note, "Notes", "", TaskStatus::Idle, true)
            .unwrap();
        let t2 = ws
            .open_task(TaskKind::Calculator, "Calc", "", TaskStatus::Idle, false)
            .unwrap();

        assert_eq!(SplitSlot::Left.opposite(), SplitSlot::Right);
        assert_eq!(SplitSlot::Right.opposite(), SplitSlot::Left);

        assert!(!ws.focus_split_slot(SplitSlot::Right));
        assert_eq!(
            ws.toggle_split(),
            Ok(WorkspaceLayout::Split {
                left: t1,
                right: t2,
                active: SplitSlot::Left,
            })
        );
        assert_eq!(ws.focused_id(), Some(t1));
        assert_eq!(ws.active_split_slot(), Some(SplitSlot::Left));

        // Focusing right slot keeps left/right positions intact.
        assert!(ws.focus_split_slot(SplitSlot::Right));
        assert_eq!(
            ws.layout(),
            WorkspaceLayout::Split {
                left: t1,
                right: t2,
                active: SplitSlot::Right,
            }
        );
        assert_eq!(ws.focused_id(), Some(t2));
        assert_eq!(ws.active_split_slot(), Some(SplitSlot::Right));

        // Fullscreen targets the active right pane and restores it cleanly on exit.
        assert_eq!(ws.toggle_fullscreen(), Ok(WorkspaceLayout::Fullscreen(t2)));
        assert!(ws.exit_fullscreen());
        assert_eq!(
            ws.layout(),
            WorkspaceLayout::Split {
                left: t1,
                right: t2,
                active: SplitSlot::Right,
            }
        );

        // Exiting split keeps the currently focused right task in SingleFocus.
        assert_eq!(ws.toggle_split(), Ok(WorkspaceLayout::SingleFocus(t2)));
        assert_eq!(ws.active_split_slot(), None);
    }

    #[test]
    fn app_size_clamps_and_workspace_resizes_focused_task_only_outside_fullscreen() {
        let mut ws = Workspace::new();
        assert!(!ws.resize_focused(-5, 0));

        let t1 = ws
            .open_task(TaskKind::Note, "Notes", "", TaskStatus::Idle, true)
            .unwrap();
        assert_eq!(ws.task(t1).unwrap().size(), AppSize::full());
        assert!(ws.task(t1).unwrap().size().is_full());

        assert!(ws.resize_focused(-APP_RESIZE_STEP_PERCENT, -10));
        assert_eq!(ws.task(t1).unwrap().size(), AppSize::clamped(95, 90));

        // Clamps cleanly at minimum and maximum bounds.
        assert!(ws.resize_focused(-100, -100));
        assert_eq!(
            ws.task(t1).unwrap().size(),
            AppSize::clamped(MIN_APP_SIZE_PERCENT, MIN_APP_SIZE_PERCENT)
        );
        assert!(!ws.resize_focused(-5, 0));

        // Explicit set_task_size for mouse drag resize.
        assert_eq!(ws.set_task_size(t1, AppSize::clamped(72, 64)), Ok(true));
        assert_eq!(ws.task(t1).unwrap().size(), AppSize::clamped(72, 64));
        assert_eq!(ws.set_task_size(t1, AppSize::clamped(72, 64)), Ok(false));

        // Fullscreen ignores incremental resize.
        ws.toggle_fullscreen().unwrap();
        assert!(!ws.resize_focused(5, 5));
        ws.exit_fullscreen();

        // Reset returns to full slot.
        assert!(ws.reset_focused_size());
        assert_eq!(ws.task(t1).unwrap().size(), AppSize::full());
        assert!(!ws.reset_focused_size());
    }

    #[test]
    fn focus_single_and_focus_pair_switch_between_single_and_paired_contexts() {
        let mut ws = Workspace::new();
        let t1 = ws
            .open_task(TaskKind::Note, "Notes", "", TaskStatus::Idle, true)
            .unwrap();
        let t2 = ws
            .open_task(TaskKind::Spreadsheet, "Sheet", "", TaskStatus::Idle, false)
            .unwrap();
        let t3 = ws
            .open_task(TaskKind::Note, "Memo", "", TaskStatus::Idle, false)
            .unwrap();

        ws.focus_pair(t1, t2, SplitSlot::Right).unwrap();
        assert_eq!(
            ws.layout(),
            WorkspaceLayout::Split {
                left: t1,
                right: t2,
                active: SplitSlot::Right,
            }
        );

        // Switching to a single context leaves split cleanly.
        ws.focus_single(t3).unwrap();
        assert_eq!(ws.layout(), WorkspaceLayout::SingleFocus(t3));

        // Returning to the paired context restores both sides and active slot.
        ws.focus_pair(t1, t2, SplitSlot::Left).unwrap();
        assert_eq!(
            ws.layout(),
            WorkspaceLayout::Split {
                left: t1,
                right: t2,
                active: SplitSlot::Left,
            }
        );

        assert_eq!(
            ws.focus_pair(t1, t1, SplitSlot::Left),
            Err(WorkspaceFault::NeedSecondTaskForSplit)
        );
    }
}
