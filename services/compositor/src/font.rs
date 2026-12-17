//! Pure `#![no_std]`, zero-heap 5×7 bitmap font and 2D primitive painters operating strictly
//! through the hardware-blind [`Framebuffer`] trait.

use crate::shape::{AntiAliased, Disc, SHAPE_UNIT};
use crate::surface::{Color, Drawable, Framebuffer, Rect};

/// Glyph width in pixels at scale `1`.
pub const GLYPH_WIDTH: u32 = 5;

/// Glyph height in pixels at scale `1`.
pub const GLYPH_HEIGHT: u32 = 7;

/// Horizontal advance per character (`5` glyph + `1` kerning) at scale `1`.
pub const GLYPH_ADVANCE: u32 = 6;

/// Stateless 5×7 uppercase/lowercase/digit/punctuation ASCII bitmap font.
#[derive(Clone, Copy, Debug, Default)]
pub struct BitmapFont;

impl BitmapFont {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// Computes the pixel width of `text` rendered at integer `scale`.
    #[must_use]
    pub fn measure_width(&self, text: &str, scale: u32) -> u32 {
        let count = text.chars().count() as u32;
        if count == 0 || scale == 0 {
            return 0;
        }
        count
            .saturating_mul(GLYPH_ADVANCE)
            .saturating_sub(1)
            .saturating_mul(scale)
    }

    /// Draws `text` starting at `(x, y)` with integer `scale` (`>= 1`).
    pub fn draw_text<F: Framebuffer>(
        &self,
        fb: &mut F,
        x: u32,
        y: u32,
        text: &str,
        color: Color,
        scale: u32,
    ) {
        if scale == 0 || color.alpha() == 0 {
            return;
        }
        let glyphs = FallbackGlyph::new(LatinExtrasGlyphs::new(AsciiGlyphs::new()), '?');
        let mut cursor_x = x;
        for ch in text.chars() {
            let rows = glyphs.rows(ch).unwrap_or([0; 7]);
            for (row_idx, &bits) in rows.iter().enumerate() {
                for col in 0..GLYPH_WIDTH {
                    if (bits & (1 << (GLYPH_WIDTH - 1 - col))) != 0 {
                        let px = cursor_x.saturating_add(col.saturating_mul(scale));
                        let py = y.saturating_add((row_idx as u32).saturating_mul(scale));
                        if scale == 1 {
                            fb.blend_pixel(px, py, color);
                        } else {
                            fb.fill_rect(Rect::new(px, py, scale, scale), color);
                        }
                    }
                }
            }
            cursor_x = cursor_x.saturating_add(GLYPH_ADVANCE.saturating_mul(scale));
        }
    }
}

/// Maximum precomputed diagonal ramp length (`w + h - 1`) kept on the stack (`16 KiB`),
/// covering displays up to `2560x1440` (`3999 <= 4096`) without per-pixel division fallback.
const DIAGONAL_RAMP_CAP: usize = 4096;

/// Immutable 1D diagonal color lookup table for [`fill_diagonal_gradient`].
///
/// Precomputes `w + h - 1` interpolated ARGB8888 colors once instead of performing
/// three integer divisions per pixel across the full 2D framebuffer.
struct DiagonalRamp {
    colors: [u32; DIAGONAL_RAMP_CAP],
    len: usize,
}

impl DiagonalRamp {
    const fn from_parts(colors: [u32; DIAGONAL_RAMP_CAP], len: usize) -> Self {
        Self { colors, len }
    }

    fn precomputed(start: Color, mid: Color, end: Color, max_sum: u32) -> Option<Self> {
        let len = (max_sum as usize).checked_add(1)?;
        if len > DIAGONAL_RAMP_CAP {
            return None;
        }
        let half = (max_sum / 2).max(1);
        let tail = max_sum.saturating_sub(half).max(1);
        let mut colors = [0_u32; DIAGONAL_RAMP_CAP];
        for (idx, slot) in colors.iter_mut().take(len).enumerate() {
            let pos = idx as u32;
            let color = if pos <= half {
                start.lerp(mid, pos, half)
            } else {
                mid.lerp(end, pos - half, tail)
            };
            *slot = color.raw();
        }
        Some(Self::from_parts(colors, len))
    }

