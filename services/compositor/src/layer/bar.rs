//! Bottom command-bar [`RenderLayer`] and immutable [`BarElement`] primitives & decorators
//! (`ShortcutLabel`, `PaddedElement`, `ActiveChip`, `HairlineDivider`, `BarCursor`) in Elegant
//! Objects style:
//! - Left side: 4 fixed-position desktop region segment tabs (`Alt+S Status`, `Alt+Space Search`,
//!   `Alt+A App`, `Alt+R Rail`), composed from [`PaddedElement`] + [`ShortcutLabel`] and decorated
//!   by [`ActiveChip`] (`accent_soft` fill + `2px` bottom `accent` underline) when active.
//! - Center divider: crisp `1px` vertical [`HairlineDivider`] in `theme.text_muted`.
//! - Right side: priority-ordered contextual [`KeyHint`]s fitted dynamically to the remaining
//!   horizontal width via [`HintFitBudget`], followed by any trailing hint (e.g. `ALT+? ALL` /
//!   `ALT+? ALLE`) rendered with blue (`theme.accent`) borderless key legends plus neutral action
//!   labels.
//! - Focus-locked Trusted-Path modals hide the region tabs via [`PowerModalHints`].

use crate::font::Font;
use crate::scene::{
    AppScopedHints, CommandHints, DesktopLayoutMetrics, DesktopScene, ErrorModalHints,
    FullscreenHints, KeyHint, NavFocusHints, PowerModalHints, RegionStrip, RegionTab,
    SearchOpenHints, ShortcutPopupHints,
};
use crate::surface::{ClippedFramebuffer, Color, Framebuffer, Rect};
use crate::theme::DesktopTheme;

use super::RenderLayer;

const BAR_PAD_X: u32 = 10;
const KEY_TO_LABEL_GAP: u32 = 5;
const CHIP_PAD_X: u32 = 7;
const CHIP_GAP: u32 = 4;
const ACTION_GAP: u32 = 14;
const DIVIDER_MARGIN: u32 = 10;
const DIVIDER_HEIGHT: u32 = 14;

/// Immutable horizontal space budget determining how many contextual [`KeyHint`]s fit inside
/// the remaining command-bar width while preserving room for any trailing hint (e.g. `ALT+?`)
/// and right-edge action slot (e.g. the touch virtual-keyboard toggle button).
#[derive(Clone, Copy, Debug)]
struct HintFitBudget {
    right_edge: u32,
    trailing_reserve: u32,
}

impl HintFitBudget {
    const fn with_right_reserve(
        bar: Rect,
        trailing_width: Option<u32>,
        right_reserve: u32,
    ) -> Self {
        let right_edge = bar
            .right()
            .saturating_sub(BAR_PAD_X)
            .saturating_sub(right_reserve);
        let trailing_reserve = match trailing_width {
            Some(width) => ACTION_GAP.saturating_add(width),
            None => 0,
        };
        Self {
            right_edge,
            trailing_reserve,
        }
    }

    const fn fits(&self, x: u32, hint_width: u32) -> bool {
        x.saturating_add(hint_width)
            .saturating_add(self.trailing_reserve)
            <= self.right_edge
    }

    const fn fits_trailing(&self, x: u32, trailing_width: u32) -> bool {
        x.saturating_add(trailing_width) <= self.right_edge
    }
}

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

/// Reusable [`Drawable`] painting a horizontal strip of [`KeyHint`] pairs inside `rect` with
/// accent-blue keys and neutral action labels via [`ShortcutLabel`] and [`BarCursor`].
#[derive(Clone, Copy)]
pub(super) struct ShortcutRow<'a> {
    rect: Rect,
    hints: &'a [KeyHint],
    theme: DesktopTheme,
}

impl<'a> ShortcutRow<'a> {
    pub(super) const fn new(rect: Rect, hints: &'a [KeyHint], theme: DesktopTheme) -> Self {
        Self { rect, hints, theme }
    }
}

