//! Workspace app cards (`Home`, `SingleFocus`, `Fullscreen`, 2-Slot `Split`) and ADR-001
//! declarative [`UiTree`] card bodies — composed strictly from immutable [`Drawable`] objects
//! and decorators.

use badger_abi::TaskStatus;
use badger_workspace::{SplitSlot, TaskEntry, WorkspaceLayout};

use super::RenderLayer;
use crate::font::{
    BitmapFont, FilledDisc, ProgressDots, RoundedBox, RoundedOutline,
};
use crate::scene::{DesktopLayoutMetrics, DesktopScene, NavFocus, RESIZE_GRIP_SIZE};
use crate::surface::{ClippedFramebuffer, Color, Drawable, Framebuffer, Rect};
use crate::theme::DesktopTheme;
use crate::ui::{MediaSurfaceSource, UiFault, UiLayout, UiNode, UiTree, UI_TABLE_ROW_HEIGHT};

/// Height of the compositor-owned card header (title chrome).
const CARD_HEADER_HEIGHT: u32 = 30;
/// Bottom padding strip of the card body above the lower frame edge.
const CARD_BODY_BOTTOM_INSET: u32 = 8;

/// Base [`Drawable`] filling `rect` with a solid or alpha-blended `color`.
#[derive(Clone, Copy, Debug)]
pub(super) struct FilledBox {
    rect: Rect,
    color: Color,
}

impl FilledBox {
    pub(super) const fn new(rect: Rect, color: Color) -> Self {
        Self { rect, color }
    }
}

impl Drawable for FilledBox {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        fb.fill_rect(self.rect, self.color);
    }
}

/// [`Drawable`] decorator adding a crisp 1px sharp-cornered border around `rect`.
#[derive(Clone, Copy, Debug)]
pub(super) struct SharpBordered<D> {
    origin: D,
    rect: Rect,
    color: Color,
}

impl<D> SharpBordered<D> {
    pub(super) const fn new(origin: D, rect: Rect, color: Color) -> Self {
        Self {
            origin,
            rect,
            color,
        }
    }
}

impl<D: Drawable> Drawable for SharpBordered<D> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        self.origin.draw(fb);
        if self.rect.is_empty() || self.color.alpha() == 0 {
            return;
        }
        fb.fill_rect(
            Rect::new(self.rect.x(), self.rect.y(), self.rect.width(), 1),
            self.color,
        );
        if self.rect.height() > 1 {
            fb.fill_rect(
                Rect::new(
                    self.rect.x(),
                    self.rect.bottom().saturating_sub(1),
                    self.rect.width(),
                    1,
                ),
                self.color,
            );
        }
        let side_h = self.rect.height().saturating_sub(2);
        if side_h > 0 {
            let side_y = self.rect.y().saturating_add(1);
            fb.fill_rect(Rect::new(self.rect.x(), side_y, 1, side_h), self.color);
            if self.rect.width() > 1 {
                fb.fill_rect(
                    Rect::new(self.rect.right().saturating_sub(1), side_y, 1, side_h),
                    self.color,
                );
            }
        }
    }
}

/// Visual focus emphasis of a rendered workspace app card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CardFocus {
    Focused,
    Unfocused,
}

impl CardFocus {
    const fn from_nav(nav: NavFocus) -> Self {
        match nav {
            NavFocus::NavApp => Self::Focused,
            NavFocus::Typing | NavFocus::NavStatus | NavFocus::NavSearch | NavFocus::NavTasks => {
                Self::Unfocused
            }
        }
    }

    const fn for_split_slot(nav: NavFocus, active: SplitSlot, slot: SplitSlot) -> Self {
        match (nav, active, slot) {
            (NavFocus::NavApp, SplitSlot::Left, SplitSlot::Left)
            | (NavFocus::NavApp, SplitSlot::Right, SplitSlot::Right) => Self::Focused,
            _ => Self::Unfocused,
        }
    }

    const fn border_color(self, theme: DesktopTheme) -> Color {
        match self {
            Self::Focused => theme.accent,
            Self::Unfocused => theme.card_border,
        }
    }

