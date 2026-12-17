//! Bottom command-bar [`RenderLayer`] and immutable [`BarElement`] primitives & decorators
//! (`KeycapBadge`, `RegionChip`, `ActiveChip`, `HairlineDivider`, `BarCursor`) in Elegant Objects
//! style:
//! - Left side: 3 fixed-position desktop region segment tabs (`Alt+S Status`, `Alt+A App`,
//!   `Alt+R Rail`), with the active tab decorated by [`ActiveChip`] (`accent_soft` fill + `2px`
//!   bottom `accent` underline).
//! - Center divider: crisp `1px` vertical [`HairlineDivider`] in `theme.border_soft`.
//! - Right side: progressive-disclosure contextual [`KeyHint`]s (capped at 5 via [`CappedHints`])
//!   rendered as [`KeycapBadge`]s plus muted labels.
//! - Focus-locked Trusted-Path modals hide the region tabs via [`PowerModalHints`].

use crate::font::BitmapFont;
use crate::scene::{
    AppScopedHints, CappedHints, CommandHints, DesktopLayoutMetrics, DesktopScene, KeyHint,
    NavFocusHints, PowerModalHints, RegionStrip, RegionTab,
};
use crate::surface::{ClippedFramebuffer, Color, Framebuffer, Rect};
use crate::theme::DesktopTheme;

use super::cards::{FilledBox, SharpBordered};
use super::{Drawable, RenderLayer};

/// Progressive-disclosure limit for contextual action badges in the bottom bar.
const MAX_CONTEXT_HINTS: usize = 5;
const KEYCAP_PAD_X: u32 = 4;
const KEYCAP_HEIGHT: u32 = 15;
const KEYCAP_TOP_OFFSET: u32 = 5;
const TEXT_TOP_OFFSET: u32 = 9;
const KEY_TO_LABEL_GAP: u32 = 5;
const CHIP_PAD_X: u32 = 6;
const CHIP_GAP: u32 = 4;
const ACTION_GAP: u32 = 12;
const DIVIDER_MARGIN: u32 = 10;
const DIVIDER_HEIGHT: u32 = 12;

/// Minimal polymorphic contract for immutable elements placed horizontally inside the command bar.
trait BarElement {
    /// Horizontal width in pixels occupied by this element.
    fn width(&self) -> u32;

    /// Paints this element at `cursor` into `fb`.
    fn paint<F: Framebuffer>(&self, fb: &mut F, cursor: BarCursor);
}

/// Immutable horizontal layout cursor advancing cleanly across the bottom command bar.
#[derive(Clone, Copy, Debug)]
struct BarCursor {
    x: u32,
    bar: Rect,
}

impl BarCursor {
    const fn new(x: u32, bar: Rect) -> Self {
        Self { x, bar }
    }

    const fn x(self) -> u32 {
        self.x
    }

    const fn bar(self) -> Rect {
        self.bar
    }

    const fn shifted(self, dx: u32) -> Self {
        Self::new(self.x.saturating_add(dx), self.bar)
    }

    fn place<F: Framebuffer, E: BarElement>(self, fb: &mut F, element: E, gap: u32) -> Self {
        element.paint(fb, self);
        self.shifted(element.width().saturating_add(gap))
    }
}

/// Immutable [`BarElement`] rendering one [`KeyHint`] as a crisp keycap box plus action label.
#[derive(Clone, Copy)]
struct KeycapBadge {
    hint: KeyHint,
    theme: DesktopTheme,
    label_ink: Color,
}

impl KeycapBadge {
    const fn new(hint: KeyHint, theme: DesktopTheme, label_ink: Color) -> Self {
        Self {
            hint,
            theme,
            label_ink,
        }
    }

    fn keycap_width(self, font: &BitmapFont) -> u32 {
        font.measure_width(self.hint.key(), 1)
            .saturating_add(KEYCAP_PAD_X.saturating_mul(2))
    }
}

impl BarElement for KeycapBadge {
    fn width(&self) -> u32 {
        let font = BitmapFont::new();
        self.keycap_width(&font)
            .saturating_add(KEY_TO_LABEL_GAP)
            .saturating_add(font.measure_width(self.hint.action(), 1))
    }

