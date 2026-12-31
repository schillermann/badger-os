//! Workspace app cards (`Home`, `SingleFocus`, `Fullscreen`, 2-Slot `Split`) and ADR-001
//! declarative [`UiTree`] card bodies — composed strictly from immutable [`Drawable`] objects
//! and decorators.

use badger_abi::TaskStatus;
use badger_workspace::{SplitSlot, TaskEntry, WorkspaceLayout};

use super::RenderLayer;
use crate::font::{
    FilledDisc, Font, ProgressDots, RoundedBox, RoundedOutline, SystemFont, TextRun,
};
use crate::hud::{GameHudLayout, GameHudPainter, HUD_BG};
use crate::scene::{
    CardTags, DesktopLayoutMetrics, DesktopScene, HeaderItem, HeaderLayout, NavFocus,
};
use crate::surface::{ClippedFramebuffer, Color, Drawable, Framebuffer, Rect};
use crate::theme::{DesktopTheme, UiScale};
use crate::ui::{
    CardUiLayout, MediaSurfaceSource, SoftWrap, TextLineStyle, UiFault, UiGeometry, UiNode, UiTree,
    UI_TABLE_ROW_HEIGHT,
};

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
    thickness: u32,
}

impl<D> SharpBordered<D> {
    pub(super) const fn with_thickness(
        origin: D,
        rect: Rect,
        color: Color,
        thickness: u32,
    ) -> Self {
        Self {
            origin,
            rect,
            color,
            thickness,
        }
    }

    pub(super) const fn new(origin: D, rect: Rect, color: Color) -> Self {
        Self::with_thickness(origin, rect, color, 1)
    }
}

impl<D: Drawable> Drawable for SharpBordered<D> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        self.origin.draw(fb);
        if self.rect.is_empty() || self.color.alpha() == 0 || self.thickness == 0 {
            return;
        }
        let mut ring = 0u32;
        while ring < self.thickness {
            let r = self.rect.inset(ring);
            if r.is_empty() {
                break;
            }
            fb.fill_rect(Rect::new(r.x(), r.y(), r.width(), 1), self.color);
            if r.height() > 1 {
                fb.fill_rect(
                    Rect::new(r.x(), r.bottom().saturating_sub(1), r.width(), 1),
                    self.color,
                );
            }
            let side_h = r.height().saturating_sub(2);
            if side_h > 0 {
                let side_y = r.y().saturating_add(1);
                fb.fill_rect(Rect::new(r.x(), side_y, 1, side_h), self.color);
                if r.width() > 1 {
                    fb.fill_rect(
                        Rect::new(r.right().saturating_sub(1), side_y, 1, side_h),
                        self.color,
                    );
                }
            }
            ring += 1;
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
    const fn from_nav(nav: NavFocus, search_open: bool) -> Self {
        if search_open {
            return Self::Unfocused;
        }
        match nav {
            NavFocus::Typing => Self::Focused,
            NavFocus::NavStatus | NavFocus::NavTasks | NavFocus::NavHeader => Self::Unfocused,
        }
    }

    const fn for_split_slot(
        nav: NavFocus,
        search_open: bool,
        active: SplitSlot,
        slot: SplitSlot,
    ) -> Self {
        if search_open {
            return Self::Unfocused;
        }
        match (nav, active, slot) {
            (NavFocus::Typing | NavFocus::NavHeader, SplitSlot::Left, SplitSlot::Left)
            | (NavFocus::Typing | NavFocus::NavHeader, SplitSlot::Right, SplitSlot::Right) => {
                Self::Focused
            }
            _ => Self::Unfocused,
        }
    }

    const fn border_color(self, theme: DesktopTheme) -> Color {
        match self {
            Self::Focused => theme.accent,
            Self::Unfocused => theme.card_border,
        }
    }

    const fn border_width(self, theme: DesktopTheme) -> u32 {
        match self {
            Self::Focused => theme.ui_scale().focus_ring_width(),
            Self::Unfocused => 1,
        }
    }

    const fn grip_color(self, theme: DesktopTheme) -> Color {
        match self {
            Self::Focused => theme.accent,
            Self::Unfocused => theme.text_muted,
        }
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
        let header_h = self
            .theme
            .ui_scale()
            .card_header_height()
            .min(self.rect.height());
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

        let font = self.theme.body_font();
        let title_y = self
            .rect
            .y()
            .saturating_add(header_h.saturating_sub(font.line_height()) / 2);
        font.paint_text(
            &mut clipped,
            self.rect.x().saturating_add(12),
            title_y,
            self.task.title(),
            self.theme.text,
        );

        if !self.task.detail().is_empty() && self.rect.height() > header_h.saturating_add(24) {
            font.paint_text(
                &mut clipped,
                self.rect.x().saturating_add(12),
                header.bottom().saturating_add(14),
                self.task.detail(),
                self.theme.text_soft,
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
    size: u32,
    color: Color,
}

impl<D> ResizeGripCorner<D> {
    const fn new(origin: D, rect: Rect, size: u32, color: Color) -> Self {
        Self {
            origin,
            rect,
            size,
            color,
        }
    }
}

impl<D: Drawable> Drawable for ResizeGripCorner<D> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        self.origin.draw(fb);
        let inner = self.rect.inset(1);
        let grip = inner.bottom_right_corner(self.size.saturating_sub(2));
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

/// Named envelope encapsulating the filled card body (`TaskCardBody<FilledBox>`, `R15`).
#[derive(Clone, Copy)]
struct TaskCardSurface<'a> {
    inner: TaskCardBody<'a, FilledBox>,
}

impl<'a> TaskCardSurface<'a> {
    const fn new(rect: Rect, task: &'a TaskEntry, theme: DesktopTheme) -> Self {
        Self {
            inner: TaskCardBody::new(FilledBox::new(rect, theme.card_bg), rect, task, theme),
        }
    }
}

impl Drawable for TaskCardSurface<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        self.inner.draw(fb);
    }
}

/// Immutable facade composing a sharp-framed app task card with a bottom-right resize triangle
/// via [`Drawable`] decorators (depth 2, `R15`).
#[derive(Clone, Copy)]
struct TaskCard<'a> {
    inner: ResizeGripCorner<SharpBordered<TaskCardSurface<'a>>>,
}

