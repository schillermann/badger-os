//! Pure `#![no_std]`, zero-heap polymorphic [`Font`] & [`GlyphMap`] subsystem (with composable
//! Elegant Objects decorators) plus 2D primitive painters operating strictly through the
//! hardware-blind [`Framebuffer`] trait.

use crate::shape::{AntiAliased, Disc, SHAPE_UNIT};
use crate::surface::{Color, Drawable, Framebuffer, Rect};

/// Maximum bitmap raster rows carried by one immutable [`BitmapGlyph`].
const MAX_GLYPH_ROWS: usize = 16;

/// Immutable raster bitmap for a single glyph, encapsulating its own dimensions, advance, and
/// self-painting behavior (Tell, don't ask) so [`GlyphMap`] contracts never leak fixed array sizes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BitmapGlyph {
    width: u8,
    height: u8,
    advance: u8,
    rows: [u8; MAX_GLYPH_ROWS],
}

impl BitmapGlyph {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(width: u8, height: u8, advance: u8, rows: [u8; MAX_GLYPH_ROWS]) -> Self {
        Self {
            width,
            height,
            advance,
            rows,
        }
    }

    /// Secondary constructor for crisp 5×9 bitmap glyphs (`7px` cap height + `2px` descender,
    /// `6px` horizontal pen advance).
    #[must_use]
    pub const fn from_5x9(src: [u8; 9]) -> Self {
        Self::new(
            5,
            9,
            6,
            [
                src[0], src[1], src[2], src[3], src[4], src[5], src[6], src[7], src[8], 0, 0, 0, 0,
                0, 0, 0,
            ],
        )
    }

    /// Secondary constructor lifting a 7-row cap-height glyph onto the 9-row baseline grid.
    #[must_use]
    const fn from_5x7_cap(src: [u8; 7]) -> Self {
        Self::from_5x9([src[0], src[1], src[2], src[3], src[4], src[5], src[6], 0, 0])
    }

    /// Raster ink width in pixels (clamped to `8`, the bit width of each row mask).
    #[must_use]
    pub const fn width(self) -> u32 {
        let raw = self.width as u32;
        if raw > 8 {
            8
        } else {
            raw
        }
    }

    /// Full cell height in pixels (clamped to [`MAX_GLYPH_ROWS`]).
    #[must_use]
    pub const fn height(self) -> u32 {
        let raw = self.height as u32;
        if raw > MAX_GLYPH_ROWS as u32 {
            MAX_GLYPH_ROWS as u32
        } else {
            raw
        }
    }

    /// Horizontal pen advance in pixels.
    #[must_use]
    pub const fn advance(self) -> u32 {
        self.advance as u32
    }

    /// Returns `true` when pixel `(col, row)` inside this glyph's raster is lit.
    #[must_use]
    pub const fn is_lit(self, col: u32, row: u32) -> bool {
        let w = self.width();
        let h = self.height();
        if col >= w || row >= h {
            return false;
        }
        let bits = self.rows[row as usize];
        let shift = (w - 1) - col;
        (bits & (1u8 << shift)) != 0
    }

    /// Paints this glyph at 1:1 pixel scale with its top-left corner at `(x, y)`.
    pub fn paint<F: Framebuffer>(self, fb: &mut F, x: u32, y: u32, color: Color) {
        if color.alpha() == 0 {
            return;
        }
        let h = self.height();
        let w = self.width();
        for row in 0..h {
            let bits = self.rows[row as usize];
            if bits == 0 {
                continue;
            }
            let py = y.saturating_add(row);
            for col in 0..w {
                if (bits & (1u8 << (w - 1 - col))) != 0 {
                    fb.blend_pixel(x.saturating_add(col), py, color);
                }
            }
        }
    }
}

/// Polymorphic contract resolving [`BitmapGlyph`] rasters for Unicode scalars without leaking
/// fixed pixel dimensions.
pub trait GlyphMap {
    /// Nominal line height in pixels for glyphs produced by this map.
    fn line_height(&self) -> u32;

    /// Resolves `ch` to its [`BitmapGlyph`], or `None` when unsupported by this map.
    fn glyph(&self, ch: char) -> Option<BitmapGlyph>;
}

impl<G: GlyphMap + ?Sized> GlyphMap for &G {
    fn line_height(&self) -> u32 {
        (**self).line_height()
    }

    fn glyph(&self, ch: char) -> Option<BitmapGlyph> {
        (**self).glyph(ch)
    }
}

/// Hardware-blind polymorphic text typeface contract encapsulating glyph metrics, rasterization,
/// and scaling behind a uniform measuring and painting API.
pub trait Font {
    /// Full vertical cell height of one rendered line in pixels.
    fn line_height(&self) -> u32;

    /// Horizontal pen advance in pixels occupied by a single scalar `ch`.
    fn char_advance(&self, ch: char) -> u32;

    /// Visual horizontal width of `text` in pixels (`0` when empty).
    fn measure_width(&self, text: &str) -> u32;

    /// Paints `text` with its top-left corner at `(x, y)` in `color` onto `fb`.
    fn paint_text<F: Framebuffer>(&self, fb: &mut F, x: u32, y: u32, text: &str, color: Color);
}

/// Immutable [`Font`] painting 1:1 bitmap glyphs resolved through an injected [`GlyphMap`].
#[derive(Clone, Copy, Debug)]
pub struct BitmapFont<G> {
    glyphs: G,
}

impl<G> BitmapFont<G> {
    /// Code-free primary constructor injecting the [`GlyphMap`] source.
    #[must_use]
    pub const fn new(glyphs: G) -> Self {
        Self { glyphs }
    }
}

impl<G: GlyphMap> Font for BitmapFont<G> {
    fn line_height(&self) -> u32 {
        self.glyphs.line_height()
    }

    fn char_advance(&self, ch: char) -> u32 {
        self.glyphs.glyph(ch).map_or(0, BitmapGlyph::advance)
    }

    fn measure_width(&self, text: &str) -> u32 {
        let mut cursor = 0u32;
        let mut width = 0u32;
        for ch in text.chars() {
            if let Some(glyph) = self.glyphs.glyph(ch) {
                width = cursor.saturating_add(glyph.width());
                cursor = cursor.saturating_add(glyph.advance());
            }
        }
        width
    }

    fn paint_text<F: Framebuffer>(&self, fb: &mut F, x: u32, y: u32, text: &str, color: Color) {
        if color.alpha() == 0 {
            return;
        }
        let mut cursor_x = x;
        for ch in text.chars() {
            if let Some(glyph) = self.glyphs.glyph(ch) {
                glyph.paint(fb, cursor_x, y, color);
                cursor_x = cursor_x.saturating_add(glyph.advance());
            }
        }
    }
}

/// Private [`Framebuffer`] decorator magnifying 1:1 pixel writes by an integer `factor` anchored
/// at `(anchor_x, anchor_y)`, enabling [`ScaledFont`] to decorate any [`Font`] polymorphically.
struct MagnifiedFramebuffer<'a, F> {
    origin: &'a mut F,
    anchor_x: u32,
    anchor_y: u32,
    factor: u32,
}