    fn paint<F: Framebuffer>(&self, fb: &mut F, cursor: BarCursor) {
        let font = BitmapFont::new();
        let bar = cursor.bar();
        let x = cursor.x();
        let key_w = self.keycap_width(&font);
        let key_rect = Rect::new(
            x,
            bar.y().saturating_add(KEYCAP_TOP_OFFSET),
            key_w,
            KEYCAP_HEIGHT,
        );
        SharpBordered::new(
            FilledBox::new(key_rect, self.theme.card_subtle_bg),
            key_rect,
            self.theme.border_soft,
        )
        .draw(fb);
        let text_y = bar.y().saturating_add(TEXT_TOP_OFFSET);
        font.draw_text(
            fb,
            x.saturating_add(KEYCAP_PAD_X),
            text_y,
            self.hint.key(),
            self.theme.text,
            1,
        );
        font.draw_text(
            fb,
            x.saturating_add(key_w).saturating_add(KEY_TO_LABEL_GAP),
            text_y,
            self.hint.action(),
            self.label_ink,
            1,
        );
    }
}

/// Immutable [`BarElement`] rendering one padded desktop [`RegionTab`] segment chip.
#[derive(Clone, Copy)]
struct RegionChip {
    badge: KeycapBadge,
}

impl RegionChip {
    const fn new(badge: KeycapBadge) -> Self {
        Self { badge }
    }

    const fn inactive(tab: RegionTab, theme: DesktopTheme) -> Self {
        Self::new(KeycapBadge::new(tab.hint(), theme, theme.text_soft))
    }

    const fn active_label(tab: RegionTab, theme: DesktopTheme) -> Self {
        Self::new(KeycapBadge::new(tab.hint(), theme, theme.text))
    }
}

impl BarElement for RegionChip {
    fn width(&self) -> u32 {
        self.badge
            .width()
            .saturating_add(CHIP_PAD_X.saturating_mul(2))
    }

    fn paint<F: Framebuffer>(&self, fb: &mut F, cursor: BarCursor) {
        self.badge.paint(fb, cursor.shifted(CHIP_PAD_X));
    }
}

/// [`BarElement`] decorator highlighting an active [`RegionChip`] with a subtle `accent_soft`
/// surface fill and a crisp `2px` bottom `accent` underline.
#[derive(Clone, Copy)]
struct ActiveChip<E> {
    origin: E,
    theme: DesktopTheme,
}

impl<E> ActiveChip<E> {
    const fn new(origin: E, theme: DesktopTheme) -> Self {
        Self { origin, theme }
    }
}

impl<E: BarElement> BarElement for ActiveChip<E> {
    fn width(&self) -> u32 {
        self.origin.width()
    }

    fn paint<F: Framebuffer>(&self, fb: &mut F, cursor: BarCursor) {
        let bar = cursor.bar();
        let w = self.origin.width();
        let x = cursor.x();
        fb.fill_rect(
            Rect::new(
                x,
                bar.y().saturating_add(1),
                w,
                bar.height().saturating_sub(1),
            ),
            self.theme.accent_soft,
        );
        fb.fill_rect(
            Rect::new(
                x,
                bar.y().saturating_add(bar.height().saturating_sub(2)),
                w,
                2,
            ),
            self.theme.accent,
        );
        self.origin.paint(fb, cursor);
    }
}

/// Immutable [`BarElement`] painting the crisp `1px` vertical hairline separating region tabs from
/// contextual action hints.
#[derive(Clone, Copy)]
struct HairlineDivider {
    color: Color,
}

impl HairlineDivider {
    const fn new(color: Color) -> Self {
        Self { color }
    }
}

impl BarElement for HairlineDivider {
    fn width(&self) -> u32 {
        1
    }

    fn paint<F: Framebuffer>(&self, fb: &mut F, cursor: BarCursor) {
        let bar = cursor.bar();
        let top = bar
            .y()
            .saturating_add(bar.height().saturating_sub(DIVIDER_HEIGHT) / 2);
        fb.fill_rect(Rect::new(cursor.x(), top, 1, DIVIDER_HEIGHT), self.color);
    }
}

/// [`RenderLayer`] decorator painting the bottom command bar (`RegionChip` / `ActiveChip` tabs on
/// the left, `1px` vertical [`HairlineDivider`], and contextual [`KeycapBadge`]s on the right).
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
}