    fn row_slice(&self, dy: u32, width: u32) -> &[u32] {
        let start = dy as usize;
        let end = (start + width as usize).min(self.len);
        &self.colors[start..end]
    }
}

/// Immutable 3-stop diagonal linear gradient (`start -> mid -> end`) implementing [`Drawable`].
#[derive(Clone, Copy, Debug)]
pub struct DiagonalGradient {
    rect: Rect,
    start: Color,
    mid: Color,
    end: Color,
}

impl DiagonalGradient {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(rect: Rect, start: Color, mid: Color, end: Color) -> Self {
        Self {
            rect,
            start,
            mid,
            end,
        }
    }
}

impl Drawable for DiagonalGradient {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let bounds = Rect::new(0, 0, fb.width(), fb.height()).intersect(self.rect);
        if bounds.is_empty() {
            return;
        }
        let max_sum = bounds
            .width()
            .saturating_sub(1)
            .saturating_add(bounds.height().saturating_sub(1))
            .max(1);

        if let Some(ramp) = DiagonalRamp::precomputed(self.start, self.mid, self.end, max_sum) {
            for py in bounds.y()..bounds.bottom() {
                let dy = py - bounds.y();
                fb.blit_row(bounds.x(), py, ramp.row_slice(dy, bounds.width()));
            }
            return;
        }

        let half = (max_sum / 2).max(1);
        let tail = max_sum.saturating_sub(half).max(1);
        for py in bounds.y()..bounds.bottom() {
            let dy = py - bounds.y();
            for px in bounds.x()..bounds.right() {
                let dx = px - bounds.x();
                let pos = dx.saturating_add(dy);
                let color = if pos <= half {
                    self.start.lerp(self.mid, pos, half)
                } else {
                    self.mid.lerp(self.end, pos - half, tail)
                };
                fb.put_pixel(px, py, color);
            }
        }
    }
}

/// Immutable rounded-rectangle band geometry decomposing a rounded rect into a solid middle
/// band plus symmetric horizontal corner spans (eliminating per-pixel interior loops).
#[derive(Clone, Copy)]
struct RoundedRectGeometry {
    rect: Rect,
    radius: u32,
    radius_sq: u32,
    left_in: u32,
    right_in: u32,
    top_in: u32,
    bottom_in: u32,
}

impl RoundedRectGeometry {
    const fn from_parts(
        rect: Rect,
        radius: u32,
        radius_sq: u32,
        left_in: u32,
        right_in: u32,
        top_in: u32,
        bottom_in: u32,
    ) -> Self {
        Self {
            rect,
            radius,
            radius_sq,
            left_in,
            right_in,
            top_in,
            bottom_in,
        }
    }

    const fn clamped(rect: Rect, radius: u32) -> Self {
        let r = {
            let half_w = rect.width() / 2;
            let half_h = rect.height() / 2;
            let min_half = if half_w < half_h { half_w } else { half_h };
            if radius < min_half {
                radius
            } else {
                min_half
            }
        };
        Self::from_parts(
            rect,
            r,
            r.saturating_mul(r),
            rect.x().saturating_add(r),
            rect.right().saturating_sub(r),
            rect.y().saturating_add(r),
            rect.bottom().saturating_sub(r),
        )
    }

    const fn corner_inset(self, dy: u32) -> u32 {
        let dy_sq = dy.saturating_mul(dy);
        let mut inset = 0_u32;
        while inset < self.radius {
            let dx = self.radius - inset;
            if dx.saturating_mul(dx).saturating_add(dy_sq) <= self.radius_sq {
                break;
            }
            inset += 1;
        }
        inset
    }

    const fn corner_span(self, py: u32, cy: u32) -> Rect {
        let inset = self.corner_inset(py.abs_diff(cy));
        let x0 = self.rect.x().saturating_add(inset);
        let x1 = self.rect.right().saturating_sub(inset);
        if x1 <= x0 {
            Rect::new(x0, py, 0, 1)
        } else {
            Rect::new(x0, py, x1 - x0, 1)
        }
    }