impl<'a, F> MagnifiedFramebuffer<'a, F> {
    const fn new(origin: &'a mut F, anchor_x: u32, anchor_y: u32, factor: u32) -> Self {
        Self {
            origin,
            anchor_x,
            anchor_y,
            factor,
        }
    }
}

impl<F: Framebuffer> Framebuffer for MagnifiedFramebuffer<'_, F> {
    fn width(&self) -> u32 {
        if self.factor == 0 {
            return 0;
        }
        self.origin
            .width()
            .saturating_sub(self.anchor_x)
            .div_ceil(self.factor)
    }

    fn height(&self) -> u32 {
        if self.factor == 0 {
            return 0;
        }
        self.origin
            .height()
            .saturating_sub(self.anchor_y)
            .div_ceil(self.factor)
    }

    fn put_pixel(&mut self, x: u32, y: u32, color: Color) {
        if self.factor == 0 {
            return;
        }
        let px = self.anchor_x.saturating_add(x.saturating_mul(self.factor));
        let py = self.anchor_y.saturating_add(y.saturating_mul(self.factor));
        for dy in 0..self.factor {
            for dx in 0..self.factor {
                self.origin
                    .put_pixel(px.saturating_add(dx), py.saturating_add(dy), color);
            }
        }
    }

    fn get_pixel(&self, x: u32, y: u32) -> Color {
        self.origin.get_pixel(
            self.anchor_x.saturating_add(x.saturating_mul(self.factor)),
            self.anchor_y.saturating_add(y.saturating_mul(self.factor)),
        )
    }

    fn blend_pixel(&mut self, x: u32, y: u32, color: Color) {
        if self.factor == 0 || color.alpha() == 0 {
            return;
        }
        let px = self.anchor_x.saturating_add(x.saturating_mul(self.factor));
        let py = self.anchor_y.saturating_add(y.saturating_mul(self.factor));
        if self.factor == 1 {
            self.origin.blend_pixel(px, py, color);
        } else {
            self.origin
                .fill_rect(Rect::new(px, py, self.factor, self.factor), color);
        }
    }

    fn fill_rect(&mut self, rect: Rect, color: Color) {
        if self.factor == 0 || rect.is_empty() || color.alpha() == 0 {
            return;
        }
        let scaled = Rect::new(
            self.anchor_x
                .saturating_add(rect.x().saturating_mul(self.factor)),
            self.anchor_y
                .saturating_add(rect.y().saturating_mul(self.factor)),
            rect.width().saturating_mul(self.factor),
            rect.height().saturating_mul(self.factor),
        );
        self.origin.fill_rect(scaled, color);
    }
}

/// [`Font`] decorator magnifying any wrapped [`Font`] by an integer pixel `factor` (`>= 1`).
#[derive(Clone, Copy, Debug)]
pub struct ScaledFont<T> {
    origin: T,
    factor: u32,
}

impl<T> ScaledFont<T> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: T, factor: u32) -> Self {
        Self { origin, factor }
    }
}

impl<T: Font> Font for ScaledFont<T> {
    fn line_height(&self) -> u32 {
        self.origin.line_height().saturating_mul(self.factor)
    }

    fn char_advance(&self, ch: char) -> u32 {
        self.origin.char_advance(ch).saturating_mul(self.factor)
    }

    fn measure_width(&self, text: &str) -> u32 {
        self.origin.measure_width(text).saturating_mul(self.factor)
    }

    fn paint_text<F: Framebuffer>(&self, fb: &mut F, x: u32, y: u32, text: &str, color: Color) {
        if self.factor == 0 || color.alpha() == 0 {
            return;
        }
        if self.factor == 1 {
            self.origin.paint_text(fb, x, y, text, color);
        } else {
            let mut magnified = MagnifiedFramebuffer::new(fb, x, y, self.factor);
            self.origin.paint_text(&mut magnified, 0, 0, text, color);
        }
    }
}

/// Immutable value object pairing a UTF-8 slice with an injected [`Font`] to measure visual
/// widths and sub-range pen advances without procedural helpers or monospace assumptions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextRun<'a, T> {
    text: &'a str,
    font: T,
}

impl<'a, T> TextRun<'a, T> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(text: &'a str, font: T) -> Self {
        Self { text, font }
    }
}

impl<T: Font> TextRun<'_, T> {
    /// Visual ink width of the full text run in pixels.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.font.measure_width(self.text)
    }

    /// Total horizontal pen advance of the full text run in pixels.
    #[must_use]
    pub fn advance(&self) -> u32 {
        self.text.chars().fold(0u32, |acc, ch| {
            acc.saturating_add(self.font.char_advance(ch))
        })
    }

    /// Horizontal pen advance of `char_len` Unicode scalars starting at `char_start`.
    #[must_use]
    pub fn advance_range(&self, char_start: usize, char_len: usize) -> u32 {
        self.text
            .chars()
            .skip(char_start)
            .take(char_len)
            .fold(0u32, |acc, ch| {
                acc.saturating_add(self.font.char_advance(ch))
            })
    }
}

/// Deterministic [`Font`] fake for isolated unit testing of layout, wrapping, and decorators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FakeFont {
    line_height: u32,
    char_advance: u32,
}

impl FakeFont {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(line_height: u32, char_advance: u32) -> Self {
        Self {
            line_height,
            char_advance,
        }
    }
}

impl Font for FakeFont {
    fn line_height(&self) -> u32 {
        self.line_height
    }

    fn char_advance(&self, _ch: char) -> u32 {
        self.char_advance
    }

    fn measure_width(&self, text: &str) -> u32 {
        (text.chars().count() as u32).saturating_mul(self.char_advance)
    }

    fn paint_text<F: Framebuffer>(&self, fb: &mut F, x: u32, y: u32, text: &str, color: Color) {
        if color.alpha() == 0 {
            return;
        }
        let mut cursor_x = x;
        for ch in text.chars() {
            if ch != ' ' {
                fb.fill_rect(
                    Rect::new(cursor_x, y, self.char_advance, self.line_height),
                    color,
                );
            }
            cursor_x = cursor_x.saturating_add(self.char_advance);
        }
    }
}

/// Terminal empty [`GlyphMap`] returning `None` for every scalar so individual glyph-map
/// decorators can compose cleanly inside a flat [`GlyphMapChain`] without generic towers (`R15`).
#[derive(Clone, Copy, Debug, Default)]
struct AbsentGlyphs;

impl GlyphMap for AbsentGlyphs {
    fn line_height(&self) -> u32 {
        9
    }

    fn glyph(&self, _ch: char) -> Option<BitmapGlyph> {
        None
    }
}

/// Flat `#![no_std]` zero-heap [`GlyphMap`] querying an ordered slice of trait objects.
#[derive(Clone, Copy)]
struct GlyphMapChain<'a> {
    maps: &'a [&'a (dyn GlyphMap + Sync)],
}

impl<'a> GlyphMapChain<'a> {
    const fn new(maps: &'a [&'a (dyn GlyphMap + Sync)]) -> Self {
        Self { maps }
    }
}

