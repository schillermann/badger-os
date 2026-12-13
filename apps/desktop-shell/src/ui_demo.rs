//! ADR-001 demo apps: each app publishes a semantic [`UiTree`] (never pixels) through its own
//! polymorphic [`UiTreeSource`] ([`SpreadsheetUi`], [`CalculatorUi`], [`NoteUi`], [`SettingsUi`],
//! [`WebResultsUi`], [`BackgroundJobUi`]). [`TaskUiTreeSource`] picks the app for a task once and
//! decorates it with a compositor-owned [`HeadedUiTree`] title.
//!
//! The trusted compositor composes its own decorators around it, e.g.
//! `CapabilityGatedUiTree(BoundedUiTree(FrozenUiTree(TaskUiTreeSource)))`.

use badger_abi::TaskStatus;
use badger_compositor::{
    HeadedUiTree, UiFault, UiNode, UiText, UiTree, UiTreeSource, MAX_UI_TEXT_BYTES,
};
use badger_workspace::{TaskEntry, TaskKind};

/// Spreadsheet app: editable 2-column budget table.
#[derive(Clone, Copy, Debug, Default)]
pub struct SpreadsheetUi;

impl UiTreeSource for SpreadsheetUi {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        UiTree::empty()
            .with(0, UiNode::Table { columns: 2 })?
            .with(1, UiNode::text("Item")?)?
            .with(1, UiNode::text("EUR")?)?
            .with(1, UiNode::text("Rent")?)?
            .with(1, UiNode::text("950")?)?
            .with(1, UiNode::text("Groceries")?)?
            .with(1, UiNode::text("320")?)?
            .with(1, UiNode::text("Total")?)?
            .with(1, UiNode::text("1270")?)?
            .with(0, UiNode::action("+ Add Row", 1)?)
    }
}

/// Calculator app: owns its expression input, output, and keypad grid inside a declarative
/// [`UiTree`] (ADR-005: intent output lives strictly inside the dedicated target app).
#[derive(Clone, Copy, Debug)]
pub struct CalculatorUi<'a> {
    expression: &'a str,
}

impl<'a> CalculatorUi<'a> {
    /// Code-free primary constructor binding the app-owned expression string.
    #[must_use]
    pub const fn with_expression(expression: &'a str) -> Self {
        Self { expression }
    }
}

impl Default for CalculatorUi<'static> {
    fn default() -> Self {
        Self::with_expression("42 * 13")
    }
}

impl UiTreeSource for CalculatorUi<'_> {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        let expr = if self.expression.is_empty() {
            "42 * 13"
        } else {
            clipped(self.expression)
        };
        UiTree::empty()
            .with(0, UiNode::input(expr, 1)?)?
            .with(0, UiNode::text("App-owned calculation output")?)?
            .with(0, UiNode::Table { columns: 4 })?
            .with(1, UiNode::text("7")?)?
            .with(1, UiNode::text("8")?)?
            .with(1, UiNode::text("9")?)?
            .with(1, UiNode::text("*")?)?
            .with(1, UiNode::text("4")?)?
            .with(1, UiNode::text("5")?)?
            .with(1, UiNode::text("6")?)?
            .with(1, UiNode::text("-")?)
    }
}

/// Note app: title input, body text, and bullet list.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoteUi;

impl UiTreeSource for NoteUi {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        UiTree::empty()
            .with(0, UiNode::input("Title", 1)?)?
            .with(0, UiNode::text("Ideas for the weekend")?)?
            .with(0, UiNode::list("")?)?
            .with(1, UiNode::text("Hike the ridge trail")?)?
            .with(1, UiNode::text("Bake pancakes")?)?
            .with(0, UiNode::action("+ Bullet", 2)?)
    }
}

/// System settings app: grouped read-only preferences.
#[derive(Clone, Copy, Debug, Default)]
pub struct SettingsUi;

impl UiTreeSource for SettingsUi {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        UiTree::empty()
            .with(0, UiNode::list("Appearance")?)?
            .with(1, UiNode::text("Theme: Calm Light")?)?
            .with(1, UiNode::text("Rail: Expanded")?)?
            .with(0, UiNode::list("Privacy")?)?
            .with(1, UiNode::text("Intent engine: Offline")?)?
            .with(1, UiNode::text("Web search: Internet-Only")?)
    }
}

/// Isolated web search results app showing its query.
#[derive(Clone, Copy, Debug)]
pub struct WebResultsUi<'a> {
    query: &'a str,
}

impl<'a> WebResultsUi<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(query: &'a str) -> Self {
        Self { query }
    }
}

impl UiTreeSource for WebResultsUi<'_> {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        UiTree::empty()
            .with(0, UiNode::Text(UiText::parse(clipped(self.query))?))?
            .with(0, UiNode::list("Results")?)?
            .with(1, UiNode::text("Isolated broker results")?)?
            .with(0, UiNode::action("Open in Browser", 3)?)
    }
}

/// Background job app rendering its structured [`TaskStatus`].
#[derive(Clone, Copy, Debug)]
pub struct BackgroundJobUi {
    status: TaskStatus,
}

impl BackgroundJobUi {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(status: TaskStatus) -> Self {
        Self { status }
    }
}