impl<'a> TaskCard<'a> {
    const fn new(rect: Rect, task: &'a TaskEntry, theme: DesktopTheme, focus: CardFocus) -> Self {
        let bordered = SharpBordered::with_thickness(
            TaskCardSurface::new(rect, task, theme),
            rect,
            focus.border_color(theme),
            focus.border_width(theme),
        );
        Self {
            inner: ResizeGripCorner::new(
                bordered,
                rect,
                theme.ui_scale().resize_grip_size(),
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
        let search_open = scene.is_search_active();

        let stage = metrics.stage();
        match ws.layout() {
            WorkspaceLayout::Empty => {}
            WorkspaceLayout::SingleFocus(id) | WorkspaceLayout::Fullscreen(id) => {
                if let Some(task) = ws.task(id) {
                    TaskCard::new(
                        stage.primary_card(),
                        task,
                        theme,
                        CardFocus::from_nav(nav, search_open),
                    )
                    .draw(fb);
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
                        CardFocus::for_split_slot(nav, search_open, active, SplitSlot::Left),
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
                        CardFocus::for_split_slot(nav, search_open, active, SplitSlot::Right),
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
        Self::for_task_with_ui_scale(
            self.scene.workspace(),
            self.metrics,
            self.scene.theme().ui_scale(),
            frame.task(),
        )
    }

    /// Body rectangle of `task_id` inside the current workspace layout at native `ui_scale`,
    /// or `None` when not visible.
    #[must_use]
    pub fn for_task_with_ui_scale(
        workspace: &badger_workspace::Workspace,
        metrics: &DesktopLayoutMetrics,
        ui_scale: crate::theme::UiScale,
        task_id: badger_workspace::TaskId,
    ) -> Option<Rect> {
        let stage = metrics.stage();
        let card = match workspace.layout() {
            WorkspaceLayout::SingleFocus(id) | WorkspaceLayout::Fullscreen(id) if id == task_id => {
                stage.primary_card()
            }
            WorkspaceLayout::Split { left, .. } if left == task_id => stage.primary_card(),
            WorkspaceLayout::Split { right, .. } if right == task_id => stage.split_right_card()?,
            _ => return None,
        };
        let header_h = ui_scale.card_header_height().min(card.height());
        let side_inset = ui_scale.focus_ring_width();
        let bottom_inset = ui_scale.resize_grip_size().max(side_inset);
        let body = Rect::new(
            card.x().saturating_add(side_inset),
            card.y().saturating_add(header_h),
            card.width().saturating_sub(side_inset.saturating_mul(2)),
            card.height()
                .saturating_sub(header_h.saturating_add(bottom_inset)),
        );
        (!body.is_empty()).then_some(body)
    }

    /// Body rectangle of `task_id` inside the current workspace layout, or `None` when not visible.
    #[must_use]
    pub fn for_task(
        workspace: &badger_workspace::Workspace,
        metrics: &DesktopLayoutMetrics,
        text_scale: crate::theme::TextScale,
        task_id: badger_workspace::TaskId,
    ) -> Option<Rect> {
        Self::for_task_with_ui_scale(
            workspace,
            metrics,
            crate::theme::UiScale::from_text(text_scale),
            task_id,
        )
    }

    /// Returns the visible header [`Rect`] of `task_id`'s workspace card, if rendered on stage.
    #[must_use]
    pub fn header_for_task(
        workspace: &badger_workspace::Workspace,
        metrics: &DesktopLayoutMetrics,
        task_id: badger_workspace::TaskId,
    ) -> Option<Rect> {
        let stage = metrics.stage();
        let card = match workspace.layout() {
            WorkspaceLayout::SingleFocus(id) | WorkspaceLayout::Fullscreen(id) if id == task_id => {
                stage.primary_card()
            }
            WorkspaceLayout::Split { left, .. } if left == task_id => stage.primary_card(),
            WorkspaceLayout::Split { right, .. } if right == task_id => stage.split_right_card()?,
            _ => return None,
        };
        let header_h = metrics.ui_scale().card_header_height().min(card.height());
        let header = Rect::new(card.x(), card.y(), card.width(), header_h).intersect(card.inset(1));
        (!header.is_empty()).then_some(header)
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

/// Immutable [`Drawable`] painting one bottom-pinned [`UiNode::StatusBar`] chrome strip so app
/// status and shortcuts never blend into document text.
#[derive(Clone, Copy)]
struct StatusBarStrip<'a> {
    rect: Rect,
    text: &'a str,
    theme: DesktopTheme,
}

impl<'a> StatusBarStrip<'a> {
    const fn new(rect: Rect, text: &'a str, theme: DesktopTheme) -> Self {
        Self { rect, text, theme }
    }
}

impl Drawable for StatusBarStrip<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let mut clipped = ClippedFramebuffer::new(fb, self.rect);
        clipped.fill_rect(self.rect, self.theme.card_chrome_bg);
        let font = self.theme.body_font();
        let text_y = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(font.line_height()) / 2);
        let ink = if self.text.starts_with("! ") {
            self.theme.accent
        } else {
            self.theme.text_muted
        };
        font.paint_text(
            &mut clipped,
            self.rect
                .x()
                .saturating_add(self.theme.ui_scale().body_padding()),
            text_y,
            self.text,
            ink,
        );
    }
}

/// Immutable [`Drawable`] painting one interactive tag or `+ Tag` chip inside a card header.
#[derive(Clone, Copy)]
struct HeaderChip<'a> {
    rect: Rect,
    label: &'a str,
    fill: Color,
    ink: Color,
    theme: DesktopTheme,
}

impl<'a> HeaderChip<'a> {
    const fn new(rect: Rect, label: &'a str, fill: Color, ink: Color, theme: DesktopTheme) -> Self {
        Self {
            rect,
            label,
            fill,
            ink,
            theme,
        }
    }
}

impl Drawable for HeaderChip<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        if self.rect.is_empty() {
            return;
        }
        SharpBordered::new(
            FilledBox::new(self.rect, self.fill),
            self.rect,
            self.theme.border_soft,
        )
        .draw(fb);
        let font = self.theme.body_font();
        let text_w = font.measure_width(self.label);
        let text_x = self
            .rect
            .x()
            .saturating_add(self.rect.width().saturating_sub(text_w) / 2);
        let text_y = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(font.line_height()) / 2);
        let mut clipped = ClippedFramebuffer::new(fb, self.rect.inset(1));
        font.paint_text(&mut clipped, text_x, text_y, self.label, self.ink);
    }
}

/// [`Drawable`] decorator painting a crisp keyboard focus frame around any header slot (`Title`,
/// `#tag`, or `+ Tag`), mirroring `FocusedPillTrigger` in `pill.rs`.
#[derive(Clone, Copy)]
struct FocusedChip<D> {
    origin: D,
    rect: Rect,
    theme: DesktopTheme,
}

impl<D> FocusedChip<D> {
    const fn new(origin: D, rect: Rect, theme: DesktopTheme) -> Self {
        Self {
            origin,
            rect,
            theme,
        }
    }
}

impl<D: Drawable> Drawable for FocusedChip<D> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        self.origin.draw(fb);
        if self.rect.is_empty() {
            return;
        }
        SharpBordered::with_thickness(
            NoopDrawable,
            self.rect,
            self.theme.accent,
            self.theme.ui_scale().focus_ring_width(),
        )
        .draw(fb);
    }
}