    const fn grip_color(self, theme: DesktopTheme) -> Color {
        match self {
            Self::Focused => theme.accent,
            Self::Unfocused => theme.text_muted,
        }
    }
}

/// Immutable [`Drawable`] painting the serene empty Home card.
#[derive(Clone, Copy)]
struct HomeCard {
    rect: Rect,
    theme: DesktopTheme,
}

impl HomeCard {
    const fn new(rect: Rect, theme: DesktopTheme) -> Self {
        Self { rect, theme }
    }
}

impl Drawable for HomeCard {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        RoundedBox::new(self.rect, 14, self.theme.card_bg).draw(fb);
        RoundedOutline::new(self.rect, 14, self.theme.card_border).draw(fb);

        let mut clipped = ClippedFramebuffer::new(fb, self.rect.inset(4));
        let font = BitmapFont::new();
        font.draw_text(
            &mut clipped,
            self.rect.x().saturating_add(18),
            self.rect.y().saturating_add(18),
            "BADGER OS",
            self.theme.text,
            2,
        );
        font.draw_text(
            &mut clipped,
            self.rect.x().saturating_add(18),
            self.rect.y().saturating_add(40),
            "TYPE WHAT YOU WANT TO DO",
            self.theme.text_soft,
            1,
        );
    }
}

/// [`Drawable`] decorator painting a task card's clipped header chrome, title, detail, and
/// progress dots inside `rect.inset(1)`.
#[derive(Clone, Copy)]
struct TaskCardBody<'a, D> {
    origin: D,
    rect: Rect,
    task: &'a TaskEntry,
    theme: DesktopTheme,
}

impl<'a, D> TaskCardBody<'a, D> {
    const fn new(origin: D, rect: Rect, task: &'a TaskEntry, theme: DesktopTheme) -> Self {
        Self {
            origin,
            rect,
            task,
            theme,
        }
    }
}

impl<D: Drawable> Drawable for TaskCardBody<'_, D> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        self.origin.draw(fb);

        let mut clipped = ClippedFramebuffer::new(fb, self.rect.inset(1));
        let header_h = CARD_HEADER_HEIGHT.min(self.rect.height());
        let header = Rect::new(self.rect.x(), self.rect.y(), self.rect.width(), header_h);
        clipped.fill_rect(header, self.theme.card_chrome_bg);
        clipped.fill_rect(
            Rect::new(
                self.rect.x(),
                header.bottom().saturating_sub(1),
                self.rect.width(),
                1,
            ),
            self.theme.border_soft,
        );

        let font = BitmapFont::new();
        font.draw_text(
            &mut clipped,
            self.rect.x().saturating_add(12),
            self.rect.y().saturating_add(11),
            self.task.title(),
            self.theme.text,
            1,
        );

        if !self.task.detail().is_empty() && self.rect.height() > header_h.saturating_add(24) {
            font.draw_text(
                &mut clipped,
                self.rect.x().saturating_add(12),
                header.bottom().saturating_add(14),
                self.task.detail(),
                self.theme.text_soft,
                1,
            );
        }

        if let TaskStatus::InProgress { done, total } = self.task.status() {
            ProgressDots::new(
                self.rect.x().saturating_add(16),
                header.bottom().saturating_add(36),
                done,
                total,
                self.theme.accent,
                self.theme.dot_empty,
            )
            .draw(&mut clipped);
        }
    }
}

/// [`Drawable`] decorator painting a crisp right-angled resize triangle in the bottom-right
/// corner of an app card (1px inset from the card frame).
#[derive(Clone, Copy, Debug)]
struct ResizeGripCorner<D> {
    origin: D,
    rect: Rect,
    color: Color,
}

impl<D> ResizeGripCorner<D> {
    const fn new(origin: D, rect: Rect, color: Color) -> Self {
        Self {
            origin,
            rect,
            color,
        }
    }
}

impl<D: Drawable> Drawable for ResizeGripCorner<D> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        self.origin.draw(fb);
        let inner = self.rect.inset(1);
        let grip = inner.bottom_right_corner(RESIZE_GRIP_SIZE.saturating_sub(2));
        let side = grip.width().min(grip.height());
        if side < 2 || self.color.alpha() == 0 {
            return;
        }
        let mut row = 0u32;
        while row < side {
            let span = row.saturating_add(1);
            let x = grip.right().saturating_sub(span);
            let y = grip.bottom().saturating_sub(side).saturating_add(row);
            fb.fill_rect(Rect::new(x, y, span, 1), self.color);
            row += 1;
        }
    }
}

