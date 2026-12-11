//! Composable Elegant Objects [`RenderLayer`] decorator pipeline for the Badger OS Classic PC
//! desktop:
//! - Base layer: [`GradientCanvasLayer`]
//! - Decorators:
//!   - [`WorkspaceCardsLayer`] (Home, centered `SingleFocus`, edge-to-edge `Fullscreen`, 50/50 `Split`)
//!   - [`UiTreeLayer`] (ADR-001 declarative UI tree inside the task's card body, capability-gated
//!     `MediaSurface` blits, compositor-drawn rejection notices)
//!   - [`StatusRailLayer`] (right-side Live Task Status Rail with status tints, progress dots,
//!     and `1`–`9` corner badges)
//!   - [`PeekingRailLayer`] (temporary right-edge Active Tasks overlay when the rail is hidden and
//!     a task newly reports a problem)
//!   - [`StatusPillLayer`] (floating top-left frosted status pill with clock, date, hardware
//!     indicators, `⚙` Settings, and `⏻` Power triggers)
//!   - [`IntentOverlayLayer`] (non-dimming in-place Intent Search + `Switch to: …` proposals)
//!   - [`CommandBarLayer`] (context-aware `CapsLock` + `WASD` navigation hint bar)
//!   - [`PowerModalLayer`] (centered, focus-locked Trusted-Path Power & Session modal)
//! - Facade envelope: [`DesktopCompositor`]

use badger_abi::TaskStatus;
use badger_workspace::{RailMode, SplitSlot, TaskEntry, WorkspaceLayout};

use crate::font::{
    draw_progress_dots, fill_circle, fill_diagonal_gradient, fill_rounded_rect,
    stroke_rounded_rect, BitmapFont,
};
use crate::scene::{DesktopLayoutMetrics, DesktopScene, NavFocus, PowerAction, PowerModalState};
use crate::surface::{ClippedFramebuffer, Color, DirtyTrackingFramebuffer, Framebuffer, Rect};
use crate::theme::DesktopTheme;
use crate::ui::{MediaSurfaceSource, UiFault, UiLayout, UiNode, UiTree, UI_TABLE_ROW_HEIGHT};

/// Polymorphic rendering layer contract composed via Elegant Objects decorators.
pub trait RenderLayer {
    /// Paints this layer (after delegating to its wrapped origin layer, if any) onto `fb`.
    fn paint<F: Framebuffer>(
        &self,
        scene: &DesktopScene<'_>,
        metrics: &DesktopLayoutMetrics,
        fb: &mut F,
    );
}

/// Base [`RenderLayer`] painting the 3-stop calm diagonal gradient desktop canvas.
#[derive(Clone, Copy, Debug, Default)]
pub struct GradientCanvasLayer;

impl GradientCanvasLayer {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl RenderLayer for GradientCanvasLayer {
    fn paint<F: Framebuffer>(
        &self,
        scene: &DesktopScene<'_>,
        metrics: &DesktopLayoutMetrics,
        fb: &mut F,
    ) {
        let theme = scene.theme();
        fill_diagonal_gradient(
            fb,
            metrics.screen,
            theme.canvas_start,
            theme.canvas_mid,
            theme.canvas_end,
        );
    }
}

/// [`RenderLayer`] decorator painting the Home screen, centered `SingleFocus` card,
/// edge-to-edge `Fullscreen` card, or 50/50 `Split` cards using per-card [`ClippedFramebuffer`]s.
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

    /// Borrows the wrapped [`RenderLayer`].
    #[must_use]
    pub const fn origin(&self) -> &L {
        &self.origin
    }
}

/// Visual focus state of a rendered workspace card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CardFocus {
    /// Card owns active keyboard focus (`accent` border ring).
    Focused,
    /// Card is visible without active keyboard focus (`card_border`).
    Unfocused,
}

impl CardFocus {
    const fn from_nav(nav: NavFocus) -> Self {
        match nav {
            NavFocus::NavApp => Self::Focused,
            NavFocus::Typing | NavFocus::NavSearch | NavFocus::NavTasks => Self::Unfocused,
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
        let nav = scene.nav_focus();
        let single_focus = CardFocus::from_nav(nav);

        match ws.layout() {
            WorkspaceLayout::Empty => {
                paint_home_card(fb, metrics.primary_card, theme);
            }
            WorkspaceLayout::SingleFocus(id) | WorkspaceLayout::Fullscreen(id) => {
                if let Some(task) = ws.task(id) {
                    TaskCard::new(metrics.primary_card, task, theme, single_focus).paint(fb);
                }
            }
            WorkspaceLayout::Split {
                left,
                right,
                active,
            } => {
                if let Some(left_task) = ws.task(left) {
                    TaskCard::new(
                        metrics.primary_card,
                        left_task,
                        theme,
                        CardFocus::for_split_slot(nav, active, SplitSlot::Left),
                    )
                    .paint(fb);
                }
                if let (Some(right_rect), Some(right_task)) =
                    (metrics.split_right_card, ws.task(right))
                {
                    TaskCard::new(
                        right_rect,
                        right_task,
                        theme,
                        CardFocus::for_split_slot(nav, active, SplitSlot::Right),
                    )
                    .paint(fb);
                }
            }
        }
    }
}

/// [`RenderLayer`] decorator interpreting a task's declarative [`UiTree`] (ADR-001) inside its
/// visible card body via a [`ClippedFramebuffer`].
///
/// The trusted compositor keeps owning the card chrome (header, sharp border, focus ring); a granted
/// `MediaSurface` blits only into its own clipped [`UiLayout`] rect, and a rejected tree is
/// replaced by a compositor-drawn notice the app cannot spoof.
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

    /// Borrows the wrapped [`RenderLayer`].
    #[must_use]
    pub const fn origin(&self) -> &L {
        &self.origin
    }
}

/// Body area of the card currently showing a [`UiFrame`]'s task: below the compositor-owned
/// header and above the bottom inset.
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
        let card = match self.scene.workspace().layout() {
            WorkspaceLayout::SingleFocus(id) | WorkspaceLayout::Fullscreen(id)
                if id == frame.task() =>
            {
                self.metrics.primary_card
            }
            WorkspaceLayout::Split { left, .. } if left == frame.task() => {
                self.metrics.primary_card
            }
            WorkspaceLayout::Split { right, .. } if right == frame.task() => {
                self.metrics.split_right_card?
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
            Ok(tree) => paint_ui_tree(&mut clipped, tree, body, frame.media(), theme),
            Err(fault) => paint_ui_rejection(&mut clipped, body, fault, theme),
        }
    }
}

/// Immutable [`CardPaint`] object painting an expanded Active Tasks rail panel into `rect`.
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

impl CardPaint for ExpandedRailPanel<'_> {
    fn paint<F: Framebuffer>(&self, fb: &mut F) {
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
        let badge_style = if self.scene.nav_focus().is_nav_mode() {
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
                .paint(&mut clipped),
                (true, false) => {
                    FocusedRailStrip::new(tile, tile_rect, theme.accent).paint(&mut clipped)
                }
                (false, true) => {
                    PickedRailBorder::new(tile, tile_rect, theme.accent).paint(&mut clipped)
                }
                (false, false) => tile.paint(&mut clipped),
            }
            tile_y = tile_y.saturating_add(tile_h);
        }
    }
}