/// Zero-size [`Drawable`] base so [`FocusedChip`] can frame already-painted chrome (e.g. `Title`).
#[derive(Clone, Copy)]
struct NoopDrawable;

impl Drawable for NoopDrawable {
    fn draw<F: Framebuffer>(&self, _fb: &mut F) {}
}

/// Immutable [`Drawable`] painting compositor-owned interactive tag chips (`#tag`), `+ Tag`/`+`,
/// and keyboard focus ring from the Single-Source-of-Truth [`HeaderLayout`].
#[derive(Clone, Copy)]
struct CardHeaderStrip<'a> {
    header: Rect,
    layout: HeaderLayout,
    tags: CardTags,
    focused: Option<HeaderItem>,
    add_label: &'a str,
    theme: DesktopTheme,
}

impl<'a> CardHeaderStrip<'a> {
    const fn new(
        header: Rect,
        layout: HeaderLayout,
        tags: CardTags,
        focused: Option<HeaderItem>,
        add_label: &'a str,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            header,
            layout,
            tags,
            focused,
            add_label,
            theme,
        }
    }
}

impl Drawable for CardHeaderStrip<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        if self.layout.is_empty() {
            return;
        }
        let mut clipped = ClippedFramebuffer::new(fb, self.header);
        for slot in self.layout.slots() {
            let is_focused = self.focused == Some(slot.item());
            match slot.item() {
                HeaderItem::Title => {
                    if is_focused {
                        FocusedChip::new(NoopDrawable, slot.rect(), self.theme).draw(&mut clipped);
                    }
                }
                HeaderItem::Tag(idx) => {
                    let Some(tag) = self.tags.get(idx) else {
                        continue;
                    };
                    let mut buf = [0u8; 20];
                    buf[0] = b'#';
                    let tb = tag.as_str().as_bytes();
                    let copy_len = tb.len().min(buf.len() - 1);
                    buf[1..1 + copy_len].copy_from_slice(&tb[..copy_len]);
                    let label = core::str::from_utf8(&buf[..1 + copy_len]).unwrap_or("#");
                    let chip = HeaderChip::new(
                        slot.rect(),
                        label,
                        self.theme.accent_soft,
                        self.theme.accent,
                        self.theme,
                    );
                    if is_focused {
                        FocusedChip::new(chip, slot.rect(), self.theme).draw(&mut clipped);
                    } else {
                        chip.draw(&mut clipped);
                    }
                }
                HeaderItem::AddTag => {
                    let label = if self.tags.is_empty() {
                        self.add_label
                    } else {
                        "+"
                    };
                    let chip = HeaderChip::new(
                        slot.rect(),
                        label,
                        self.theme.card_bg,
                        self.theme.text_muted,
                        self.theme,
                    );
                    if is_focused {
                        FocusedChip::new(chip, slot.rect(), self.theme).draw(&mut clipped);
                    } else {
                        chip.draw(&mut clipped);
                    }
                }
            }
        }
    }
}

/// Immutable [`Drawable`] painting data-centric [`UiNode::HeaderMeta`] right-aligned inside the
/// card header chrome without colliding with the left-aligned title or tag chips.
#[derive(Clone, Copy)]
struct CardHeaderMeta<'a> {
    header: Rect,
    min_x: u32,
    meta: &'a str,
    theme: DesktopTheme,
}

impl<'a> CardHeaderMeta<'a> {
    const fn with_min_x(header: Rect, min_x: u32, meta: &'a str, theme: DesktopTheme) -> Self {
        Self {
            header,
            min_x,
            meta,
            theme,
        }
    }

    #[cfg(test)]
    fn new(header: Rect, title: &'a str, meta: &'a str, theme: DesktopTheme) -> Self {
        let min_x = header
            .x()
            .saturating_add(12)
            .saturating_add(theme.body_font().measure_width(title))
            .saturating_add(12);
        Self::with_min_x(header, min_x, meta, theme)
    }
}

impl Drawable for CardHeaderMeta<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        if self.meta.is_empty() {
            return;
        }
        let font = self.theme.body_font();
        let meta_w = font.measure_width(self.meta);
        let right_edge = self.header.right().saturating_sub(12);
        if right_edge <= self.min_x || right_edge - self.min_x < meta_w {
            return;
        }
        let meta_x = right_edge.saturating_sub(meta_w);
        let text_y = self
            .header
            .y()
            .saturating_add(self.header.height().saturating_sub(font.line_height()) / 2);
        let mut clipped = ClippedFramebuffer::new(fb, self.header);
        font.paint_text(
            &mut clipped,
            meta_x,
            text_y,
            self.meta,
            self.theme.text_muted,
        );
    }
}

/// Immutable [`Drawable`] painting soft-wrapped text inside `rect` using the shared [`SoftWrap`]
/// rules of [`SoftWrappedLayout`] and an injected [`Font`].
#[derive(Clone, Copy)]
struct WrappedTextPainter<'a, T> {
    rect: Rect,
    text: &'a str,
    ink: Color,
    font: T,
}

impl<'a, T> WrappedTextPainter<'a, T> {
    const fn new(rect: Rect, text: &'a str, ink: Color, font: T) -> Self {
        Self {
            rect,
            text,
            ink,
            font,
        }
    }
}

impl<T: Font + Copy> Drawable for WrappedTextPainter<'_, T> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let row_step = self.font.line_height().saturating_add(4);
        let mut clipped = ClippedFramebuffer::new(fb, self.rect);
        for slice in SoftWrap::for_font(self.text, self.rect.width(), self.font).lines() {
            let y = self
                .rect
                .y()
                .saturating_add(2)
                .saturating_add((slice.row_index() as u32).saturating_mul(row_step));
            self.font
                .paint_text(&mut clipped, self.rect.x(), y, slice.text(), self.ink);
        }
    }
}

/// Immutable half-open character cursor range `[start..end)` on a [`UiNode::EditableLine`].
#[derive(Clone, Copy)]
struct LineCursor {
    start: usize,
    end: usize,
}

impl LineCursor {
    const fn new(start: u16, end: u16) -> Self {
        Self {
            start: start as usize,
            end: end as usize,
        }
    }

    const fn is_caret(self) -> bool {
        self.start == self.end
    }

    const fn is_block(self) -> bool {
        self.end == self.start.saturating_add(1)
    }

    const fn is_span(self) -> bool {
        self.end > self.start.saturating_add(1)
    }
}

/// Immutable [`Drawable`] painting a crisp vertical accent caret bar without displacing glyphs.
#[derive(Clone, Copy)]
struct CaretBar {
    row: Rect,
    offset_x: u32,
    width: u32,
    height: u32,
    color: Color,
}