impl GlyphMap for GlyphMapChain<'_> {
    fn line_height(&self) -> u32 {
        self.maps.first().map_or(9, |m| m.line_height())
    }

    fn glyph(&self, ch: char) -> Option<BitmapGlyph> {
        for map in self.maps {
            if let Some(glyph) = map.glyph(ch) {
                return Some(glyph);
            }
        }
        None
    }
}

static LATIN1_MAP: Latin1GlyphMap<AbsentGlyphs> = Latin1GlyphMap::new(AbsentGlyphs);
static LATIN_EXTRAS_MAP: LatinExtrasGlyphs<AbsentGlyphs> = LatinExtrasGlyphs::new(AbsentGlyphs);
static PUNCTUATION_MAP: PunctuationGlyphs<AbsentGlyphs> = PunctuationGlyphs::new(AbsentGlyphs);
static LOWERCASE_MAP: LowercaseAsciiGlyphs<AbsentGlyphs> = LowercaseAsciiGlyphs::new(AbsentGlyphs);
static UPPERCASE_MAP: UppercaseAsciiGlyphs = UppercaseAsciiGlyphs::new();

static DEFAULT_GLYPH_MAPS: [&'static (dyn GlyphMap + Sync); 5] = [
    &LOWERCASE_MAP,
    &UPPERCASE_MAP,
    &PUNCTUATION_MAP,
    &LATIN_EXTRAS_MAP,
    &LATIN1_MAP,
];

/// Encapsulated default [`GlyphMap`] combining all built-in Badger OS glyph tables with `'?'`
/// fallback behind a flat trait-object chain (`R15`, zero generic tower).
#[derive(Clone, Copy, Debug, Default)]
struct DefaultGlyphs;

impl GlyphMap for DefaultGlyphs {
    fn line_height(&self) -> u32 {
        FallbackGlyph::new(GlyphMapChain::new(&DEFAULT_GLYPH_MAPS), '?').line_height()
    }

    fn glyph(&self, ch: char) -> Option<BitmapGlyph> {
        FallbackGlyph::new(GlyphMapChain::new(&DEFAULT_GLYPH_MAPS), '?').glyph(ch)
    }
}

/// Fixed-point sub-units per glyph grid cell used by [`SmoothGlyph`] anti-aliased rasterization.
const SMOOTH_GLYPH_UNIT: i32 = 256;

/// Exact integer floor square root (`isqrt`) for pure `#![no_std]` fixed-point distance evaluation.
#[inline]
const fn isqrt_u32(n: u32) -> u32 {
    if n < 2 {
        return n;
    }
    let mut x = 1u32 << ((32 - n.leading_zeros()).div_ceil(2));
    loop {
        let next = (x + n / x) >> 1;
        if next >= x {
            return x;
        }
        x = next;
    }
}

/// Immutable anti-aliased HiDPI glyph rasterizer reconstructing crisp orthogonal stems and smooth
/// diagonal capsule strokes directly from any [`BitmapGlyph`] without extra font ROM tables.
#[derive(Clone, Copy, Debug)]
struct SmoothGlyph {
    glyph: BitmapGlyph,
    scale: u32,
}

impl SmoothGlyph {
    const fn new(glyph: BitmapGlyph, scale: u32) -> Self {
        Self { glyph, scale }
    }

    #[inline]
    const fn is_lit(self, col: i32, row: i32) -> bool {
        if col < 0 || row < 0 {
            return false;
        }
        self.glyph.is_lit(col as u32, row as u32)
    }

    #[inline]
    const fn stroke_radius(self) -> i32 {
        match self.scale {
            2 => 124,
            3 => 120,
            _ => 112,
        }
    }

    #[inline]
    const fn aa_half_width(self) -> i32 {
        let half = SMOOTH_GLYPH_UNIT / (2 * self.scale as i32);
        if half < 20 {
            20
        } else if half > 48 {
            48
        } else {
            half
        }
    }

    /// Evaluates minimum squared fixed-point distance from `(ux, uy)` to active local stroke
    /// segments inside the `3×3` neighborhood centered on `(gx, gy)`.
    fn local_min_dist_sq(self, ux: i32, uy: i32, gx: i32, gy: i32) -> i32 {
        let mut best = i32::MAX;
        let mut r = gy - 1;
        while r <= gy + 1 {
            let mut c = gx - 1;
            while c <= gx + 1 {
                if self.is_lit(c, r) {
                    let cx = c * SMOOTH_GLYPH_UNIT + (SMOOTH_GLYPH_UNIT / 2);
                    let cy = r * SMOOTH_GLYPH_UNIT + (SMOOTH_GLYPH_UNIT / 2);

                    let dx0 = ux - cx;
                    let dy0 = uy - cy;
                    best = best.min(dx0 * dx0 + dy0 * dy0);

                    if self.is_lit(c + 1, r) {
                        let tx = ux.clamp(cx, cx + SMOOTH_GLYPH_UNIT);
                        let dx = ux - tx;
                        best = best.min(dx * dx + dy0 * dy0);
                    }
                    if self.is_lit(c, r + 1) {
                        let ty = uy.clamp(cy, cy + SMOOTH_GLYPH_UNIT);
                        let dy = uy - ty;
                        best = best.min(dx0 * dx0 + dy * dy);
                    }
                    if self.is_lit(c + 1, r + 1) && !self.is_lit(c + 1, r) && !self.is_lit(c, r + 1)
                    {
                        let t = ((ux - cx) + (uy - cy)).clamp(0, SMOOTH_GLYPH_UNIT * 2) >> 1;
                        let dx = ux - (cx + t);
                        let dy = uy - (cy + t);
                        best = best.min(dx * dx + dy * dy);
                    }
                    if self.is_lit(c - 1, r + 1) && !self.is_lit(c - 1, r) && !self.is_lit(c, r + 1)
                    {
                        let t = ((cx - ux) + (uy - cy)).clamp(0, SMOOTH_GLYPH_UNIT * 2) >> 1;
                        let dx = ux - (cx - t);
                        let dy = uy - (cy + t);
                        best = best.min(dx * dx + dy * dy);
                    }
                }
                c += 1;
            }
            r += 1;
        }
        best
    }