    const fn middle_band(self) -> Rect {
        Rect::new(
            self.rect.x(),
            self.top_in,
            self.rect.width(),
            self.bottom_in.saturating_sub(self.top_in),
        )
    }

    const fn corner_boxes(self) -> [Rect; 4] {
        let r = self.radius;
        [
            Rect::new(self.rect.x(), self.rect.y(), r, r),
            Rect::new(self.right_in, self.rect.y(), r, r),
            Rect::new(self.rect.x(), self.bottom_in, r, r),
            Rect::new(self.right_in, self.bottom_in, r, r),
        ]
    }

    const fn contains(self, px: u32, py: u32) -> bool {
        if px < self.rect.x()
            || px >= self.rect.right()
            || py < self.rect.y()
            || py >= self.rect.bottom()
        {
            return false;
        }
        if self.radius == 0 {
            return true;
        }
        let cx = if px < self.left_in {
            self.left_in
        } else if px >= self.right_in {
            self.right_in.saturating_sub(1)
        } else {
            return true;
        };
        let cy = if py < self.top_in {
            self.top_in
        } else if py >= self.bottom_in {
            self.bottom_in.saturating_sub(1)
        } else {
            return true;
        };
        let dx = px.abs_diff(cx);
        let dy = py.abs_diff(cy);
        dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy)) <= self.radius_sq
    }
}

/// Immutable filled rounded rectangle implementing [`Drawable`].
#[derive(Clone, Copy, Debug)]
pub struct RoundedBox {
    rect: Rect,
    radius: u32,
    color: Color,
}

impl RoundedBox {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(rect: Rect, radius: u32, color: Color) -> Self {
        Self {
            rect,
            radius,
            color,
        }
    }
}

impl Drawable for RoundedBox {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let bounds = Rect::new(0, 0, fb.width(), fb.height()).intersect(self.rect);
        if bounds.is_empty() || self.color.alpha() == 0 {
            return;
        }
        let geom = RoundedRectGeometry::clamped(self.rect, self.radius);
        if geom.radius == 0 {
            fb.fill_rect(bounds, self.color);
            return;
        }

        let top_end = geom.top_in.min(bounds.bottom());
        for py in bounds.y()..top_end {
            let span = geom.corner_span(py, geom.top_in).intersect(bounds);
            if !span.is_empty() {
                fb.fill_rect(span, self.color);
            }
        }

        let middle = geom.middle_band().intersect(bounds);
        if !middle.is_empty() {
            fb.fill_rect(middle, self.color);
        }

        let bottom_start = geom.bottom_in.max(bounds.y());
        let bottom_cy = geom.bottom_in.saturating_sub(1);
        for py in bottom_start..bounds.bottom() {
            let span = geom.corner_span(py, bottom_cy).intersect(bounds);
            if !span.is_empty() {
                fb.fill_rect(span, self.color);
            }
        }
    }
}

/// Immutable 1px rounded rectangle outline implementing [`Drawable`].
#[derive(Clone, Copy, Debug)]
pub struct RoundedOutline {
    rect: Rect,
    radius: u32,
    color: Color,
}

impl RoundedOutline {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(rect: Rect, radius: u32, color: Color) -> Self {
        Self {
            rect,
            radius,
            color,
        }
    }
}

impl Drawable for RoundedOutline {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let bounds = Rect::new(0, 0, fb.width(), fb.height()).intersect(self.rect);
        if bounds.is_empty() || self.color.alpha() == 0 {
            return;
        }
        let geom = RoundedRectGeometry::clamped(self.rect, self.radius);
        let inner = self.rect.inset(1);
        if inner.is_empty() {
            RoundedBox::new(self.rect, geom.radius, self.color).draw(fb);
            return;
        }

        let horiz_w = geom.right_in.saturating_sub(geom.left_in);
        if horiz_w > 0 {
            let top_edge = Rect::new(geom.left_in, self.rect.y(), horiz_w, 1).intersect(bounds);
            if !top_edge.is_empty() {
                fb.fill_rect(top_edge, self.color);
            }
            let bottom_edge = Rect::new(
                geom.left_in,
                self.rect.bottom().saturating_sub(1),
                horiz_w,
                1,
            )
            .intersect(bounds);
            if !bottom_edge.is_empty() {
                fb.fill_rect(bottom_edge, self.color);
            }
        }

