//! Right-side Live Task Status Rail (`Expanded`, `Hidden`, and temporary `RailPeekLayer`)
//! composed from immutable [`Drawable`] objects and decorators.

use badger_abi::TaskStatus;
use badger_workspace::{RailMode, TaskEntry};

use super::cards::SharpBordered;
use super::RenderLayer;
use crate::font::{FilledDisc, Font, ProgressDots};
use crate::scene::{DesktopLayoutMetrics, DesktopScene, NavFocus};
use crate::surface::{ClippedFramebuffer, Color, Drawable, Framebuffer, Rect};
use crate::theme::DesktopTheme;

/// Visual emphasis of the `1`–`9` shortcut corner badge inside a rail tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NavBadgeStyle {
    Highlighted,
    Muted,
}

impl NavBadgeStyle {
    const fn ink(self, theme: DesktopTheme) -> Color {
        match self {
            Self::Highlighted => theme.accent,
            Self::Muted => theme.text_muted,
        }
    }
}

/// Immutable status-to-color mapping for Active Tasks rail tiles and compact dots.
#[derive(Clone, Copy)]
struct TaskStatusColors {
    background: Color,
    accent: Color,
}

impl TaskStatusColors {
    const fn new(background: Color, accent: Color) -> Self {
        Self { background, accent }
    }

    const fn for_status(status: TaskStatus, theme: DesktopTheme) -> Self {
        match status {
            TaskStatus::Done => Self::new(theme.ok_bg, theme.ok),
            TaskStatus::PendingInput => Self::new(theme.warn_bg, theme.warn),
            TaskStatus::Error => Self::new(theme.err_bg, theme.err),
            TaskStatus::InProgress { .. } => Self::new(theme.card_bg, theme.accent),
            TaskStatus::Idle => Self::new(theme.card_subtle_bg, theme.text_muted),
        }
    }

    const fn background(self) -> Color {
        self.background
    }

    const fn accent(self) -> Color {
        self.accent
    }
}

/// Immutable [`Drawable`] rendering one Active Tasks rail tile.
#[derive(Clone, Copy)]
struct RailTile<'a> {
    rect: Rect,
    task: &'a TaskEntry,
    idx: usize,
    badge: NavBadgeStyle,
    theme: DesktopTheme,
}

impl<'a> RailTile<'a> {
    const fn new(
        rect: Rect,
        task: &'a TaskEntry,
        idx: usize,
        badge: NavBadgeStyle,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            rect,
            task,
            idx,
            badge,
            theme,
        }
    }
}

impl Drawable for RailTile<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let colors = TaskStatusColors::for_status(self.task.status(), self.theme);
        fb.fill_rect(self.rect, colors.background());
        fb.fill_rect(
            Rect::new(
                self.rect.x(),
                self.rect.bottom().saturating_sub(1),
                self.rect.width(),
                1,
            ),
            self.theme.rail_border,
        );

        let font = self.theme.chrome_font();
        let scale = self.theme.ui_scale();
        let factor = scale.factor();
        let line_h = font.line_height();
        let badge_w = font.char_advance('1');
        if self.idx < 9 {
            let badge_char = [b'1' + (self.idx as u8)];
            let badge_str = core::str::from_utf8(&badge_char).unwrap_or("1");
            font.paint_text(
                fb,
                self.rect.x().saturating_add(6),
                self.rect.y().saturating_add(6),
                badge_str,
                self.badge.ink(self.theme),
            );
        }

        let title_x = self
            .rect
            .x()
            .saturating_add(6)
            .saturating_add(badge_w)
            .saturating_add(6);
        let title_y = self
            .rect
            .y()
            .saturating_add(8u32.saturating_add(factor.saturating_mul(2)));
        font.paint_text(fb, title_x, title_y, self.task.title(), self.theme.text);

        let indicator_x = title_x.saturating_add(2);
        let indicator_y = title_y.saturating_add(line_h).saturating_add(15);
        match self.task.status() {
            TaskStatus::InProgress { done, total } => {
                ProgressDots::new(
                    indicator_x,
                    indicator_y,
                    done,
                    total,
                    self.theme.accent,
                    self.theme.dot_empty,
                )
                .draw(fb);
            }
            _ => {
                FilledDisc::new(
                    indicator_x,
                    indicator_y,
                    2u32.saturating_add(factor).min(6),
                    colors.accent(),
                )
                .draw(fb);
            }
        }
    }
}