/// [`RenderLayer`] decorator painting the right-side Live Task Status Rail (`Expanded` flush
/// square tiles with 1px dividers, status tints, progress dots, and `1`–`9` corner badges;
/// `Compact` badge column; omitted when `Hidden` or `Fullscreen`).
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

    /// Borrows the wrapped [`RenderLayer`].
    #[must_use]
    pub const fn origin(&self) -> &L {
        &self.origin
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
        let Some(rail_rect) = metrics.rail else {
            return;
        };

        let theme = scene.theme();
        let nav_tasks = scene.nav_focus() == NavFocus::NavTasks;
        let divider_color = if nav_tasks {
            theme.accent
        } else {
            theme.rail_border
        };
        let picked_idx = if nav_tasks {
            scene.selected_task()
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
                    .paint(fb);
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
                    let (_, accent) = status_colors(task.status(), theme);
                    let cx = rail_rect.x().saturating_add(rail_rect.width() / 2);
                    let dot = CompactRailDot::new(cx, dot_y, 7, accent);
                    if picked_idx == Some(idx) {
                        let ring =
                            Rect::new(cx.saturating_sub(11), dot_y.saturating_sub(11), 23, 23);
                        PickedRailBorder::new(dot, ring, theme.accent).paint(&mut clipped);
                    } else {
                        dot.paint(&mut clipped);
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

    /// Borrows the wrapped [`RenderLayer`].
    #[must_use]
    pub const fn origin(&self) -> &L {
        &self.origin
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
        if metrics.rail.is_some()
            || ws.rail_mode() != RailMode::Hidden
            || ws.is_fullscreen()
            || !scene.is_rail_peeking()
        {
            return;
        }
        let peek_w = (metrics.screen.width() / 4)
            .clamp(120, 260)
            .min(metrics.screen.width() / 2);
        if peek_w == 0 {
            return;
        }
        let rail_rect = Rect::new(
            metrics.screen.width().saturating_sub(peek_w),
            0,
            peek_w,
            metrics.screen.height(),
        );
        let theme = scene.theme();
        ExpandedRailPanel::new(rail_rect, scene, theme.err_border, theme.err, None).paint(fb);
    }
}

/// Immutable [`CardPaint`] glyph rendering a crisp pixel-art Settings gear (`⚙`) centered in `rect`.
#[derive(Clone, Copy)]
struct SettingsGearGlyph {
    rect: Rect,
    ink: Color,
    cutout: Color,
}

impl SettingsGearGlyph {
    const fn new(rect: Rect, ink: Color, cutout: Color) -> Self {
        Self { rect, ink, cutout }
    }
}

impl CardPaint for SettingsGearGlyph {
    fn paint<F: Framebuffer>(&self, fb: &mut F) {
        let cx = self.rect.x().saturating_add(self.rect.width() / 2);
        let cy = self.rect.y().saturating_add(self.rect.height() / 2);
        // 8 gear teeth around a hollow ring (N, S, E, W + diagonals).
        fb.fill_rect(Rect::new(cx.saturating_sub(1), cy.saturating_sub(6), 3, 2), self.ink);
        fb.fill_rect(Rect::new(cx.saturating_sub(1), cy.saturating_add(5), 3, 2), self.ink);
        fb.fill_rect(Rect::new(cx.saturating_sub(6), cy.saturating_sub(1), 2, 3), self.ink);
        fb.fill_rect(Rect::new(cx.saturating_add(5), cy.saturating_sub(1), 2, 3), self.ink);
        fb.fill_rect(Rect::new(cx.saturating_sub(5), cy.saturating_sub(5), 2, 2), self.ink);
        fb.fill_rect(Rect::new(cx.saturating_add(4), cy.saturating_sub(5), 2, 2), self.ink);
        fb.fill_rect(Rect::new(cx.saturating_sub(5), cy.saturating_add(4), 2, 2), self.ink);
        fb.fill_rect(Rect::new(cx.saturating_add(4), cy.saturating_add(4), 2, 2), self.ink);
        fill_circle(fb, cx, cy, 4, self.ink);
        fill_circle(fb, cx, cy, 2, self.cutout);
    }
}

/// Immutable [`CardPaint`] glyph rendering a crisp pixel-art Power symbol (`⏻`) centered in `rect`.
#[derive(Clone, Copy)]
struct PowerGlyph {
    rect: Rect,
    ink: Color,
    cutout: Color,
}

impl PowerGlyph {
    const fn new(rect: Rect, ink: Color, cutout: Color) -> Self {
        Self { rect, ink, cutout }
    }
}

impl CardPaint for PowerGlyph {
    fn paint<F: Framebuffer>(&self, fb: &mut F) {
        let cx = self.rect.x().saturating_add(self.rect.width() / 2);
        let cy = self.rect.y().saturating_add(self.rect.height() / 2);
        fill_circle(fb, cx, cy.saturating_add(1), 5, self.ink);
        fill_circle(fb, cx, cy.saturating_add(1), 3, self.cutout);
        // Open top gap of the ring so the vertical power stem stands cleanly inside it.
        fb.fill_rect(
            Rect::new(cx.saturating_sub(2), cy.saturating_sub(5), 5, 4),
            self.cutout,
        );
        fb.fill_rect(
            Rect::new(cx.saturating_sub(1), cy.saturating_sub(5), 2, 6),
            self.ink,
        );
    }
}

/// Immutable [`CardPaint`] cluster painting the status-pill divider, `⚙` Settings trigger,
/// and `⏻` Power trigger.
#[derive(Clone, Copy)]
struct PillActionCluster {
    pill: Rect,
    settings_rect: Rect,
    power_rect: Rect,
    power_active: bool,
    theme: DesktopTheme,
}

impl PillActionCluster {
    const fn new(
        pill: Rect,
        settings_rect: Rect,
        power_rect: Rect,
        power_active: bool,
        theme: DesktopTheme,
    ) -> Self {
        Self {
            pill,
            settings_rect,
            power_rect,
            power_active,
            theme,
        }
    }
}

impl CardPaint for PillActionCluster {
    fn paint<F: Framebuffer>(&self, fb: &mut F) {
        let sep_x = self.settings_rect.x().saturating_sub(4);
        fb.fill_rect(
            Rect::new(
                sep_x,
                self.pill.y().saturating_add(6),
                1,
                self.pill.height().saturating_sub(12),
            ),
            self.theme.border_soft,
        );
        SettingsGearGlyph::new(self.settings_rect, self.theme.text_soft, self.theme.pill_bg)
            .paint(fb);
        let power_ink = if self.power_active {
            self.theme.accent
        } else {
            self.theme.text_soft
        };
        PowerGlyph::new(self.power_rect, power_ink, self.theme.pill_bg).paint(fb);
    }
}

/// [`RenderLayer`] decorator painting the floating top-left frosted status pill (clock, date,
/// Wi-Fi/battery indicators, `⚙` Settings trigger, and `⏻` Power trigger).
#[derive(Clone, Copy, Debug)]
pub struct StatusPillLayer<L> {
    origin: L,
}

impl<L> StatusPillLayer<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }

    /// Borrows the wrapped [`RenderLayer`].
    #[must_use]
    pub const fn origin(&self) -> &L {
        &self.origin
    }
}

impl<L: RenderLayer> RenderLayer for StatusPillLayer<L> {
    fn paint<F: Framebuffer>(
        &self,
        scene: &DesktopScene<'_>,
        metrics: &DesktopLayoutMetrics,
        fb: &mut F,
    ) {
        self.origin.paint(scene, metrics, fb);
        let Some(pill) = metrics.status_pill else {
            return;
        };

        let theme = scene.theme();
        let font = BitmapFont::new();
        let data = scene.status_pill();

        fill_rounded_rect(fb, pill, 10, theme.pill_bg);
        stroke_rounded_rect(fb, pill, 10, theme.pill_border);

        let text_y = pill.y().saturating_add(11);
        {
            let mut clipped = ClippedFramebuffer::new(&mut *fb, pill.inset(2));
            font.draw_text(
                &mut clipped,
                pill.x().saturating_add(10),
                text_y,
                data.clock(),
                theme.text,
                1,
            );
            font.draw_text(
                &mut clipped,
                pill.x().saturating_add(46),
                text_y,
                data.date(),
                theme.text_soft,
                1,
            );

            // Wi-Fi & battery indicator dots; shift left when Settings/Power buttons are present.
            let wifi_col = if data.wifi_connected() {
                theme.ok
            } else {
                theme.text_muted
            };
            let bat_col = if data.battery_percent() <= 20 {
                theme.err
            } else {
                theme.ok
            };
            let cy = pill.y().saturating_add(pill.height() / 2);
            let has_actions = metrics.settings_button.is_some() && metrics.power_button.is_some();
            let (wifi_x, bat_x) = if has_actions {
                (pill.right().saturating_sub(74), pill.right().saturating_sub(62))
            } else {
                (pill.right().saturating_sub(24), pill.right().saturating_sub(12))
            };
            fill_circle(&mut clipped, wifi_x, cy, 3, wifi_col);
            fill_circle(&mut clipped, bat_x, cy, 3, bat_col);

            if let (Some(settings_rect), Some(power_rect)) =
                (metrics.settings_button, metrics.power_button)
            {
                PillActionCluster::new(
                    pill,
                    settings_rect,
                    power_rect,
                    scene.power_modal().is_open(),
                    theme,
                )
                .paint(&mut clipped);
            }
        }
    }
}