/// Immutable facade composing a sharp-framed app task card with a bottom-right resize triangle
/// via [`Drawable`] decorators.
#[derive(Clone, Copy)]
struct TaskCard<'a> {
    inner: ResizeGripCorner<TaskCardBody<'a, SharpBordered<FilledBox>>>,
}

impl<'a> TaskCard<'a> {
    const fn new(rect: Rect, task: &'a TaskEntry, theme: DesktopTheme, focus: CardFocus) -> Self {
        Self {
            inner: ResizeGripCorner::new(
                TaskCardBody::new(
                    SharpBordered::new(
                        FilledBox::new(rect, theme.card_bg),
                        rect,
                        focus.border_color(theme),
                    ),
                    rect,
                    task,
                    theme,
                ),
                rect,
                focus.grip_color(theme),
            ),
        }
    }
}

impl Drawable for TaskCard<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        self.inner.draw(fb);
    }
}

/// [`RenderLayer`] decorator painting the workspace stage (`Home`, `SingleFocus`, `Fullscreen`,
/// or 50/50 2-Slot `Split`).
#[derive(Clone, Copy, Debug)]
pub struct WorkspaceCardsLayer<L> {
    origin: L,
}

impl<L> WorkspaceCardsLayer<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }
}

impl<L: RenderLayer> RenderLayer for WorkspaceCardsLayer<L> {
    fn paint<F: Framebuffer>(
        &self,
        scene: &DesktopScene<'_>,
        metrics: &DesktopLayoutMetrics,
        fb: &mut F,
    ) {
        self.origin.paint(scene, metrics, fb);
        let ws = scene.workspace();
        let theme = scene.theme();
        let nav = scene.chrome().nav_focus();

        let stage = metrics.stage();
        match ws.layout() {
            WorkspaceLayout::Empty => HomeCard::new(stage.primary_card(), theme).draw(fb),
            WorkspaceLayout::SingleFocus(id) | WorkspaceLayout::Fullscreen(id) => {
                if let Some(task) = ws.task(id) {
                    TaskCard::new(stage.primary_card(), task, theme, CardFocus::from_nav(nav))
                        .draw(fb);
                } else {
                    HomeCard::new(stage.primary_card(), theme).draw(fb);
                }
            }
            WorkspaceLayout::Split {
                left,
                right,
                active,
            } => {
                if let Some(left_task) = ws.task(left) {
                    TaskCard::new(
                        stage.primary_card(),
                        left_task,
                        theme,
                        CardFocus::for_split_slot(nav, active, SplitSlot::Left),
                    )
                    .draw(fb);
                }
                if let (Some(right_rect), Some(right_task)) =
                    (stage.split_right_card(), ws.task(right))
                {
                    TaskCard::new(
                        right_rect,
                        right_task,
                        theme,
                        CardFocus::for_split_slot(nav, active, SplitSlot::Right),
                    )
                    .draw(fb);
                }
            }
        }
    }
}

/// Body area of the card currently showing a [`crate::scene::UiFrame`]'s task: below the
/// compositor-owned header and above the bottom inset.
#[derive(Clone, Copy)]
pub struct CardBody<'s> {
    scene: &'s DesktopScene<'s>,
    metrics: &'s DesktopLayoutMetrics,
}

