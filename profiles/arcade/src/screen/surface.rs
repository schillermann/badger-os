//! Zero-heap integer-DDA media surface blitter and dimming decorator for ARMv6 TV rendering.

use badger_compositor::{Color, Drawable, Framebuffer, MediaSurfaceSource, Rect};

use super::palette::BG_BLACK;

/// Darkens a single pixel by ~35% (used for unselected launcher tiles).
#[inline]
const fn dim_color(c: Color) -> Color {
    Color::rgb(
        ((c.red() as u16 * 165) >> 8) as u8,
        ((c.green() as u16 * 165) >> 8) as u8,
        ((c.blue() as u16 * 165) >> 8) as u8,
    )
}

/// [`MediaSurfaceSource`] decorator that darkens sampled pixels by ~35% without altering the
/// underlying surface or introducing a boolean flag into [`MediaBlit`].
pub(crate) struct DimmedSurface<'a> {
    origin: &'a dyn MediaSurfaceSource,
}

impl<'a> DimmedSurface<'a> {
    /// Code-free primary constructor.
    pub(crate) const fn new(origin: &'a dyn MediaSurfaceSource) -> Self {
        Self { origin }
    }
}

impl MediaSurfaceSource for DimmedSurface<'_> {
    fn sample(&self, surface_id: u32, x: u32, y: u32) -> Color {
        dim_color(self.origin.sample(surface_id, x, y))
    }

    fn sample_row(&self, surface_id: u32, x_start: u32, y: u32, out: &mut [Color]) {
        self.origin.sample_row(surface_id, x_start, y, out);
        for slot in out {
            *slot = dim_color(*slot);
        }
    }
}

/// Fast, zero-heap, zero-per-pixel-division integer DDA nearest-neighbor blit from any
/// [`MediaSurfaceSource`] into `dest`.
pub(crate) struct MediaBlit<'a> {
    dest: Rect,
    source: &'a dyn MediaSurfaceSource,
    surface_id: u32,
    src_w: u32,
    src_h: u32,
}

impl<'a> MediaBlit<'a> {
    /// Code-free primary constructor.
    pub(crate) const fn new(
        dest: Rect,
        source: &'a dyn MediaSurfaceSource,
        surface_id: u32,
        src_w: u32,
        src_h: u32,
    ) -> Self {
        Self {
            dest,
            source,
            surface_id,
            src_w,
            src_h,
        }
    }
}

impl Drawable for MediaBlit<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let clipped = Rect::new(0, 0, fb.width(), fb.height()).intersect(self.dest);
        if clipped.is_empty() || self.src_w == 0 || self.src_h == 0 {
            return;
        }
        let dst_w = self.dest.width();
        let dst_h = self.dest.height();

        // Exact integer DDA starting coordinates & remainders (only 2 divisions for the entire blit,
        // avoiding hundreds of thousands of software `__aeabi_uidiv` calls on ARMv6).
        let y_num = (clipped.y() - self.dest.y()).saturating_mul(self.src_h);
        let mut sy = y_num / dst_h;
        let mut y_rem = y_num % dst_h;

        let x_num = (clipped.x() - self.dest.x()).saturating_mul(self.src_w);
        let sx_start = x_num / dst_w;
        let x_rem_start = x_num % dst_w;

        // Sample each unique source scanline once via `MediaSurfaceSource::sample_row` into a
        // compact L1-resident stack buffer (up to 512 px wide) to avoid per-pixel dynamic dispatch
        // and redundant per-tile work on ARMv6.
        const ROW_BUF_CAP: usize = 512;
        let mut row_buf = [BG_BLACK; ROW_BUF_CAP];
        let x_end_num =
            (clipped.right().saturating_sub(1) - self.dest.x()).saturating_mul(self.src_w);
        let sx_last = (x_end_num / dst_w).min(self.src_w.saturating_sub(1));
        let src_span = (sx_last.saturating_sub(sx_start) as usize) + 1;
        let use_row_buf = src_span <= ROW_BUF_CAP;
        let mut cached_sy = u32::MAX;

        for py in clipped.y()..clipped.bottom() {
            let mut sx = sx_start;
            let mut x_rem = x_rem_start;

            if use_row_buf {
                if sy != cached_sy {
                    self.source
                        .sample_row(self.surface_id, sx_start, sy, &mut row_buf[..src_span]);
                    cached_sy = sy;
                }
                for px in clipped.x()..clipped.right() {
                    let idx = (sx - sx_start) as usize;
                    fb.put_pixel(px, py, row_buf[idx]);

                    x_rem += self.src_w;
                    while x_rem >= dst_w {
                        x_rem -= dst_w;
                        sx += 1;
                    }
                }
            } else {
                let mut cached_sx = u32::MAX;
                let mut cached_color = BG_BLACK;

                for px in clipped.x()..clipped.right() {
                    if sx != cached_sx {
                        cached_color = self.source.sample(self.surface_id, sx, sy);
                        cached_sx = sx;
                    }
                    fb.put_pixel(px, py, cached_color);

                    x_rem += self.src_w;
                    while x_rem >= dst_w {
                        x_rem -= dst_w;
                        sx += 1;
                    }
                }
            }

            y_rem += self.src_h;
            while y_rem >= dst_h {
                y_rem -= dst_h;
                sy += 1;
            }
        }
    }
}
