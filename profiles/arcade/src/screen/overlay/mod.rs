//! Centered OLED modal overlays (`ModalCard`, `MenuModal`, `HelpModal`, `AboutModal`).

mod about;
mod guide;
mod menu;

use badger_compositor::{
    Drawable, Font, Framebuffer, Rect, RoundedOutline, ScaledFont, SystemFont,
};

use crate::layout::ConsoleLayout;
use crate::session::{ConsoleModal, ConsoleSession};

use super::label::TextLabel;
use super::palette::{
    ACCENT_BLUE_GLOW, CARD_BG, CARD_BORDER, HEADER_DIVIDER, TEXT_PRIMARY, TEXT_SECONDARY,
};

use about::AboutModal;
use guide::HelpModal;
use menu::MenuModal;

/// Sharp-cornered elevated OLED modal card with bright blue accent border.
#[derive(Clone, Copy)]
pub(crate) struct ModalFrame(pub(crate) Rect);

impl Drawable for ModalFrame {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        fb.fill_rect(self.0, CARD_BG);
        RoundedOutline::new(self.0, 0, ACCENT_BLUE_GLOW).draw(fb);
        RoundedOutline::new(self.0.inset(1), 0, CARD_BORDER).draw(fb);
    }
}

/// Modal header layout variant (replaces boolean flags with explicit domain variants).
#[derive(Clone, Copy)]
pub(crate) enum ModalTitle<'a> {
    Centered(&'a str),
    LeftWithClose { title: &'a str, close: &'a str },
}

/// Immutable outer bounds, padding, and divider positions shared across modal cards.
#[derive(Clone, Copy)]
pub(crate) struct ModalMetrics {
    bounds: Rect,
    pad_x: u32,
    pad_y: u32,
    header_div_y: u32,
    footer_div_y: u32,
}

impl ModalMetrics {
    /// Code-free primary constructor.
    pub(crate) const fn new(
        bounds: Rect,
        pad_x: u32,
        pad_y: u32,
        header_div_y: u32,
        footer_div_y: u32,
    ) -> Self {
        Self {
            bounds,
            pad_x,
            pad_y,
            header_div_y,
            footer_div_y,
        }
    }

    pub(crate) const fn bounds(&self) -> Rect {
        self.bounds
    }

    pub(crate) const fn pad_x(&self) -> u32 {
        self.pad_x
    }

    pub(crate) const fn header_div_y(&self) -> u32 {
        self.header_div_y
    }

    pub(crate) const fn footer_div_y(&self) -> u32 {
        self.footer_div_y
    }
}

/// Shared modal card chrome (frame, title bar, dividers, centered footer).
#[derive(Clone, Copy)]
pub(crate) struct ModalCard<'a> {
    metrics: ModalMetrics,
    title: ModalTitle<'a>,
    footer: &'a str,
    scale: u32,
}

impl<'a> ModalCard<'a> {
    /// Code-free primary constructor.
    pub(crate) const fn new(
        metrics: ModalMetrics,
        title: ModalTitle<'a>,
        footer: &'a str,
        scale: u32,
    ) -> Self {
        Self {
            metrics,
            title,
            footer,
            scale,
        }
    }

    pub(crate) const fn metrics(&self) -> ModalMetrics {
        self.metrics
    }
}

impl Drawable for ModalCard<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let font = ScaledFont::new(SystemFont::new(), self.scale);
        let modal = self.metrics.bounds;
        let pad_x = self.metrics.pad_x;
        let inner_w = modal.width().saturating_sub(pad_x * 2);

        ModalFrame(modal).draw(fb);

        let title_y = modal.y() + self.metrics.pad_y;
        match self.title {
            ModalTitle::Centered(title) => {
                TextLabel::centered(
                    Rect::new(modal.x(), title_y, modal.width(), font.line_height()),
                    title,
                    self.scale,
                    TEXT_PRIMARY,
                )
                .draw(fb);
            }
            ModalTitle::LeftWithClose { title, close } => {
                let title_rect = Rect::new(modal.x() + pad_x, title_y, inner_w, font.line_height());
                TextLabel::left(title_rect, title, self.scale, TEXT_PRIMARY).draw(fb);
                let close_w = font.measure_width(close);
                let close_x = modal.right().saturating_sub(close_w + pad_x);
                if close_x > modal.x() + pad_x + font.measure_width(title) + 8 * self.scale {
                    font.paint_text(fb, close_x, title_y, close, ACCENT_BLUE_GLOW);
                }
            }
        }

        fb.fill_rect(
            Rect::new(modal.x() + pad_x, self.metrics.header_div_y, inner_w, 1),
            HEADER_DIVIDER,
        );
        fb.fill_rect(
            Rect::new(modal.x() + pad_x, self.metrics.footer_div_y, inner_w, 1),
            HEADER_DIVIDER,
        );

        let footer_rect = Rect::new(
            modal.x(),
            self.metrics.footer_div_y,
            modal.width(),
            modal.bottom().saturating_sub(self.metrics.footer_div_y),
        );
        TextLabel::centered(footer_rect, self.footer, self.scale, TEXT_SECONDARY).draw(fb);
    }
}

/// Active modal overlay dispatcher (single point of dispatch shared by full and dirty renders).
pub(crate) struct ModalOverlay<'a> {
    session: &'a ConsoleSession,
    layout: ConsoleLayout,
}

impl<'a> ModalOverlay<'a> {
    pub(crate) const fn new(session: &'a ConsoleSession, layout: ConsoleLayout) -> Self {
        Self { session, layout }
    }
}

impl Drawable for ModalOverlay<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        match self.session.modal() {
            ConsoleModal::None => {}
            ConsoleModal::Menu { selected } => {
                MenuModal::new(self.session, selected, self.layout).draw(fb);
            }
            ConsoleModal::Controls { return_to_menu } => {
                HelpModal::new(self.session, return_to_menu, self.layout).draw(fb);
            }
            ConsoleModal::About => {
                AboutModal::new(self.session, self.layout).draw(fb);
            }
        }
    }
}
