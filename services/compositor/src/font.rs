//! Pure `#![no_std]`, zero-heap 5×7 bitmap font and 2D primitive painters operating strictly
//! through the hardware-blind [`Framebuffer`] trait.

use crate::surface::{Color, Framebuffer, Rect};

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
        let mut cursor_x = x;
        for ch in text.chars() {
            let rows = glyph_rows(ch);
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

/// Paints a 3-stop diagonal linear gradient across `rect` (`start -> mid -> end`).
pub fn fill_diagonal_gradient<F: Framebuffer>(
    fb: &mut F,
    rect: Rect,
    start: Color,
    mid: Color,
    end: Color,
) {
    let bounds = Rect::new(0, 0, fb.width(), fb.height()).intersect(rect);
    if bounds.is_empty() {
        return;
    }
    let max_sum = bounds
        .width()
        .saturating_sub(1)
        .saturating_add(bounds.height().saturating_sub(1))
        .max(1);
    let half = (max_sum / 2).max(1);

    for py in bounds.y()..bounds.bottom() {
        let dy = py - bounds.y();
        for px in bounds.x()..bounds.right() {
            let dx = px - bounds.x();
            let pos = dx.saturating_add(dy);
            let color = if pos <= half {
                start.lerp(mid, pos, half)
            } else {
                mid.lerp(end, pos - half, max_sum.saturating_sub(half).max(1))
            };
            fb.put_pixel(px, py, color);
        }
    }
}

/// Fills a rounded rectangle with corner radius `radius` using pure integer distance checks.
pub fn fill_rounded_rect<F: Framebuffer>(fb: &mut F, rect: Rect, radius: u32, color: Color) {
    let bounds = Rect::new(0, 0, fb.width(), fb.height()).intersect(rect);
    if bounds.is_empty() || color.alpha() == 0 {
        return;
    }
    let r = radius.min(rect.width() / 2).min(rect.height() / 2);
    if r == 0 {
        fb.fill_rect(bounds, color);
        return;
    }

    let r_sq = r.saturating_mul(r);
    for py in bounds.y()..bounds.bottom() {
        for px in bounds.x()..bounds.right() {
            if inside_rounded_rect(px, py, rect, r, r_sq) {
                fb.blend_pixel(px, py, color);
            }
        }
    }
}

/// Draws a 1px outline around a rounded rectangle.
pub fn stroke_rounded_rect<F: Framebuffer>(fb: &mut F, rect: Rect, radius: u32, color: Color) {
    let bounds = Rect::new(0, 0, fb.width(), fb.height()).intersect(rect);
    if bounds.is_empty() || color.alpha() == 0 {
        return;
    }
    let r = radius.min(rect.width() / 2).min(rect.height() / 2);
    let r_sq = r.saturating_mul(r);
    let inner = rect.inset(1);
    let inner_r = r.saturating_sub(1);
    let inner_r_sq = inner_r.saturating_mul(inner_r);

    for py in bounds.y()..bounds.bottom() {
        for px in bounds.x()..bounds.right() {
            if inside_rounded_rect(px, py, rect, r, r_sq)
                && (inner.is_empty() || !inside_rounded_rect(px, py, inner, inner_r, inner_r_sq))
            {
                fb.blend_pixel(px, py, color);
            }
        }
    }
}

/// Fills a crisp circle centered at `(cx, cy)` with `radius`.
pub fn fill_circle<F: Framebuffer>(fb: &mut F, cx: u32, cy: u32, radius: u32, color: Color) {
    if radius == 0 || color.alpha() == 0 {
        return;
    }
    let x0 = cx.saturating_sub(radius);
    let y0 = cy.saturating_sub(radius);
    let x1 = cx.saturating_add(radius).min(fb.width().saturating_sub(1));
    let y1 = cy.saturating_add(radius).min(fb.height().saturating_sub(1));
    let r_sq = radius.saturating_mul(radius);

    for py in y0..=y1 {
        let dy = py.abs_diff(cy);
        for px in x0..=x1 {
            let dx = px.abs_diff(cx);
            if dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy)) <= r_sq {
                fb.blend_pixel(px, py, color);
            }
        }
    }
}

/// Draws a horizontal row of progress dots (used by `InProgress` tiles in the Status Rail).
pub fn draw_progress_dots<F: Framebuffer>(
    fb: &mut F,
    x: u32,
    cy: u32,
    done: u16,
    total: u16,
    filled_color: Color,
    empty_color: Color,
) {
    let count = total.clamp(1, 8);
    let filled = done.min(count);
    for i in 0..count {
        let dot_x = x.saturating_add(u32::from(i).saturating_mul(10));
        let col = if i < filled {
            filled_color
        } else {
            empty_color
        };
        fill_circle(fb, dot_x, cy, 3, col);
    }
}

const fn inside_rounded_rect(px: u32, py: u32, rect: Rect, r: u32, r_sq: u32) -> bool {
    if px < rect.x() || px >= rect.right() || py < rect.y() || py >= rect.bottom() {
        return false;
    }
    if r == 0 {
        return true;
    }
    let left_in = rect.x().saturating_add(r);
    let right_in = rect.right().saturating_sub(r);
    let top_in = rect.y().saturating_add(r);
    let bottom_in = rect.bottom().saturating_sub(r);

    let cx = if px < left_in {
        left_in
    } else if px >= right_in {
        right_in.saturating_sub(1)
    } else {
        return true;
    };
    let cy = if py < top_in {
        top_in
    } else if py >= bottom_in {
        bottom_in.saturating_sub(1)
    } else {
        return true;
    };

    let dx = px.abs_diff(cx);
    let dy = py.abs_diff(cy);
    dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy)) <= r_sq
}

/// Compact 5×7 glyph lookup (maps lowercase to uppercase cleanly where needed for ultra-small
/// `no_std` footprint while keeping all digits and UI punctuation crisp).
const fn glyph_rows(ch: char) -> [u8; 7] {
    match ch {
        'ä' | 'Ä' => return [0x0A, 0x00, 0x0E, 0x11, 0x1F, 0x11, 0x11],
        'ö' | 'Ö' => return [0x0A, 0x00, 0x0E, 0x11, 0x11, 0x11, 0x0E],
        'ü' | 'Ü' => return [0x0A, 0x00, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'ß' => return [0x0E, 0x11, 0x12, 0x1C, 0x12, 0x11, 0x1E],
        '·' | '•' => return [0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00],
        '–' | '—' => return [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '=' => return [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00],
        _ => {}
    }
    match ch.to_ascii_uppercase() {
        ' ' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
        '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04],
        '#' => [0x0A, 0x1F, 0x0A, 0x0A, 0x1F, 0x0A, 0x00],
        '%' => [0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '*' => [0x00, 0x0A, 0x04, 0x1F, 0x04, 0x0A, 0x00],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x04, 0x04, 0x08],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x06, 0x06],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        ':' => [0x00, 0x06, 0x06, 0x00, 0x06, 0x06, 0x00],
        '>' => [0x10, 0x08, 0x04, 0x02, 0x04, 0x08, 0x10],
        '?' => [0x0E, 0x11, 0x02, 0x04, 0x04, 0x00, 0x04],
        '[' => [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E],
        ']' => [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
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
        _ => [0x0E, 0x11, 0x02, 0x04, 0x00, 0x04, 0x00],
    }
}
