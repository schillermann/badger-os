//! Immutable zero-heap text labels, gamepad button hints, and fixed-capacity stack strings.

use core::fmt::{self, Write};

use badger_compositor::{
    Color, Drawable, Font, Framebuffer, Rect, RoundedBox, RoundedOutline, ScaledFont, SystemFont,
};

use super::palette::{ACCENT_BLUE_GLOW, ACCENT_BLUE_SOFT, BTN_CONFIRM, BTN_SELECT, TEXT_PRIMARY};

/// Horizontal text alignment inside a bounding [`Rect`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TextAlign {
    Left,
    Center,
    Right,
}

/// Immutable single-line text label that aligns and draws itself inside a bounding [`Rect`].
#[derive(Clone, Copy)]
pub(crate) struct TextLabel<'a> {
    bounds: Rect,
    text: &'a str,
    scale: u32,
    color: Color,
    align: TextAlign,
}

impl<'a> TextLabel<'a> {
    /// Code-free primary constructor.
    pub(crate) const fn new(
        bounds: Rect,
        text: &'a str,
        scale: u32,
        color: Color,
        align: TextAlign,
    ) -> Self {
        Self {
            bounds,
            text,
            scale,
            color,
            align,
        }
    }

    pub(crate) const fn left(bounds: Rect, text: &'a str, scale: u32, color: Color) -> Self {
        Self::new(bounds, text, scale, color, TextAlign::Left)
    }

    pub(crate) const fn centered(bounds: Rect, text: &'a str, scale: u32, color: Color) -> Self {
        Self::new(bounds, text, scale, color, TextAlign::Center)
    }

    pub(crate) const fn right(bounds: Rect, text: &'a str, scale: u32, color: Color) -> Self {
        Self::new(bounds, text, scale, color, TextAlign::Right)
    }
}

impl Drawable for TextLabel<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let font = ScaledFont::new(SystemFont::new(), self.scale);
        let text_w = font.measure_width(self.text);
        let x = match self.align {
            TextAlign::Left => self.bounds.x(),
            TextAlign::Center => self.bounds.x() + self.bounds.width().saturating_sub(text_w) / 2,
            TextAlign::Right => self.bounds.right().saturating_sub(text_w),
        };
        let y = self.bounds.y() + self.bounds.height().saturating_sub(font.line_height()) / 2;
        font.paint_text(fb, x, y, self.text, self.color);
    }
}

/// Fixed-capacity zero-heap ASCII formatter for `#![no_std]` display labels and diagnostics.
pub(crate) struct StackStr<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> StackStr<N> {
    /// Code-free primary constructor.
    pub(crate) const fn new() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
        }
    }

    pub(crate) fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> Write for StackStr<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for &b in s.as_bytes() {
            if self.len >= N {
                break;
            }
            self.bytes[self.len] = b;
            self.len += 1;
        }
        Ok(())
    }
}

/// Immutable gamepad button badge + borderless action label (`[BUTTON] LABEL`) so only the
/// button keycap is drawn as a pill and its description remains plain text.
#[derive(Clone, Copy)]
pub(crate) struct ButtonHint {
    x: u32,
    y: u32,
    button: &'static str,
    label: &'static str,
    badge_fill: Color,
    badge_border: Color,
    scale: u32,
}

impl ButtonHint {
    /// Code-free primary constructor (starts at `(0, 0)`; position with [`ButtonHint::at`]).
    pub(crate) const fn new(
        button: &'static str,
        label: &'static str,
        badge_fill: Color,
        badge_border: Color,
        scale: u32,
    ) -> Self {
        Self {
            x: 0,
            y: 0,
            button,
            label,
            badge_fill,
            badge_border,
            scale,
        }
    }

    pub(crate) const fn menu(scale: u32) -> Self {
        Self::new(
            BTN_SELECT,
            "MENU",
            ACCENT_BLUE_SOFT,
            ACCENT_BLUE_GLOW,
            scale,
        )
    }

    pub(crate) const fn play(scale: u32) -> Self {
        Self::new(
            BTN_CONFIRM,
            "PLAY",
            ACCENT_BLUE_GLOW,
            ACCENT_BLUE_GLOW,
            scale,
        )
    }

    pub(crate) const fn at(self, x: u32, y: u32) -> Self {
        Self { x, y, ..self }
    }

    fn font(&self) -> ScaledFont<SystemFont> {
        ScaledFont::new(SystemFont::new(), self.scale)
    }

    pub(crate) fn badge_width(&self) -> u32 {
        self.font().measure_width(self.button) + 12 * self.scale
    }

    pub(crate) fn gap(&self) -> u32 {
        6 * self.scale
    }

    pub(crate) fn size(&self) -> (u32, u32) {
        let font = self.font();
        (
            self.badge_width() + self.gap() + font.measure_width(self.label),
            font.line_height() + 8 * self.scale,
        )
    }
}

impl Drawable for ButtonHint {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let font = self.font();
        let pad_x = 6 * self.scale;
        let pad_y = 4 * self.scale;
        let badge_w = self.badge_width();
        let badge_h = font.line_height() + pad_y * 2;
        let badge_rect = Rect::new(self.x, self.y, badge_w, badge_h);

        RoundedBox::new(badge_rect, 6 * self.scale, self.badge_fill).draw(fb);
        RoundedOutline::new(badge_rect, 6 * self.scale, self.badge_border).draw(fb);
        font.paint_text(
            fb,
            self.x + pad_x,
            self.y + pad_y,
            self.button,
            TEXT_PRIMARY,
        );

        let label_x = self.x + badge_w + self.gap();
        font.paint_text(fb, label_x, self.y + pad_y, self.label, TEXT_PRIMARY);
    }
}

#[cfg(test)]
mod tests {
    extern crate alloc;

    use alloc::vec;
    use badger_compositor::{Drawable, Framebuffer, SliceFramebuffer};

    use super::*;
    use crate::screen::palette::BG_BLACK;

    #[test]
    fn button_hint_frames_only_button_and_keeps_description_borderless() {
        let hint = ButtonHint::menu(1);
        let (w, h) = hint.size();
        let mut pixels = vec![BG_BLACK.raw(); ((w + 4) * (h + 4)) as usize];
        let mut fb = SliceFramebuffer::new(&mut pixels, w + 4, h + 4).expect("valid fb");

        hint.at(2, 2).draw(&mut fb);

        let badge_w = hint.badge_width();
        let label_start_x = 2 + badge_w + hint.gap();

        let mut saw_badge_fill = false;
        let mut saw_badge_border = false;
        for y in 2..(2 + h) {
            for x in 2..(2 + badge_w) {
                let c = fb.get_pixel(x, y);
                if c == ACCENT_BLUE_SOFT {
                    saw_badge_fill = true;
                }
                if c == ACCENT_BLUE_GLOW {
                    saw_badge_border = true;
                }
            }
        }
        assert!(saw_badge_fill, "button keycap must have badge fill");
        assert!(saw_badge_border, "button keycap must have badge outline");

        let mut saw_label_ink = false;
        for y in 2..(2 + h) {
            for x in label_start_x..(2 + w) {
                let c = fb.get_pixel(x, y);
                assert!(
                    c == BG_BLACK || c == TEXT_PRIMARY,
                    "description pixel ({x}, {y}) must stay borderless, got {c:?}"
                );
                if c == TEXT_PRIMARY {
                    saw_label_ink = true;
                }
            }
        }
        assert!(saw_label_ink, "description text must be painted");
    }
}
