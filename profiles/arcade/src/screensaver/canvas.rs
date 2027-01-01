//! Shared zero-heap visual & integer-math building blocks for Badger Arcade screensavers:
//! - [`PixelCanvas`] for integer-scaled `320 × 180` retro pixel art on any [`Framebuffer`]
//! - [`scale_color`] for fixed-point RGB brightness scaling without floating point
//! - [`Wave16`] for smooth periodic motion without duplicated LUT arrays
//! - [`Starfield`] and [`SkyBands`] for reusable night/twilight sky composition.

use badger_compositor::{Color, Framebuffer, Rect};

use crate::screen::palette::BG_BLACK;

/// Logical 16:9 retro pixel-art width of every screensaver scene.
pub(super) const VIRTUAL_WIDTH: u32 = 320;

/// Logical 16:9 retro pixel-art height of every screensaver scene.
pub(super) const VIRTUAL_HEIGHT: u32 = 180;

/// Fixed-point shift (`1 << FP_SHIFT == 256` subpixels per virtual pixel).
pub(super) const FP_SHIFT: i32 = 8;

/// Scales RGB channels by `num / 256` without floating point.
#[inline]
pub(super) const fn scale_color(c: Color, num: u16) -> Color {
    Color::rgb(
        ((c.red() as u16 * num) >> 8) as u8,
        ((c.green() as u16 * num) >> 8) as u8,
        ((c.blue() as u16 * num) >> 8) as u8,
    )
}

/// Linearly blends between `a` (`t = 0`) and `b` (`t = 256`) without floating point.
#[inline]
pub(super) const fn lerp_color(a: Color, b: Color, t: u16) -> Color {
    let t = if t > 256 { 256 } else { t };
    let inv = 256 - t;
    Color::rgb(
        ((a.red() as u16 * inv + b.red() as u16 * t) >> 8) as u8,
        ((a.green() as u16 * inv + b.green() as u16 * t) >> 8) as u8,
        ((a.blue() as u16 * inv + b.blue() as u16 * t) >> 8) as u8,
    )
}

/// 16-step smooth periodic integer wave table (`-4..=4` or `-3..=3`).
#[derive(Clone, Copy, Debug)]
pub(super) struct Wave16(&'static [i32; 16]);

impl Wave16 {
    /// Standard amplitude `-4..=4` wave used for bobbing, swaying, spotlights, and palm fronds.
    pub(super) const STANDARD: Self =
        Self(&[0, 2, 3, 4, 4, 4, 3, 2, 0, -2, -3, -4, -4, -4, -3, -2]);

    /// Gentle amplitude `-3..=3` wave used for lantern sway, curtain flutter, and water reflections.
    pub(super) const GENTLE: Self = Self(&[0, 1, 2, 3, 3, 3, 2, 1, 0, -1, -2, -3, -3, -3, -2, -1]);

    /// Samples the wave at `phase` (wraps cleanly modulo 16).
    #[inline]
    pub(super) const fn at(self, phase: usize) -> i32 {
        self.0[phase & 15]
    }
}

/// Horizontal sky-gradient bands composed directly onto a [`PixelCanvas`].
#[derive(Clone, Copy, Debug)]
pub(super) struct SkyBands<'a> {
    start_y: i32,
    band_height: i32,
    colors: &'a [Color],
}

impl<'a> SkyBands<'a> {
    pub(super) const fn new(start_y: i32, band_height: i32, colors: &'a [Color]) -> Self {
        Self {
            start_y,
            band_height,
            colors,
        }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let w = VIRTUAL_WIDTH as i32;
        for (idx, &color) in self.colors.iter().enumerate() {
            canvas.rect(
                0,
                self.start_y + (idx as i32) * self.band_height,
                w,
                self.band_height,
                color,
            );
        }
    }
}

/// Twinkling night-sky starfield composed directly onto a [`PixelCanvas`].
#[derive(Clone, Copy, Debug)]
pub(super) struct Starfield<'a> {
    stars: &'a [(i32, i32, u32)],
    bright: Color,
    mid: Color,
    dim: Color,
}

impl<'a> Starfield<'a> {
    pub(super) const fn new(
        stars: &'a [(i32, i32, u32)],
        bright: Color,
        mid: Color,
        dim: Color,
    ) -> Self {
        Self {
            stars,
            bright,
            mid,
            dim,
        }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, frame: u32) {
        for &(x, y, phase) in self.stars {
            let cycle = (frame / 4 + phase) % 16;
            let color = match cycle {
                0 => self.bright,
                1 | 15 => self.mid,
                _ => self.dim,
            };
            canvas.px(x, y, color);
        }
    }
}

/// Crisp integer-scaled `320 × 180` retro pixel canvas centered on any [`Framebuffer`].
pub(super) struct PixelCanvas<'a, F: Framebuffer> {
    fb: &'a mut F,
    ox: u32,
    oy: u32,
    scale: u32,
}

impl<'a, F: Framebuffer> PixelCanvas<'a, F> {
    pub(super) fn new(fb: &'a mut F) -> Self {
        let w = fb.width();
        let h = fb.height();
        let scale = (w / VIRTUAL_WIDTH).min(h / VIRTUAL_HEIGHT).max(1);
        let used_w = VIRTUAL_WIDTH.saturating_mul(scale);
        let used_h = VIRTUAL_HEIGHT.saturating_mul(scale);
        let ox = w.saturating_sub(used_w) / 2;
        let oy = h.saturating_sub(used_h) / 2;
        Self { fb, ox, oy, scale }
    }

    pub(super) fn clear_black(&mut self) {
        let rect = Rect::new(0, 0, self.fb.width(), self.fb.height());
        self.fb.fill_rect(rect, BG_BLACK);
    }

    pub(super) fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: Color) {
        if w <= 0 || h <= 0 {
            return;
        }
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(VIRTUAL_WIDTH as i32);
        let y1 = (y + h).min(VIRTUAL_HEIGHT as i32);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let rx = self.ox + (x0 as u32) * self.scale;
        let ry = self.oy + (y0 as u32) * self.scale;
        let rw = ((x1 - x0) as u32) * self.scale;
        let rh = ((y1 - y0) as u32) * self.scale;
        self.fb.fill_rect(Rect::new(rx, ry, rw, rh), color);
    }

    #[inline]
    pub(super) fn px(&mut self, x: i32, y: i32, color: Color) {
        self.rect(x, y, 1, 1, color);
    }
}