/// [`RenderLayer`] decorator painting the non-dimming in-place Central Intent Surface and live
/// ranked proposals (including `Switch to: …` open tasks).
#[derive(Clone, Copy, Debug)]
pub struct IntentOverlayLayer<L> {
    origin: L,
}

impl<L> IntentOverlayLayer<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }

    /// Borrows the wrapped [`RenderLayer`].
    #[must_use]
    pub const fn origin(&self) -> &L {
        &self.origin
    }
}

impl<L: RenderLayer> RenderLayer for IntentOverlayLayer<L> {
    fn paint<F: Framebuffer>(
        &self,
        scene: &DesktopScene<'_>,
        metrics: &DesktopLayoutMetrics,
        fb: &mut F,
    ) {
        self.origin.paint(scene, metrics, fb);
        if !scene.is_intent_open() {
            return;
        }

        let panel = metrics.intent_panel;
        let theme = scene.theme();
        let font = BitmapFont::new();

        fill_rounded_rect(fb, panel, 12, theme.card_bg);
        let border = if scene.nav_focus() == NavFocus::NavSearch {
            theme.accent
        } else {
            theme.border_soft
        };
        stroke_rounded_rect(fb, panel, 12, border);

        let mut clipped = ClippedFramebuffer::new(fb, panel.inset(2));
        // Input row
        let input_rect = Rect::new(
            panel.x().saturating_add(10),
            panel.y().saturating_add(10),
            panel.width().saturating_sub(20),
            24,
        );
        fill_rounded_rect(&mut clipped, input_rect, 6, theme.card_subtle_bg);
        let prompt = if scene.query().is_empty() {
            "WHAT WOULD YOU LIKE TO DO?"
        } else {
            scene.query()
        };
        let prompt_color = if scene.query().is_empty() {
            theme.text_muted
        } else {
            theme.text
        };
        font.draw_text(
            &mut clipped,
            input_rect.x().saturating_add(8),
            input_rect.y().saturating_add(8),
            prompt,
            prompt_color,
            1,
        );

        // Ranked proposal rows
        let mut row_y = input_rect.bottom().saturating_add(8);
        let row_h = 24u32;
        for (idx, item) in scene.proposals().iter().enumerate() {
            if row_y.saturating_add(row_h) > panel.bottom().saturating_sub(6) {
                break;
            }
            let row_rect = Rect::new(
                panel.x().saturating_add(10),
                row_y,
                panel.width().saturating_sub(20),
                row_h,
            );
            if idx == scene.selected_proposal() {
                fill_rounded_rect(&mut clipped, row_rect, 6, theme.accent_soft);
            }
            let label = item.label_text();
            font.draw_text(
                &mut clipped,
                row_rect.x().saturating_add(8),
                row_rect.y().saturating_add(8),
                label.as_str(),
                theme.text,
                1,
            );
            row_y = row_y.saturating_add(row_h.saturating_add(2));
        }
    }
}

/// [`RenderLayer`] decorator painting the bottom context-aware `CapsLock` + `WASD` command bar.
#[derive(Clone, Copy, Debug)]
pub struct CommandBarLayer<L> {
    origin: L,
}

impl<L> CommandBarLayer<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }

    /// Borrows the wrapped [`RenderLayer`].
    #[must_use]
    pub const fn origin(&self) -> &L {
        &self.origin
    }
}

impl<L: RenderLayer> RenderLayer for CommandBarLayer<L> {
    fn paint<F: Framebuffer>(
        &self,
        scene: &DesktopScene<'_>,
        metrics: &DesktopLayoutMetrics,
        fb: &mut F,
    ) {
        self.origin.paint(scene, metrics, fb);
        let Some(bar) = metrics.command_bar else {
            return;
        };

        let theme = scene.theme();
        let font = BitmapFont::new();
        let mut clipped = ClippedFramebuffer::new(fb, bar);
        clipped.fill_rect(bar, theme.pill_bg);
        clipped.fill_rect(
            Rect::new(bar.x(), bar.y(), bar.width(), 1),
            theme.border_soft,
        );

        let (text, ink) = if scene.power_modal().is_open() {
            (
                "TRUSTED PATH  [W/S] PICK  [ENTER] CONFIRM  [ESC] CANCEL",
                theme.accent,
            )
        } else {
            let ink = if scene.nav_focus().is_nav_mode() {
                theme.accent
            } else {
                theme.text_soft
            };
            (scene.nav_focus().hint_text(), ink)
        };
        font.draw_text(
            &mut clipped,
            bar.x().saturating_add(14),
            bar.y().saturating_add(8),
            text,
            ink,
            1,
        );
    }
}

/// Immutable [`CardPaint`] painting the Trusted-Path header strip of the Power modal.
#[derive(Clone, Copy)]
struct PowerModalHeader {
    rect: Rect,
    theme: DesktopTheme,
}

impl PowerModalHeader {
    const fn new(rect: Rect, theme: DesktopTheme) -> Self {
        Self { rect, theme }
    }
}

impl CardPaint for PowerModalHeader {
    fn paint<F: Framebuffer>(&self, fb: &mut F) {
        let font = BitmapFont::new();
        fb.fill_rect(self.rect, self.theme.accent_soft);
        fb.fill_rect(
            Rect::new(
                self.rect.x(),
                self.rect.bottom().saturating_sub(1),
                self.rect.width(),
                1,
            ),
            self.theme.border_soft,
        );
        font.draw_text(
            fb,
            self.rect.x().saturating_add(12),
            self.rect.y().saturating_add(7),
            "TRUSTED PATH",
            self.theme.accent,
            1,
        );
        font.draw_text(
            fb,
            self.rect.x().saturating_add(12),
            self.rect.y().saturating_add(21),
            "POWER & SESSION",
            self.theme.text,
            1,
        );
    }
}

/// Immutable [`CardPaint`] painting one selectable option row inside the Trusted-Path Power modal.
#[derive(Clone, Copy)]
struct PowerModalOptionRow {
    rect: Rect,
    action: PowerAction,
    selected: bool,
    theme: DesktopTheme,
}

impl PowerModalOptionRow {
    const fn new(rect: Rect, action: PowerAction, selected: bool, theme: DesktopTheme) -> Self {
        Self {
            rect,
            action,
            selected,
            theme,
        }
    }

    const fn palette(&self) -> (Color, Color, Color) {
        if self.selected {
            let fill = if self.action.is_destructive() {
                self.theme.err
            } else {
                self.theme.accent
            };
            (fill, fill, Color::rgb(0xff, 0xff, 0xff))
        } else if self.action.is_destructive() {
            (self.theme.err_bg, self.theme.err_border, self.theme.err)
        } else {
            (
                self.theme.card_chrome_bg,
                self.theme.border_soft,
                self.theme.text,
            )
        }
    }
}

impl CardPaint for PowerModalOptionRow {
    fn paint<F: Framebuffer>(&self, fb: &mut F) {
        let font = BitmapFont::new();
        let (bg, border, ink) = self.palette();
        SharpBorderedCard::new(FilledCard::new(self.rect, bg), self.rect, border).paint(fb);
        let marker = if self.selected { ">" } else { " " };
        font.draw_text(
            fb,
            self.rect.x().saturating_add(8),
            self.rect.y().saturating_add(9),
            marker,
            ink,
            1,
        );
        font.draw_text(
            fb,
            self.rect.x().saturating_add(20),
            self.rect.y().saturating_add(9),
            self.action.label(),
            ink,
            1,
        );
    }
}

/// Immutable [`CardPaint`] composing the centered Trusted-Path Power & Session modal surface.
#[derive(Clone, Copy)]
struct PowerModalCard<'a> {
    metrics: &'a DesktopLayoutMetrics,
    selected: usize,
    theme: DesktopTheme,
}