impl crate::surface::Drawable for ShortcutRow<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let font = self.theme.chrome_font();
        let mut cursor = BarCursor::new(self.rect.x(), self.rect);
        for &hint in self.hints {
            let label = ShortcutLabel::new(hint, self.theme.accent, self.theme.text_soft, font);
            if cursor.x() > self.rect.x()
                && cursor.x().saturating_add(label.width()) > self.rect.right()
            {
                break;
            }
            cursor = cursor.place(fb, label, ACTION_GAP);
        }
    }
}

/// Reusable [`Drawable`] painting a full-width bottom shortcuts bar (`theme.pill_bg` + `1px` top
/// border + accent-blue [`KeyHint`]s fitted within the bar's horizontal budget, reserving room on
/// the right for the touch virtual-keyboard toggle button).
#[derive(Clone, Copy)]
pub(super) struct BottomShortcutBar<'a> {
    screen: Rect,
    hints: &'a [KeyHint],
    theme: DesktopTheme,
}

impl<'a> BottomShortcutBar<'a> {
    pub(super) const fn new(screen: Rect, hints: &'a [KeyHint], theme: DesktopTheme) -> Self {
        Self {
            screen,
            hints,
            theme,
        }
    }
}

impl crate::surface::Drawable for BottomShortcutBar<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let ui_scale = self.theme.ui_scale();
        let Some(bar) = ui_scale.command_bar_rect(self.screen) else {
            return;
        };
        let mut clipped = ClippedFramebuffer::new(fb, bar);
        clipped.fill_rect(bar, self.theme.pill_bg);
        clipped.fill_rect(
            Rect::new(bar.x(), bar.y(), bar.width(), 1),
            self.theme.border_soft,
        );
        let font = self.theme.chrome_font();
        let mut cursor = BarCursor::new(bar.x().saturating_add(BAR_PAD_X), bar);
        let budget = HintFitBudget::with_right_reserve(bar, None, ui_scale.keyboard_toggle_width());
        for &hint in self.hints {
            let label = ShortcutLabel::new(hint, self.theme.accent, self.theme.text_soft, font);
            if !budget.fits(cursor.x(), label.width()) {
                break;
            }
            cursor = cursor.place(&mut clipped, label, ACTION_GAP);
        }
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
        let underline_h = self.theme.ui_scale().factor().saturating_add(1).min(4);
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
                bar.y()
                    .saturating_add(bar.height().saturating_sub(underline_h)),
                w,
                underline_h,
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
    height: u32,
}

impl HairlineDivider {
    const fn with_height(color: Color, height: u32) -> Self {
        Self { color, height }
    }
}

impl BarElement for HairlineDivider {
    fn width(&self) -> u32 {
        1
    }