    fn paint<F: Framebuffer>(self, fb: &mut F, x: u32, y: u32, color: Color) {
        if self.scale == 0 || color.alpha() == 0 {
            return;
        }
        if self.scale == 1 {
            self.glyph.paint(fb, x, y, color);
            return;
        }
        let gw = self.glyph.width();
        let gh = self.glyph.height();
        let out_w = gw.saturating_mul(self.scale);
        let out_h = gh.saturating_mul(self.scale);
        let radius = self.stroke_radius();
        let aa = self.aa_half_width();
        let inner = radius - aa;
        let outer = radius + aa;
        let outer_sq = outer * outer;
        let inner_sq = if inner > 0 { inner * inner } else { 0 };
        let span = (outer - inner).max(1) as u32;
        let denom = 2 * self.scale as i32;

        for py in 0..out_h {
            let gy = (py / self.scale) as i32;
            let uy = ((py as i32 * 2 + 1) * SMOOTH_GLYPH_UNIT) / denom;
            let dst_y = y.saturating_add(py);
            for px in 0..out_w {
                let gx = (px / self.scale) as i32;
                if self.is_lit(gx, gy)
                    && self.is_lit(gx - 1, gy)
                    && self.is_lit(gx + 1, gy)
                    && self.is_lit(gx, gy - 1)
                    && self.is_lit(gx, gy + 1)
                {
                    fb.blend_pixel(x.saturating_add(px), dst_y, color);
                    continue;
                }
                let ux = ((px as i32 * 2 + 1) * SMOOTH_GLYPH_UNIT) / denom;
                let dist_sq = self.local_min_dist_sq(ux, uy, gx, gy);
                if dist_sq >= outer_sq {
                    continue;
                }
                if dist_sq <= inner_sq {
                    fb.blend_pixel(x.saturating_add(px), dst_y, color);
                    continue;
                }
                let dist = isqrt_u32(dist_sq as u32) as i32;
                let cov = ((outer - dist).max(0) as u32).saturating_mul(255) / span;
                let alpha = (u32::from(color.alpha()).saturating_mul(cov) + 127) / 255;
                if alpha > 0 {
                    let blended =
                        Color::argb(alpha as u8, color.red(), color.green(), color.blue());
                    fb.blend_pixel(x.saturating_add(px), dst_y, blended);
                }
            }
        }
    }
}

/// Polymorphic HiDPI [`Font`] rendering crisp 1:1 glyphs at `factor == 1` and smooth anti-aliased
/// stroke-reconstructed typography at `factor >= 2` for any injected [`GlyphMap`].
#[derive(Clone, Copy, Debug)]
pub struct SmoothFont<G> {
    glyphs: G,
    factor: u32,
}

impl<G> SmoothFont<G> {
    /// Code-free primary constructor injecting the [`GlyphMap`] source and integer `factor`.
    #[must_use]
    pub const fn new(glyphs: G, factor: u32) -> Self {
        Self { glyphs, factor }
    }
}

impl<G: GlyphMap> Font for SmoothFont<G> {
    fn line_height(&self) -> u32 {
        ScaledFont::new(BitmapFont::new(&self.glyphs), self.factor).line_height()
    }

    fn char_advance(&self, ch: char) -> u32 {
        ScaledFont::new(BitmapFont::new(&self.glyphs), self.factor).char_advance(ch)
    }

    fn measure_width(&self, text: &str) -> u32 {
        ScaledFont::new(BitmapFont::new(&self.glyphs), self.factor).measure_width(text)
    }

    fn paint_text<F: Framebuffer>(&self, fb: &mut F, x: u32, y: u32, text: &str, color: Color) {
        if self.factor == 0 || color.alpha() == 0 {
            return;
        }
        let mut cursor_x = x;
        for ch in text.chars() {
            if let Some(glyph) = self.glyphs.glyph(ch) {
                SmoothGlyph::new(glyph, self.factor).paint(fb, cursor_x, y, color);
                cursor_x = cursor_x.saturating_add(glyph.advance().saturating_mul(self.factor));
            }
        }
    }
}

/// Facade envelope composing Badger OS's default HiDPI [`Font`] stack (`SmoothFont<DefaultGlyphs>`).
#[derive(Clone, Copy, Debug)]
pub struct SystemFont {
    inner: SmoothFont<DefaultGlyphs>,
}

impl SystemFont {
    /// Primary code-free constructor at integer scale `factor` (`1` = crisp 1:1 bitmap, `>= 2` =
    /// smooth anti-aliased HiDPI typography).
    #[must_use]
    pub const fn scaled(factor: u32) -> Self {
        Self {
            inner: SmoothFont::new(DefaultGlyphs, factor),
        }
    }

    /// Secondary constructor at crisp `1×` native scale.
    #[must_use]
    pub const fn new() -> Self {
        Self::scaled(1)
    }
}

impl Default for SystemFont {
    fn default() -> Self {
        Self::new()
    }
}

impl Font for SystemFont {
    fn line_height(&self) -> u32 {
        self.inner.line_height()
    }

    fn char_advance(&self, ch: char) -> u32 {
        self.inner.char_advance(ch)
    }

    fn measure_width(&self, text: &str) -> u32 {
        self.inner.measure_width(text)
    }

    fn paint_text<F: Framebuffer>(&self, fb: &mut F, x: u32, y: u32, text: &str, color: Color) {
        self.inner.paint_text(fb, x, y, text, color);
    }
}

/// Edge length of one diagonal gradient tile (`256×256` pixels -> `<= 511` distinct ramp steps).
const DIAGONAL_TILE_EDGE: u32 = 256;
/// Stack-allocated ramp capacity covering any `256×256` tile (`2 KiB`, resolution-independent).
const DIAGONAL_TILE_RAMP_CAP: usize = (DIAGONAL_TILE_EDGE as usize) * 2;

/// Immutable 3-stop diagonal gradient interpolation parameters (`5` cohesive fields, `R14`).
#[derive(Clone, Copy, Debug)]
struct GradientPalette {
    start: Color,
    mid: Color,
    end: Color,
    half: u32,
    tail: u32,
}

impl GradientPalette {
    const fn from_parts(start: Color, mid: Color, end: Color, half: u32, tail: u32) -> Self {
        Self {
            start,
            mid,
            end,
            half,
            tail,
        }
    }

    const fn for_span(start: Color, mid: Color, end: Color, max_sum: u32) -> Self {
        let half = if max_sum / 2 == 0 { 1 } else { max_sum / 2 };
        let rem = max_sum.saturating_sub(half);
        let tail = if rem == 0 { 1 } else { rem };
        Self::from_parts(start, mid, end, half, tail)
    }

    const fn color_at(self, pos: u32) -> Color {
        if pos <= self.half {
            self.start.lerp(self.mid, pos, self.half)
        } else {
            self.mid.lerp(self.end, pos - self.half, self.tail)
        }
    }
}

/// Reusable 2 KiB stack buffer holding one diagonal tile's precomputed ARGB8888 ramp so
/// [`DiagonalGradient::draw`] never returns a 2 KiB value per tile (`R15`) and works at any
/// display resolution.
struct DiagonalTileRamp {
    colors: [u32; DIAGONAL_TILE_RAMP_CAP],
    len: usize,
}

impl DiagonalTileRamp {
    const fn new() -> Self {
        Self {
            colors: [0_u32; DIAGONAL_TILE_RAMP_CAP],
            len: 0,
        }
    }

