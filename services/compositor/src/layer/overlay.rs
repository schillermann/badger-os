//! In-place Central Intent Surface overlay and centered, focus-locked Trusted-Path Power modal.

use super::cards::{FilledBox, SharpBordered};
use super::RenderLayer;
use crate::font::{BitmapFont, RoundedBox, RoundedOutline};
use crate::scene::{DesktopLayoutMetrics, DesktopScene, NavFocus, PowerAction, PowerModalState};
use crate::surface::{ClippedFramebuffer, Color, Drawable, Framebuffer, Rect};
use crate::theme::DesktopTheme;

/// Immutable [`Drawable`] painting the non-dimming in-place Central Intent Surface and ranked
/// proposals inside `panel`.
#[derive(Clone, Copy)]
struct IntentOverlayCard<'a> {
    panel: Rect,
    scene: &'a DesktopScene<'a>,
}

impl<'a> IntentOverlayCard<'a> {
    const fn new(panel: Rect, scene: &'a DesktopScene<'a>) -> Self {
        Self { panel, scene }
    }
}

impl Drawable for IntentOverlayCard<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let intent = self.scene.intent();
        let theme = self.scene.theme();
        let font = BitmapFont::new();

        RoundedBox::new(self.panel, 12, theme.card_bg).draw(fb);
        let border = if self.scene.chrome().nav_focus() == NavFocus::NavSearch {
            theme.accent
        } else {
            theme.border_soft
        };
        RoundedOutline::new(self.panel, 12, border).draw(fb);

        let mut clipped = ClippedFramebuffer::new(fb, self.panel.inset(2));
        let input_rect = Rect::new(
            self.panel.x().saturating_add(10),
            self.panel.y().saturating_add(10),
            self.panel.width().saturating_sub(20),
            24,
        );
        RoundedBox::new(input_rect, 6, theme.card_subtle_bg).draw(&mut clipped);
        let prompt = if intent.query().is_empty() {
            "WHAT WOULD YOU LIKE TO DO?"
        } else {
            intent.query()
        };
        let prompt_color = if intent.query().is_empty() {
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

        let mut row_y = input_rect.bottom().saturating_add(8);
        let row_h = 24u32;
        for (idx, item) in intent.proposals().iter().enumerate() {
            if row_y.saturating_add(row_h) > self.panel.bottom().saturating_sub(6) {
                break;
            }
            let row_rect = Rect::new(
                self.panel.x().saturating_add(10),
                row_y,
                self.panel.width().saturating_sub(20),
                row_h,
            );
            if idx == intent.selected() {
                RoundedBox::new(row_rect, 6, theme.accent_soft).draw(&mut clipped);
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
}

impl<L: RenderLayer> RenderLayer for IntentOverlayLayer<L> {
    fn paint<F: Framebuffer>(
        &self,
        scene: &DesktopScene<'_>,
        metrics: &DesktopLayoutMetrics,
        fb: &mut F,
    ) {
        self.origin.paint(scene, metrics, fb);
        if scene.intent().is_open() {
            IntentOverlayCard::new(metrics.overlays().intent_panel(), scene).draw(fb);
        }
    }
}

/// Immutable [`Drawable`] painting the Trusted-Path header strip of the Power modal.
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

impl Drawable for PowerModalHeader {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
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

/// Immutable [`Drawable`] painting one selectable option row inside the Trusted-Path Power modal.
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

impl Drawable for PowerModalOptionRow {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let font = BitmapFont::new();
        let (bg, border, ink) = self.palette();
        SharpBordered::new(FilledBox::new(self.rect, bg), self.rect, border).draw(fb);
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

/// Immutable [`Drawable`] composing the centered Trusted-Path Power & Session modal surface.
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

impl Drawable for PowerModalCard<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let modal = self.metrics.overlays().power_modal();
        SharpBordered::new(
            SharpBordered::new(
                FilledBox::new(modal, self.theme.card_bg),
                modal.inset(1),
                self.theme.accent,
            ),
            modal,
            self.theme.accent,
        )
        .draw(fb);

        let mut clipped = ClippedFramebuffer::new(fb, modal.inset(2));
        let header = Rect::new(
            modal.x().saturating_add(2),
            modal.y().saturating_add(2),
            modal.width().saturating_sub(4),
            36,
        );
        PowerModalHeader::new(header, self.theme).draw(&mut clipped);

        for (idx, action) in PowerAction::ALL.iter().copied().enumerate() {
            if let Some(row) = self.metrics.power_modal_option_rect(idx) {
                PowerModalOptionRow::new(row, action, idx == self.selected, self.theme)
                    .draw(&mut clipped);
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
}

impl<L: RenderLayer> RenderLayer for PowerModalLayer<L> {
    fn paint<F: Framebuffer>(
        &self,
        scene: &DesktopScene<'_>,
        metrics: &DesktopLayoutMetrics,
        fb: &mut F,
    ) {
        self.origin.paint(scene, metrics, fb);
        if let PowerModalState::Open { selected } = scene.chrome().power_modal() {
            PowerModalCard::new(metrics, selected, scene.theme()).draw(fb);
        }
    }
}
