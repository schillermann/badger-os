//! Shared dark OLED modal card and button chrome (`ModalFrame`, `ModalCard`, `ModalButtonFrame`).
//!
//! Used identically by the Badger Arcade `GAME MENU` / `BADGER ARCADE MENU` / `CONTROLS` / `ABOUT`
//! overlays and in-game [`crate::HudOverlay::MatchSetup`] modals (e.g. Badger Kart & Bomber
//! Badger) so every menu shares a single visual language and codebase.

use crate::font::{Font, RoundedOutline, ScaledFont, SystemFont};
use crate::surface::{Color, Drawable, Framebuffer, Rect};

/// Dark OLED modal card background.
pub const MODAL_BG: Color = Color::rgb(0x0E, 0x11, 0x18);
/// Inner modal card border and unselected button border.
pub const MODAL_BORDER: Color = Color::rgb(0x26, 0x32, 0x46);
/// Subtle 1 px horizontal divider below the header and above the footer.
pub const MODAL_DIVIDER: Color = Color::rgb(0x16, 0x22, 0x38);
/// Bright blue OLED outer accent glow for modal cards and focused buttons.
pub const MODAL_ACCENT: Color = Color::rgb(0x1E, 0x78, 0xFF);
/// Deep blue fill for focused standard modal buttons.
pub const MODAL_ACCENT_SOFT: Color = Color::rgb(0x10, 0x36, 0x74);
/// Crisp light inner focus ring for focused modal buttons.
pub const MODAL_ACTIVE_RING: Color = Color::rgb(0xF2, 0xF7, 0xFF);
/// Unselected modal button fill.
const MODAL_BUTTON_BG: Color = Color::rgb(0x16, 0x20, 0x32);
/// Focused destructive modal button fill.
const MODAL_DANGER_FILL: Color = Color::rgb(0x46, 0x16, 0x1E);
/// Focused destructive modal button border.
const MODAL_DANGER_BORDER: Color = Color::rgb(0xF0, 0x48, 0x56);
/// Primary crisp white text color for titles and focused buttons.
pub const MODAL_TEXT_PRIMARY: Color = Color::rgb(0xF4, 0xF7, 0xFC);
/// Secondary muted text color for footers and unfocused buttons.
pub const MODAL_TEXT_SECONDARY: Color = Color::rgb(0x98, 0xA8, 0xC2);

/// Sharp-cornered elevated OLED modal card with bright blue accent border.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModalFrame(pub Rect);

impl Drawable for ModalFrame {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        fb.fill_rect(self.0, MODAL_BG);
        RoundedOutline::new(self.0, 0, MODAL_ACCENT).draw(fb);
        RoundedOutline::new(self.0.inset(1), 0, MODAL_BORDER).draw(fb);
    }
}

/// Modal header layout variant (replaces boolean flags with explicit domain variants).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModalTitle<'a> {
    Centered(&'a str),
    LeftWithClose { title: &'a str, close: &'a str },
}

/// Immutable outer bounds, padding, and divider positions shared across modal cards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModalMetrics {
    bounds: Rect,
    pad_x: u32,
    pad_y: u32,
    header_div_y: u32,
    footer_div_y: u32,
}

impl ModalMetrics {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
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

    #[must_use]
    pub const fn bounds(&self) -> Rect {
        self.bounds
    }

    #[must_use]
    pub const fn pad_x(&self) -> u32 {
        self.pad_x
    }

    #[must_use]
    pub const fn pad_y(&self) -> u32 {
        self.pad_y
    }

    #[must_use]
    pub const fn header_div_y(&self) -> u32 {
        self.header_div_y
    }

    #[must_use]
    pub const fn footer_div_y(&self) -> u32 {
        self.footer_div_y
    }

    /// Computes a text-fitted, centered modal layout for a vertical stack of `row_count` uniform
    /// button rows (shared by `GAME MENU`, `BADGER ARCADE MENU`, and `MatchSetup`).
    #[must_use]
    pub fn for_rows(viewport: Rect, content_w: u32, row_count: u32, scale: u32) -> Self {
        let line_h = ScaledFont::new(SystemFont::new(), scale).line_height();
        let pad_x = 16 * scale;
        let pad_y = 12 * scale;
        let header_h = line_h + 10 * scale;
        let footer_h = line_h + 10 * scale;
        let row_h = Self::row_height(scale);
        let row_gap = Self::row_gap(scale);
        let buttons_h = row_count * row_h + row_count.saturating_sub(1) * row_gap + 16 * scale;

        let modal_w = (content_w + pad_x * 2).min(viewport.width().saturating_sub(16 * scale));
        let modal_h = (pad_y * 2 + header_h + buttons_h + footer_h)
            .min(viewport.height().saturating_sub(16 * scale));
        let modal_x = viewport.x() + viewport.width().saturating_sub(modal_w) / 2;
        let modal_y = viewport.y() + viewport.height().saturating_sub(modal_h) / 2;
        let bounds = Rect::new(modal_x, modal_y, modal_w, modal_h);
        Self::new(
            bounds,
            pad_x,
            pad_y,
            bounds.y() + pad_y + header_h,
            bounds.bottom().saturating_sub(footer_h + pad_y / 2),
        )
    }