    fn fill_for(&mut self, palette: GradientPalette, base_pos: u32, span: u32) {
        self.len = (span as usize).min(DIAGONAL_TILE_RAMP_CAP);
        for (idx, slot) in self.colors.iter_mut().take(self.len).enumerate() {
            let pos = base_pos.saturating_add(idx as u32);
            *slot = palette.color_at(pos).raw();
        }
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
        let palette = GradientPalette::for_span(self.start, self.mid, self.end, max_sum);
        let mut ramp = DiagonalTileRamp::new();

        let mut tile_y = 0u32;
        while tile_y < bounds.height() {
            let th = (bounds.height() - tile_y).min(DIAGONAL_TILE_EDGE);
            let mut tile_x = 0u32;
            while tile_x < bounds.width() {
                let tw = (bounds.width() - tile_x).min(DIAGONAL_TILE_EDGE);
                let base_pos = tile_x.saturating_add(tile_y);
                let span = tw.saturating_add(th).saturating_sub(1);
                ramp.fill_for(palette, base_pos, span);
                for dy in 0..th {
                    fb.blit_row(
                        bounds.x().saturating_add(tile_x),
                        bounds.y().saturating_add(tile_y).saturating_add(dy),
                        ramp.row_slice(dy, tw),
                    );
                }
                tile_x = tile_x.saturating_add(tw);
            }
            tile_y = tile_y.saturating_add(th);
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

/// Base [`GlyphMap`] covering space, digits `0`–`9`, and uppercase ASCII letters `A`–`Z` on a
/// crisp 5×9 baseline grid (cap height `7px`, `2px` descender reserve).
///
/// Honest contract: returns `None` for lowercase letters and punctuation so dedicated decorators
/// ([`LowercaseAsciiGlyphs`], [`PunctuationGlyphs`], [`LatinExtrasGlyphs`], [`FallbackGlyph`])
/// compose cleanly atop it.
#[derive(Clone, Copy, Debug, Default)]
pub struct UppercaseAsciiGlyphs;

impl UppercaseAsciiGlyphs {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl GlyphMap for UppercaseAsciiGlyphs {
    fn line_height(&self) -> u32 {
        9
    }

    fn glyph(&self, ch: char) -> Option<BitmapGlyph> {
        let cap = match ch {
            ' ' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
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
        };
        Some(BitmapGlyph::from_5x7_cap(cap))
    }
}

/// [`GlyphMap`] decorator adding genuine lowercase ASCII letters `a`–`z` with true x-height
/// (`5px`), ascenders (`b`, `d`, `f`, `h`, `i`, `k`, `l`, `t`), and `2px` descenders
/// (`g`, `j`, `p`, `q`, `y`) atop `origin`.
#[derive(Clone, Copy, Debug)]
pub struct LowercaseAsciiGlyphs<G> {
    origin: G,
}

impl<G> LowercaseAsciiGlyphs<G> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: G) -> Self {
        Self { origin }
    }
}

impl<G: GlyphMap> GlyphMap for LowercaseAsciiGlyphs<G> {
    fn line_height(&self) -> u32 {
        self.origin.line_height()
    }

    fn glyph(&self, ch: char) -> Option<BitmapGlyph> {
        let rows = match ch {
            'a' => [0x00, 0x00, 0x0E, 0x01, 0x0F, 0x11, 0x0F, 0x00, 0x00],
            'b' => [0x10, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x1E, 0x00, 0x00],
            'c' => [0x00, 0x00, 0x0E, 0x11, 0x10, 0x11, 0x0E, 0x00, 0x00],
            'd' => [0x01, 0x01, 0x0F, 0x11, 0x11, 0x11, 0x0F, 0x00, 0x00],
            'e' => [0x00, 0x00, 0x0E, 0x11, 0x1F, 0x10, 0x0E, 0x00, 0x00],
            'f' => [0x06, 0x08, 0x1E, 0x08, 0x08, 0x08, 0x08, 0x00, 0x00],
            'g' => [0x00, 0x00, 0x0F, 0x11, 0x11, 0x11, 0x0F, 0x01, 0x0E],
            'h' => [0x10, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x11, 0x00, 0x00],
            'i' => [0x04, 0x00, 0x0C, 0x04, 0x04, 0x04, 0x0E, 0x00, 0x00],
            'j' => [0x02, 0x00, 0x06, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C],
            'k' => [0x10, 0x10, 0x12, 0x14, 0x18, 0x14, 0x12, 0x00, 0x00],
            'l' => [0x0C, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E, 0x00, 0x00],
            'm' => [0x00, 0x00, 0x1A, 0x15, 0x15, 0x15, 0x15, 0x00, 0x00],
            'n' => [0x00, 0x00, 0x1E, 0x11, 0x11, 0x11, 0x11, 0x00, 0x00],
            'o' => [0x00, 0x00, 0x0E, 0x11, 0x11, 0x11, 0x0E, 0x00, 0x00],
            'p' => [0x00, 0x00, 0x1E, 0x11, 0x11, 0x11, 0x1E, 0x10, 0x10],
            'q' => [0x00, 0x00, 0x0F, 0x11, 0x11, 0x11, 0x0F, 0x01, 0x01],
            'r' => [0x00, 0x00, 0x16, 0x19, 0x10, 0x10, 0x10, 0x00, 0x00],
            's' => [0x00, 0x00, 0x0F, 0x10, 0x0E, 0x01, 0x1E, 0x00, 0x00],
            't' => [0x08, 0x08, 0x1E, 0x08, 0x08, 0x09, 0x06, 0x00, 0x00],
            'u' => [0x00, 0x00, 0x11, 0x11, 0x11, 0x11, 0x0F, 0x00, 0x00],
            'v' => [0x00, 0x00, 0x11, 0x11, 0x11, 0x0A, 0x04, 0x00, 0x00],
            'w' => [0x00, 0x00, 0x11, 0x15, 0x15, 0x15, 0x0A, 0x00, 0x00],
            'x' => [0x00, 0x00, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x00, 0x00],
            'y' => [0x00, 0x00, 0x11, 0x11, 0x11, 0x11, 0x0F, 0x01, 0x0E],
            'z' => [0x00, 0x00, 0x1F, 0x02, 0x04, 0x08, 0x1F, 0x00, 0x00],
            _ => return self.origin.glyph(ch),
        };
        Some(BitmapGlyph::from_5x9(rows))
    }
}

/// [`GlyphMap`] decorator adding the complete printable ASCII punctuation and symbol set
/// (`!`, `"`, `#`, `$`, `%`, `&`, `'`, `(`, `)`, `*`, `+`, `,`, `-`, `.`, `/`, `:`, `;`, `<`, `=`,
/// `>`, `?`, `@`, `[`, `\`, `]`, `^`, `_`, `` ` ``, `{`, `|`, `}`, `~`) atop `origin`.
#[derive(Clone, Copy, Debug)]
pub struct PunctuationGlyphs<G> {
    origin: G,
}

impl<G> PunctuationGlyphs<G> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: G) -> Self {
        Self { origin }
    }
}

impl<G: GlyphMap> GlyphMap for PunctuationGlyphs<G> {
    fn line_height(&self) -> u32 {
        self.origin.line_height()
    }