impl<'s> CardBody<'s> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(scene: &'s DesktopScene<'s>, metrics: &'s DesktopLayoutMetrics) -> Self {
        Self { scene, metrics }
    }

    /// Body rectangle, or `None` when the frame's task is not visible.
    #[must_use]
    pub fn rect(&self) -> Option<Rect> {
        let frame = self.scene.ui_frame()?;
        let stage = self.metrics.stage();
        let card = match self.scene.workspace().layout() {
            WorkspaceLayout::SingleFocus(id) | WorkspaceLayout::Fullscreen(id)
                if id == frame.task() =>
            {
                stage.primary_card()
            }
            WorkspaceLayout::Split { left, .. } if left == frame.task() => stage.primary_card(),
            WorkspaceLayout::Split { right, .. } if right == frame.task() => {
                stage.split_right_card()?
            }
            _ => return None,
        };
        let header_h = CARD_HEADER_HEIGHT.min(card.height());
        let body = Rect::new(
            card.x().saturating_add(1),
            card.y().saturating_add(header_h),
            card.width().saturating_sub(2),
            card.height()
                .saturating_sub(header_h.saturating_add(CARD_BODY_BOTTOM_INSET)),
        );
        (!body.is_empty()).then_some(body)
    }
}

/// Immutable [`Drawable`] rendering a validated ADR-001 [`UiTree`] inside `body`.
#[derive(Clone, Copy)]
struct UiTreeCanvas<'a> {
    tree: &'a UiTree,
    body: Rect,
    media: Option<&'a dyn MediaSurfaceSource>,
    theme: DesktopTheme,
}

impl<'a> UiTreeCanvas<'a> {
    const fn new(
        tree: &'a UiTree,
        body: Rect,
        media: Option<&'a dyn MediaSurfaceSource>,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            tree,
            body,
            media,
            theme,
        }
    }
}

impl Drawable for UiTreeCanvas<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let rects = UiLayout::new(self.tree, self.body).rects();
        let font = BitmapFont::new();
        for (i, element) in self.tree.elements().enumerate() {
            let Some(r) = rects.get(i) else {
                continue;
            };
            if r.is_empty() {
                continue;
            }
            let parent = self
                .tree
                .parent_of(i)
                .and_then(|p| self.tree.get(p))
                .map(|p| p.node());
            match element.node() {
                UiNode::Heading(text) => {
                    font.draw_text(
                        fb,
                        r.x(),
                        r.y().saturating_add(2),
                        text.as_str(),
                        self.theme.text,
                        2,
                    );
                }
                UiNode::Text(text) => match parent {
                    Some(UiNode::Table { columns }) => {
                        let header_row = self
                            .tree
                            .parent_of(i)
                            .is_some_and(|p| i.saturating_sub(p + 1) < usize::from(columns));
                        fb.fill_rect(
                            Rect::new(r.x(), r.bottom().saturating_sub(1), r.width(), 1),
                            self.theme.border_soft,
                        );
                        let mut cell = ClippedFramebuffer::new(&mut *fb, r);
                        font.draw_text(
                            &mut cell,
                            r.x().saturating_add(4),
                            r.y().saturating_add(5),
                            text.as_str(),
                            if header_row {
                                self.theme.text
                            } else {
                                self.theme.text_soft
                            },
                            1,
                        );
                    }
                    Some(UiNode::List(_)) => {
                        FilledDisc::new(
                            r.x().saturating_add(2),
                            r.y().saturating_add(5),
                            2,
                            self.theme.accent,
                        )
                        .draw(fb);
                        font.draw_text(
                            fb,
                            r.x().saturating_add(10),
                            r.y().saturating_add(2),
                            text.as_str(),
                            self.theme.text_soft,
                            1,
                        );
                    }
                    _ => {
                        font.draw_text(
                            fb,
                            r.x(),
                            r.y().saturating_add(2),
                            text.as_str(),
                            self.theme.text_soft,
                            1,
                        );
                    }
                },
                UiNode::Action { label, .. } => {
                    RoundedBox::new(r, 6, self.theme.accent_soft).draw(fb);
                    font.draw_text(
                        fb,
                        r.x().saturating_add(8),
                        r.y().saturating_add(7),
                        label.as_str(),
                        self.theme.accent,
                        1,
                    );
                }
                UiNode::Input { placeholder, .. } => {
                    RoundedBox::new(r, 6, self.theme.card_subtle_bg).draw(fb);
                    RoundedOutline::new(r, 6, self.theme.border_soft).draw(fb);
                    font.draw_text(
                        fb,
                        r.x().saturating_add(8),
                        r.y().saturating_add(8),
                        placeholder.as_str(),
                        self.theme.text_muted,
                        1,
                    );
                }
                UiNode::Progress { done, total } => {
                    ProgressDots::new(
                        r.x().saturating_add(4),
                        r.y().saturating_add(6),
                        done,
                        total,
                        self.theme.accent,
                        self.theme.dot_empty,
                    )
                    .draw(fb);
                }
                UiNode::List(label) => {
                    font.draw_text(
                        fb,
                        r.x(),
                        r.y().saturating_add(2),
                        label.as_str(),
                        self.theme.text_muted,
                        1,
                    );
                }
                UiNode::Table { .. } => {
                    let header_band =
                        Rect::new(r.x(), r.y(), r.width(), UI_TABLE_ROW_HEIGHT).intersect(r);
                    fb.fill_rect(header_band, self.theme.card_chrome_bg);
                    RoundedOutline::new(r, 4, self.theme.border_soft).draw(fb);
                }
                UiNode::MediaSurface { surface_id, .. } => {
                    let mut region = ClippedFramebuffer::new(&mut *fb, r);
                    match self.media {
                        Some(source) => {
                            for py in r.y()..r.bottom() {
                                for px in r.x()..r.right() {
                                    let local = source.sample(surface_id, px - r.x(), py - r.y());
                                    region.put_pixel(px, py, local);
                                }
                            }
                        }
                        None => {
                            region.fill_rect(r, self.theme.card_subtle_bg);
                            font.draw_text(
                                &mut region,
                                r.x().saturating_add(6),
                                r.y().saturating_add(6),
                                "MEDIA",
                                self.theme.text_muted,
                                1,
                            );
                        }
                    }
                }
            }
        }
    }
}