        let vert_h = geom.bottom_in.saturating_sub(geom.top_in);
        if vert_h > 0 {
            let left_edge = Rect::new(self.rect.x(), geom.top_in, 1, vert_h).intersect(bounds);
            if !left_edge.is_empty() {
                fb.fill_rect(left_edge, self.color);
            }
            let right_edge = Rect::new(self.rect.right().saturating_sub(1), geom.top_in, 1, vert_h)
                .intersect(bounds);
            if !right_edge.is_empty() {
                fb.fill_rect(right_edge, self.color);
            }
        }

        if geom.radius == 0 {
            return;
        }

        let inner_geom = RoundedRectGeometry::clamped(inner, geom.radius.saturating_sub(1));
        for corner in geom.corner_boxes() {
            let clipped = corner.intersect(bounds);
            for py in clipped.y()..clipped.bottom() {
                for px in clipped.x()..clipped.right() {
                    if geom.contains(px, py) && !inner_geom.contains(px, py) {
                        fb.blend_pixel(px, py, self.color);
                    }
                }
            }
        }
    }
}

/// Immutable filled circle implementing [`Drawable`].
#[derive(Clone, Copy, Debug)]
pub struct FilledDisc {
    cx: u32,
    cy: u32,
    radius: u32,
    color: Color,
}

impl FilledDisc {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(cx: u32, cy: u32, radius: u32, color: Color) -> Self {
        Self {
            cx,
            cy,
            radius,
            color,
        }
    }
}

impl Drawable for FilledDisc {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        if self.radius == 0 || self.color.alpha() == 0 {
            return;
        }
        let span = self.radius.saturating_add(1);
        let x0 = self.cx.saturating_sub(span);
        let y0 = self.cy.saturating_sub(span);
        let x1 = self.cx.saturating_add(span).saturating_add(1);
        let y1 = self.cy.saturating_add(span).saturating_add(1);
        let bounds = Rect::new(x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0));
        let side = bounds.width().min(bounds.height()).max(1) as i64;
        let cx_doubled = (x0 as i64) * 2 + (bounds.width() as i64);
        let cy_doubled = (y0 as i64) * 2 + (bounds.height() as i64);
        let disc_cx = (((self.cx as i64 * 2 + 1) - cx_doubled) * (SHAPE_UNIT as i64) / side) as i32;
        let disc_cy = (((self.cy as i64 * 2 + 1) - cy_doubled) * (SHAPE_UNIT as i64) / side) as i32;
        let disc_r = ((self.radius as i64) * 2 * (SHAPE_UNIT as i64) / side) as i32;
        AntiAliased::new(Disc::new(disc_cx, disc_cy, disc_r), bounds, self.color).draw(fb);
    }
}

/// Immutable horizontal row of progress dots implementing [`Drawable`].
#[derive(Clone, Copy, Debug)]
pub struct ProgressDots {
    x: u32,
    cy: u32,
    done: u16,
    total: u16,
    filled_color: Color,
    empty_color: Color,
}

impl ProgressDots {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        x: u32,
        cy: u32,
        done: u16,
        total: u16,
        filled_color: Color,
        empty_color: Color,
    ) -> Self {
        Self {
            x,
            cy,
            done,
            total,
            filled_color,
            empty_color,
        }
    }
}

impl Drawable for ProgressDots {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let count = self.total.clamp(1, 8);
        let filled = self.done.min(count);
        for i in 0..count {
            let dot_x = self.x.saturating_add(u32::from(i).saturating_mul(10));
            let col = if i < filled {
                self.filled_color
            } else {
                self.empty_color
            };
            FilledDisc::new(dot_x, self.cy, 3, col).draw(fb);
        }
    }
}

/// Minimal 1-method contract resolving a 5×7 bitmap raster for a Unicode scalar.
trait GlyphMap {
    /// Returns the 7-row bitmap mask for `ch`, or `None` when unsupported by this map.
    fn rows(&self, ch: char) -> Option<[u8; 7]>;
}