    fn glyph(&self, ch: char) -> Option<BitmapGlyph> {
        let rows = match ch {
            '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04, 0x00, 0x00],
            '"' => [0x0A, 0x0A, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
            '#' => [0x0A, 0x1F, 0x0A, 0x0A, 0x1F, 0x0A, 0x00, 0x00, 0x00],
            '$' => [0x04, 0x0F, 0x14, 0x0E, 0x05, 0x1E, 0x04, 0x00, 0x00],
            '%' => [0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03, 0x00, 0x00],
            '&' => [0x0C, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0D, 0x00, 0x00],
            '\'' => [0x04, 0x04, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
            '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02, 0x00, 0x00],
            ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08, 0x00, 0x00],
            '*' => [0x00, 0x0A, 0x04, 0x1F, 0x04, 0x0A, 0x00, 0x00, 0x00],
            '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00, 0x00, 0x00],
            ',' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x06, 0x06, 0x04, 0x08],
            '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00, 0x00, 0x00],
            '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x06, 0x06, 0x00, 0x00],
            '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10, 0x00, 0x00],
            ':' => [0x00, 0x06, 0x06, 0x00, 0x06, 0x06, 0x00, 0x00, 0x00],
            ';' => [0x00, 0x00, 0x06, 0x06, 0x00, 0x06, 0x06, 0x04, 0x08],
            '<' => [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02, 0x00, 0x00],
            '=' => [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00, 0x00, 0x00],
            '>' => [0x10, 0x08, 0x04, 0x02, 0x04, 0x08, 0x10, 0x00, 0x00],
            '?' => [0x0E, 0x11, 0x02, 0x04, 0x04, 0x00, 0x04, 0x00, 0x00],
            '@' => [0x0E, 0x11, 0x17, 0x15, 0x17, 0x10, 0x0E, 0x00, 0x00],
            '[' => [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E, 0x00, 0x00],
            '\\' => [0x10, 0x08, 0x08, 0x04, 0x02, 0x02, 0x01, 0x00, 0x00],
            ']' => [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E, 0x00, 0x00],
            '^' => [0x04, 0x0A, 0x11, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
            '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F, 0x00],
            '`' => [0x08, 0x04, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
            '{' => [0x02, 0x04, 0x04, 0x08, 0x04, 0x04, 0x02, 0x00, 0x00],
            '|' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x00],
            '}' => [0x08, 0x04, 0x04, 0x02, 0x04, 0x04, 0x08, 0x00, 0x00],
            '~' => [0x00, 0x00, 0x08, 0x15, 0x02, 0x00, 0x00, 0x00, 0x00],
            _ => return self.origin.glyph(ch),
        };
        Some(BitmapGlyph::from_5x9(rows))
    }
}

/// [`GlyphMap`] decorator adding distinct uppercase/lowercase German umlauts (`Ä`/`ä`, `Ö`/`ö`,
/// `Ü`/`ü`, `ß`), typographic punctuation (`·`, `•`, `–`, `—`), and symmetric directional chevrons
/// (`∧`, `∨`, `‹`, `›`) atop `origin`.
#[derive(Clone, Copy, Debug)]
pub struct LatinExtrasGlyphs<G> {
    origin: G,
}

impl<G> LatinExtrasGlyphs<G> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: G) -> Self {
        Self { origin }
    }
}

impl<G: GlyphMap> GlyphMap for LatinExtrasGlyphs<G> {
    fn line_height(&self) -> u32 {
        self.origin.line_height()
    }

    fn glyph(&self, ch: char) -> Option<BitmapGlyph> {
        let rows = match ch {
            'Ä' => [0x0A, 0x00, 0x0E, 0x11, 0x1F, 0x11, 0x11, 0x00, 0x00],
            'Ö' => [0x0A, 0x00, 0x0E, 0x11, 0x11, 0x11, 0x0E, 0x00, 0x00],
            'Ü' => [0x0A, 0x00, 0x11, 0x11, 0x11, 0x11, 0x0E, 0x00, 0x00],
            'ä' => [0x0A, 0x00, 0x0E, 0x01, 0x0F, 0x11, 0x0F, 0x00, 0x00],
            'ö' => [0x00, 0x0A, 0x00, 0x0E, 0x11, 0x11, 0x0E, 0x00, 0x00],
            'ü' => [0x0A, 0x00, 0x11, 0x11, 0x11, 0x11, 0x0F, 0x00, 0x00],
            'ß' => [0x0E, 0x11, 0x12, 0x1C, 0x12, 0x11, 0x1E, 0x00, 0x00],
            '·' | '•' => [0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00],
            '–' | '—' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00, 0x00, 0x00],
            '∧' => [0x00, 0x00, 0x04, 0x0A, 0x11, 0x00, 0x00, 0x00, 0x00],
            '∨' => [0x00, 0x00, 0x11, 0x0A, 0x04, 0x00, 0x00, 0x00, 0x00],
            '‹' => [0x00, 0x02, 0x04, 0x08, 0x04, 0x02, 0x00, 0x00, 0x00],
            '›' => [0x00, 0x08, 0x04, 0x02, 0x04, 0x08, 0x00, 0x00, 0x00],
            _ => return self.origin.glyph(ch),
        };
        Some(BitmapGlyph::from_5x9(rows))
    }
}

/// [`GlyphMap`] decorator adding Western European Latin-1 accented characters (`é`, `è`, `ê`,
/// `ë`, `à`, `â`, `ç`, `ñ`, `ó`, `ò`, `ô`, `ú`, `ù`, `û`, `î`, `ï`, `É`, `È`, `À`, `Ç`, `Ñ`) and
/// European keyboard symbols (`§`, `°`, `²`, `³`, `€`, `µ`, `´`) atop `origin`.
#[derive(Clone, Copy, Debug)]
pub struct Latin1GlyphMap<G> {
    origin: G,
}

impl<G> Latin1GlyphMap<G> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: G) -> Self {
        Self { origin }
    }
}

impl<G: GlyphMap> GlyphMap for Latin1GlyphMap<G> {
    fn line_height(&self) -> u32 {
        self.origin.line_height()
    }

