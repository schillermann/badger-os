//! COM1-free linear framebuffer text console ([`FramebufferConsole`]) implementing
//! `badger_core::Console` using `badger-compositor`'s crisp 5×9 [`SystemFont`].
//!
//! Designed for real consumer x86_64 hardware without RS-232 COM1 (such as the Asus Eee PC
//! 1015PX `1024×600` display), enabling visible early-boot diagnostics and unmistakable
//! panic strips directly over any [`Framebuffer`] (including [`crate::GopFramebuffer`] and
//! [`crate::BgrSwizzledFramebuffer`]).
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

use badger_compositor::{Color, Font, Framebuffer, Rect, SystemFont};
use badger_core::Console;

/// Vertical leading pixels added below each 5×9 glyph row (`9 + 2 = 11px` line pitch).
const LINE_LEADING_PX: u32 = 2;
/// Default inner pixel inset when binding a full-screen diagnostic console.
const DEFAULT_MARGIN_PX: u32 = 8;
/// Horizontal tab stop width in monospace character columns.
const TAB_STOP_COLS: u32 = 4;

/// Immutable foreground/background color pair for [`FramebufferConsole`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenPalette {
    fg: Color,
    bg: Color,
}

impl ScreenPalette {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(fg: Color, bg: Color) -> Self {
        Self { fg, bg }
    }

    /// High-contrast boot-diagnostic palette (light ink on deep slate).
    #[must_use]
    pub const fn diagnostic() -> Self {
        Self::new(Color::rgb(0xE8, 0xEE, 0xF5), Color::rgb(0x14, 0x18, 0x1F))
    }

    /// Unmistakable panic-strip palette (white ink on deep crimson).
    #[must_use]
    pub const fn panic() -> Self {
        Self::new(Color::rgb(0xFF, 0xFF, 0xFF), Color::rgb(0x8B, 0x14, 0x1E))
    }

    /// Glyph foreground color.
    #[must_use]
    pub const fn fg(self) -> Color {
        self.fg
    }

    /// Cell and line background fill color.
    #[must_use]
    pub const fn bg(self) -> Color {
        self.bg
    }
}

/// Typed line-background freshness state avoiding naked boolean flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowCleanState {
    Dirty,
    Cleared,
}

/// Linear framebuffer [`Console`] rendering ASCII diagnostics with `badger-compositor`'s
/// 5×9 [`SystemFont`] inside a confined [`Rect`] with zero-heap ring-row wrapping.
pub struct FramebufferConsole<F> {
    fb: F,
    region: Rect,
    palette: ScreenPalette,
    col: u32,
    row: u32,
    row_state: RowCleanState,
    lines_written: u64,
}

impl<F> FramebufferConsole<F> {
    /// Primary code-free constructor binding `fb`, target `region`, and `palette`.
    #[must_use]
    pub const fn with_region(fb: F, region: Rect, palette: ScreenPalette) -> Self {
        Self {
            fb,
            region,
            palette,
            col: 0,
            row: 0,
            row_state: RowCleanState::Dirty,
            lines_written: 0,
        }
    }

    /// Active pixel rectangle painted by this console.
    #[must_use]
    pub const fn region(&self) -> Rect {
        self.region
    }

    /// Active foreground/background [`ScreenPalette`].
    #[must_use]
    pub const fn palette(&self) -> ScreenPalette {
        self.palette
    }

    /// Current character grid cursor `(col, row)`.
    #[must_use]
    pub const fn cursor(&self) -> (u32, u32) {
        (self.col, self.row)
    }

    /// Total newline transitions or automatic wraps performed since construction.
    #[must_use]
    pub const fn lines_written(&self) -> u64 {
        self.lines_written
    }

    /// Borrows the wrapped [`Framebuffer`].
    #[must_use]
    pub const fn inner(&self) -> &F {
        &self.fb
    }

    /// Mutably borrows the wrapped [`Framebuffer`].
    pub fn inner_mut(&mut self) -> &mut F {
        &mut self.fb
    }
}