/// [`Drawable`] decorator painting a 3px left accent strip on the focused rail tile.
#[derive(Clone, Copy)]
struct FocusedRailStrip<D> {
    origin: D,
    rect: Rect,
    color: Color,
}

impl<D> FocusedRailStrip<D> {
    const fn new(origin: D, rect: Rect, color: Color) -> Self {
        Self {
            origin,
            rect,
            color,
        }
    }
}

impl<D: Drawable> Drawable for FocusedRailStrip<D> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        self.origin.draw(fb);
        fb.fill_rect(
            Rect::new(self.rect.x(), self.rect.y(), 3, self.rect.height()),
            self.color,
        );
    }
}

/// [`Drawable`] decorator composing a crisp 2px sharp accent ring around a picked rail tile.
#[derive(Clone, Copy)]
struct PickedRailBorder<D> {
    inner: SharpBordered<SharpBordered<D>>,
}

impl<D> PickedRailBorder<D> {
    const fn new(origin: D, rect: Rect, color: Color) -> Self {
        Self {
            inner: SharpBordered::new(
                SharpBordered::new(origin, rect.inset(1), color),
                rect,
                color,
            ),
        }
    }
}

impl<D: Drawable> Drawable for PickedRailBorder<D> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        self.inner.draw(fb);
    }
}

/// Immutable [`Drawable`] painting an expanded Active Tasks rail panel into `rect`.
#[derive(Clone, Copy)]
struct ExpandedRailPanel<'a> {
    rect: Rect,
    scene: &'a DesktopScene<'a>,
    divider_color: Color,
    heading_color: Color,
    picked_idx: Option<usize>,
}

impl<'a> ExpandedRailPanel<'a> {
    const fn new(
        rect: Rect,
        scene: &'a DesktopScene<'a>,
        divider_color: Color,
        heading_color: Color,
        picked_idx: Option<usize>,
    ) -> Self {
        Self {
            rect,
            scene,
            divider_color,
            heading_color,
            picked_idx,
        }
    }
}

impl Drawable for ExpandedRailPanel<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let theme = self.scene.theme();
        let font = theme.chrome_font();
        let ws = self.scene.workspace();
        let mut clipped = ClippedFramebuffer::new(fb, self.rect);

        clipped.fill_rect(self.rect, theme.rail_bg);
        clipped.fill_rect(
            Rect::new(self.rect.x(), self.rect.y(), 1, self.rect.height()),
            self.divider_color,
        );
        let scale = theme.ui_scale();
        let heading_y = self.rect.y().saturating_add(scale.rail_heading_y_offset());
        font.paint_text(
            &mut clipped,
            self.rect.x().saturating_add(12),
            heading_y,
            "ACTIVE TASKS",
            self.heading_color,
        );

        let mut tile_y = self.rect.y().saturating_add(scale.rail_tiles_top_offset());
        let tile_h = scale.rail_tile_height();
        let focused_id = ws.focused_id();
        let badge_style = if self.scene.chrome().nav_focus().is_nav_mode() {
            NavBadgeStyle::Highlighted
        } else {
            NavBadgeStyle::Muted
        };

        for (idx, task) in ws.tasks().enumerate() {
            if tile_y >= self.rect.bottom() {
                break;
            }
            let tile_rect = Rect::new(
                self.rect.x().saturating_add(1),
                tile_y,
                self.rect.width().saturating_sub(1),
                tile_h,
            );
            let tile = RailTile::new(tile_rect, task, idx, badge_style, theme);
            let is_focused = focused_id == Some(task.id());
            let is_picked = self.picked_idx == Some(idx);
            match (is_focused, is_picked) {
                (true, true) => PickedRailBorder::new(
                    FocusedRailStrip::new(tile, tile_rect, theme.accent),
                    tile_rect,
                    theme.accent,
                )
                .draw(&mut clipped),
                (true, false) => {
                    FocusedRailStrip::new(tile, tile_rect, theme.accent).draw(&mut clipped)
                }
                (false, true) => {
                    PickedRailBorder::new(tile, tile_rect, theme.accent).draw(&mut clipped)
                }
                (false, false) => tile.draw(&mut clipped),
            }
            tile_y = tile_y.saturating_add(tile_h);
        }
    }
}

