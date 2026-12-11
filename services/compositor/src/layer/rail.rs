//! Right-side Live Task Status Rail (`Expanded`, `Compact`, and temporary `PeekingRailLayer`)
//! composed from immutable [`Drawable`] objects and decorators.

use badger_abi::TaskStatus;
use badger_workspace::{RailMode, TaskEntry};

use super::cards::SharpBordered;
use super::RenderLayer;
use crate::font::{BitmapFont, FilledDisc, ProgressDots};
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

        let font = BitmapFont::new();
        if self.idx < 9 {
            let badge_char = [b'1' + (self.idx as u8)];
            let badge_str = core::str::from_utf8(&badge_char).unwrap_or("1");
            font.draw_text(
                fb,
                self.rect.x().saturating_add(6),
                self.rect.y().saturating_add(6),
                badge_str,
                self.badge.ink(self.theme),
                1,
            );
        }

        font.draw_text(
            fb,
            self.rect.x().saturating_add(18),
            self.rect.y().saturating_add(10),
            self.task.title(),
            self.theme.text,
            1,
        );

        match self.task.status() {
            TaskStatus::InProgress { done, total } => {
                ProgressDots::new(
                    self.rect.x().saturating_add(20),
                    self.rect.y().saturating_add(34),
                    done,
                    total,
                    self.theme.accent,
                    self.theme.dot_empty,
                )
                .draw(fb);
            }
            _ => {
                FilledDisc::new(
                    self.rect.x().saturating_add(20),
                    self.rect.y().saturating_add(34),
                    3,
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
        let font = BitmapFont::new();
        let ws = self.scene.workspace();
        let mut clipped = ClippedFramebuffer::new(fb, self.rect);

        clipped.fill_rect(self.rect, theme.rail_bg);
        clipped.fill_rect(
            Rect::new(self.rect.x(), self.rect.y(), 1, self.rect.height()),
            self.divider_color,
        );
        font.draw_text(
            &mut clipped,
            self.rect.x().saturating_add(12),
            self.rect.y().saturating_add(14),
            "ACTIVE TASKS",
            self.heading_color,
            1,
        );

        let mut tile_y = self.rect.y().saturating_add(32);
        let tile_h = 56u32;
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
            RailMode::Compact => {
                let mut clipped = ClippedFramebuffer::new(fb, rail_rect);
                clipped.fill_rect(rail_rect, theme.rail_bg);
                clipped.fill_rect(
                    Rect::new(rail_rect.x(), rail_rect.y(), 1, rail_rect.height()),
                    divider_color,
                );
                let mut dot_y = rail_rect.y().saturating_add(24);
                for (idx, task) in ws.tasks().enumerate() {
                    if dot_y >= rail_rect.bottom().saturating_sub(8) {
                        break;
                    }
                    let accent = TaskStatusColors::for_status(task.status(), theme).accent();
                    let cx = rail_rect.x().saturating_add(rail_rect.width() / 2);
                    let dot = FilledDisc::new(cx, dot_y, 7, accent);
                    if picked_idx == Some(idx) {
                        let ring =
                            Rect::new(cx.saturating_sub(11), dot_y.saturating_sub(11), 23, 23);
                        PickedRailBorder::new(dot, ring, theme.accent).draw(&mut clipped);
                    } else {
                        dot.draw(&mut clipped);
                    }
                    dot_y = dot_y.saturating_add(24);
                }
            }
            RailMode::Hidden => {}
        }
    }
}

/// [`RenderLayer`] decorator temporarily sliding the Active Tasks rail into view on the right
/// edge when the rail is [`RailMode::Hidden`] (outside Fullscreen) and a task newly reports a
/// problem.
#[derive(Clone, Copy, Debug)]
pub struct PeekingRailLayer<L> {
    origin: L,
}

impl<L> PeekingRailLayer<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }
}

impl<L: RenderLayer> RenderLayer for PeekingRailLayer<L> {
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
            || !scene.chrome().rail().is_peeking()
        {
            return;
        }
        let screen = metrics.screen();
        let peek_w = (screen.width() / 4)
            .clamp(120, 260)
            .min(screen.width() / 2);
        if peek_w == 0 {
            return;
        }
        let rail_rect = Rect::new(
            screen.width().saturating_sub(peek_w),
            0,
            peek_w,
            screen.height(),
        );
        let theme = scene.theme();
        ExpandedRailPanel::new(rail_rect, scene, theme.err_border, theme.err, None).draw(fb);
    }
}