impl<F: Framebuffer> FramebufferConsole<F> {
    /// Secondary constructor covering the full `fb` with a small margin and diagnostic palette.
    #[must_use]
    pub fn new(fb: F) -> Self {
        let w = fb.width();
        let h = fb.height();
        let inset_x = if w > DEFAULT_MARGIN_PX * 2 {
            DEFAULT_MARGIN_PX
        } else {
            0
        };
        let inset_y = if h > DEFAULT_MARGIN_PX * 2 {
            DEFAULT_MARGIN_PX
        } else {
            0
        };
        let region = Rect::new(
            inset_x,
            inset_y,
            w.saturating_sub(inset_x * 2),
            h.saturating_sub(inset_y * 2),
        );
        Self::with_region(fb, region, ScreenPalette::diagnostic())
    }

    /// Secondary constructor anchoring a top-edge crimson panic banner of up to `banner_height` px.
    #[must_use]
    pub fn panic_banner(fb: F, banner_height: u32) -> Self {
        let height = if banner_height < fb.height() {
            banner_height
        } else {
            fb.height()
        };
        let region = Rect::new(0, 0, fb.width(), height);
        Self::with_region(fb, region, ScreenPalette::panic())
    }

    /// Fills the entire console [`Rect`] with the background color and resets the cursor to `(0, 0)`.
    pub fn clear(&mut self) {
        self.fb.fill_rect(self.region, self.palette.bg());
        self.col = 0;
        self.row = 0;
        self.row_state = RowCleanState::Cleared;
    }

    fn cell_metrics() -> (u32, u32) {
        let font = SystemFont::new();
        let cell_w = font.char_advance('M').max(1);
        let line_h = font.line_height().saturating_add(LINE_LEADING_PX).max(1);
        (cell_w, line_h)
    }

    fn grid_dims(&self) -> (u32, u32) {
        let (cell_w, line_h) = Self::cell_metrics();
        let bounds = Rect::new(0, 0, self.fb.width(), self.fb.height()).intersect(self.region);
        (bounds.width() / cell_w, bounds.height() / line_h)
    }

    fn ensure_row_cleared(&mut self, line_h: u32) {
        if self.row_state == RowCleanState::Dirty {
            let y = self
                .region
                .y()
                .saturating_add(self.row.saturating_mul(line_h));
            let row_rect =
                Rect::new(self.region.x(), y, self.region.width(), line_h).intersect(self.region);
            self.fb.fill_rect(row_rect, self.palette.bg());
            self.row_state = RowCleanState::Cleared;
        }
    }

    fn advance_line(&mut self, max_rows: u32) {
        self.col = 0;
        self.lines_written = self.lines_written.saturating_add(1);
        if max_rows > 0 {
            self.row = (self.row + 1) % max_rows;
        }
        self.row_state = RowCleanState::Dirty;
    }
}