    fn glyph(&self, ch: char) -> Option<BitmapGlyph> {
        let rows = match ch {
            'é' => [0x02, 0x04, 0x0E, 0x11, 0x1F, 0x10, 0x0E, 0x00, 0x00],
            'è' => [0x08, 0x04, 0x0E, 0x11, 0x1F, 0x10, 0x0E, 0x00, 0x00],
            'ê' => [0x04, 0x0A, 0x0E, 0x11, 0x1F, 0x10, 0x0E, 0x00, 0x00],
            'ë' => [0x0A, 0x00, 0x0E, 0x11, 0x1F, 0x10, 0x0E, 0x00, 0x00],
            'à' => [0x08, 0x04, 0x0E, 0x01, 0x0F, 0x11, 0x0F, 0x00, 0x00],
            'â' => [0x04, 0x0A, 0x0E, 0x01, 0x0F, 0x11, 0x0F, 0x00, 0x00],
            'ç' => [0x00, 0x00, 0x0E, 0x10, 0x10, 0x11, 0x0E, 0x04, 0x08],
            'ñ' => [0x0D, 0x12, 0x1E, 0x11, 0x11, 0x11, 0x11, 0x00, 0x00],
            'ó' => [0x02, 0x04, 0x0E, 0x11, 0x11, 0x11, 0x0E, 0x00, 0x00],
            'ò' => [0x08, 0x04, 0x0E, 0x11, 0x11, 0x11, 0x0E, 0x00, 0x00],
            'ô' => [0x04, 0x0A, 0x0E, 0x11, 0x11, 0x11, 0x0E, 0x00, 0x00],
            'ú' => [0x02, 0x04, 0x11, 0x11, 0x11, 0x11, 0x0F, 0x00, 0x00],
            'ù' => [0x08, 0x04, 0x11, 0x11, 0x11, 0x11, 0x0F, 0x00, 0x00],
            'û' => [0x04, 0x0A, 0x11, 0x11, 0x11, 0x11, 0x0F, 0x00, 0x00],
            'î' => [0x04, 0x0A, 0x0C, 0x04, 0x04, 0x04, 0x0E, 0x00, 0x00],
            'ï' => [0x0A, 0x00, 0x0C, 0x04, 0x04, 0x04, 0x0E, 0x00, 0x00],
            'É' => [0x02, 0x04, 0x1F, 0x10, 0x1E, 0x10, 0x1F, 0x00, 0x00],
            'È' => [0x08, 0x04, 0x1F, 0x10, 0x1E, 0x10, 0x1F, 0x00, 0x00],
            'À' => [0x08, 0x04, 0x0E, 0x11, 0x1F, 0x11, 0x11, 0x00, 0x00],
            'Ç' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E, 0x04, 0x08],
            'Ñ' => [0x0D, 0x12, 0x11, 0x19, 0x15, 0x13, 0x11, 0x00, 0x00],
            '§' => [0x0E, 0x10, 0x0E, 0x11, 0x0E, 0x01, 0x0E, 0x00, 0x00],
            '°' => [0x06, 0x09, 0x06, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
            '²' => [0x0C, 0x02, 0x04, 0x0E, 0x00, 0x00, 0x00, 0x00, 0x00],
            '³' => [0x0C, 0x02, 0x06, 0x02, 0x0C, 0x00, 0x00, 0x00, 0x00],
            '€' => [0x06, 0x09, 0x1E, 0x08, 0x1E, 0x09, 0x06, 0x00, 0x00],
            'µ' => [0x00, 0x00, 0x11, 0x11, 0x11, 0x19, 0x16, 0x10, 0x10],
            '´' => [0x02, 0x04, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
            _ => return self.origin.glyph(ch),
        };
        Some(BitmapGlyph::from_5x9(rows))
    }
}

/// [`GlyphMap`] decorator substituting `fallback` whenever `origin` does not map a scalar.
#[derive(Clone, Copy, Debug)]
pub struct FallbackGlyph<G> {
    origin: G,
    fallback: char,
}

impl<G> FallbackGlyph<G> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: G, fallback: char) -> Self {
        Self { origin, fallback }
    }
}

impl<G: GlyphMap> GlyphMap for FallbackGlyph<G> {
    fn line_height(&self) -> u32 {
        self.origin.line_height()
    }