    fn paint<F: Framebuffer>(&self, fb: &mut F, cursor: BarCursor) {
        let bar = cursor.bar();
        let h = self.height.min(bar.height().saturating_sub(4));
        let top = bar.y().saturating_add(bar.height().saturating_sub(h) / 2);
        fb.fill_rect(Rect::new(cursor.x(), top, 1, h), self.color);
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
        let nav_hints = NavFocusHints::with_strings(chrome.nav_focus(), strings);
        let app_hints = AppScopedHints::new(
            &nav_hints as &dyn CommandHints,
            chrome.nav_focus(),
            chrome.app_hints(),
        );
        let search_hints = SearchOpenHints::with_strings(
            &app_hints as &dyn CommandHints,
            scene.intent().visibility(),
            strings,
        );
        let fullscreen_hints =
            FullscreenHints::with_strings(&search_hints as &dyn CommandHints, strings);
        let active_hints: &dyn CommandHints = if scene.workspace().is_fullscreen() {
            &fullscreen_hints
        } else {
            &search_hints
        };
        let popup_hints =
            ShortcutPopupHints::with_strings(active_hints, chrome.shortcut_popup(), strings);
        let error_hints = ErrorModalHints::with_strings(
            &popup_hints as &dyn CommandHints,
            chrome.error_modal(),
            strings,
        );
        let power_hints = PowerModalHints::with_strings(
            &error_hints as &dyn CommandHints,
            chrome.power_modal(),
            strings,
        );
        let content = power_hints.content();

        let font = theme.chrome_font();
        let divider_h = font.line_height().saturating_add(5).max(DIVIDER_HEIGHT);
        let mut cursor = BarCursor::new(bar.x().saturating_add(BAR_PAD_X), bar);
        match content.regions() {
            RegionStrip::Visible(active_tab) => {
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
            }
            RegionStrip::Fullscreen(exit_hint) => {
                cursor = cursor.place(
                    &mut clipped,
                    ActiveChip::new(
                        PaddedElement::new(
                            ShortcutLabel::new(exit_hint, theme.accent, theme.text, font),
                            CHIP_PAD_X,
                        ),
                        theme,
                    ),
                    CHIP_GAP,
                );
            }
            RegionStrip::Hidden => {}
        }
        if !matches!(content.regions(), RegionStrip::Hidden)
            && (!content.actions().is_empty() || content.trailing().is_some())
        {
            cursor = cursor
                .shifted(DIVIDER_MARGIN.saturating_sub(CHIP_GAP))
                .place(
                    &mut clipped,
                    HairlineDivider::with_height(theme.text_muted, divider_h),
                    DIVIDER_MARGIN,
                );
        }

        let trailing_label = content
            .trailing()
            .map(|hint| ShortcutLabel::new(hint, theme.accent, theme.text_soft, font));
        let budget = HintFitBudget::with_right_reserve(
            bar,
            trailing_label.as_ref().map(BarElement::width),
            theme.ui_scale().keyboard_toggle_width(),
        );
        for &hint in content.actions() {
            let label = ShortcutLabel::new(hint, theme.accent, theme.text_soft, font);
            if !budget.fits(cursor.x(), label.width()) {
                break;
            }
            cursor = cursor.place(&mut clipped, label, ACTION_GAP);
        }
        if let Some(trailing) = trailing_label {
            if budget.fits_trailing(cursor.x(), trailing.width()) {
                let _ = cursor.place(&mut clipped, trailing, ACTION_GAP);
            }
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
        SearchVisibility, StatusTelemetry,
    };
    use crate::surface::{FakeFramebuffer, Framebuffer};
    use crate::theme::DesktopTheme;

    use super::*;

    fn accent_xs_on_bottom_row(
        focus: NavFocus,
        search: SearchVisibility,
        modal: PowerModalState,
    ) -> (u32, u32) {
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
            IntentOverlay::new(ProposalList::empty(), "", search, 0),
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
        let (status_x, status_w) = accent_xs_on_bottom_row(
            NavFocus::NavStatus,
            SearchVisibility::Closed,
            PowerModalState::Closed,
        );
        let (search_x, search_w) = accent_xs_on_bottom_row(
            NavFocus::Typing,
            SearchVisibility::Open,
            PowerModalState::Closed,
        );
        let (app_x, app_w) = accent_xs_on_bottom_row(
            NavFocus::Typing,
            SearchVisibility::Closed,
            PowerModalState::Closed,
        );
        let (rail_x, rail_w) = accent_xs_on_bottom_row(
            NavFocus::NavTasks,
            SearchVisibility::Closed,
            PowerModalState::Closed,
        );

        assert!(status_w > 20 && search_w > 20 && app_w > 20 && rail_w > 20);
        assert!(status_x < search_x && search_x < app_x && app_x < rail_x);

        let (_, modal_accent_count) = accent_xs_on_bottom_row(
            NavFocus::Typing,
            SearchVisibility::Closed,
            PowerModalState::Open { selected: 0 },
        );
        assert_eq!(modal_accent_count, 0);
    }

    #[test]
    fn hint_fit_budget_fills_available_width_while_reserving_trailing_alt_help() {
        let wide_bar = Rect::new(0, 0, 1280, 28);
        let narrow_bar = Rect::new(0, 0, 640, 28);
        let theme = DesktopTheme::calm_light();
        let font = theme.chrome_font();
        let trailing = ShortcutLabel::new(
            KeyHint::new("ALT+?", "ALL"),
            theme.accent,
            theme.text_soft,
            font,
        );
        let sample_hints = [
            KeyHint::new("WASD", "MOVE"),
            KeyHint::new("E", "SELECT"),
            KeyHint::new("F", "SAVE"),
            KeyHint::new("SHIFT+Q/E A/D G", "JUMP"),
            KeyHint::new("ESC", "WRITE"),
            KeyHint::new("B/K/H/L", "FORMAT"),
            KeyHint::new("C/X", "COPY/CUT"),
            KeyHint::new("R", "REPLACE"),
            KeyHint::new("U/SHIFT+U", "UNDO/REDO"),
        ];

        let toggle_reserve = theme.ui_scale().keyboard_toggle_width();
        let count_fitted = |bar: Rect, start_x: u32, reserve: u32| -> (usize, u32) {
            let budget = HintFitBudget::with_right_reserve(bar, Some(trailing.width()), reserve);
            let mut x = start_x;
            let mut fitted = 0;
            for hint in sample_hints {
                let w = ShortcutLabel::new(hint, theme.accent, theme.text_soft, font).width();
                if !budget.fits(x, w) {
                    break;
                }
                x += w + ACTION_GAP;
                fitted += 1;
            }
            let end = if budget.fits_trailing(x, trailing.width()) {
                x + trailing.width()
            } else {
                x
            };
            (fitted, end)
        };

        let (wide_count, wide_end) = count_fitted(wide_bar, 410, toggle_reserve);
        let (narrow_count, narrow_end) = count_fitted(narrow_bar, 410, toggle_reserve);
        assert!(
            wide_count > 5,
            "wide bar should show >5 hints, got {wide_count}"
        );
        assert!(narrow_count < wide_count);
        assert!(wide_end <= wide_bar.right() - BAR_PAD_X - toggle_reserve);
        assert!(narrow_end <= narrow_bar.right() - BAR_PAD_X - toggle_reserve);

        // Extremely narrow start_x must suppress even trailing `ALT+?` so it never enters the
        // bottom-right virtual-keyboard toggle button slot.
        let tight =
            HintFitBudget::with_right_reserve(narrow_bar, Some(trailing.width()), toggle_reserve);
        assert!(!tight.fits_trailing(narrow_bar.right() - toggle_reserve - 4, trailing.width()));
    }

    #[test]
    fn fullscreen_keeps_full_width_bottom_command_bar_with_app_hints() {
        let mut ws = Workspace::new();
        ws.open_task(TaskKind::Note, "Notes", "Body", TaskStatus::Idle, true)
            .unwrap();
        ws.toggle_fullscreen().unwrap();

        let theme = DesktopTheme::calm_light();
        let metrics = DesktopLayoutMetrics::compute(640, 240, &ws);
        let bar = metrics
            .overlays()
            .command_bar()
            .expect("command bar stays visible in fullscreen");
        assert_eq!(
            bar,
            Rect::new(
                0,
                240 - theme.ui_scale().command_bar_height(),
                640,
                theme.ui_scale().command_bar_height()
            )
        );
        assert_eq!(
            metrics.stage().primary_card(),
            Rect::new(0, 0, 640, 240 - bar.height())
        );

        const APP_HINTS: [KeyHint; 2] = [KeyHint::new("WASD", "MOVE"), KeyHint::new("F", "SAVE")];
        let chrome = Chrome::basic(
            NavFocus::Typing,
            StatusTelemetry::new("10:42", "Thu", true, 80),
        )
        .with_app_hints(&APP_HINTS);
        let scene = DesktopScene::new(
            &ws,
            IntentOverlay::closed(ProposalList::empty()),
            chrome,
            theme,
            None,
        );
        let mut fb = FakeFramebuffer::<{ 640 * 240 }>::new(640, 240).unwrap();
        CommandBarLayer::new(GradientCanvasLayer::new()).paint(&scene, &metrics, &mut fb);

        let has_accent = (bar.y()..bar.bottom())
            .any(|y| (bar.x()..bar.right()).any(|x| fb.get_pixel(x, y) == theme.accent));
        assert!(
            has_accent,
            "fullscreen command bar must paint exit chip and shortcut keys"
        );
    }
}
