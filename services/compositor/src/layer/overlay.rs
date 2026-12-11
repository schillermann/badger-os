//! Always-visible persistent Central Intent Search bar ([`SearchBarLayer`]), in-place ranked
//! proposals dropdown ([`IntentOverlayLayer`]), and centered, focus-locked Trusted-Path Power
//! modal ([`PowerModalLayer`]).

use super::cards::{FilledBox, SharpBordered};
use super::RenderLayer;
use crate::font::{BitmapFont, RoundedBox, RoundedOutline};
use crate::scene::{DesktopLayoutMetrics, DesktopScene, NavFocus, PowerAction, PowerModalState};
use crate::surface::{ClippedFramebuffer, Color, Drawable, Framebuffer, Rect};
use crate::theme::DesktopTheme;

/// Immutable [`Drawable`] painting a rounded query/placeholder input box inside `rect`.
#[derive(Clone, Copy)]
struct SearchPromptBox<'a> {
    rect: Rect,
    radius: u32,
    bg: Color,
    border: Option<Color>,
    scene: &'a DesktopScene<'a>,
}

impl<'a> SearchPromptBox<'a> {
    const fn new(
        rect: Rect,
        radius: u32,
        bg: Color,
        border: Option<Color>,
        scene: &'a DesktopScene<'a>,
    ) -> Self {
        Self {
            rect,
            radius,
            bg,
            border,
            scene,
        }
    }
}

impl Drawable for SearchPromptBox<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let intent = self.scene.intent();
        let theme = self.scene.theme();
        RoundedBox::new(self.rect, self.radius, self.bg).draw(fb);
        if let Some(outline) = self.border {
            RoundedOutline::new(self.rect, self.radius, outline).draw(fb);
        }
        let mut clipped = ClippedFramebuffer::new(fb, self.rect.inset(2));
        let (prompt, color) = if intent.query().is_empty() {
            ("WHAT WOULD YOU LIKE TO DO?", theme.text_muted)
        } else {
            (intent.query(), theme.text)
        };
        let text_y = self
            .rect
            .y()
            .saturating_add(self.rect.height().saturating_sub(7) / 2);
        BitmapFont::new().draw_text(
            &mut clipped,
            self.rect.x().saturating_add(10),
            text_y,
            prompt,
            color,
            1,
        );
    }
}

/// [`RenderLayer`] decorator painting the always-visible persistent Intent Search bar cleanly
/// above workspace apps (side-by-side with the status pill on wide displays, stacked below it on
/// narrow displays, hidden in Fullscreen).
#[derive(Clone, Copy, Debug)]
pub struct SearchBarLayer<L> {
    origin: L,
}

impl<L> SearchBarLayer<L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: L) -> Self {
        Self { origin }
    }
}

impl<L: RenderLayer> RenderLayer for SearchBarLayer<L> {
    fn paint<F: Framebuffer>(
        &self,
        scene: &DesktopScene<'_>,
        metrics: &DesktopLayoutMetrics,
        fb: &mut F,
    ) {
        self.origin.paint(scene, metrics, fb);
        if let Some(bar) = metrics.search_bar() {
            let theme = scene.theme();
            let active =
                scene.chrome().nav_focus() == NavFocus::NavSearch || scene.intent().is_open();
            let bg = if active {
                theme.card_bg
            } else {
                theme.pill_bg
            };
            let border = if active {
                theme.accent
            } else {
                theme.pill_border
            };
            SearchPromptBox::new(bar, 10, bg, Some(border), scene).draw(fb);
        }
    }
}

/// Immutable [`Drawable`] painting the non-dimming Central Intent proposals card inside `panel`
/// starting at `list_top`.
#[derive(Clone, Copy)]
struct IntentProposalsCard<'a> {
    panel: Rect,
    list_top: u32,
    scene: &'a DesktopScene<'a>,
}

impl<'a> IntentProposalsCard<'a> {
    const fn new(panel: Rect, list_top: u32, scene: &'a DesktopScene<'a>) -> Self {
        Self {
            panel,
            list_top,
            scene,
        }
    }
}

impl Drawable for IntentProposalsCard<'_> {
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
        let mut row_y = self.list_top;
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

/// [`Drawable`] decorator overlaying an embedded [`SearchPromptBox`] at the top of `origin`
/// (used in Fullscreen where the persistent top bar is hidden).
#[derive(Clone, Copy)]
struct WithEmbeddedSearchPrompt<'a, D> {
    origin: D,
    panel: Rect,
    scene: &'a DesktopScene<'a>,
}

impl<'a, D> WithEmbeddedSearchPrompt<'a, D> {
    const fn new(origin: D, panel: Rect, scene: &'a DesktopScene<'a>) -> Self {
        Self {
            origin,
            panel,
            scene,
        }
    }
}

impl<D: Drawable> Drawable for WithEmbeddedSearchPrompt<'_, D> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        self.origin.draw(fb);
        let input_rect = Rect::new(
            self.panel.x().saturating_add(10),
            self.panel.y().saturating_add(10),
            self.panel.width().saturating_sub(20),
            24,
        );
        let mut clipped = ClippedFramebuffer::new(fb, self.panel.inset(2));
        SearchPromptBox::new(
            input_rect,
            6,
            self.scene.theme().card_subtle_bg,
            None,
            self.scene,
        )
        .draw(&mut clipped);
    }
}

/// [`RenderLayer`] decorator painting the non-dimming in-place Central Intent Surface proposals
/// dropdown (including `Switch to: …` open tasks).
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
        if !scene.intent().is_open() {
            return;
        }
        let panel = metrics.overlays().intent_panel();
        if metrics.search_bar().is_some() {
            IntentProposalsCard::new(panel, panel.y().saturating_add(8), scene).draw(fb);
        } else {
            let list_top = panel.y().saturating_add(42);
            WithEmbeddedSearchPrompt::new(
                IntentProposalsCard::new(panel, list_top, scene),
                panel,
                scene,
            )
            .draw(fb);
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