/// Immutable [`Drawable`] rendering a compositor-owned rejection notice when an app's [`UiTree`]
/// violates capability or budget policy.
#[derive(Clone, Copy)]
struct UiRejectionNotice {
    body: Rect,
    fault: UiFault,
    theme: DesktopTheme,
}

impl UiRejectionNotice {
    const fn new(body: Rect, fault: UiFault, theme: DesktopTheme) -> Self {
        Self { body, fault, theme }
    }
}

impl Drawable for UiRejectionNotice {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let notice = Rect::new(
            self.body.x().saturating_add(12),
            self.body.y().saturating_add(12),
            self.body.width().saturating_sub(24),
            40,
        )
        .intersect(self.body);
        RoundedBox::new(notice, 8, self.theme.err_bg).draw(fb);
        RoundedOutline::new(notice, 8, self.theme.err_border).draw(fb);
        let font = BitmapFont::new();
        let mut inner = ClippedFramebuffer::new(fb, notice.inset(2));
        font.draw_text(
            &mut inner,
            notice.x().saturating_add(10),
            notice.y().saturating_add(9),
            "UI REJECTED BY COMPOSITOR",
            self.theme.err,
            1,
        );
        font.draw_text(
            &mut inner,
            notice.x().saturating_add(10),
            notice.y().saturating_add(23),
            self.fault.label(),
            self.theme.text_soft,
            1,
        );
    }
}

/// [`RenderLayer`] decorator painting a task's declarative ADR-001 [`UiTree`] inside its card body.
#[derive(Clone, Copy, Debug)]
pub struct UiTreeLayer<L> {
    origin: L,
}

impl<L> UiTreeLayer<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }
}

impl<L: RenderLayer> RenderLayer for UiTreeLayer<L> {
    fn paint<F: Framebuffer>(
        &self,
        scene: &DesktopScene<'_>,
        metrics: &DesktopLayoutMetrics,
        fb: &mut F,
    ) {
        self.origin.paint(scene, metrics, fb);
        let (Some(frame), Some(body)) = (scene.ui_frame(), CardBody::new(scene, metrics).rect())
        else {
            return;
        };
        let theme = scene.theme();
        let mut clipped = ClippedFramebuffer::new(fb, body);
        clipped.fill_rect(body, theme.card_bg);
        match frame.content() {
            Ok(tree) => UiTreeCanvas::new(tree, body, frame.media(), theme).draw(&mut clipped),
            Err(fault) => UiRejectionNotice::new(body, fault, theme).draw(&mut clipped),
        }
    }
}