impl CaretBar {
    const fn new(row: Rect, offset_x: u32, width: u32, height: u32, color: Color) -> Self {
        Self {
            row,
            offset_x,
            width,
            height,
            color,
        }
    }
}

impl Drawable for CaretBar {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let raw_x = self.row.x().saturating_add(self.offset_x);
        let caret_x = raw_x.saturating_sub(1).max(self.row.x());
        let caret_rect = Rect::new(
            caret_x,
            self.row.y().saturating_add(1),
            self.width,
            self.height.saturating_add(2),
        )
        .intersect(self.row);
        fb.fill_rect(caret_rect, self.color);
    }
}

/// Immutable [`Drawable`] painting a solid accent block cursor cell with an inverted glyph
/// through an injected [`Font`].
#[derive(Clone, Copy)]
struct BlockCursorCell<T> {
    row: Rect,
    offset_x: u32,
    glyph: Option<char>,
    font: T,
    theme: DesktopTheme,
}

impl<T> BlockCursorCell<T> {
    const fn new(
        row: Rect,
        offset_x: u32,
        glyph: Option<char>,
        font: T,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            row,
            offset_x,
            glyph,
            font,
            theme,
        }
    }
}

impl<T: Font> Drawable for BlockCursorCell<T> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let adv = self.font.char_advance(self.glyph.unwrap_or(' '));
        let x = self.row.x().saturating_add(self.offset_x);
        let cell = Rect::new(x, self.row.y(), adv, self.row.height()).intersect(self.row);
        fb.fill_rect(cell, self.theme.accent);
        if let Some(ch) = self.glyph {
            let mut buf = [0u8; 4];
            let ch_str = ch.encode_utf8(&mut buf);
            self.font.paint_text(
                fb,
                x,
                self.row.y().saturating_add(2),
                ch_str,
                self.theme.card_bg,
            );
        }
    }
}

/// Immutable [`Drawable`] painting a soft accent selection span with a crisp `2px` underline.
#[derive(Clone, Copy)]
struct SelectionHighlight {
    row: Rect,
    offset_x: u32,
    span_w: u32,
    theme: DesktopTheme,
}

impl SelectionHighlight {
    const fn new(row: Rect, offset_x: u32, span_w: u32, theme: DesktopTheme) -> Self {
        Self {
            row,
            offset_x,
            span_w,
            theme,
        }
    }
}

impl Drawable for SelectionHighlight {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let x = self.row.x().saturating_add(self.offset_x);
        let sel_rect =
            Rect::new(x, self.row.y(), self.span_w, self.row.height()).intersect(self.row);
        fb.fill_rect(sel_rect, self.theme.accent_soft);
        if sel_rect.height() >= 2 {
            let underline = Rect::new(
                sel_rect.x(),
                sel_rect.bottom().saturating_sub(2),
                sel_rect.width(),
                2,
            );
            fb.fill_rect(underline, self.theme.accent);
        }
    }
}

/// Immutable [`Drawable`] composing soft-wrapped text with a subtle active-line backdrop and
/// [`CaretBar`], [`BlockCursorCell`], or [`SelectionHighlight`] (zero text shifting).
#[derive(Clone, Copy)]
struct EditableLinePainter<'a> {
    rect: Rect,
    text: &'a str,
    style: TextLineStyle,
    cursor: LineCursor,
    theme: DesktopTheme,
}

impl<'a> EditableLinePainter<'a> {
    const fn new(
        rect: Rect,
        text: &'a str,
        style: TextLineStyle,
        cursor: LineCursor,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            rect,
            text,
            style,
            cursor,
            theme,
        }
    }
}

impl Drawable for EditableLinePainter<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let (font, ink) = match self.style {
            TextLineStyle::Heading => (self.theme.heading_font(), self.theme.text),
            TextLineStyle::List => (self.theme.body_font(), self.theme.text_muted),
            TextLineStyle::Body => (self.theme.body_font(), self.theme.text_soft),
        };
        let line_h = font.line_height();
        let row_step = line_h.saturating_add(4);
        let caret_w = (font.char_advance(' ') / 3).max(2);

        fb.fill_rect(self.rect, self.theme.card_subtle_bg);
        let mut clipped = ClippedFramebuffer::new(fb, self.rect);

        for slice in SoftWrap::for_font(self.text, self.rect.width(), font).lines() {
            let row_top = self
                .rect
                .y()
                .saturating_add((slice.row_index() as u32).saturating_mul(row_step));
            let row_rect =
                Rect::new(self.rect.x(), row_top, self.rect.width(), row_step).intersect(self.rect);
            let text_y = row_top.saturating_add(2);
            let run = TextRun::new(slice.text(), font);

            if self.cursor.is_span() {
                let inter_start = self.cursor.start.max(slice.char_start());
                let inter_end = self.cursor.end.min(slice.char_end());
                if inter_start < inter_end {
                    let local_start = inter_start.saturating_sub(slice.char_start());
                    let local_len = inter_end.saturating_sub(inter_start);
                    let start_x = run.advance_range(0, local_start);
                    let span_w = run.advance_range(local_start, local_len);
                    SelectionHighlight::new(row_rect, start_x, span_w, self.theme)
                        .draw(&mut clipped);
                }
            }

            font.paint_text(&mut clipped, self.rect.x(), text_y, slice.text(), ink);

            if self.cursor.is_block() && slice.owns_caret(self.cursor.start) {
                let local_col = self.cursor.start.saturating_sub(slice.char_start());
                let offset_x = run.advance_range(0, local_col);
                BlockCursorCell::new(
                    row_rect,
                    offset_x,
                    slice.text().chars().nth(local_col),
                    font,
                    self.theme,
                )
                .draw(&mut clipped);
            } else if self.cursor.is_caret() && slice.owns_caret(self.cursor.start) {
                let local_col = self.cursor.start.saturating_sub(slice.char_start());
                let offset_x = run.advance_range(0, local_col);
                CaretBar::new(row_rect, offset_x, caret_w, line_h, self.theme.accent)
                    .draw(&mut clipped);
            }
        }
    }
}

/// [`Drawable`] decorator painting a crisp 1px top separator rule along `rect` after `origin`.
#[derive(Clone, Copy)]
struct TopRuled<D> {
    origin: D,
    rect: Rect,
    color: Color,
}

impl<D> TopRuled<D> {
    const fn new(origin: D, rect: Rect, color: Color) -> Self {
        Self {
            origin,
            rect,
            color,
        }
    }
}

impl<D: Drawable> Drawable for TopRuled<D> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        self.origin.draw(fb);
        if !self.rect.is_empty() {
            fb.fill_rect(
                Rect::new(self.rect.x(), self.rect.y(), self.rect.width(), 1),
                self.color,
            );
        }
    }
}