/// [`RenderLayer`] decorator painting the right-side Live Task Status Rail.
#[derive(Clone, Copy, Debug)]
pub struct StatusRailLayer<L> {
    origin: L,
}

impl<L> StatusRailLayer<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }
}

impl<L: RenderLayer> RenderLayer for StatusRailLayer<L> {
    fn paint<F: Framebuffer>(
        &self,
        scene: &DesktopScene<'_>,
        metrics: &DesktopLayoutMetrics,
        fb: &mut F,
    ) {
        self.origin.paint(scene, metrics, fb);
        let Some(rail_rect) = metrics.stage().rail() else {
            return;
        };

        let theme = scene.theme();
        let chrome = scene.chrome();
        let nav_tasks = chrome.nav_focus() == NavFocus::NavTasks;
        let divider_color = if nav_tasks {
            theme.accent
        } else {
            theme.rail_border
        };
        let picked_idx = if nav_tasks {
            chrome.rail().selected_task()
        } else {
            None
        };

        let ws = scene.workspace();
        match ws.rail_mode() {
            RailMode::Expanded => {
                let heading_color = if nav_tasks {
                    theme.accent
                } else {
                    theme.text_muted
                };
                ExpandedRailPanel::new(rail_rect, scene, divider_color, heading_color, picked_idx)
                    .draw(fb);
            }
            RailMode::Hidden => {}
        }
    }
}

/// [`Drawable`] decorator restricting all pixel writes of `origin` strictly inside `clip`.
#[derive(Clone, Copy)]
struct ClippedDrawable<D> {
    origin: D,
    clip: Rect,
}

impl<D> ClippedDrawable<D> {
    const fn new(origin: D, clip: Rect) -> Self {
        Self { origin, clip }
    }
}

impl<D: Drawable> Drawable for ClippedDrawable<D> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let mut clipped = ClippedFramebuffer::new(fb, self.clip);
        self.origin.draw(&mut clipped);
    }
}

/// Immutable right-edge peek geometry projecting `peek_percent` (`0..=100`) onto a subtle slice
/// of the Active Tasks rail along the right edge of `screen`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RightEdgePeek {
    screen: Rect,
    peek_percent: u8,
}

impl RightEdgePeek {
    const fn new(screen: Rect, peek_percent: u8) -> Self {
        Self {
            screen,
            peek_percent,
        }
    }

    fn rect(&self) -> Option<Rect> {
        if self.peek_percent == 0 {
            return None;
        }
        let full_w = (self.screen.width() / 4)
            .clamp(120, 260)
            .min(self.screen.width() / 2);
        if full_w == 0 {
            return None;
        }
        let max_peek_w = (full_w.saturating_mul(28) / 100).clamp(40, 76).min(full_w);
        let visible_w = (max_peek_w.saturating_mul(u32::from(self.peek_percent)) / 100).max(1);
        Some(Rect::new(
            self.screen.width().saturating_sub(visible_w),
            0,
            full_w,
            self.screen.height(),
        ))
    }
}

/// [`RenderLayer`] decorator temporarily sliding the collapsed Active Tasks rail slightly into
/// view from the right edge when [`RailMode::Hidden`] (outside Fullscreen) and a task newly
/// reports a problem, before sliding immediately back out to the right.
#[derive(Clone, Copy, Debug)]
pub struct RailPeekLayer<L> {
    origin: L,
}

impl<L> RailPeekLayer<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }
}

impl<L: RenderLayer> RenderLayer for RailPeekLayer<L> {
    fn paint<F: Framebuffer>(
        &self,
        scene: &DesktopScene<'_>,
        metrics: &DesktopLayoutMetrics,
        fb: &mut F,
    ) {
        self.origin.paint(scene, metrics, fb);
        let ws = scene.workspace();
        if metrics.stage().rail().is_some()
            || ws.rail_mode() != RailMode::Hidden
            || ws.is_fullscreen()
        {
            return;
        }
        let screen = metrics.screen();
        let Some(rail_rect) =
            RightEdgePeek::new(screen, scene.chrome().rail().peek_percent()).rect()
        else {
            return;
        };
        let theme = scene.theme();
        ClippedDrawable::new(
            ExpandedRailPanel::new(rail_rect, scene, theme.err_border, theme.err, None),
            screen,
        )
        .draw(fb);
    }
}
