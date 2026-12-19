//! Bottom command-bar [`RenderLayer`] and immutable [`BarElement`] primitives & decorators
//! (`ShortcutLabel`, `PaddedElement`, `ActiveChip`, `HairlineDivider`, `BarCursor`) in Elegant
//! Objects style:
//! - Left side: 4 fixed-position desktop region segment tabs (`Alt+S Status`, `Alt+Space Search`,
//!   `Alt+A App`, `Alt+R Rail`), composed from [`PaddedElement`] + [`ShortcutLabel`] and decorated
//!   by [`ActiveChip`] (`accent_soft` fill + `2px` bottom `accent` underline) when active.
//! - Center divider: crisp `1px` vertical [`HairlineDivider`] in `theme.text_muted`.
//! - Right side: progressive-disclosure contextual [`KeyHint`]s (capped at 5 via [`CappedHints`])
//!   rendered with blue (`theme.accent`) borderless key legends plus neutral action labels.
//! - Focus-locked Trusted-Path modals hide the region tabs via [`PowerModalHints`].

use crate::font::Font;
use crate::scene::{
    AppScopedHints, CappedHints, CommandHints, DesktopLayoutMetrics, DesktopScene, KeyHint,
    NavFocusHints, PowerModalHints, RegionStrip, RegionTab, SearchOpenHints, ShortcutPopupHints,
};
use crate::surface::{ClippedFramebuffer, Color, Framebuffer, Rect};
use crate::theme::DesktopTheme;

use super::RenderLayer;

/// Progressive-disclosure limit for contextual action hints in the bottom bar.
const MAX_CONTEXT_HINTS: usize = 5;
const KEY_TO_LABEL_GAP: u32 = 5;
const CHIP_PAD_X: u32 = 7;
const CHIP_GAP: u32 = 4;
const ACTION_GAP: u32 = 14;
const DIVIDER_MARGIN: u32 = 10;
const DIVIDER_HEIGHT: u32 = 14;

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

/// Immutable [`BarElement`] rendering one [`KeyHint`] with a borderless accent-blue key legend
/// followed by its action label through an injected [`Font`].
#[derive(Clone, Copy)]
struct ShortcutLabel<T> {
    hint: KeyHint,
    key_ink: Color,
    label_ink: Color,
    font: T,
}

impl<T> ShortcutLabel<T> {
    const fn new(hint: KeyHint, key_ink: Color, label_ink: Color, font: T) -> Self {
        Self {
            hint,
            key_ink,
            label_ink,
            font,
        }
    }
}

impl<T: Font> BarElement for ShortcutLabel<T> {
    fn width(&self) -> u32 {
        self.font
            .measure_width(self.hint.key())
            .saturating_add(KEY_TO_LABEL_GAP)
            .saturating_add(self.font.measure_width(self.hint.action()))
    }

    fn paint<F: Framebuffer>(&self, fb: &mut F, cursor: BarCursor) {
        let x = cursor.x();
        let text_y = cursor.bar().y().saturating_add(
            cursor
                .bar()
                .height()
                .saturating_sub(self.font.line_height())
                / 2,
        );
        let key_w = self.font.measure_width(self.hint.key());
        self.font
            .paint_text(fb, x, text_y, self.hint.key(), self.key_ink);
        self.font.paint_text(
            fb,
            x.saturating_add(key_w).saturating_add(KEY_TO_LABEL_GAP),
            text_y,
            self.hint.action(),
            self.label_ink,
        );
    }
}

/// [`BarElement`] decorator adding symmetric horizontal padding (`pad_x` on left and right) around
/// any wrapped `origin` element.
#[derive(Clone, Copy)]
struct PaddedElement<E> {
    origin: E,
    pad_x: u32,
}

impl<E> PaddedElement<E> {
    const fn new(origin: E, pad_x: u32) -> Self {
        Self { origin, pad_x }
    }
}

impl<E: BarElement> BarElement for PaddedElement<E> {
    fn width(&self) -> u32 {
        self.origin
            .width()
            .saturating_add(self.pad_x.saturating_mul(2))
    }

    fn paint<F: Framebuffer>(&self, fb: &mut F, cursor: BarCursor) {
        self.origin.paint(fb, cursor.shifted(self.pad_x));
    }
}

/// [`BarElement`] decorator highlighting an active region tab with a subtle `accent_soft`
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

/// [`RenderLayer`] decorator painting the bottom command bar (`PaddedElement` / `ActiveChip`
/// region tabs on the left, `1px` vertical [`HairlineDivider`], and borderless accent-key
/// [`ShortcutLabel`]s on the right).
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
        let strings = chrome.strings();
        let hints = PowerModalHints::with_strings(
            ShortcutPopupHints::with_strings(
                CappedHints::new(
                    SearchOpenHints::with_strings(
                        AppScopedHints::new(
                            NavFocusHints::with_strings(chrome.nav_focus(), strings),
                            chrome.nav_focus(),
                            chrome.app_hints(),
                        ),
                        scene.intent().visibility(),
                        strings,
                    ),
                    MAX_CONTEXT_HINTS,
                ),
                chrome.shortcut_popup(),
                strings,
            ),
            chrome.power_modal(),
            strings,
        );
        let content = hints.content();

        let font = theme.chrome_font();
        let mut cursor = BarCursor::new(bar.x().saturating_add(10), bar);
        if let RegionStrip::Visible(active_tab) = content.regions() {
            for tab in RegionTab::ALL {
                let tab_hint = tab.hint_in(strings);
                cursor = if active_tab == tab {
                    cursor.place(
                        &mut clipped,
                        ActiveChip::new(
                            PaddedElement::new(
                                ShortcutLabel::new(tab_hint, theme.accent, theme.text, font),
                                CHIP_PAD_X,
                            ),
                            theme,
                        ),
                        CHIP_GAP,
                    )
                } else {
                    cursor.place(
                        &mut clipped,
                        PaddedElement::new(
                            ShortcutLabel::new(tab_hint, theme.accent, theme.text_soft, font),
                            CHIP_PAD_X,
                        ),
                        CHIP_GAP,
                    )
                };
            }
            if !content.actions().is_empty() {
                cursor = cursor
                    .shifted(DIVIDER_MARGIN.saturating_sub(CHIP_GAP))
                    .place(
                        &mut clipped,
                        HairlineDivider::new(theme.text_muted),
                        DIVIDER_MARGIN,
                    );
            }
        }

        for &hint in content.actions() {
            cursor = cursor.place(
                &mut clipped,
                ShortcutLabel::new(hint, theme.accent, theme.text_soft, font),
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
        let (search_x, search_w) =
            accent_xs_on_bottom_row(NavFocus::NavSearch, PowerModalState::Closed);
        let (app_x, app_w) = accent_xs_on_bottom_row(NavFocus::Typing, PowerModalState::Closed);
        let (rail_x, rail_w) = accent_xs_on_bottom_row(NavFocus::NavTasks, PowerModalState::Closed);

        assert!(status_w > 20 && search_w > 20 && app_w > 20 && rail_w > 20);
        assert!(status_x < search_x && search_x < app_x && app_x < rail_x);

        let (_, modal_accent_count) =
            accent_xs_on_bottom_row(NavFocus::Typing, PowerModalState::Open { selected: 0 });
        assert_eq!(modal_accent_count, 0);
    }
}