impl Drawable for UiTreeCanvas<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let scale = self.theme.ui_scale();
        let body_font = self.theme.body_font();
        let heading_font = self.theme.heading_font();
        let chrome_font = self.theme.chrome_font();
        let layout = CardUiLayout::with_ui_scale(self.tree, self.body, scale);
        let split_div_x = layout.split_divider_x();
        let rects = layout.rects();
        if let Some(div_x) = split_div_x {
            let pad = scale.body_padding();
            let div_y = self.body.y().saturating_add(pad);
            let div_h = self.body.height().saturating_sub(pad.saturating_mul(2));
            fb.fill_rect(Rect::new(div_x, div_y, 1, div_h), self.theme.border_soft);
        }
        let mut saw_status_bar = false;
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
                    WrappedTextPainter::new(r, text.as_str(), self.theme.text, heading_font)
                        .draw(fb);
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
                        body_font.paint_text(
                            &mut cell,
                            r.x().saturating_add(4),
                            r.y().saturating_add(4),
                            text.as_str(),
                            if header_row {
                                self.theme.text
                            } else {
                                self.theme.text_soft
                            },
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
                        let text_rect = Rect::new(
                            r.x().saturating_add(10),
                            r.y(),
                            r.width().saturating_sub(10),
                            r.height(),
                        );
                        WrappedTextPainter::new(
                            text_rect,
                            text.as_str(),
                            self.theme.text_soft,
                            body_font,
                        )
                        .draw(fb);
                    }
                    _ => {
                        WrappedTextPainter::new(r, text.as_str(), self.theme.text_soft, body_font)
                            .draw(fb);
                    }
                },
                UiNode::Action { label, .. } => match parent {
                    Some(UiNode::ActionGrid { .. }) => {
                        let text = label.as_str();
                        let (fill, outline, fg) = if text == "=" {
                            (self.theme.accent, self.theme.accent, self.theme.card_bg)
                        } else if matches!(
                            text,
                            "/" | "*" | "-" | "+" | "^" | "%" | "C" | "(" | ")" | "<"
                        ) {
                            (
                                self.theme.accent_soft,
                                self.theme.border_soft,
                                self.theme.accent,
                            )
                        } else {
                            (
                                self.theme.card_subtle_bg,
                                self.theme.border_soft,
                                self.theme.text,
                            )
                        };
                        RoundedBox::new(r, 6, fill).draw(fb);
                        RoundedOutline::new(r, 6, outline).draw(fb);
                        let tw = body_font.measure_width(text);
                        let th = body_font.line_height();
                        let tx = r.x().saturating_add(r.width().saturating_sub(tw) / 2);
                        let ty = r.y().saturating_add(r.height().saturating_sub(th) / 2);
                        body_font.paint_text(fb, tx, ty, text, fg);
                    }
                    _ => {
                        RoundedBox::new(r, 6, self.theme.accent_soft).draw(fb);
                        let ty = r
                            .y()
                            .saturating_add(r.height().saturating_sub(body_font.line_height()) / 2);
                        body_font.paint_text(
                            fb,
                            r.x().saturating_add(8),
                            ty,
                            label.as_str(),
                            self.theme.accent,
                        );
                    }
                },
                UiNode::Input { placeholder, .. } => {
                    RoundedBox::new(r, 6, self.theme.card_subtle_bg).draw(fb);
                    RoundedOutline::new(r, 6, self.theme.border_soft).draw(fb);
                    let ty = r
                        .y()
                        .saturating_add(r.height().saturating_sub(body_font.line_height()) / 2);
                    body_font.paint_text(
                        fb,
                        r.x().saturating_add(8),
                        ty,
                        placeholder.as_str(),
                        self.theme.text_muted,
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
                    WrappedTextPainter::new(r, label.as_str(), self.theme.text_muted, body_font)
                        .draw(fb);
                }
                UiNode::Table { .. } => {
                    let table_header_h = body_font.line_height().saturating_add(
                        UI_TABLE_ROW_HEIGHT.saturating_sub(SystemFont::new().line_height()),
                    );
                    let header_band =
                        Rect::new(r.x(), r.y(), r.width(), table_header_h).intersect(r);
                    fb.fill_rect(header_band, self.theme.card_chrome_bg);
                    RoundedOutline::new(r, 4, self.theme.border_soft).draw(fb);
                }
                UiNode::ActionGrid { .. } => {}
                UiNode::MediaSurface {
                    surface_id,
                    width: src_w,
                    height: src_h,
                } => match self.media {
                    Some(source) => {
                        MediaSurfaceBlit::new(r, source, surface_id, src_w, src_h).draw(fb);
                    }
                    None => {
                        let mut region = ClippedFramebuffer::new(&mut *fb, r);
                        region.fill_rect(r, self.theme.card_subtle_bg);
                        chrome_font.paint_text(
                            &mut region,
                            r.x().saturating_add(6),
                            r.y().saturating_add(6),
                            "MEDIA",
                            self.theme.text_muted,
                        );
                    }
                },
                UiNode::StatusBar(text) => {
                    let strip = StatusBarStrip::new(r, text.as_str(), self.theme);
                    if saw_status_bar {
                        strip.draw(fb);
                    } else {
                        TopRuled::new(strip, r, self.theme.border_soft).draw(fb);
                        saw_status_bar = true;
                    }
                }
                UiNode::HeaderMeta(_) => {}
                UiNode::EditableLine {
                    text,
                    style,
                    cursor_start,
                    cursor_end,
                } => {
                    EditableLinePainter::new(
                        r,
                        text.as_str(),
                        style,
                        LineCursor::new(cursor_start, cursor_end),
                        self.theme,
                    )
                    .draw(fb);
                }
            }
        }
    }
}

/// Immutable [`Drawable`] blitting a granted [`MediaSurfaceSource`] into `rect` with 1:1 /
/// integer-multiple fast paths and sharp pixel-box (area-weighted) filtering for fractional
/// desktop scales so 1px HUD strokes stay even and crisp without blurry bilinear softening.
#[derive(Clone, Copy)]
struct MediaSurfaceBlit<'a> {
    rect: Rect,
    source: &'a dyn MediaSurfaceSource,
    surface_id: u32,
    src_w: u16,
    src_h: u16,
}

impl<'a> MediaSurfaceBlit<'a> {
    const fn new(
        rect: Rect,
        source: &'a dyn MediaSurfaceSource,
        surface_id: u32,
        src_w: u16,
        src_h: u16,
    ) -> Self {
        Self {
            rect,
            source,
            surface_id,
            src_w,
            src_h,
        }
    }

    fn load_row(&self, sy: u32, sw: u32, out: &mut [u32]) {
        const SPAN: usize = 512;
        let mut colors = [Color::TRANSPARENT; SPAN];
        let mut x = 0usize;
        let total = sw as usize;
        while x < total {
            let len = (total - x).min(SPAN);
            self.source
                .sample_row(self.surface_id, x as u32, sy, &mut colors[..len]);
            for i in 0..len {
                out[x + i] = colors[i].raw();
            }
            x += len;
        }
    }
}