impl UiTreeSource for BackgroundJobUi {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        let tree = UiTree::empty();
        match self.status {
            TaskStatus::InProgress { done, total } => tree.with(
                0,
                UiNode::Progress {
                    done: done.min(total.max(1)),
                    total: total.max(1),
                },
            ),
            TaskStatus::Done => tree.with(0, UiNode::text("Completed")?),
            TaskStatus::Error => tree
                .with(0, UiNode::text("Failed")?)?
                .with(0, UiNode::action("Retry Connection", 4)?),
            TaskStatus::PendingInput => tree
                .with(0, UiNode::text("Waiting for your confirmation")?)?
                .with(0, UiNode::action("Confirm & Continue", 5)?),
            TaskStatus::Idle => tree.with(0, UiNode::text("Idle")?),
        }
    }
}

/// App-side [`UiTreeSource`] for one workspace task: selects the task's app once and decorates
/// it with a [`HeadedUiTree`] carrying the app label.
#[derive(Clone, Copy, Debug)]
pub struct TaskUiTreeSource<'a> {
    task: &'a TaskEntry,
}

impl<'a> TaskUiTreeSource<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(task: &'a TaskEntry) -> Self {
        Self { task }
    }
}

impl UiTreeSource for TaskUiTreeSource<'_> {
    fn ui_tree(&mut self) -> Result<UiTree, UiFault> {
        let title = UiText::parse(self.task.kind().label())?;
        match self.task.kind() {
            TaskKind::Spreadsheet => HeadedUiTree::new(SpreadsheetUi, title).ui_tree(),
            TaskKind::Calculator => {
                HeadedUiTree::new(CalculatorUi::with_expression(self.task.detail()), title)
                    .ui_tree()
            }
            TaskKind::Note => HeadedUiTree::new(NoteUi, title).ui_tree(),
            TaskKind::Settings => HeadedUiTree::new(SettingsUi, title).ui_tree(),
            TaskKind::WebResults => {
                HeadedUiTree::new(WebResultsUi::new(self.task.detail()), title).ui_tree()
            }
            TaskKind::BackgroundJob => {
                HeadedUiTree::new(BackgroundJobUi::new(self.task.status()), title).ui_tree()
            }
        }
    }
}

/// Longest prefix of `text` fitting a [`UiText`] and ending on a UTF-8 character boundary.
fn clipped(text: &str) -> &str {
    let mut end = text.len().min(MAX_UI_TEXT_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[cfg(test)]
mod tests {
    use badger_compositor::{
        BoundedUiTree, CapabilityGatedUiTree, FakeUiTreeSource, FrozenUiTree, SurfaceGrant,
        UiLimits,
    };
    use badger_workspace::TaskId;

    use super::*;

    fn compositor_side<S: UiTreeSource>(app: S, grant: SurfaceGrant) -> Result<UiTree, UiFault> {
        CapabilityGatedUiTree::new(
            BoundedUiTree::new(FrozenUiTree::new(app), UiLimits::compositor_default()),
            grant,
        )
        .ui_tree()
    }

    #[test]
    fn every_task_kind_publishes_a_headed_tree_accepted_by_the_compositor_stack() {
        let kinds = [
            (TaskKind::Spreadsheet, TaskStatus::Idle),
            (TaskKind::Calculator, TaskStatus::Idle),
            (TaskKind::Note, TaskStatus::Idle),
            (TaskKind::Settings, TaskStatus::Idle),
            (TaskKind::WebResults, TaskStatus::Done),
            (
                TaskKind::BackgroundJob,
                TaskStatus::InProgress { done: 2, total: 5 },
            ),
            (TaskKind::BackgroundJob, TaskStatus::Error),
            (TaskKind::BackgroundJob, TaskStatus::PendingInput),
        ];
        for (i, (kind, status)) in kinds.into_iter().enumerate() {
            let task = TaskEntry::new(
                TaskId::new(i as u16 + 1),
                kind,
                "Demo",
                "Rezept Pfannkuchen mit Ahornsirup und frischen Beeren",
                status,
            );
            let tree = compositor_side(TaskUiTreeSource::new(&task), SurfaceGrant::DeclarativeOnly)
                .unwrap_or_else(|f| panic!("{kind:?} rejected: {f}"));
            assert_eq!(
                tree.get(0).unwrap().node(),
                UiNode::heading(kind.label()).unwrap()
            );
            assert!(tree.len() >= 2);
            assert_eq!(tree.media_count(), 0);
        }
    }

    #[test]
    fn declarative_only_stack_rejects_media_surface_requests() {
        let media = UiTree::empty()
            .with(
                0,
                UiNode::MediaSurface {
                    surface_id: 9,
                    width: 64,
                    height: 48,
                },
            )
            .unwrap();
        assert_eq!(
            compositor_side(FakeUiTreeSource::new(media), SurfaceGrant::DeclarativeOnly)
                .unwrap_err(),
            UiFault::MediaSurfaceDenied { surface_id: 9 }
        );
        assert_eq!(
            compositor_side(FakeUiTreeSource::new(media), SurfaceGrant::Media).unwrap(),
            media
        );
    }
}