    fn glyph(&self, ch: char) -> Option<BitmapGlyph> {
        self.origin
            .glyph(ch)
            .or_else(|| self.origin.glyph(self.fallback))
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
    fn diagonal_gradient_tiled_ramp_matches_per_pixel_formula_across_tile_boundaries() {
        const W: u32 = 540;
        const H: u32 = 300;
        let mut fast_buf = [0u32; (W * H) as usize];
        let mut ref_buf = [0u32; (W * H) as usize];
        let mut fast = crate::surface::SliceFramebuffer::new(&mut fast_buf, W, H).unwrap();
        let mut ref_fb = crate::surface::SliceFramebuffer::new(&mut ref_buf, W, H).unwrap();
        let rect = Rect::new(3, 5, W - 7, H - 9);
        let start = Color::rgb(0x10, 0x24, 0x3C);
        let mid = Color::rgb(0x2A, 0x4E, 0x7A);
        let end = Color::rgb(0x0E, 0x1A, 0x2B);

        DiagonalGradient::new(rect, start, mid, end).draw(&mut fast);

        let max_sum = (rect.width() - 1) + (rect.height() - 1);
        let half = (max_sum / 2).max(1);
        let tail = max_sum.saturating_sub(half).max(1);
        for py in rect.y()..rect.bottom() {
            for px in rect.x()..rect.right() {
                let pos = (px - rect.x()) + (py - rect.y());
                let color = if pos <= half {
                    start.lerp(mid, pos, half)
                } else {
                    mid.lerp(end, pos - half, tail)
                };
                ref_fb.put_pixel(px, py, color);
            }
        }
        assert_eq!(fast_buf, ref_buf);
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
    fn glyph_map_decorators_are_honest_complete_and_distinct_for_lowercase_and_umlauts() {
        let base = UppercaseAsciiGlyphs::new();
        assert!(base.glyph('A').is_some());
        assert!(base.glyph('a').is_none());
        assert!(base.glyph('&').is_none());
        assert!(base.glyph('ä').is_none());
        assert!(base.glyph('\u{FFFD}').is_none());

        let with_lower = LowercaseAsciiGlyphs::new(&base as &dyn GlyphMap);
        let with_punct = PunctuationGlyphs::new(&with_lower as &dyn GlyphMap);
        let with_latin = LatinExtrasGlyphs::new(&with_punct as &dyn GlyphMap);
        let composed = FallbackGlyph::new(&with_latin as &dyn GlyphMap, '?');

        // Every printable ASCII character (0x20..=0x7E) is mapped natively without fallback.
        for code in 0x20u8..=0x7Eu8 {
            let ch = code as char;
            assert!(
                with_punct.glyph(ch).is_some(),
                "printable ASCII '{ch}' must be natively mapped"
            );
        }

        // Every lowercase letter 'a'..'z' has a genuinely distinct glyph from 'A'..'Z'.
        for lower in 'a'..='z' {
            let upper = lower.to_ascii_uppercase();
            assert_ne!(
                with_lower.glyph(lower),
                with_lower.glyph(upper),
                "lowercase '{lower}' must differ from uppercase '{upper}'"
            );
        }

        // True descenders paint ink below row 6 (rows 7..=8).
        for ch in ['g', 'j', 'p', 'q', 'y'] {
            let glyph = with_lower.glyph(ch).unwrap();
            let has_descender = (7..9).any(|r| (0..5).any(|c| glyph.is_lit(c, r)));
            assert!(has_descender, "'{ch}' must render a true descender");
        }

        // Distinct uppercase & lowercase German umlauts + Eszett + fallback.
        for (lo, hi) in [('ä', 'Ä'), ('ö', 'Ö'), ('ü', 'Ü')] {
            assert!(with_latin.glyph(lo).is_some());
            assert!(with_latin.glyph(hi).is_some());
            assert_ne!(with_latin.glyph(lo), with_latin.glyph(hi));
        }
        assert!(with_latin.glyph('ß').is_some());
        assert_ne!(composed.glyph('{'), composed.glyph('?'));
        assert_ne!(composed.glyph(';'), composed.glyph('?'));
        assert_eq!(composed.glyph('\u{FFFD}'), composed.glyph('?'));
    }

    #[test]
    fn scaled_font_decorator_magnifies_metrics_and_pixels_polymorphically() {
        let fake = FakeFont::new(9, 6);
        let scaled_fake = ScaledFont::new(fake, 2);
        assert_eq!(scaled_fake.line_height(), 18);
        assert_eq!(scaled_fake.char_advance('a'), 12);
        assert_eq!(scaled_fake.measure_width("ab"), 24);

        // BitmapFont + ScaledFont renders distinct pixel footprints for "abc" vs "ABC".
        let ink = Color::rgb(0x11, 0x22, 0x33);
        let font_1x = SystemFont::new();
        let font_2x = SystemFont::scaled(2);
        assert_eq!(font_2x.line_height(), font_1x.line_height() * 2);
        assert_eq!(
            font_2x.measure_width("Hello"),
            font_1x.measure_width("Hello") * 2
        );

        let mut fb_lo = FakeFramebuffer::<{ 48 * 24 }>::new(48, 24).unwrap();
        let mut fb_hi = FakeFramebuffer::<{ 48 * 24 }>::new(48, 24).unwrap();
        font_1x.paint_text(&mut fb_lo, 2, 2, "abc", ink);
        font_1x.paint_text(&mut fb_hi, 2, 2, "ABC", ink);
        assert_ne!(fb_lo.pixels(), fb_hi.pixels());

        // ScaledFont<BitmapFont<...>> magnifies pixel blocks exactly 4× at scale=2.
        let exact_1x = BitmapFont::new(DefaultGlyphs);
        let exact_2x = ScaledFont::new(exact_1x, 2);
        let mut fb_2x = FakeFramebuffer::<{ 64 * 32 }>::new(64, 32).unwrap();
        exact_2x.paint_text(&mut fb_2x, 4, 4, "g", ink);
        let mut lit_2x = 0u32;
        for y in 4..22 {
            for x in 4..14 {
                if fb_2x.get_pixel(x, y) == ink {
                    lit_2x += 1;
                }
            }
        }
        let mut fb_1x = FakeFramebuffer::<{ 64 * 32 }>::new(64, 32).unwrap();
        exact_1x.paint_text(&mut fb_1x, 4, 4, "g", ink);
        let mut lit_1x = 0u32;
        for y in 4..13 {
            for x in 4..9 {
                if fb_1x.get_pixel(x, y) == ink {
                    lit_1x += 1;
                }
            }
        }
        assert!(lit_1x > 0);
        assert_eq!(lit_2x, lit_1x * 4);

        // SmoothFont / SystemFont::scaled(>=2) preserves exact metrics while rendering smooth
        // anti-aliased intermediate coverage pixels along diagonal/curved strokes ('O', 'A').
        let bg = Color::rgb(0xFF, 0xFF, 0xFF);
        let mut fb_smooth = FakeFramebuffer::<{ 64 * 48 }>::new(64, 48).unwrap();
        fb_smooth.fill_rect(Rect::new(0, 0, 64, 48), bg);
        let font_3x = SystemFont::scaled(3);
        assert_eq!(font_3x.line_height(), font_1x.line_height() * 3);
        font_3x.paint_text(&mut fb_smooth, 4, 4, "OA", ink);
        let mut solid_count = 0u32;
        let mut aa_count = 0u32;
        for y in 4..31 {
            for x in 4..40 {
                let px = fb_smooth.get_pixel(x, y);
                if px == ink {
                    solid_count += 1;
                } else if px != bg {
                    aa_count += 1;
                }
            }
        }
        assert!(
            solid_count > 40,
            "smooth HiDPI glyphs must paint solid stroke cores"
        );
        assert!(
            aa_count > 10,
            "smooth HiDPI glyphs must emit anti-aliased edge pixels along curves & diagonals"
        );

        // ScaledFont<FakeFont> magnifies fill_rect calls cleanly and TextRun measures sub-ranges.
        let mut fb_fake = FakeFramebuffer::<{ 64 * 32 }>::new(64, 32).unwrap();
        scaled_fake.paint_text(&mut fb_fake, 2, 2, "a", ink);
        assert_eq!(fb_fake.get_pixel(2, 2), ink);
        assert_eq!(fb_fake.get_pixel(13, 19), ink);
        assert_eq!(fb_fake.get_pixel(14, 2), Color::TRANSPARENT);

        let run = TextRun::new("hello", font_1x);
        assert_eq!(run.advance(), 30);
        assert_eq!(run.advance_range(1, 3), 18);
        assert_eq!(run.width(), 29);

        // BitmapGlyph clamps oversized dimensions safely without panicking.
        let clamped = BitmapGlyph::new(25, 40, 8, [0xFF; MAX_GLYPH_ROWS]);
        assert_eq!(clamped.width(), 8);
        assert_eq!(clamped.height(), MAX_GLYPH_ROWS as u32);
        assert!(clamped.is_lit(7, (MAX_GLYPH_ROWS - 1) as u32));
        assert!(!clamped.is_lit(8, 0));
    }

    #[test]
    fn latin1_glyph_map_decorator_supplies_western_european_accents_and_symbols() {
        let base = LowercaseAsciiGlyphs::new(UppercaseAsciiGlyphs::new());
        assert!(base.glyph('é').is_none());
        assert!(base.glyph('ç').is_none());
        assert!(base.glyph('€').is_none());

        let latin1 = Latin1GlyphMap::new(base);
        for ch in ['é', 'è', 'ç', 'ñ', 'à', 'É', 'Ç', 'Ñ', '§', '°', '€', 'µ'] {
            assert!(
                latin1.glyph(ch).is_some(),
                "Latin1GlyphMap must supply glyph for '{ch}'"
            );
        }
        assert_ne!(latin1.glyph('é'), latin1.glyph('è'));
        assert_ne!(latin1.glyph('é'), latin1.glyph('e'));
        // Delegates unknown ASCII to origin cleanly.
        assert_eq!(latin1.glyph('a'), base.glyph('a'));
    }

    #[test]
    fn directional_chevron_glyphs_are_exact_90_degree_rotations() {
        let extras = LatinExtrasGlyphs::new(AbsentGlyphs);
        let up = extras.glyph('∧').expect("up chevron glyph");
        let down = extras.glyph('∨').expect("down chevron glyph");
        let left = extras.glyph('‹').expect("left chevron glyph");
        let right = extras.glyph('›').expect("right chevron glyph");

        // All four chevrons occupy the centered 5×5 box (cols 0..5, rows 1..6) as exact rotations.
        for r in 0..5u32 {
            for c in 0..5u32 {
                assert_eq!(up.is_lit(c, 1 + r), down.is_lit(c, 5 - r));
                assert_eq!(left.is_lit(c, 1 + r), right.is_lit(4 - c, 1 + r));
                assert_eq!(up.is_lit(c, 1 + r), right.is_lit(4 - r, 1 + c));
            }
        }
    }
}