/// Exact pixel-box coverage tuple `(s0, s1, weight_256)` for destination coordinate `d` in
/// `0..dst` mapping onto source span `0..src`: returns `weight_256 == 0` whenever destination
/// pixel `d` lies completely inside texel `s0` (zero blur), and blends proportionally only on
/// boundary pixels straddling `s0` and `s1`.
#[inline]
const fn pixel_box_axis(d: u32, src: u32, dst: u32) -> (usize, usize, u32) {
    let start = d * src;
    let end = start + src;
    let s0 = start / dst;
    let boundary = (s0 + 1) * dst;
    if end <= boundary || s0 + 1 >= src {
        return (s0 as usize, s0 as usize, 0);
    }
    let s1 = s0 + 1;
    let over = end - boundary;
    let w = (over * 256) / src;
    let clamped = if w > 255 { 255 } else { w };
    (s0 as usize, s1 as usize, clamped)
}

/// Linearly blends two packed `0xAARRGGBB` pixels with weight `w` in `0..=255` (`0 => a`).
#[inline]
const fn lerp_argb(a: u32, b: u32, w: u32) -> u32 {
    if w == 0 || a == b {
        return a;
    }
    let inv = 256 - w;
    let aa = (((a >> 24) & 0xFF) * inv + ((b >> 24) & 0xFF) * w) >> 8;
    let rr = (((a >> 16) & 0xFF) * inv + ((b >> 16) & 0xFF) * w) >> 8;
    let gg = (((a >> 8) & 0xFF) * inv + ((b >> 8) & 0xFF) * w) >> 8;
    let bb = ((a & 0xFF) * inv + (b & 0xFF) * w) >> 8;
    (aa << 24) | (rr << 16) | (gg << 8) | bb
}

fn blit_media_chunk<F: Framebuffer>(
    region: &mut ClippedFramebuffer<&mut F>,
    x: u32,
    y: u32,
    pixels: &[u32],
) {
    if pixels.iter().all(|&px| (px >> 24) != 0) {
        region.blit_row(x, y, pixels);
        return;
    }
    for (i, &px) in pixels.iter().enumerate() {
        if (px >> 24) != 0 {
            region.put_pixel(x + i as u32, y, Color::from_argb_u32(px));
        }
    }
}

impl Drawable for MediaSurfaceBlit<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        if let Some(hud) = self.source.game_hud(self.surface_id) {
            let layout = GameHudLayout::compute_for_hud(
                self.rect,
                u32::from(self.src_w),
                u32::from(self.src_h),
                &hud,
            );
            fb.fill_rect(self.rect, HUD_BG);
            self.blit_pixels(fb, layout.play_rect());
            GameHudPainter::new(layout).paint(fb, &hud);
            return;
        }
        self.blit_pixels(fb, self.rect);
    }
}

impl MediaSurfaceBlit<'_> {
    fn blit_pixels<F: Framebuffer>(&self, fb: &mut F, r: Rect) {
        const CHUNK: usize = 256;
        const MAX_CACHED_SRC_W: usize = 512;

        let dst_w = r.width();
        let dst_h = r.height();
        if dst_w == 0 || dst_h == 0 || self.src_w == 0 || self.src_h == 0 {
            return;
        }
        let sw = u32::from(self.src_w);
        let sh = u32::from(self.src_h);
        let mut region = ClippedFramebuffer::new(fb, r);
        let mut chunk = [0u32; CHUNK];

        // 1:1 fast path using `sample_row`.
        if dst_w == sw && dst_h == sh {
            let mut color_chunk = [Color::TRANSPARENT; CHUNK];
            for py in r.y()..r.bottom() {
                let sy = py - r.y();
                let mut offset = 0u32;
                while offset < dst_w {
                    let len = ((dst_w - offset) as usize).min(CHUNK);
                    self.source
                        .sample_row(self.surface_id, offset, sy, &mut color_chunk[..len]);
                    for i in 0..len {
                        chunk[i] = color_chunk[i].raw();
                    }
                    blit_media_chunk(&mut region, r.x() + offset, py, &chunk[..len]);
                    offset += len as u32;
                }
            }
            return;
        }

        // Exact integer-multiple upscaling fast path (zero blur, razor-sharp pixel blocks).
        if (sw as usize) <= MAX_CACHED_SRC_W && dst_w.is_multiple_of(sw) && dst_h.is_multiple_of(sh)
        {
            let kx = dst_w / sw;
            let ky = dst_h / sh;
            let mut src_row = [0u32; MAX_CACHED_SRC_W];
            let mut last_sy = u32::MAX;
            for py in r.y()..r.bottom() {
                let sy = (py - r.y()) / ky;
                if sy != last_sy {
                    self.load_row(sy, sw, &mut src_row);
                    last_sy = sy;
                }
                let mut offset = 0u32;
                while offset < dst_w {
                    let len = ((dst_w - offset) as usize).min(CHUNK);
                    for (i, slot) in chunk[..len].iter_mut().enumerate() {
                        let sx = (offset + i as u32) / kx;
                        *slot = src_row[sx as usize];
                    }
                    blit_media_chunk(&mut region, r.x() + offset, py, &chunk[..len]);
                    offset += len as u32;
                }
            }
            return;
        }

        // Fractional scaling: sharp pixel-box (area-weighted) filter with 2-row scanline cache.
        if (sw as usize) <= MAX_CACHED_SRC_W {
            let mut row0 = [0u32; MAX_CACHED_SRC_W];
            let mut row1 = [0u32; MAX_CACHED_SRC_W];
            let mut cached_y0 = u32::MAX;
            let mut cached_y1 = u32::MAX;
            for py in r.y()..r.bottom() {
                let (sy0, sy1, wy) = pixel_box_axis(py - r.y(), sh, dst_h);
                let sy0_u = sy0 as u32;
                let sy1_u = sy1 as u32;
                if sy0_u != cached_y0 {
                    if sy0_u == cached_y1 {
                        row0[..sw as usize].copy_from_slice(&row1[..sw as usize]);
                    } else {
                        self.load_row(sy0_u, sw, &mut row0);
                    }
                    cached_y0 = sy0_u;
                }
                if wy != 0 && sy1_u != cached_y1 {
                    self.load_row(sy1_u, sw, &mut row1);
                    cached_y1 = sy1_u;
                }
                let mut offset = 0u32;
                while offset < dst_w {
                    let len = ((dst_w - offset) as usize).min(CHUNK);
                    if wy == 0 {
                        for (i, slot) in chunk[..len].iter_mut().enumerate() {
                            let (sx0, sx1, wx) = pixel_box_axis(offset + i as u32, sw, dst_w);
                            *slot = lerp_argb(row0[sx0], row0[sx1], wx);
                        }
                    } else {
                        for (i, slot) in chunk[..len].iter_mut().enumerate() {
                            let (sx0, sx1, wx) = pixel_box_axis(offset + i as u32, sw, dst_w);
                            let top = lerp_argb(row0[sx0], row0[sx1], wx);
                            let bot = lerp_argb(row1[sx0], row1[sx1], wx);
                            *slot = lerp_argb(top, bot, wy);
                        }
                    }
                    blit_media_chunk(&mut region, r.x() + offset, py, &chunk[..len]);
                    offset += len as u32;
                }
            }
            return;
        }

        for py in r.y()..r.bottom() {
            let sy = ((py - r.y()) * sh) / dst_h;
            let mut last_sx = u32::MAX;
            let mut cached = 0u32;
            let mut offset = 0u32;
            while offset < dst_w {
                let len = ((dst_w - offset) as usize).min(CHUNK);
                for (i, slot) in chunk[..len].iter_mut().enumerate() {
                    let sx = ((offset + i as u32) * sw) / dst_w;
                    if sx != last_sx {
                        cached = self.source.sample(self.surface_id, sx, sy).raw();
                        last_sx = sx;
                    }
                    *slot = cached;
                }
                blit_media_chunk(&mut region, r.x() + offset, py, &chunk[..len]);
                offset += len as u32;
            }
        }
    }
}