impl<L: RenderLayer> RenderLayer for CommandBarLayer<L> {
    fn paint<F: Framebuffer>(
        &self,
        scene: &DesktopScene<'_>,
        metrics: &DesktopLayoutMetrics,
        fb: &mut F,
    ) {
        self.origin.paint(scene, metrics, fb);
        let Some(bar) = metrics.overlays().command_bar() else {
            return;
        };

        let theme = scene.theme();
        let mut clipped = ClippedFramebuffer::new(fb, bar);
        clipped.fill_rect(bar, theme.pill_bg);
        clipped.fill_rect(
            Rect::new(bar.x(), bar.y(), bar.width(), 1),
            theme.border_soft,
        );

        let chrome = scene.chrome();
        let hints = PowerModalHints::new(
            CappedHints::new(
                AppScopedHints::new(
                    NavFocusHints::new(chrome.nav_focus()),
                    chrome.nav_focus(),
                    chrome.app_hints(),
                ),
                MAX_CONTEXT_HINTS,
            ),
            chrome.power_modal(),
        );
        let content = hints.content();

        let mut cursor = BarCursor::new(bar.x().saturating_add(10), bar);
        if let RegionStrip::Visible(active_tab) = content.regions() {
            for tab in RegionTab::ALL {
                cursor = if active_tab == Some(tab) {
                    cursor.place(
                        &mut clipped,
                        ActiveChip::new(RegionChip::active_label(tab, theme), theme),
                        CHIP_GAP,
                    )
                } else {
                    cursor.place(&mut clipped, RegionChip::inactive(tab, theme), CHIP_GAP)
                };
            }
            if !content.actions().is_empty() {
                cursor = cursor
                    .shifted(DIVIDER_MARGIN.saturating_sub(CHIP_GAP))
                    .place(
                        &mut clipped,
                        HairlineDivider::new(theme.border_soft),
                        DIVIDER_MARGIN,
                    );
            }
        }

        for &hint in content.actions() {
            cursor = cursor.place(
                &mut clipped,
                KeycapBadge::new(hint, theme, theme.text_soft),
                ACTION_GAP,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use badger_intent::ProposalList;
    use badger_workspace::{TaskKind, TaskStatus, Workspace};

    use crate::layer::GradientCanvasLayer;
    use crate::scene::{
        Chrome, DesktopLayoutMetrics, DesktopScene, IntentOverlay, NavFocus, PowerModalState,
        StatusTelemetry,
    };
    use crate::surface::{FakeFramebuffer, Framebuffer};
    use crate::theme::DesktopTheme;

    use super::*;

    fn accent_xs_on_bottom_row(focus: NavFocus, modal: PowerModalState) -> (u32, u32) {
        let mut ws = Workspace::new();
        ws.open_task(TaskKind::Note, "Notes", "Body", TaskStatus::Idle, true)
            .unwrap();
        let theme = DesktopTheme::calm_light();
        let metrics = DesktopLayoutMetrics::compute(640, 240, &ws);
        let bar = metrics.overlays().command_bar().unwrap();
        let chrome = Chrome::new(
            focus,
            StatusTelemetry::new("10:42", "Thu", true, 80),
            crate::scene::RailView::new(None, false),
            modal,
        );
        let scene = DesktopScene::new(
            &ws,
            IntentOverlay::closed(ProposalList::empty()),
            chrome,
            theme,
            None,
        );
        let mut fb = FakeFramebuffer::<{ 640 * 240 }>::new(640, 240).unwrap();
        CommandBarLayer::new(GradientCanvasLayer::new()).paint(&scene, &metrics, &mut fb);

        let y = bar.y() + bar.height() - 1;
        let mut first = None;
        let mut count = 0u32;
        for x in 0..bar.width() {
            if fb.get_pixel(x, y) == theme.accent {
                first.get_or_insert(x);
                count += 1;
            }
        }
        (first.unwrap_or(0), count)
    }

    #[test]
    fn command_bar_moves_active_region_underline_and_hides_tabs_under_power_modal() {
        let (status_x, status_w) =
            accent_xs_on_bottom_row(NavFocus::NavStatus, PowerModalState::Closed);
        let (app_x, app_w) = accent_xs_on_bottom_row(NavFocus::Typing, PowerModalState::Closed);
        let (rail_x, rail_w) = accent_xs_on_bottom_row(NavFocus::NavTasks, PowerModalState::Closed);

        assert!(status_w > 20 && app_w > 20 && rail_w > 20);
        assert!(status_x < app_x && app_x < rail_x);

        let (_, modal_accent_count) =
            accent_xs_on_bottom_row(NavFocus::Typing, PowerModalState::Open { selected: 0 });
        assert_eq!(modal_accent_count, 0);
    }
}