impl<F: Framebuffer> Console for FramebufferConsole<F> {
    fn put(&mut self, byte: u8) {
        let (cell_w, line_h) = Self::cell_metrics();
        let (max_cols, max_rows) = self.grid_dims();
        if max_cols == 0 || max_rows == 0 {
            return;
        }

        match byte {
            b'\r' => {
                self.col = 0;
            }
            b'\n' => {
                self.ensure_row_cleared(line_h);
                self.advance_line(max_rows);
            }
            b'\t' => {
                self.ensure_row_cleared(line_h);
                let next_stop = ((self.col / TAB_STOP_COLS) + 1).saturating_mul(TAB_STOP_COLS);
                if next_stop >= max_cols {
                    self.advance_line(max_rows);
                } else {
                    self.col = next_stop;
                }
            }
            printable => {
                self.ensure_row_cleared(line_h);
                let safe_byte = if (0x20..=0x7E).contains(&printable) {
                    printable
                } else {
                    b'?'
                };
                let buf = [safe_byte];
                if let Ok(glyph_str) = core::str::from_utf8(&buf) {
                    let px = self
                        .region
                        .x()
                        .saturating_add(self.col.saturating_mul(cell_w));
                    let py = self
                        .region
                        .y()
                        .saturating_add(self.row.saturating_mul(line_h));
                    SystemFont::new().paint_text(
                        &mut self.fb,
                        px,
                        py,
                        glyph_str,
                        self.palette.fg(),
                    );
                }
                self.col += 1;
                if self.col >= max_cols {
                    self.advance_line(max_rows);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use badger_core::{FakeConsole, MirroredConsole, Scribe};

    use super::*;
    use crate::gop::{BgrSwizzledFramebuffer, FakeGopFramebuffer};
    use crate::uefi::{GopPixelFormat, UefiFramebuffer};

    #[test]
    fn framebuffer_console_renders_5x9_glyphs_and_tracks_newlines_and_tabs() {
        let info = UefiFramebuffer::new(0xE000_0000, 128, 48, 128);
        let fb = FakeGopFramebuffer::<{ 128 * 48 }>::new(info).unwrap();
        let mut screen = FramebufferConsole::with_region(
            fb,
            Rect::new(0, 0, 128, 48),
            ScreenPalette::diagnostic(),
        );
        screen.clear();
        Scribe::new(&mut screen).println("OK\t1");

        assert_eq!(screen.cursor(), (0, 1));
        assert_eq!(screen.lines_written(), 1);

        // Verify background fill and at least one foreground glyph pixel inside row 0.
        let mut fg_pixels = 0usize;
        let mut bg_pixels = 0usize;
        for y in 0..11 {
            for x in 0..64 {
                let px = screen.inner().get_pixel(x, y);
                if px == ScreenPalette::diagnostic().fg() {
                    fg_pixels += 1;
                } else if px == ScreenPalette::diagnostic().bg() {
                    bg_pixels += 1;
                }
            }
        }
        assert!(fg_pixels > 0);
        assert!(bg_pixels > 0);
    }

    #[test]
    fn framebuffer_console_wraps_horizontally_and_rings_vertically_without_panicking() {
        // 24x22 fits exactly 4 columns (6px each) x 2 rows (11px each).
        let info = UefiFramebuffer::new(0xE000_0000, 24, 22, 24);
        let fb = FakeGopFramebuffer::<{ 24 * 22 }>::new(info).unwrap();
        let mut screen = FramebufferConsole::with_region(
            fb,
            Rect::new(0, 0, 24, 22),
            ScreenPalette::diagnostic(),
        );

        // Write 9 characters -> wraps row 0 -> row 1 -> wraps back to row 0, col 1.
        Scribe::new(&mut screen).print("ABCDEFGHI");
        assert_eq!(screen.cursor(), (1, 0));
        assert_eq!(screen.lines_written(), 2);
    }

    #[test]
    fn panic_banner_confines_crimson_strip_to_top_region_and_composes_with_mirrored_console() {
        let info = UefiFramebuffer::with_format(0xE000_0000, 96, 48, 96, GopPixelFormat::Rgbx8888);
        let mut raw_fb = FakeGopFramebuffer::<{ 96 * 48 }>::new(info).unwrap();
        let sentinel = Color::rgb(0x20, 0x40, 0x60);
        raw_fb.fill_rect(Rect::new(0, 0, 96, 48), sentinel);

        let mut serial_sink = FakeConsole::<64>::new();
        {
            let mut swizzled = BgrSwizzledFramebuffer::new(&mut raw_fb as &mut dyn Framebuffer);
            let mut banner =
                FramebufferConsole::panic_banner(&mut swizzled as &mut dyn Framebuffer, 16);
            let mut mirrored = MirroredConsole::new(&mut serial_sink, &mut banner);
            Scribe::new(&mut mirrored).println("[PANIC] test");
        }

        assert_eq!(serial_sink.text().unwrap(), "[PANIC] test\n");
        // Pixels below the 16px banner must remain untouched.
        assert_eq!(raw_fb.get_pixel(10, 30), sentinel);
        // Raw buffer inside the crimson banner has R<->B swapped panic background/foreground.
        assert_ne!(raw_fb.get_pixel(0, 0), sentinel);
    }

    #[test]
    fn tiny_framebuffer_region_is_a_safe_noop() {
        let info = UefiFramebuffer::new(0xE000_0000, 4, 4, 4);
        let fb = FakeGopFramebuffer::<16>::new(info).unwrap();
        let mut screen = FramebufferConsole::new(fb);
        Scribe::new(&mut screen).println("too small");
        assert_eq!(screen.cursor(), (0, 0));
        assert_eq!(screen.lines_written(), 0);
    }
}