impl<'a> PowerModalCard<'a> {
    const fn new(metrics: &'a DesktopLayoutMetrics, selected: usize, theme: DesktopTheme) -> Self {
        Self {
            metrics,
            selected,
            theme,
        }
    }
}

impl CardPaint for PowerModalCard<'_> {
    fn paint<F: Framebuffer>(&self, fb: &mut F) {
        let modal = self.metrics.power_modal;
        SharpBorderedCard::new(
            SharpBorderedCard::new(
                FilledCard::new(modal, self.theme.card_bg),
                modal.inset(1),
                self.theme.accent,
            ),
            modal,
            self.theme.accent,
        )
        .paint(fb);

        let mut clipped = ClippedFramebuffer::new(fb, modal.inset(2));
        let header = Rect::new(
            modal.x().saturating_add(2),
            modal.y().saturating_add(2),
            modal.width().saturating_sub(4),
            36,
        );
        PowerModalHeader::new(header, self.theme).paint(&mut clipped);

        for (idx, action) in PowerAction::ALL.iter().copied().enumerate() {
            if let Some(row) = self.metrics.power_modal_option_rect(idx) {
                PowerModalOptionRow::new(row, action, idx == self.selected, self.theme)
                    .paint(&mut clipped);
            }
        }

        BitmapFont::new().draw_text(
            &mut clipped,
            modal.x().saturating_add(14),
            modal.bottom().saturating_sub(14),
            "[W/S] PICK [ENTER] OK [ESC]",
            self.theme.text_muted,
            1,
        );
    }
}

/// [`RenderLayer`] decorator painting the centered, focus-locked Trusted-Path Power & Session
/// modal (`Log Out`, `Restart`, `Shut Down`, `Cancel`) above all workspace chrome.
#[derive(Clone, Copy, Debug)]
pub struct PowerModalLayer<L> {
    origin: L,
}

impl<L> PowerModalLayer<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }

    /// Borrows the wrapped [`RenderLayer`].
    #[must_use]
    pub const fn origin(&self) -> &L {
        &self.origin
    }
}

impl<L: RenderLayer> RenderLayer for PowerModalLayer<L> {
    fn paint<F: Framebuffer>(
        &self,
        scene: &DesktopScene<'_>,
        metrics: &DesktopLayoutMetrics,
        fb: &mut F,
    ) {
        self.origin.paint(scene, metrics, fb);
        if let PowerModalState::Open { selected } = scene.power_modal() {
            PowerModalCard::new(metrics, selected, scene.theme()).paint(fb);
        }
    }
}

/// Immutable telemetry summary returned after rendering one frame via [`DesktopCompositor`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderReport {
    /// Rendered layout geometry for this frame.
    pub metrics: DesktopLayoutMetrics,
    /// Minimal dirty bounding rectangle written during this frame.
    pub dirty: Option<Rect>,
    /// Total pixel writes performed during this frame.
    pub pixels_written: u64,
}

type FullDesktopPipeline = PowerModalLayer<
    CommandBarLayer<
        IntentOverlayLayer<
            StatusPillLayer<
                PeekingRailLayer<
                    StatusRailLayer<UiTreeLayer<WorkspaceCardsLayer<GradientCanvasLayer>>>,
                >,
            >,
        >,
    >,
>;

/// Facade envelope composing the full Badger OS Classic PC [`RenderLayer`] decorator pipeline.
#[derive(Clone, Copy, Debug)]
pub struct DesktopCompositor {
    pipeline: FullDesktopPipeline,
}

impl DesktopCompositor {
    /// Primary code-free constructor assembling the complete decorator stack.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            pipeline: PowerModalLayer::new(CommandBarLayer::new(IntentOverlayLayer::new(
                StatusPillLayer::new(PeekingRailLayer::new(StatusRailLayer::new(
                    UiTreeLayer::new(WorkspaceCardsLayer::new(GradientCanvasLayer::new())),
                ))),
            ))),
        }
    }

    /// Renders `scene` onto any [`Framebuffer`], returning a [`RenderReport`] with dirty-rect
    /// bounds for minimal hardware flushes (`virtio-gpu` / HDMI).
    pub fn render<F: Framebuffer>(&self, scene: &DesktopScene<'_>, fb: &mut F) -> RenderReport {
        let metrics = DesktopLayoutMetrics::compute(fb.width(), fb.height(), scene.workspace());
        let mut tracked = DirtyTrackingFramebuffer::new(fb);
        self.pipeline.paint(scene, &metrics, &mut tracked);
        RenderReport {
            metrics,
            dirty: tracked.dirty_rect(),
            pixels_written: tracked.pixels_written(),
        }
    }
}

impl Default for DesktopCompositor {
    fn default() -> Self {
        Self::new()
    }
}

/// Height of the compositor-owned card header (title chrome).
const CARD_HEADER_HEIGHT: u32 = 30;
/// Bottom padding strip of the card body above the lower frame edge.
const CARD_BODY_BOTTOM_INSET: u32 = 8;

fn paint_ui_tree<F: Framebuffer>(
    fb: &mut F,
    tree: &UiTree,
    body: Rect,
    media: Option<&dyn MediaSurfaceSource>,
    theme: DesktopTheme,
) {
    let rects = UiLayout::new(tree, body).rects();
    let font = BitmapFont::new();
    for (i, element) in tree.elements().enumerate() {
        let Some(r) = rects.get(i) else {
            continue;
        };
        if r.is_empty() {
            continue;
        }
        let parent = tree
            .parent_of(i)
            .and_then(|p| tree.get(p))
            .map(|p| p.node());
        match element.node() {
            UiNode::Heading(text) => {
                font.draw_text(
                    fb,
                    r.x(),
                    r.y().saturating_add(2),
                    text.as_str(),
                    theme.text,
                    2,
                );
            }
            UiNode::Text(text) => match parent {
                Some(UiNode::Table { columns }) => {
                    let header_row = tree
                        .parent_of(i)
                        .is_some_and(|p| i.saturating_sub(p + 1) < usize::from(columns));
                    fb.fill_rect(
                        Rect::new(r.x(), r.bottom().saturating_sub(1), r.width(), 1),
                        theme.border_soft,
                    );
                    let mut cell = ClippedFramebuffer::new(&mut *fb, r);
                    font.draw_text(
                        &mut cell,
                        r.x().saturating_add(4),
                        r.y().saturating_add(5),
                        text.as_str(),
                        if header_row {
                            theme.text
                        } else {
                            theme.text_soft
                        },
                        1,
                    );
                }
                Some(UiNode::List(_)) => {
                    fill_circle(
                        fb,
                        r.x().saturating_add(2),
                        r.y().saturating_add(5),
                        2,
                        theme.accent,
                    );
                    font.draw_text(
                        fb,
                        r.x().saturating_add(10),
                        r.y().saturating_add(2),
                        text.as_str(),
                        theme.text_soft,
                        1,
                    );
                }
                _ => {
                    font.draw_text(
                        fb,
                        r.x(),
                        r.y().saturating_add(2),
                        text.as_str(),
                        theme.text_soft,
                        1,
                    );
                }
            },
            UiNode::Action { label, .. } => {
                fill_rounded_rect(fb, r, 6, theme.accent_soft);
                font.draw_text(
                    fb,
                    r.x().saturating_add(8),
                    r.y().saturating_add(7),
                    label.as_str(),
                    theme.accent,
                    1,
                );
            }
            UiNode::Input { placeholder, .. } => {
                fill_rounded_rect(fb, r, 6, theme.card_subtle_bg);
                stroke_rounded_rect(fb, r, 6, theme.border_soft);
                font.draw_text(
                    fb,
                    r.x().saturating_add(8),
                    r.y().saturating_add(8),
                    placeholder.as_str(),
                    theme.text_muted,
                    1,
                );
            }
            UiNode::Progress { done, total } => {
                draw_progress_dots(
                    fb,
                    r.x().saturating_add(4),
                    r.y().saturating_add(6),
                    done,
                    total,
                    theme.accent,
                    theme.dot_empty,
                );
            }
            UiNode::List(label) => {
                font.draw_text(
                    fb,
                    r.x(),
                    r.y().saturating_add(2),
                    label.as_str(),
                    theme.text_muted,
                    1,
                );
            }
            UiNode::Table { .. } => {
                let header_band =
                    Rect::new(r.x(), r.y(), r.width(), UI_TABLE_ROW_HEIGHT).intersect(r);
                fb.fill_rect(header_band, theme.card_chrome_bg);
                stroke_rounded_rect(fb, r, 4, theme.border_soft);
            }
            UiNode::MediaSurface { surface_id, .. } => {
                let mut region = ClippedFramebuffer::new(&mut *fb, r);
                match media {
                    Some(source) => {
                        for py in r.y()..r.bottom() {
                            for px in r.x()..r.right() {
                                let local = source.sample(surface_id, px - r.x(), py - r.y());
                                region.put_pixel(px, py, local);
                            }
                        }
                    }
                    None => {
                        region.fill_rect(r, theme.card_subtle_bg);
                        font.draw_text(
                            &mut region,
                            r.x().saturating_add(6),
                            r.y().saturating_add(6),
                            "MEDIA",
                            theme.text_muted,
                            1,
                        );
                    }
                }
            }
        }
    }
}