/// Base [`GlyphMap`] covering uppercase/lowercase ASCII letters, digits, and core punctuation.
#[derive(Clone, Copy)]
struct AsciiGlyphs;

impl AsciiGlyphs {
    const fn new() -> Self {
        Self
    }
}

impl GlyphMap for AsciiGlyphs {
    fn rows(&self, ch: char) -> Option<[u8; 7]> {
        Some(match ch.to_ascii_uppercase() {
            ' ' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
            '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04],
            '#' => [0x0A, 0x1F, 0x0A, 0x0A, 0x1F, 0x0A, 0x00],
            '%' => [0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03],
            '&' => [0x0C, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0D],
            '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
            ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
            '*' => [0x00, 0x0A, 0x04, 0x1F, 0x04, 0x0A, 0x00],
            '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
            ',' => [0x00, 0x00, 0x00, 0x00, 0x04, 0x04, 0x08],
            '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
            '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x06, 0x06],
            '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
            ':' => [0x00, 0x06, 0x06, 0x00, 0x06, 0x06, 0x00],
            '=' => [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00],
            '>' => [0x10, 0x08, 0x04, 0x02, 0x04, 0x08, 0x10],
            '?' => [0x0E, 0x11, 0x02, 0x04, 0x04, 0x00, 0x04],
            '[' => [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E],
            ']' => [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E],
            '^' => [0x04, 0x0A, 0x11, 0x00, 0x00, 0x00, 0x00],
            '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
            '|' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
            '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
            '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
            '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
            '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
            '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
            '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
            '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
            '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
            '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
            '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
            'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
            'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
            'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
            'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
            'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
            'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
            'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0E],
            'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
            'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
            'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
            'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
            'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
            'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
            'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
            'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
            'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
            'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
            'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
            'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
            'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
            'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
            'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
            'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
            'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
            'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
            'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
            _ => return None,
        })
    }
}

/// [`GlyphMap`] decorator adding German umlauts and typographic punctuation atop `origin`.
#[derive(Clone, Copy)]
struct LatinExtrasGlyphs<G> {
    origin: G,
}

impl<G> LatinExtrasGlyphs<G> {
    const fn new(origin: G) -> Self {
        Self { origin }
    }
}

impl<G: GlyphMap> GlyphMap for LatinExtrasGlyphs<G> {
    fn rows(&self, ch: char) -> Option<[u8; 7]> {
        match ch {
            'ä' | 'Ä' => Some([0x0A, 0x00, 0x0E, 0x11, 0x1F, 0x11, 0x11]),
            'ö' | 'Ö' => Some([0x0A, 0x00, 0x0E, 0x11, 0x11, 0x11, 0x0E]),
            'ü' | 'Ü' => Some([0x0A, 0x00, 0x11, 0x11, 0x11, 0x11, 0x0E]),
            'ß' => Some([0x0E, 0x11, 0x12, 0x1C, 0x12, 0x11, 0x1E]),
            '·' | '•' => Some([0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00]),
            '–' | '—' => Some([0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00]),
            _ => self.origin.rows(ch),
        }
    }
}

/// [`GlyphMap`] decorator substituting `fallback` whenever `origin` does not map a scalar.
#[derive(Clone, Copy)]
struct FallbackGlyph<G> {
    origin: G,
    fallback: char,
}

impl<G> FallbackGlyph<G> {
    const fn new(origin: G, fallback: char) -> Self {
        Self { origin, fallback }
    }
}

