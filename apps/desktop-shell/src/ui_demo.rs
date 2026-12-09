//! ADR-001 demo apps: each open task publishes a semantic [`UiTree`] (never pixels) via
//! [`TaskUiTreeSource`]; [`CompositorUiPipeline`] freezes it into a page and reads it back through
//! the trusted compositor's decorator stack ([`BoundedUiTree`] → [`CapabilityGatedUiTree`]).

use badger_abi::TaskStatus;
use badger_compositor::{
    BoundedUiTree, CapabilityGatedUiTree, FrozenUiPage, SurfaceGrant, UiFault, UiLimits, UiNode,
    UiTree, UiTreeSource, MAX_UI_TEXT_BYTES,
};
use badger_workspace::{TaskEntry, TaskKind};

/// App-side [`UiTreeSource`] describing a task's card content as a declarative tree.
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
        let tree = UiTree::empty().with(0, UiNode::heading(self.task.kind().label())?)?;
        match self.task.kind() {
            TaskKind::Spreadsheet => tree
                .with(0, UiNode::Table { columns: 2 })?
                .with(1, UiNode::text("Item")?)?
                .with(1, UiNode::text("EUR")?)?
                .with(1, UiNode::text("Rent")?)?
                .with(1, UiNode::text("950")?)?
                .with(1, UiNode::text("Groceries")?)?
                .with(1, UiNode::text("320")?)?
                .with(1, UiNode::text("Total")?)?
                .with(1, UiNode::text("1270")?)?
                .with(0, UiNode::action("+ Add Row", 1)?),
            TaskKind::Calculator => tree
                .with(0, UiNode::input("42 * 13", 1)?)?
                .with(0, UiNode::text("= 546")?)?
                .with(0, UiNode::Table { columns: 4 })?
                .with(1, UiNode::text("7")?)?
                .with(1, UiNode::text("8")?)?
                .with(1, UiNode::text("9")?)?
                .with(1, UiNode::text("*")?)?
                .with(1, UiNode::text("4")?)?
                .with(1, UiNode::text("5")?)?
                .with(1, UiNode::text("6")?)?
                .with(1, UiNode::text("-")?),
            TaskKind::Note => tree
                .with(0, UiNode::input("Title", 1)?)?
                .with(0, UiNode::text("Ideas for the weekend")?)?
                .with(0, UiNode::list("")?)?
                .with(1, UiNode::text("Hike the ridge trail")?)?
                .with(1, UiNode::text("Bake pancakes")?)?
                .with(0, UiNode::action("+ Bullet", 2)?),
            TaskKind::Settings => tree
                .with(0, UiNode::list("Appearance")?)?
                .with(1, UiNode::text("Theme: Calm Light")?)?
                .with(1, UiNode::text("Rail: Expanded")?)?
                .with(0, UiNode::list("Privacy")?)?
                .with(1, UiNode::text("Intent engine: Offline")?)?
                .with(1, UiNode::text("Web search: Internet-Only")?),
            TaskKind::WebResults => tree
                .with(
                    0,
                    UiNode::text(clipped(self.task.detail(), MAX_UI_TEXT_BYTES))?,
                )?
                .with(0, UiNode::list("Results")?)?
                .with(1, UiNode::text("Isolated broker results")?)?
                .with(0, UiNode::action("Open in Browser", 3)?),
            TaskKind::BackgroundJob => {
                let tree = match self.task.status() {
                    TaskStatus::InProgress { done, total } => tree.with(
                        0,
                        UiNode::Progress {
                            done,
                            total: total.max(1),
                        },
                    )?,
                    TaskStatus::Done => tree.with(0, UiNode::text("Completed")?)?,
                    TaskStatus::Error => tree
                        .with(0, UiNode::text("Failed")?)?
                        .with(0, UiNode::action("Retry Connection", 4)?)?,
                    TaskStatus::PendingInput => tree
                        .with(0, UiNode::text("Waiting for your confirmation")?)?
                        .with(0, UiNode::action("Confirm & Continue", 5)?)?,
                    TaskStatus::Idle => tree.with(0, UiNode::text("Idle")?)?,
                };
                Ok(tree)
            }
        }
    }
}

/// Longest prefix of `text` within `max` bytes ending on a UTF-8 character boundary.
fn clipped(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Trusted compositor-side pipeline: app writes a [`FrozenUiPage`]; the compositor reads it
/// back strictly through [`BoundedUiTree`] and [`CapabilityGatedUiTree`].
#[derive(Clone, Copy, Debug)]
pub struct CompositorUiPipeline {
    limits: UiLimits,
    grant: SurfaceGrant,
}

impl CompositorUiPipeline {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(limits: UiLimits, grant: SurfaceGrant) -> Self {
        Self { limits, grant }
    }

    /// Validated tree for `writer`'s published UI, or the rejection reason.
    pub fn accept<S: UiTreeSource>(&self, writer: S) -> Result<UiTree, UiFault> {
        let page = FrozenUiPage::freeze(writer)?;
        CapabilityGatedUiTree::new(BoundedUiTree::new(page.reader(), self.limits), self.grant)
            .ui_tree()
    }
}

impl Default for CompositorUiPipeline {
    fn default() -> Self {
        Self::new(
            UiLimits::compositor_default(),
            SurfaceGrant::DeclarativeOnly,
        )
    }
}

#[cfg(test)]
mod tests {
    use badger_compositor::FkUiTreeSource;
    use badger_workspace::TaskId;

    use super::*;

    #[test]
    fn every_task_kind_publishes_a_tree_accepted_by_the_compositor_pipeline() {
        let pipeline = CompositorUiPipeline::default();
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
                "Rezept Pfannkuchen",
                status,
            );
            let tree = pipeline
                .accept(TaskUiTreeSource::new(&task))
                .unwrap_or_else(|f| panic!("{kind:?} rejected: {f}"));
            assert!(tree.len() >= 2);
            assert_eq!(tree.media_count(), 0);
        }
    }

    #[test]
    fn declarative_only_pipeline_rejects_media_surface_requests() {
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
            CompositorUiPipeline::default()
                .accept(FkUiTreeSource::new(media))
                .unwrap_err(),
            UiFault::MediaSurfaceDenied { surface_id: 9 }
        );
        let granted = CompositorUiPipeline::new(UiLimits::default(), SurfaceGrant::Media);
        assert_eq!(granted.accept(FkUiTreeSource::new(media)).unwrap(), media);
    }
}