fn paint_ui_rejection<F: Framebuffer>(fb: &mut F, body: Rect, fault: UiFault, theme: DesktopTheme) {
    let notice = Rect::new(
        body.x().saturating_add(12),
        body.y().saturating_add(12),
        body.width().saturating_sub(24),
        40,
    )
    .intersect(body);
    fill_rounded_rect(fb, notice, 8, theme.err_bg);
    stroke_rounded_rect(fb, notice, 8, theme.err_border);
    let font = BitmapFont::new();
    let mut inner = ClippedFramebuffer::new(fb, notice.inset(2));
    font.draw_text(
        &mut inner,
        notice.x().saturating_add(10),
        notice.y().saturating_add(9),
        "UI REJECTED BY COMPOSITOR",
        theme.err,
        1,
    );
    font.draw_text(
        &mut inner,
        notice.x().saturating_add(10),
        notice.y().saturating_add(23),
        fault.label(),
        theme.text_soft,
        1,
    );
}

fn paint_home_card<F: Framebuffer>(fb: &mut F, rect: Rect, theme: DesktopTheme) {
    fill_rounded_rect(fb, rect, 14, theme.card_bg);
    stroke_rounded_rect(fb, rect, 14, theme.card_border);

    let mut clipped = ClippedFramebuffer::new(fb, rect.inset(4));
    let font = BitmapFont::new();
    font.draw_text(
        &mut clipped,
        rect.x().saturating_add(18),
        rect.y().saturating_add(18),
        "BADGER OS",
        theme.text,
        2,
    );
    font.draw_text(
        &mut clipped,
        rect.x().saturating_add(18),
        rect.y().saturating_add(40),
        "TYPE WHAT YOU WANT TO DO",
        theme.text_soft,
        1,
    );
}

/// Minimal 1-method contract for painting a card's visual layers onto a [`Framebuffer`].
trait CardPaint {
    /// Paints this card layer onto `fb`.
    fn paint<F: Framebuffer>(&self, fb: &mut F);
}

/// Base [`CardPaint`] filling `rect` with a solid or alpha-blended `color`.
#[derive(Clone, Copy, Debug)]
struct FilledCard {
    rect: Rect,
    color: Color,
}

impl FilledCard {
    const fn new(rect: Rect, color: Color) -> Self {
        Self { rect, color }
    }
}

impl CardPaint for FilledCard {
    fn paint<F: Framebuffer>(&self, fb: &mut F) {
        fb.fill_rect(self.rect, self.color);
    }
}

/// [`CardPaint`] decorator adding a crisp 1px sharp-cornered border around `rect`.
///
/// Vertical side spans exclude the top and bottom corner rows so translucent borders blend
/// every corner pixel exactly once.
#[derive(Clone, Copy, Debug)]
struct SharpBorderedCard<C> {
    origin: C,
    rect: Rect,
    color: Color,
}

impl<C> SharpBorderedCard<C> {
    const fn new(origin: C, rect: Rect, color: Color) -> Self {
        Self {
            origin,
            rect,
            color,
        }
    }
}

impl<C: CardPaint> CardPaint for SharpBorderedCard<C> {
    fn paint<F: Framebuffer>(&self, fb: &mut F) {
        self.origin.paint(fb);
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

/// [`CardPaint`] decorator painting a task card's clipped header chrome, title, detail, and
/// progress dots inside `rect.inset(1)`.
#[derive(Clone, Copy)]
struct TaskCardBody<'a, C> {
    origin: C,
    rect: Rect,
    task: &'a TaskEntry,
    theme: DesktopTheme,
}

impl<'a, C> TaskCardBody<'a, C> {
    const fn new(origin: C, rect: Rect, task: &'a TaskEntry, theme: DesktopTheme) -> Self {
        Self {
            origin,
            rect,
            task,
            theme,
        }
    }
}

impl<C: CardPaint> CardPaint for TaskCardBody<'_, C> {
    fn paint<F: Framebuffer>(&self, fb: &mut F) {
        self.origin.paint(fb);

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
            draw_progress_dots(
                &mut clipped,
                self.rect.x().saturating_add(16),
                header.bottom().saturating_add(36),
                done,
                total,
                self.theme.accent,
                self.theme.dot_empty,
            );
        }
    }
}

/// Immutable facade composing a sharp-framed app task card via [`CardPaint`] decorators.
#[derive(Clone, Copy)]
struct TaskCard<'a> {
    inner: TaskCardBody<'a, SharpBorderedCard<FilledCard>>,
}

impl<'a> TaskCard<'a> {
    const fn new(rect: Rect, task: &'a TaskEntry, theme: DesktopTheme, focus: CardFocus) -> Self {
        Self {
            inner: TaskCardBody::new(
                SharpBorderedCard::new(
                    FilledCard::new(rect, theme.card_bg),
                    rect,
                    focus.border_color(theme),
                ),
                rect,
                task,
                theme,
            ),
        }
    }
}

impl CardPaint for TaskCard<'_> {
    fn paint<F: Framebuffer>(&self, fb: &mut F) {
        self.inner.paint(fb);
    }
}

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

/// Immutable [`CardPaint`] object rendering one Active Tasks rail tile.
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

impl CardPaint for RailTile<'_> {
    fn paint<F: Framebuffer>(&self, fb: &mut F) {
        let (bg, accent) = status_colors(self.task.status(), self.theme);
        fb.fill_rect(self.rect, bg);
        // 1px bottom divider between flush square tiles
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
        // Top-left 1-9 corner index badge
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
                draw_progress_dots(
                    fb,
                    self.rect.x().saturating_add(20),
                    self.rect.y().saturating_add(34),
                    done,
                    total,
                    self.theme.accent,
                    self.theme.dot_empty,
                );
            }
            _ => {
                fill_circle(
                    fb,
                    self.rect.x().saturating_add(20),
                    self.rect.y().saturating_add(34),
                    3,
                    accent,
                );
            }
        }
    }
}

/// [`CardPaint`] decorator painting a 3px left accent strip on the focused rail tile.
#[derive(Clone, Copy)]
struct FocusedRailStrip<C> {
    origin: C,
    rect: Rect,
    color: Color,
}

impl<C> FocusedRailStrip<C> {
    const fn new(origin: C, rect: Rect, color: Color) -> Self {
        Self {
            origin,
            rect,
            color,
        }
    }
}

impl<C: CardPaint> CardPaint for FocusedRailStrip<C> {
    fn paint<F: Framebuffer>(&self, fb: &mut F) {
        self.origin.paint(fb);
        fb.fill_rect(
            Rect::new(self.rect.x(), self.rect.y(), 3, self.rect.height()),
            self.color,
        );
    }
}

/// [`CardPaint`] decorator composing a crisp 2px sharp accent ring around a picked rail tile.
#[derive(Clone, Copy)]
struct PickedRailBorder<C> {
    inner: SharpBorderedCard<SharpBorderedCard<C>>,
}

impl<C> PickedRailBorder<C> {
    const fn new(origin: C, rect: Rect, color: Color) -> Self {
        Self {
            inner: SharpBorderedCard::new(
                SharpBorderedCard::new(origin, rect.inset(1), color),
                rect,
                color,
            ),
        }
    }
}