    /// Standard stacked button row height for a given text scale.
    #[must_use]
    pub fn row_height(scale: u32) -> u32 {
        ScaledFont::new(SystemFont::new(), scale).line_height() + 14 * scale
    }

    /// Standard vertical gap between stacked modal buttons.
    #[must_use]
    pub const fn row_gap(scale: u32) -> u32 {
        8 * scale
    }

    /// Bounding rectangle of the `index`-th stacked button row inside this modal.
    #[must_use]
    pub fn row_rect(&self, index: u32, scale: u32) -> Rect {
        let row_h = Self::row_height(scale);
        let stride = row_h + Self::row_gap(scale);
        Rect::new(
            self.bounds.x() + self.pad_x,
            self.header_div_y + 9 * scale + index * stride,
            self.bounds.width().saturating_sub(self.pad_x * 2),
            row_h,
        )
    }
}

/// Shared modal card chrome (frame, title bar, dividers, centered footer).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModalCard<'a> {
    metrics: ModalMetrics,
    title: ModalTitle<'a>,
    footer: &'a str,
    scale: u32,
}

impl<'a> ModalCard<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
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

    #[must_use]
    pub const fn metrics(&self) -> ModalMetrics {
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
                let tw = font.measure_width(title);
                let tx = modal.x() + modal.width().saturating_sub(tw) / 2;
                font.paint_text(fb, tx, title_y, title, MODAL_TEXT_PRIMARY);
            }
            ModalTitle::LeftWithClose { title, close } => {
                font.paint_text(fb, modal.x() + pad_x, title_y, title, MODAL_TEXT_PRIMARY);
                let close_w = font.measure_width(close);
                let close_x = modal.right().saturating_sub(close_w + pad_x);
                if close_x > modal.x() + pad_x + font.measure_width(title) + 8 * self.scale {
                    font.paint_text(fb, close_x, title_y, close, MODAL_ACCENT);
                }
            }
        }

        fb.fill_rect(
            Rect::new(modal.x() + pad_x, self.metrics.header_div_y, inner_w, 1),
            MODAL_DIVIDER,
        );
        fb.fill_rect(
            Rect::new(modal.x() + pad_x, self.metrics.footer_div_y, inner_w, 1),
            MODAL_DIVIDER,
        );

        let footer_h = modal.bottom().saturating_sub(self.metrics.footer_div_y);
        let fw = font.measure_width(self.footer);
        let fx = modal.x() + modal.width().saturating_sub(fw) / 2;
        let fy = self.metrics.footer_div_y + footer_h.saturating_sub(font.line_height()) / 2;
        font.paint_text(fb, fx, fy, self.footer, MODAL_TEXT_SECONDARY);
    }
}

/// Shared sharp-cornered modal button background and selection outline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModalButtonFrame {
    bounds: Rect,
    fill: Color,
    border: Color,
    selected: bool,
}

impl ModalButtonFrame {
    /// Standard blue-highlighted modal button frame.
    #[must_use]
    pub const fn standard(bounds: Rect, selected: bool) -> Self {
        let (fill, border) = if selected {
            (MODAL_ACCENT_SOFT, MODAL_ACCENT)
        } else {
            (MODAL_BUTTON_BG, MODAL_BORDER)
        };
        Self {
            bounds,
            fill,
            border,
            selected,
        }
    }

    /// Destructive red-highlighted modal button frame (e.g. Exit Game / Power Off).
    #[must_use]
    pub const fn danger(bounds: Rect, selected: bool) -> Self {
        let (fill, border) = if selected {
            (MODAL_DANGER_FILL, MODAL_DANGER_BORDER)
        } else {
            (MODAL_BUTTON_BG, MODAL_BORDER)
        };
        Self {
            bounds,
            fill,
            border,
            selected,
        }
    }

    /// Recommended foreground text color for this button state.
    #[must_use]
    pub const fn text_color(&self) -> Color {
        if self.selected {
            MODAL_TEXT_PRIMARY
        } else {
            MODAL_TEXT_SECONDARY
        }
    }
}

impl Drawable for ModalButtonFrame {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        fb.fill_rect(self.bounds, self.fill);
        RoundedOutline::new(self.bounds, 0, self.border).draw(fb);
        if self.selected {
            RoundedOutline::new(self.bounds.inset(1), 0, MODAL_ACTIVE_RING).draw(fb);
        }
    }
}