impl<G: GlyphMap> GlyphMap for FallbackGlyph<G> {
    fn rows(&self, ch: char) -> Option<[u8; 7]> {
        self.origin
            .rows(ch)
            .or_else(|| self.origin.rows(self.fallback))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::surface::{ClippedFramebuffer, FakeFramebuffer};

    #[test]
    fn diagonal_gradient_ramp_matches_per_pixel_formula() {
        let mut fast = FakeFramebuffer::<{ 64 * 48 }>::new(64, 48).unwrap();
        let mut ref_fb = FakeFramebuffer::<{ 64 * 48 }>::new(64, 48).unwrap();
        let rect = Rect::new(4, 3, 55, 41);
        let start = Color::rgb(0xE8, 0xEE, 0xF5);
        let mid = Color::rgb(0xF6, 0xF7, 0xFB);
        let end = Color::rgb(0xE2, 0xEC, 0xF8);

        DiagonalGradient::new(rect, start, mid, end).draw(&mut fast);

        let max_sum = (rect.width() - 1) + (rect.height() - 1);
        let half = (max_sum / 2).max(1);
        for py in rect.y()..rect.bottom() {
            for px in rect.x()..rect.right() {
                let pos = (px - rect.x()) + (py - rect.y());
                let color = if pos <= half {
                    start.lerp(mid, pos, half)
                } else {
                    mid.lerp(end, pos - half, max_sum.saturating_sub(half).max(1))
                };
                ref_fb.put_pixel(px, py, color);
            }
        }
        assert_eq!(fast.pixels(), ref_fb.pixels());
    }

    #[test]
    fn rounded_rect_fill_and_stroke_match_per_pixel_predicate() {
        for radius in [0, 1, 6, 12, 20] {
            let mut fast = FakeFramebuffer::<{ 64 * 48 }>::new(64, 48).unwrap();
            let mut ref_fb = FakeFramebuffer::<{ 64 * 48 }>::new(64, 48).unwrap();
            let bg = Color::rgb(0x20, 0x30, 0x40);
            fast.fill_rect(Rect::new(0, 0, 64, 48), bg);
            ref_fb.fill_rect(Rect::new(0, 0, 64, 48), bg);

            let rect = Rect::new(5, 4, 47, 35);
            let fill_col = Color::argb(200, 0xFF, 0xFF, 0xFF);
            let stroke_col = Color::rgb(0x3B, 0x82, 0xF6);

            RoundedBox::new(rect, radius, fill_col).draw(&mut fast);
            RoundedOutline::new(rect, radius, stroke_col).draw(&mut fast);

            let outer_geom = RoundedRectGeometry::clamped(rect, radius);
            let inner = rect.inset(1);
            let inner_geom =
                RoundedRectGeometry::clamped(inner, outer_geom.radius.saturating_sub(1));
            for py in rect.y()..rect.bottom() {
                for px in rect.x()..rect.right() {
                    if outer_geom.contains(px, py) {
                        ref_fb.blend_pixel(px, py, fill_col);
                    }
                    if outer_geom.contains(px, py)
                        && (inner.is_empty() || !inner_geom.contains(px, py))
                    {
                        ref_fb.blend_pixel(px, py, stroke_col);
                    }
                }
            }
            assert_eq!(
                fast.pixels(),
                ref_fb.pixels(),
                "mismatch for radius={radius}"
            );
        }
    }

    #[test]
    fn clipped_blit_row_respects_clip_bounds() {
        let mut fb = FakeFramebuffer::<{ 16 * 8 }>::new(16, 8).unwrap();
        let row = [Color::rgb(0x11, 0x22, 0x33).raw(); 10];
        {
            let mut clipped = ClippedFramebuffer::new(&mut fb, Rect::new(4, 2, 5, 3));
            clipped.blit_row(2, 3, &row);
        }
        assert_eq!(fb.get_pixel(3, 3), Color::TRANSPARENT);
        assert_eq!(fb.get_pixel(4, 3), Color::rgb(0x11, 0x22, 0x33));
        assert_eq!(fb.get_pixel(8, 3), Color::rgb(0x11, 0x22, 0x33));
        assert_eq!(fb.get_pixel(9, 3), Color::TRANSPARENT);
    }

    #[test]
    fn glyph_map_decorators_resolve_ampersand_latin_extras_and_fallback() {
        let base = AsciiGlyphs::new();
        assert!(base.rows('&').is_some());
        assert!(base.rows('ä').is_none());
        assert!(base.rows('\u{FFFD}').is_none());

        let composed = FallbackGlyph::new(LatinExtrasGlyphs::new(base), '?');
        assert_ne!(composed.rows('&'), composed.rows('?'));
        assert_ne!(composed.rows('|'), composed.rows('?'));
        assert!(composed.rows('ä').is_some());
        assert_eq!(composed.rows('\u{FFFD}'), composed.rows('?'));
    }
}