impl<C: CardPaint> CardPaint for PickedRailBorder<C> {
    fn paint<F: Framebuffer>(&self, fb: &mut F) {
        self.inner.paint(fb);
    }
}

/// Immutable [`CardPaint`] object rendering one status dot in [`RailMode::Compact`].
#[derive(Clone, Copy)]
struct CompactRailDot {
    cx: u32,
    cy: u32,
    radius: u32,
    color: Color,
}

impl CompactRailDot {
    const fn new(cx: u32, cy: u32, radius: u32, color: Color) -> Self {
        Self {
            cx,
            cy,
            radius,
            color,
        }
    }
}

impl CardPaint for CompactRailDot {
    fn paint<F: Framebuffer>(&self, fb: &mut F) {
        fill_circle(fb, self.cx, self.cy, self.radius, self.color);
    }
}

const fn status_colors(status: TaskStatus, theme: DesktopTheme) -> (Color, Color) {
    match status {
        TaskStatus::Done => (theme.ok_bg, theme.ok),
        TaskStatus::PendingInput => (theme.warn_bg, theme.warn),
        TaskStatus::Error => (theme.err_bg, theme.err),
        TaskStatus::InProgress { .. } => (theme.card_bg, theme.accent),
        TaskStatus::Idle => (theme.card_subtle_bg, theme.text_muted),
    }
}

#[cfg(test)]
mod tests {
    use badger_intent::{IntentEngine, IntentResolver, OpenTaskRef, OpenTaskSwitchResolver};
    use badger_workspace::{TaskKind, Workspace};

    use super::*;
    use crate::scene::StatusPillData;
    use crate::surface::SliceFramebuffer;
    use crate::theme::ThemeMode;

    fn sample_workspace() -> Workspace {
        let mut ws = Workspace::new();
        let _ = ws.open_task(
            TaskKind::BackgroundJob,
            "Build Badger OS",
            "cargo xtask build",
            TaskStatus::InProgress { done: 3, total: 5 },
            true,
        );
        let _ = ws.open_task(
            TaskKind::BackgroundJob,
            "Backup Photos",
            "badger-store snapshot",
            TaskStatus::Done,
            false,
        );
        let _ = ws.open_task(
            TaskKind::BackgroundJob,
            "Sync Server",
            "Connection refused",
            TaskStatus::Error,
            false,
        );
        ws
    }

    #[test]
    fn compositor_renders_deterministic_light_dark_split_and_fullscreen_frames() {
        let mut ws = sample_workspace();
        let engine = IntentEngine::new();
        let mut resolver = OpenTaskSwitchResolver::<_, 8>::new(&engine);
        for task in ws.tasks() {
            resolver.add_task(OpenTaskRef::new(
                task.id().raw(),
                task.title(),
                task.status().needs_attention(),
            ));
        }
        let proposals = resolver.resolve("backup");
        let pill = StatusPillData::new("14:32", "TUE 08 DEC", true, 92);

        let compositor = DesktopCompositor::new();
        let mut pixels = [0u32; 320 * 200];
        let mut fb = SliceFramebuffer::new(&mut pixels, 320, 200).unwrap();

        let scene_light = DesktopScene::new(
            &ws,
            proposals,
            "backup",
            true,
            0,
            NavFocus::NavSearch,
            DesktopTheme::for_mode(ThemeMode::Light),
            pill,
        );
        let report_light = compositor.render(&scene_light, &mut fb);
        assert_eq!(report_light.dirty, Some(Rect::new(0, 0, 320, 200)));
        assert!(report_light.metrics.rail.is_some());
        assert!(report_light.metrics.status_pill.is_some());
        let hash_light = fb.checksum();

        // Identical scene renders bit-for-bit deterministically
        compositor.render(&scene_light, &mut fb);
        assert_eq!(fb.checksum(), hash_light);

        // Dark mode produces distinct pixel snapshot
        let scene_dark = DesktopScene::new(
            &ws,
            proposals,
            "backup",
            true,
            0,
            NavFocus::NavSearch,
            DesktopTheme::for_mode(ThemeMode::Dark),
            pill,
        );
        compositor.render(&scene_dark, &mut fb);
        assert_ne!(fb.checksum(), hash_light);

        // Fullscreen hides rail, status pill, and command bar, filling edge-to-edge
        ws.toggle_fullscreen().unwrap();
        let scene_full = DesktopScene::new(
            &ws,
            proposals,
            "",
            false,
            0,
            NavFocus::NavApp,
            DesktopTheme::calm_light(),
            pill,
        );
        let report_full = compositor.render(&scene_full, &mut fb);
        assert!(report_full.metrics.rail.is_none());
        assert!(report_full.metrics.status_pill.is_none());
        assert!(report_full.metrics.command_bar.is_none());
        assert_eq!(report_full.metrics.primary_card, Rect::new(0, 0, 320, 200));
        assert_ne!(fb.checksum(), hash_light);
    }

    #[test]
    fn ui_tree_layer_renders_declarative_tree_and_confines_granted_media_to_its_rect() {
        use crate::ui::{
            CapabilityGatedUiTree, FkMediaSurface, FkUiTreeSource, SurfaceGrant, UiLayout,
            UiTreeSource,
        };
        use crate::UiFrame;

        let ws = sample_workspace();
        let focused = ws.focused_id().unwrap();
        let pill = StatusPillData::new("14:32", "TUE 08 DEC", true, 92);
        let compositor = DesktopCompositor::new();
        let base = DesktopScene::new(
            &ws,
            badger_intent::ProposalList::empty(),
            "",
            false,
            0,
            NavFocus::NavApp,
            DesktopTheme::calm_light(),
            pill,
        );
        let mut pixels = [0u32; 320 * 200];
        let mut fb = SliceFramebuffer::new(&mut pixels, 320, 200).unwrap();
        compositor.render(&base, &mut fb);
        let hash_plain = fb.checksum();

        // A frame bound to an invisible task leaves the frame bit-for-bit unchanged
        let hidden_tree = UiTree::empty()
            .with(0, UiNode::heading("Hidden").unwrap())
            .unwrap();
        let hidden = base.with_ui(UiFrame::new(
            badger_workspace::TaskId::new(999),
            Ok(&hidden_tree),
        ));
        compositor.render(&hidden, &mut fb);
        assert_eq!(fb.checksum(), hash_plain);

        // Declarative tree replaces the card body deterministically
        let tree = UiTree::empty()
            .with(0, UiNode::heading("Build").unwrap())
            .unwrap()
            .with(0, UiNode::Progress { done: 3, total: 5 })
            .unwrap()
            .with(0, UiNode::action("Cancel", 1).unwrap())
            .unwrap();
        let declarative = base.with_ui(UiFrame::new(focused, Ok(&tree)));
        compositor.render(&declarative, &mut fb);
        let hash_tree = fb.checksum();
        assert_ne!(hash_tree, hash_plain);
        compositor.render(&declarative, &mut fb);
        assert_eq!(fb.checksum(), hash_tree);

        // MediaSurface: denied without grant -> compositor-drawn rejection notice
        let media_tree = UiTree::empty()
            .with(0, UiNode::heading("Cam").unwrap())
            .unwrap()
            .with(
                0,
                UiNode::MediaSurface {
                    surface_id: 7,
                    width: 48,
                    height: 24,
                },
            )
            .unwrap();
        let denied = CapabilityGatedUiTree::new(
            FkUiTreeSource::new(media_tree),
            SurfaceGrant::DeclarativeOnly,
        )
        .ui_tree();
        assert!(denied.is_err());
        let rejected_scene = base.with_ui(UiFrame::from_outcome(focused, &denied));
        compositor.render(&rejected_scene, &mut fb);
        let hash_rejected = fb.checksum();
        assert_ne!(hash_rejected, hash_tree);
        assert_ne!(hash_rejected, hash_plain);

        // Granted: magenta pixels land exactly inside the media rect and nowhere else
        let granted =
            CapabilityGatedUiTree::new(FkUiTreeSource::new(media_tree), SurfaceGrant::Media)
                .ui_tree()
                .unwrap();
        let magenta = Color::rgb(255, 0, 255);
        let source = FkMediaSurface::solid(magenta);
        let media_scene = base.with_ui(UiFrame::new(focused, Ok(&granted)).with_media(&source));
        let report = compositor.render(&media_scene, &mut fb);
        let body = CardBody::new(&media_scene, &report.metrics).rect().unwrap();
        let media_rect = UiLayout::new(&granted, body).rects().get(1).unwrap();
        assert!(!media_rect.is_empty());
        let mut inside = 0u32;
        for y in 0..200u32 {
            for x in 0..320u32 {
                if fb.get_pixel(x, y) == magenta {
                    assert!(
                        media_rect.contains(x, y),
                        "media pixel escaped at ({x},{y})"
                    );
                    inside += 1;
                }
            }
        }
        assert_eq!(inside, media_rect.width() * media_rect.height());
    }