/// Fast-path partial render blitting strictly [`UiNode::MediaSurface`] elements inside `body`
/// (clipped to `body`, matching [`UiTreeLayer`]), returning the clipped union [`Rect`] painted.
pub(crate) fn paint_media_only<F: Framebuffer>(
    tree: &UiTree,
    body: Rect,
    ui_scale: UiScale,
    media: &dyn MediaSurfaceSource,
    fb: &mut F,
) -> Option<Rect> {
    let rects = CardUiLayout::with_ui_scale(tree, body, ui_scale).rects();
    let mut clipped = ClippedFramebuffer::new(fb, body);
    let mut dirty: Option<Rect> = None;
    for (i, element) in tree.elements().enumerate() {
        let UiNode::MediaSurface {
            surface_id,
            width,
            height,
        } = element.node()
        else {
            continue;
        };
        let Some(rect) = rects.get(i) else {
            continue;
        };
        let visible = rect.intersect(body);
        if visible.is_empty() {
            continue;
        }
        MediaSurfaceBlit::new(rect, media, surface_id, width, height).draw(&mut clipped);
        dirty = Some(match dirty {
            Some(existing) => existing.union(visible),
            None => visible,
        });
    }
    dirty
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
        let font = self.theme.chrome_font();
        let line_h = font.line_height();
        let notice_h = line_h.saturating_mul(2).saturating_add(22);
        let notice = Rect::new(
            self.body.x().saturating_add(12),
            self.body.y().saturating_add(12),
            self.body.width().saturating_sub(24),
            notice_h,
        )
        .intersect(self.body);
        RoundedBox::new(notice, 8, self.theme.err_bg).draw(fb);
        RoundedOutline::new(notice, 8, self.theme.err_border).draw(fb);
        let mut inner = ClippedFramebuffer::new(fb, notice.inset(2));
        let title_y = notice.y().saturating_add(9);
        font.paint_text(
            &mut inner,
            notice.x().saturating_add(10),
            title_y,
            "UI REJECTED BY COMPOSITOR",
            self.theme.err,
        );
        font.paint_text(
            &mut inner,
            notice.x().saturating_add(10),
            title_y.saturating_add(line_h).saturating_add(5),
            self.fault.label(),
            self.theme.text_soft,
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
        let theme = scene.theme();
        for frame in scene.ui_frames().into_iter().flatten() {
            let Some(body) = CardBody::for_task_with_ui_scale(
                scene.workspace(),
                metrics,
                theme.ui_scale(),
                frame.task(),
            ) else {
                continue;
            };
            let mut clipped = ClippedFramebuffer::new(&mut *fb, body);
            clipped.fill_rect(body, theme.card_bg);
            match frame.content() {
                Ok(tree) => {
                    UiTreeCanvas::new(tree, body, frame.media(), theme).draw(&mut clipped);
                    if let (Some(header), Some(task)) = (
                        CardBody::header_for_task(scene.workspace(), metrics, frame.task()),
                        scene.workspace().task(frame.task()),
                    ) {
                        let meta_node = tree.elements().find_map(|el| match el.node() {
                            UiNode::HeaderMeta(meta) => Some(meta),
                            _ => None,
                        });
                        let meta_str = meta_node.as_ref().map_or("", |meta| meta.as_str());
                        let font = theme.body_font();
                        let meta_w = if meta_str.is_empty() {
                            0
                        } else {
                            font.measure_width(meta_str)
                        };
                        let add_label = scene.chrome().strings().add_tag_label();
                        let header_layout = HeaderLayout::compute(
                            header,
                            task.title(),
                            frame.tags(),
                            meta_w,
                            add_label,
                            font,
                        );
                        let focused_item = (scene.chrome().nav_focus() == NavFocus::NavHeader
                            && scene.workspace().focused_id() == Some(frame.task()))
                        .then(|| scene.chrome().header_item().clamped(frame.tags().len()));
                        CardHeaderStrip::new(
                            header,
                            header_layout,
                            frame.tags(),
                            focused_item,
                            add_label,
                            theme,
                        )
                        .draw(&mut *fb);
                        CardHeaderMeta::with_min_x(
                            header,
                            header_layout.content_right().saturating_add(12),
                            meta_str,
                            theme,
                        )
                        .draw(&mut *fb);
                    }
                }
                Err(fault) => UiRejectionNotice::new(body, fault, theme).draw(&mut clipped),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::surface::FakeFramebuffer;

    #[test]
    fn header_meta_paints_right_aligned_and_editable_line_distinguishes_modes_without_shift() {
        let theme = DesktopTheme::calm_light();
        let rect = Rect::new(0, 0, 240, 20);

        // CardHeaderMeta paints muted metadata right-aligned inside the header.
        let header = Rect::new(0, 0, 240, 30);
        let mut hdr_fb = FakeFramebuffer::<{ 240 * 30 }>::new(240, 30).unwrap();
        hdr_fb.fill_rect(header, theme.card_chrome_bg);
        CardHeaderMeta::new(header, "Notes", "3 lines | 18 words", theme).draw(&mut hdr_fb);
        let mut meta_px = 0u32;
        for y in 0..30 {
            for x in 120..240 {
                if hdr_fb.get_pixel(x, y) == theme.text_muted {
                    meta_px += 1;
                }
            }
        }
        assert!(meta_px > 20);

        // Moving caret in EditableLinePainter from col 0 to col 5 moves ONLY the accent caret;
        // every glyph pixel of "world" (x >= 36) stays at identical coordinates.
        let mut fb_a = FakeFramebuffer::<{ 240 * 20 }>::new(240, 20).unwrap();
        let mut fb_b = FakeFramebuffer::<{ 240 * 20 }>::new(240, 20).unwrap();
        fb_a.fill_rect(rect, theme.card_bg);
        fb_b.fill_rect(rect, theme.card_bg);
        EditableLinePainter::new(
            rect,
            "Hello world",
            TextLineStyle::Body,
            LineCursor::new(0, 0),
            theme,
        )
        .draw(&mut fb_a);
        EditableLinePainter::new(
            rect,
            "Hello world",
            TextLineStyle::Body,
            LineCursor::new(5, 5),
            theme,
        )
        .draw(&mut fb_b);

        // Active line has subtle background tint.
        assert_eq!(fb_a.get_pixel(200, 10), theme.card_subtle_bg);

        let mut world_text_pixels = 0u32;
        for y in 0..20 {
            for x in 36..100 {
                assert_eq!(fb_a.get_pixel(x, y), fb_b.get_pixel(x, y));
                if fb_a.get_pixel(x, y) == theme.text_soft {
                    world_text_pixels += 1;
                }
            }
        }
        assert!(world_text_pixels > 20);
        // Caret moved to column 5 (~x = 29..31).
        assert_eq!(fb_b.get_pixel(29, 4), theme.accent);
        assert_ne!(fb_a.get_pixel(29, 4), theme.accent);

        // Navigate-mode 1-cell block cursor paints solid accent cell + inverted card_bg glyph.
        let mut fb_block = FakeFramebuffer::<{ 240 * 20 }>::new(240, 20).unwrap();
        fb_block.fill_rect(rect, theme.card_bg);
        EditableLinePainter::new(
            rect,
            "Hello world",
            TextLineStyle::Body,
            LineCursor::new(0, 1),
            theme,
        )
        .draw(&mut fb_block);
        let mut inverted_px = 0u32;
        let mut accent_cell_px = 0u32;
        for y in 0..20 {
            for x in 0..6 {
                let px = fb_block.get_pixel(x, y);
                if px == theme.card_bg {
                    inverted_px += 1;
                } else if px == theme.accent {
                    accent_cell_px += 1;
                }
            }
        }
        assert!(inverted_px > 5);
        assert!(accent_cell_px > 20);

        // Soft-wrapped EditableLine paints caret on the 2nd wrapped visual row (y >= 13).
        let narrow = Rect::new(0, 0, 72, 30); // 72 / 6 = 12 chars per row
        let mut fb_wrap = FakeFramebuffer::<{ 72 * 30 }>::new(72, 30).unwrap();
        fb_wrap.fill_rect(narrow, theme.card_bg);
        EditableLinePainter::new(
            narrow,
            "Hello world from Badger",
            TextLineStyle::Body,
            LineCursor::new(15, 15),
            theme,
        )
        .draw(&mut fb_wrap);
        let mut second_row_caret = 0u32;
        for y in 13..28 {
            for x in 0..72 {
                if fb_wrap.get_pixel(x, y) == theme.accent {
                    second_row_caret += 1;
                }
            }
        }
        assert!(second_row_caret >= 10);

        // EditableLinePainter renders genuinely distinct pixels for lowercase vs uppercase text.
        let mut fb_lo = FakeFramebuffer::<{ 120 * 20 }>::new(120, 20).unwrap();
        let mut fb_hi = FakeFramebuffer::<{ 120 * 20 }>::new(120, 20).unwrap();
        let line_box = Rect::new(0, 0, 120, 20);
        fb_lo.fill_rect(line_box, theme.card_bg);
        fb_hi.fill_rect(line_box, theme.card_bg);
        EditableLinePainter::new(
            line_box,
            "hallo welt",
            TextLineStyle::Body,
            LineCursor::new(0, 0),
            theme,
        )
        .draw(&mut fb_lo);
        EditableLinePainter::new(
            line_box,
            "HALLO WELT",
            TextLineStyle::Body,
            LineCursor::new(0, 0),
            theme,
        )
        .draw(&mut fb_hi);
        assert_ne!(fb_lo.pixels(), fb_hi.pixels());
    }

    #[test]
    fn card_header_strip_paints_tag_chips_and_focus_ring_distinctly() {
        use badger_intent::ContentTag;

        let theme = DesktopTheme::calm_light();
        let header = Rect::new(0, 0, 320, 30);
        let tags = CardTags::saved([ContentTag::parse("arbeit").unwrap()]);
        let layout = HeaderLayout::compute(header, "Notiz", tags, 40, "+ Tag", theme.body_font());

        let mut fb_idle = FakeFramebuffer::<{ 320 * 30 }>::new(320, 30).unwrap();
        let mut fb_focus = FakeFramebuffer::<{ 320 * 30 }>::new(320, 30).unwrap();
        fb_idle.fill_rect(header, theme.card_chrome_bg);
        fb_focus.fill_rect(header, theme.card_chrome_bg);

        CardHeaderStrip::new(header, layout, tags, None, "+ Tag", theme).draw(&mut fb_idle);
        CardHeaderStrip::new(
            header,
            layout,
            tags,
            Some(HeaderItem::Tag(0)),
            "+ Tag",
            theme,
        )
        .draw(&mut fb_focus);

        assert_ne!(fb_idle.pixels(), fb_focus.pixels());
        let tag_rect = layout.rect_of(HeaderItem::Tag(0)).unwrap();
        assert_eq!(fb_focus.get_pixel(tag_rect.x(), tag_rect.y()), theme.accent);
    }

    #[test]
    fn pixel_box_axis_keeps_texel_interiors_unblurred_and_blends_only_straddling_edges() {
        // 1.5x upscale (2 source texels -> 3 destination pixels):
        // px 0 covers [0, 2/3] -> 100% inside texel 0 (weight 0).
        assert_eq!(pixel_box_axis(0, 2, 3), (0, 0, 0));
        // px 1 covers [2/3, 4/3] -> 50% texel 0 + 50% texel 1 (weight 128).
        assert_eq!(pixel_box_axis(1, 2, 3), (0, 1, 128));
        // px 2 covers [4/3, 2] -> 100% inside texel 1 (weight 0).
        assert_eq!(pixel_box_axis(2, 2, 3), (1, 1, 0));

        // 50% midpoint blend between black and white -> mid-gray.
        assert_eq!(lerp_argb(0xFF00_0000, 0xFFFF_FFFF, 128), 0xFF7F_7F7F);
        assert_eq!(lerp_argb(0xFF12_3456, 0xFFAB_CDEF, 0), 0xFF12_3456);
    }
}