    #[test]
    fn split_focus_ring_moves_to_right_card_when_right_slot_is_active() {
        use crate::surface::FkFramebuffer;
        use badger_intent::ProposalList;

        let mut ws = Workspace::new();
        ws.open_task(TaskKind::Note, "Left", "A", TaskStatus::Idle, true)
            .unwrap();
        ws.open_task(TaskKind::Calculator, "Right", "B", TaskStatus::Idle, false)
            .unwrap();
        ws.toggle_split().unwrap();

        let theme = DesktopTheme::for_mode(ThemeMode::Light);
        let pill = StatusPillData::new("10:00", "WED", true, 100);
        let compositor = DesktopCompositor::new();
        let mut fb_left = FkFramebuffer::<{ 320 * 200 }>::new(320, 200).unwrap();
        let scene_left = DesktopScene::new(
            &ws,
            ProposalList::empty(),
            "",
            false,
            0,
            NavFocus::NavApp,
            theme,
            pill,
        );
        let report_left = compositor.render(&scene_left, &mut fb_left);
        let left_rect = report_left.metrics.primary_card;
        let right_rect = report_left.metrics.split_right_card.unwrap();

        // Top-edge midpoint of each card sits on its 1px border ring.
        let left_mid_x = left_rect.x() + left_rect.width() / 2;
        let right_mid_x = right_rect.x() + right_rect.width() / 2;
        assert_eq!(fb_left.get_pixel(left_mid_x, left_rect.y()), theme.accent);
        assert_ne!(fb_left.get_pixel(right_mid_x, right_rect.y()), theme.accent);

        assert!(ws.focus_split_slot(SplitSlot::Right));
        let mut fb_right = FkFramebuffer::<{ 320 * 200 }>::new(320, 200).unwrap();
        let scene_right = DesktopScene::new(
            &ws,
            ProposalList::empty(),
            "",
            false,
            0,
            NavFocus::NavApp,
            theme,
            pill,
        );
        compositor.render(&scene_right, &mut fb_right);
        assert_ne!(fb_right.get_pixel(left_mid_x, left_rect.y()), theme.accent);
        assert_eq!(
            fb_right.get_pixel(right_mid_x, right_rect.y()),
            theme.accent
        );
        assert_ne!(fb_left.checksum(), fb_right.checksum());
    }

    #[test]
    fn app_task_cards_render_sharp_corners_in_single_focus_and_split() {
        use crate::surface::FkFramebuffer;
        use badger_intent::ProposalList;

        let mut ws = Workspace::new();
        ws.open_task(TaskKind::Note, "Editor", "Body", TaskStatus::Idle, true)
            .unwrap();
        ws.open_task(TaskKind::Calculator, "Calc", "0", TaskStatus::Idle, false)
            .unwrap();

        let theme = DesktopTheme::for_mode(ThemeMode::Light);
        let pill = StatusPillData::new("10:00", "WED", true, 100);
        let compositor = DesktopCompositor::new();
        let mut fb = FkFramebuffer::<{ 320 * 200 }>::new(320, 200).unwrap();

        let assert_sharp_corners =
            |fb: &FkFramebuffer<{ 320 * 200 }>, rect: Rect, border: Color| {
                let expected = border.blend_over(theme.card_bg);
                assert_eq!(fb.get_pixel(rect.x(), rect.y()), expected);
                assert_eq!(fb.get_pixel(rect.right() - 1, rect.y()), expected);
                assert_eq!(fb.get_pixel(rect.x(), rect.bottom() - 1), expected);
                assert_eq!(fb.get_pixel(rect.right() - 1, rect.bottom() - 1), expected);
            };

        let single_scene = DesktopScene::new(
            &ws,
            ProposalList::empty(),
            "",
            false,
            0,
            NavFocus::NavApp,
            theme,
            pill,
        );
        let single_report = compositor.render(&single_scene, &mut fb);
        assert_sharp_corners(&fb, single_report.metrics.primary_card, theme.accent);

        ws.toggle_split().unwrap();
        let split_scene = DesktopScene::new(
            &ws,
            ProposalList::empty(),
            "",
            false,
            0,
            NavFocus::NavApp,
            theme,
            pill,
        );
        let split_report = compositor.render(&split_scene, &mut fb);
        assert_sharp_corners(&fb, split_report.metrics.primary_card, theme.accent);
        assert_sharp_corners(
            &fb,
            split_report.metrics.split_right_card.unwrap(),
            theme.card_border,
        );
    }

    #[test]
    fn sharp_bordered_card_decorator_blends_translucent_corners_exactly_once() {
        use crate::surface::FkFramebuffer;

        let mut fb = FkFramebuffer::<{ 16 * 16 }>::new(16, 16).unwrap();
        let rect = Rect::new(2, 2, 8, 6);
        let bg = Color::rgb(20, 40, 60);
        let border = Color::argb(128, 220, 100, 40);

        SharpBorderedCard::new(FilledCard::new(rect, bg), rect, border).paint(&mut fb);

        let expected = border.blend_over(bg);
        assert_eq!(fb.get_pixel(rect.x(), rect.y()), expected);
        assert_eq!(fb.get_pixel(rect.right() - 1, rect.y()), expected);
        assert_eq!(fb.get_pixel(rect.x(), rect.bottom() - 1), expected);
        assert_eq!(fb.get_pixel(rect.right() - 1, rect.bottom() - 1), expected);
        assert_eq!(fb.get_pixel(rect.x() + 1, rect.y() + 1), bg);
    }

    #[test]
    fn nav_tasks_highlights_picked_rail_tile_with_sharp_accent_border() {
        use crate::surface::fnv1a_pixels;
        use badger_intent::ProposalList;

        let mut ws = Workspace::new();
        ws.open_task(TaskKind::Note, "First Task", "Body", TaskStatus::Idle, true)
            .unwrap();
        ws.open_task(
            TaskKind::BackgroundJob,
            "Second Task",
            "Body",
            TaskStatus::PendingInput,
            false,
        )
        .unwrap();

        let theme = DesktopTheme::for_mode(ThemeMode::Light);
        let pill = StatusPillData::new("10:00", "WED 09 DEC", true, 100);
        let compositor = DesktopCompositor::new();

        let mut buf = [0u32; 320 * 240];
        let scene0 = DesktopScene::new(
            &ws,
            ProposalList::empty(),
            "",
            false,
            0,
            NavFocus::NavTasks,
            theme,
            pill,
        )
        .with_selected_task(0);
        let (rail, pixel0) = {
            let mut fb = SliceFramebuffer::new(&mut buf, 320, 240).unwrap();
            let report = compositor.render(&scene0, &mut fb);
            let rail = report.metrics.rail.unwrap();
            let pixel = fb.get_pixel(rail.right() - 1, rail.y() + 32 + 56);
            (rail, pixel)
        };
        let hash0 = fnv1a_pixels(&buf);

        let scene1 = scene0.with_selected_task(1);
        let pixel1 = {
            let mut fb = SliceFramebuffer::new(&mut buf, 320, 240).unwrap();
            let _ = compositor.render(&scene1, &mut fb);
            fb.get_pixel(rail.right() - 1, rail.y() + 32 + 56)
        };
        let hash1 = fnv1a_pixels(&buf);

        // Second tile top-right corner is accent-bordered when picked (index 1), not when index 0.
        assert_eq!(pixel1, theme.accent);
        assert_ne!(pixel0, theme.accent);
        assert_ne!(
            hash0, hash1,
            "picking a different rail tile must update pixels"
        );
    }

    #[test]
    fn compact_rail_highlights_picked_dot_with_sharp_accent_border() {
        use crate::surface::fnv1a_pixels;
        use badger_intent::ProposalList;

        let mut ws = Workspace::new();
        ws.open_task(TaskKind::Note, "First", "Body", TaskStatus::Idle, true)
            .unwrap();
        ws.open_task(
            TaskKind::BackgroundJob,
            "Second",
            "Body",
            TaskStatus::PendingInput,
            false,
        )
        .unwrap();
        ws.set_rail_mode(RailMode::Compact);

        let theme = DesktopTheme::for_mode(ThemeMode::Light);
        let pill = StatusPillData::new("10:00", "WED 09 DEC", true, 100);
        let compositor = DesktopCompositor::new();
        let mut buf = [0u32; 320 * 240];

        let scene0 = DesktopScene::new(
            &ws,
            ProposalList::empty(),
            "",
            false,
            0,
            NavFocus::NavTasks,
            theme,
            pill,
        )
        .with_selected_task(0);
        let (rail, pixel0) = {
            let mut fb = SliceFramebuffer::new(&mut buf, 320, 240).unwrap();
            let report = compositor.render(&scene0, &mut fb);
            let rail = report.metrics.rail.unwrap();
            let cx = rail.x() + rail.width() / 2;
            let dot1_y = rail.y() + 24 + 24;
            let pixel = fb.get_pixel(cx - 11, dot1_y - 11);
            (rail, pixel)
        };
        let hash0 = fnv1a_pixels(&buf);

        let scene1 = scene0.with_selected_task(1);
        let pixel1 = {
            let mut fb = SliceFramebuffer::new(&mut buf, 320, 240).unwrap();
            let _ = compositor.render(&scene1, &mut fb);
            let cx = rail.x() + rail.width() / 2;
            let dot1_y = rail.y() + 24 + 24;
            fb.get_pixel(cx - 11, dot1_y - 11)
        };
        let hash1 = fnv1a_pixels(&buf);

        assert_eq!(pixel1, theme.accent);
        assert_ne!(pixel0, theme.accent);
        assert_ne!(hash0, hash1);
    }

    #[test]
    fn hidden_rail_peeks_on_right_edge_without_status_pill_alert_chip() {
        use crate::surface::fnv1a_pixels;
        use badger_intent::ProposalList;

        let mut ws = Workspace::new();
        ws.open_task(TaskKind::Note, "Notes", "Body", TaskStatus::Idle, true)
            .unwrap();
        ws.open_task(
            TaskKind::BackgroundJob,
            "Sync",
            "Disk full",
            TaskStatus::Error,
            false,
        )
        .unwrap();
        ws.set_rail_mode(RailMode::Hidden);

        let theme = DesktopTheme::for_mode(ThemeMode::Light);
        let pill = StatusPillData::new("10:00", "WED 09 DEC", true, 100);
        let compositor = DesktopCompositor::new();
        let mut buf = [0u32; 640 * 360];

        let base_scene = DesktopScene::new(
            &ws,
            ProposalList::empty(),
            "",
            false,
            0,
            NavFocus::NavApp,
            theme,
            pill,
        );
        let (pill_rect, right_divider_x, pixel_no_chip, pixel_hidden_edge, pixel_hidden_bg) = {
            let mut fb = SliceFramebuffer::new(&mut buf, 640, 360).unwrap();
            let report = compositor.render(&base_scene, &mut fb);
            assert!(report.metrics.rail.is_none());
            let pill_rect = report.metrics.status_pill.unwrap();
            let peek_w = (640u32 / 4).clamp(120, 260);
            let right_divider_x = 640 - peek_w;
            // No ALERT chip should be painted next to the top-left status pill.
            let pixel_no_chip = fb.get_pixel(pill_rect.right() + 12, pill_rect.y() + 10);
            let pixel_hidden_edge = fb.get_pixel(right_divider_x, 20);
            let pixel_hidden_bg = fb.get_pixel(right_divider_x + 4, 20);
            (
                pill_rect,
                right_divider_x,
                pixel_no_chip,
                pixel_hidden_edge,
                pixel_hidden_bg,
            )
        };
        let hash_hidden = fnv1a_pixels(&buf);
        assert_ne!(pixel_no_chip, theme.err_bg);
        assert_ne!(pixel_hidden_edge, theme.err_border);

        // When peeking, the hidden rail overlays the right edge with an error-tinted divider.
        let peek_scene = base_scene.with_rail_peek(true);
        let (pixel_peek_divider, pixel_peek_bg, pixel_no_chip_peek) = {
            let mut fb = SliceFramebuffer::new(&mut buf, 640, 360).unwrap();
            let report = compositor.render(&peek_scene, &mut fb);
            assert!(report.metrics.rail.is_none());
            (
                fb.get_pixel(right_divider_x, 20),
                fb.get_pixel(right_divider_x + 4, 20),
                fb.get_pixel(pill_rect.right() + 12, pill_rect.y() + 10),
            )
        };
        let hash_peeking = fnv1a_pixels(&buf);

        assert_eq!(pixel_peek_divider, theme.err_border);
        assert_ne!(pixel_peek_bg, pixel_hidden_bg);
        assert_ne!(pixel_no_chip_peek, theme.err_bg);
        assert_ne!(hash_hidden, hash_peeking);
    }

    #[test]
    fn status_pill_paints_settings_and_power_icons_and_power_modal_renders_centered() {
        let mut ws = Workspace::new();
        ws.open_task(
            TaskKind::Spreadsheet,
            "Budget Q4",
            "Monthly expenses",
            TaskStatus::Idle,
            true,
        )
        .unwrap();

        let theme = DesktopTheme::for_mode(ThemeMode::Light);
        let pill = StatusPillData::new("10:00", "WED 09 DEC", true, 100);
        let compositor = DesktopCompositor::new();
        let mut buf = [0u32; 640 * 360];

        let closed_scene = DesktopScene::new(
            &ws,
            IntentEngine::new().resolve(""),
            "",
            false,
            0,
            NavFocus::NavApp,
            theme,
            pill,
        );
        let (settings_rect, power_rect, modal_rect) = {
            let mut fb = SliceFramebuffer::new(&mut buf, 640, 360).unwrap();
            let report = compositor.render(&closed_scene, &mut fb);
            let settings_rect = report.metrics.settings_button.expect("settings button");
            let power_rect = report.metrics.power_button.expect("power button");
            // Both icon cells inside the top-left pill must contain non-pill-bg ink pixels.
            let has_ink = |r: Rect| {
                (r.y()..r.bottom())
                    .any(|y| (r.x()..r.right()).any(|x| fb.get_pixel(x, y) == theme.text_soft))
            };
            assert!(has_ink(settings_rect), "Settings gear glyph must paint ink");
            assert!(has_ink(power_rect), "Power glyph must paint ink");
            (settings_rect, power_rect, report.metrics.power_modal)
        };
        let hash_closed = crate::surface::fnv1a_pixels(&buf);
        assert!(settings_rect.right() <= power_rect.x());

        // Open centered Trusted-Path Power modal on Shut Down (index 2).
        let open_scene = closed_scene.with_power_modal(PowerModalState::Open { selected: 2 });
        let (border_pixel, shutdown_fill, power_icon_active) = {
            let mut fb = SliceFramebuffer::new(&mut buf, 640, 360).unwrap();
            let report = compositor.render(&open_scene, &mut fb);
            let shutdown_row = report
                .metrics
                .power_modal_option_rect(2)
                .expect("shutdown row");
            let active_power_ink = (power_rect.y()..power_rect.bottom())
                .any(|y| (power_rect.x()..power_rect.right()).any(|x| fb.get_pixel(x, y) == theme.accent));
            (
                fb.get_pixel(modal_rect.x(), modal_rect.y()),
                fb.get_pixel(shutdown_row.x() + 2, shutdown_row.y() + 2),
                active_power_ink,
            )
        };
        let hash_open = crate::surface::fnv1a_pixels(&buf);

        assert_eq!(border_pixel, theme.accent);
        assert_eq!(shutdown_fill, theme.err);
        assert!(
            power_icon_active,
            "Power icon must highlight when modal is open"
        );
        assert_ne!(hash_closed, hash_open);
    }
}
