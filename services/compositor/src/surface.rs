//! Hardware-blind ARGB8888 [`Framebuffer`] contract, immutable geometry/color value objects
//! ([`Color`], [`Rect`]), core surfaces ([`SliceFramebuffer`], [`FakeFramebuffer`]), and
//! composable Elegant Objects decorators ([`ClippedFramebuffer`], [`DirtyTrackedFramebuffer`],
//! [`CountedFramebuffer`]).

use core::fmt;

/// Immutable ARGB8888 pixel color (`0xAA_RR_GG_BB`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Color(u32);

impl Color {
    /// Transparent black (`0x0000_0000`).
    pub const TRANSPARENT: Self = Self(0x0000_0000);

    /// Code-free primary constructor from a raw `0xAARRGGBB` word.
    #[must_use]
    pub const fn from_argb_u32(raw: u32) -> Self {
        Self(raw)
    }

    /// Opaque RGB color (`alpha = 0xFF`).
    #[must_use]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self::argb(0xFF, r, g, b)
    }

    /// Alpha-enabled ARGB color.
    #[must_use]
    pub const fn argb(a: u8, r: u8, g: u8, b: u8) -> Self {
        Self(((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32))
    }

    /// Raw `0xAARRGGBB` word.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// Alpha channel (`0..=255`).
    #[must_use]
    pub const fn alpha(self) -> u8 {
        ((self.0 >> 24) & 0xFF) as u8
    }

    /// Red channel (`0..=255`).
    #[must_use]
    pub const fn red(self) -> u8 {
        ((self.0 >> 16) & 0xFF) as u8
    }

    /// Green channel (`0..=255`).
    #[must_use]
    pub const fn green(self) -> u8 {
        ((self.0 >> 8) & 0xFF) as u8
    }

    /// Blue channel (`0..=255`).
    #[must_use]
    pub const fn blue(self) -> u8 {
        (self.0 & 0xFF) as u8
    }

    /// Alpha-blends `self` (source) over `dst` using pure integer arithmetic.
    #[must_use]
    pub const fn blend_over(self, dst: Self) -> Self {
        let a = self.alpha() as u32;
        if a == 255 {
            return self;
        }
        if a == 0 {
            return dst;
        }
        let inv = 255 - a;
        let r = (self.red() as u32 * a + dst.red() as u32 * inv + 127) / 255;
        let g = (self.green() as u32 * a + dst.green() as u32 * inv + 127) / 255;
        let b = (self.blue() as u32 * a + dst.blue() as u32 * inv + 127) / 255;
        Self::rgb(r as u8, g as u8, b as u8)
    }

    /// Linearly interpolates between `self` and `other` at fraction `num / den`.
    #[must_use]
    pub const fn lerp(self, other: Self, num: u32, den: u32) -> Self {
        if den == 0 {
            return self;
        }
        let t = if num > den { den } else { num };
        let inv = den - t;
        let r = (self.red() as u32 * inv + other.red() as u32 * t) / den;
        let g = (self.green() as u32 * inv + other.green() as u32 * t) / den;
        let b = (self.blue() as u32 * inv + other.blue() as u32 * t) / den;
        Self::rgb(r as u8, g as u8, b as u8)
    }
}

/// Immutable axis-aligned pixel rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rect {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

impl Rect {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Left coordinate.
    #[must_use]
    pub const fn x(self) -> u32 {
        self.x
    }

    /// Top coordinate.
    #[must_use]
    pub const fn y(self) -> u32 {
        self.y
    }

    /// Width in pixels.
    #[must_use]
    pub const fn width(self) -> u32 {
        self.width
    }

    /// Height in pixels.
    #[must_use]
    pub const fn height(self) -> u32 {
        self.height
    }

    /// Exclusive right edge (`x + width`, saturating).
    #[must_use]
    pub const fn right(self) -> u32 {
        self.x.saturating_add(self.width)
    }

    /// Exclusive bottom edge (`y + height`, saturating).
    #[must_use]
    pub const fn bottom(self) -> u32 {
        self.y.saturating_add(self.height)
    }

    /// Returns `true` when either dimension is zero.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// Returns `true` when `(px, py)` lies inside this rectangle.
    #[must_use]
    pub const fn contains(self, px: u32, py: u32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }

    /// Shrinks the rectangle symmetrically by `pad` pixels on each side.
    #[must_use]
    pub const fn inset(self, pad: u32) -> Self {
        let double = pad.saturating_mul(2);
        Self {
            x: self.x.saturating_add(pad),
            y: self.y.saturating_add(pad),
            width: self.width.saturating_sub(double),
            height: self.height.saturating_sub(double),
        }
    }

    /// Extends the left edge to `left_x` (if `left_x < self.x`) while keeping the right edge
    /// anchored in place.
    #[must_use]
    pub const fn extended_left_to(self, left_x: u32) -> Self {
        let new_x = if left_x < self.x { left_x } else { self.x };
        Self::new(
            new_x,
            self.y,
            self.right().saturating_sub(new_x),
            self.height,
        )
    }

    /// Scales this rectangle to `(width_percent%, height_percent%)` anchored at the top and
    /// centered horizontally inside `self`.
    #[must_use]
    pub const fn scaled_inside(self, width_percent: u8, height_percent: u8) -> Self {
        if width_percent >= 100 && height_percent >= 100 {
            return self;
        }
        let wp = if width_percent > 100 {
            100
        } else {
            width_percent as u32
        };
        let hp = if height_percent > 100 {
            100
        } else {
            height_percent as u32
        };
        let new_w = self.width.saturating_mul(wp) / 100;
        let new_h = self.height.saturating_mul(hp) / 100;
        let new_x = self.x.saturating_add(self.width.saturating_sub(new_w) / 2);
        Self::new(new_x, self.y, new_w, new_h)
    }

    /// Returns a `size × size` square anchored at the bottom-right corner of `self`.
    #[must_use]
    pub const fn bottom_right_corner(self, size: u32) -> Self {
        let w = if size < self.width { size } else { self.width };
        let h = if size < self.height {
            size
        } else {
            self.height
        };
        Self::new(
            self.right().saturating_sub(w),
            self.bottom().saturating_sub(h),
            w,
            h,
        )
    }

    /// Computes the intersection of `self` and `other`.
    #[must_use]
    pub const fn intersect(self, other: Self) -> Self {
        let x1 = if self.x > other.x { self.x } else { other.x };
        let y1 = if self.y > other.y { self.y } else { other.y };
        let x2 = if self.right() < other.right() {
            self.right()
        } else {
            other.right()
        };
        let y2 = if self.bottom() < other.bottom() {
            self.bottom()
        } else {
            other.bottom()
        };
        if x2 <= x1 || y2 <= y1 {
            Self::new(x1, y1, 0, 0)
        } else {
            Self::new(x1, y1, x2 - x1, y2 - y1)
        }
    }

    /// Computes the minimal bounding rectangle enclosing both `self` and `other`.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let x1 = if self.x < other.x { self.x } else { other.x };
        let y1 = if self.y < other.y { self.y } else { other.y };
        let x2 = if self.right() > other.right() {
            self.right()
        } else {
            other.right()
        };
        let y2 = if self.bottom() > other.bottom() {
            self.bottom()
        } else {
            other.bottom()
        };
        Self::new(x1, y1, x2 - x1, y2 - y1)
    }
}

/// Typed failure returned when constructing a [`SliceFramebuffer`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceFault {
    /// Zero width or zero height framebuffer is invalid.
    ZeroDimensions,
    /// Provided pixel buffer was smaller than `width * height`.
    BufferTooSmall { required: usize, provided: usize },
}

impl fmt::Display for SurfaceFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZeroDimensions => f.write_str("framebuffer width and height must be non-zero"),
            Self::BufferTooSmall { required, provided } => {
                write!(
                    f,
                    "framebuffer slice too small: need {required} pixels, got {provided}"
                )
            }
        }
    }
}

/// Hardware-blind ARGB8888 pixel surface contract.
///
/// Implemented by slice-backed framebuffers (DMA / `virtio-gpu` / HDMI / host `<canvas>`),
/// deterministic test fakes, and composable decorators.
pub trait Framebuffer {
    /// Surface width in pixels.
    fn width(&self) -> u32;

    /// Surface height in pixels.
    fn height(&self) -> u32;

    /// Writes an opaque or raw pixel at `(x, y)` (out-of-bounds writes are ignored).
    fn put_pixel(&mut self, x: u32, y: u32, color: Color);

    /// Reads the pixel at `(x, y)` (returns [`Color::TRANSPARENT`] if out of bounds).
    fn get_pixel(&self, x: u32, y: u32) -> Color;

    /// Alpha-blends `color` over the existing pixel at `(x, y)`.
    fn blend_pixel(&mut self, x: u32, y: u32, color: Color) {
        if color.alpha() == 255 {
            self.put_pixel(x, y, color);
        } else if color.alpha() > 0 && x < self.width() && y < self.height() {
            let dst = self.get_pixel(x, y);
            self.put_pixel(x, y, color.blend_over(dst));
        }
    }

    /// Fills `rect` with `color` (alpha-blended if `color.alpha() < 255`).
    fn fill_rect(&mut self, rect: Rect, color: Color) {
        let bounds = Rect::new(0, 0, self.width(), self.height()).intersect(rect);
        if bounds.is_empty() || color.alpha() == 0 {
            return;
        }
        for py in bounds.y()..bounds.bottom() {
            for px in bounds.x()..bounds.right() {
                self.blend_pixel(px, py, color);
            }
        }
    }

    /// Copies a contiguous horizontal span of opaque ARGB8888 pixels starting at `(x, y)`.
    fn blit_row(&mut self, x: u32, y: u32, pixels: &[u32]) {
        if y >= self.height() || x >= self.width() || pixels.is_empty() {
            return;
        }
        let count = pixels.len().min((self.width() - x) as usize);
        for (offset, &raw) in pixels[..count].iter().enumerate() {
            self.put_pixel(x + offset as u32, y, Color::from_argb_u32(raw));
        }
    }
}

impl<F: Framebuffer + ?Sized> Framebuffer for &mut F {
    fn width(&self) -> u32 {
        (**self).width()
    }

    fn height(&self) -> u32 {
        (**self).height()
    }

    fn put_pixel(&mut self, x: u32, y: u32, color: Color) {
        (**self).put_pixel(x, y, color);
    }

    fn get_pixel(&self, x: u32, y: u32) -> Color {
        (**self).get_pixel(x, y)
    }

    fn blend_pixel(&mut self, x: u32, y: u32, color: Color) {
        (**self).blend_pixel(x, y, color);
    }

    fn fill_rect(&mut self, rect: Rect, color: Color) {
        (**self).fill_rect(rect, color);
    }

    fn blit_row(&mut self, x: u32, y: u32, pixels: &[u32]) {
        (**self).blit_row(x, y, pixels);
    }
}

/// [`Framebuffer`] wrapping a caller-owned `&mut [u32]` ARGB8888 pixel buffer (suitable for
/// QEMU `virtio-gpu`, Raspberry Pi HDMI, or host `<canvas>` streaming).
pub struct SliceFramebuffer<'a> {
    pixels: &'a mut [u32],
    width: u32,
    height: u32,
}

impl<'a> SliceFramebuffer<'a> {
    /// Validates dimensions and wraps `pixels` in a [`SliceFramebuffer`].
    pub fn new(pixels: &'a mut [u32], width: u32, height: u32) -> Result<Self, SurfaceFault> {
        if width == 0 || height == 0 {
            return Err(SurfaceFault::ZeroDimensions);
        }
        let required = (width as usize).saturating_mul(height as usize);
        if pixels.len() < required {
            return Err(SurfaceFault::BufferTooSmall {
                required,
                provided: pixels.len(),
            });
        }
        Ok(Self {
            pixels,
            width,
            height,
        })
    }

    /// Read-only view of the active ARGB8888 pixel slice (`width * height`).
    #[must_use]
    pub fn pixels(&self) -> &[u32] {
        let len = (self.width as usize) * (self.height as usize);
        &self.pixels[..len]
    }

    /// Deterministic FNV-1a 64-bit snapshot checksum over all active pixels.
    #[must_use]
    pub fn checksum(&self) -> u64 {
        PixelChecksum::new(self.pixels()).value()
    }
}

impl Framebuffer for SliceFramebuffer<'_> {
    fn width(&self) -> u32 {
        self.width
    }

    fn height(&self) -> u32 {
        self.height
    }

    fn put_pixel(&mut self, x: u32, y: u32, color: Color) {
        if x < self.width && y < self.height {
            let idx = (y as usize) * (self.width as usize) + (x as usize);
            self.pixels[idx] = color.raw();
        }
    }

    fn get_pixel(&self, x: u32, y: u32) -> Color {
        if x < self.width && y < self.height {
            let idx = (y as usize) * (self.width as usize) + (x as usize);
            Color::from_argb_u32(self.pixels[idx])
        } else {
            Color::TRANSPARENT
        }
    }

    fn fill_rect(&mut self, rect: Rect, color: Color) {
        let bounds = Rect::new(0, 0, self.width, self.height).intersect(rect);
        if bounds.is_empty() || color.alpha() == 0 {
            return;
        }
        let stride = self.width as usize;
        if color.alpha() == 255 {
            let raw = color.raw();
            for py in bounds.y()..bounds.bottom() {
                let start = (py as usize) * stride + (bounds.x() as usize);
                let end = start + (bounds.width() as usize);
                self.pixels[start..end].fill(raw);
            }
        } else {
            for py in bounds.y()..bounds.bottom() {
                let start = (py as usize) * stride + (bounds.x() as usize);
                let end = start + (bounds.width() as usize);
                for dst in &mut self.pixels[start..end] {
                    *dst = color.blend_over(Color::from_argb_u32(*dst)).raw();
                }
            }
        }
    }

    fn blit_row(&mut self, x: u32, y: u32, pixels: &[u32]) {
        if y >= self.height || x >= self.width || pixels.is_empty() {
            return;
        }
        let count = pixels.len().min((self.width - x) as usize);
        let start = (y as usize) * (self.width as usize) + (x as usize);
        self.pixels[start..start + count].copy_from_slice(&pixels[..count]);
    }
}

/// Deterministic zero-heap stack-allocated [`Framebuffer`] fake for unit & snapshot tests.
pub struct FakeFramebuffer<const PIXELS: usize> {
    pixels: [u32; PIXELS],
    width: u32,
    height: u32,
}

impl<const PIXELS: usize> FakeFramebuffer<PIXELS> {
    /// Creates a zeroed [`FakeFramebuffer`] after validating `width * height <= PIXELS`.
    pub const fn new(width: u32, height: u32) -> Result<Self, SurfaceFault> {
        if width == 0 || height == 0 {
            return Err(SurfaceFault::ZeroDimensions);
        }
        let required = (width as usize).saturating_mul(height as usize);
        if PIXELS < required {
            return Err(SurfaceFault::BufferTooSmall {
                required,
                provided: PIXELS,
            });
        }
        Ok(Self {
            pixels: [0; PIXELS],
            width,
            height,
        })
    }

    /// Read-only view of the active ARGB8888 pixel slice (`width * height`).
    #[must_use]
    pub fn pixels(&self) -> &[u32] {
        let len = (self.width as usize) * (self.height as usize);
        &self.pixels[..len]
    }

    /// Deterministic FNV-1a 64-bit snapshot checksum over all active pixels.
    #[must_use]
    pub fn checksum(&self) -> u64 {
        PixelChecksum::new(self.pixels()).value()
    }
}

impl<const PIXELS: usize> Framebuffer for FakeFramebuffer<PIXELS> {
    fn width(&self) -> u32 {
        self.width
    }

    fn height(&self) -> u32 {
        self.height
    }

    fn put_pixel(&mut self, x: u32, y: u32, color: Color) {
        if x < self.width && y < self.height {
            let idx = (y as usize) * (self.width as usize) + (x as usize);
            self.pixels[idx] = color.raw();
        }
    }

    fn get_pixel(&self, x: u32, y: u32) -> Color {
        if x < self.width && y < self.height {
            let idx = (y as usize) * (self.width as usize) + (x as usize);
            Color::from_argb_u32(self.pixels[idx])
        } else {
            Color::TRANSPARENT
        }
    }

    fn fill_rect(&mut self, rect: Rect, color: Color) {
        let bounds = Rect::new(0, 0, self.width, self.height).intersect(rect);
        if bounds.is_empty() || color.alpha() == 0 {
            return;
        }
        let stride = self.width as usize;
        if color.alpha() == 255 {
            let raw = color.raw();
            for py in bounds.y()..bounds.bottom() {
                let start = (py as usize) * stride + (bounds.x() as usize);
                let end = start + (bounds.width() as usize);
                self.pixels[start..end].fill(raw);
            }
        } else {
            for py in bounds.y()..bounds.bottom() {
                let start = (py as usize) * stride + (bounds.x() as usize);
                let end = start + (bounds.width() as usize);
                for dst in &mut self.pixels[start..end] {
                    *dst = color.blend_over(Color::from_argb_u32(*dst)).raw();
                }
            }
        }
    }

    fn blit_row(&mut self, x: u32, y: u32, pixels: &[u32]) {
        if y >= self.height || x >= self.width || pixels.is_empty() {
            return;
        }
        let count = pixels.len().min((self.width - x) as usize);
        let start = (y as usize) * (self.width as usize) + (x as usize);
        self.pixels[start..start + count].copy_from_slice(&pixels[..count]);
    }
}

/// [`Framebuffer`] decorator restricting all pixel writes strictly inside `clip`.
pub struct ClippedFramebuffer<F> {
    origin: F,
    clip: Rect,
}

impl<F> ClippedFramebuffer<F> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: F, clip: Rect) -> Self {
        Self { origin, clip }
    }

    /// Configured clipping rectangle.
    #[must_use]
    pub const fn clip(&self) -> Rect {
        self.clip
    }

    /// Borrows the wrapped [`Framebuffer`].
    #[must_use]
    pub const fn origin(&self) -> &F {
        &self.origin
    }
}

impl<F: Framebuffer> Framebuffer for ClippedFramebuffer<F> {
    fn width(&self) -> u32 {
        self.origin.width()
    }

    fn height(&self) -> u32 {
        self.origin.height()
    }

    fn put_pixel(&mut self, x: u32, y: u32, color: Color) {
        if self.clip.contains(x, y) {
            self.origin.put_pixel(x, y, color);
        }
    }

    fn get_pixel(&self, x: u32, y: u32) -> Color {
        self.origin.get_pixel(x, y)
    }

    fn blend_pixel(&mut self, x: u32, y: u32, color: Color) {
        if self.clip.contains(x, y) {
            self.origin.blend_pixel(x, y, color);
        }
    }

    fn fill_rect(&mut self, rect: Rect, color: Color) {
        let clipped = rect.intersect(self.clip);
        if !clipped.is_empty() {
            self.origin.fill_rect(clipped, color);
        }
    }

    fn blit_row(&mut self, x: u32, y: u32, pixels: &[u32]) {
        if pixels.is_empty() || y < self.clip.y() || y >= self.clip.bottom() {
            return;
        }
        let span = Rect::new(x, y, pixels.len().min(u32::MAX as usize) as u32, 1);
        let clipped = span.intersect(self.clip);
        if clipped.is_empty() {
            return;
        }
        let skip = (clipped.x() - x) as usize;
        let count = clipped.width() as usize;
        self.origin
            .blit_row(clipped.x(), y, &pixels[skip..skip + count]);
    }
}

/// [`Framebuffer`] decorator exposing a sub-rectangle `viewport` as an independent local
/// `(0..viewport.width(), 0..viewport.height())` surface, clamped strictly inside `origin`.
pub struct ViewportFramebuffer<F> {
    origin: F,
    viewport: Rect,
}

impl<F> ViewportFramebuffer<F> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: F, viewport: Rect) -> Self {
        Self { origin, viewport }
    }

    /// Configured viewport rectangle inside `origin`.
    #[must_use]
    pub const fn viewport(&self) -> Rect {
        self.viewport
    }

    /// Borrows the wrapped [`Framebuffer`].
    #[must_use]
    pub const fn origin(&self) -> &F {
        &self.origin
    }
}

impl<F: Framebuffer> Framebuffer for ViewportFramebuffer<F> {
    fn width(&self) -> u32 {
        self.viewport
            .width()
            .min(self.origin.width().saturating_sub(self.viewport.x()))
    }

    fn height(&self) -> u32 {
        self.viewport
            .height()
            .min(self.origin.height().saturating_sub(self.viewport.y()))
    }

    fn put_pixel(&mut self, x: u32, y: u32, color: Color) {
        if x < self.width() && y < self.height() {
            self.origin.put_pixel(
                self.viewport.x().saturating_add(x),
                self.viewport.y().saturating_add(y),
                color,
            );
        }
    }

    fn get_pixel(&self, x: u32, y: u32) -> Color {
        if x < self.width() && y < self.height() {
            self.origin.get_pixel(
                self.viewport.x().saturating_add(x),
                self.viewport.y().saturating_add(y),
            )
        } else {
            Color::TRANSPARENT
        }
    }

    fn blend_pixel(&mut self, x: u32, y: u32, color: Color) {
        if x < self.width() && y < self.height() {
            self.origin.blend_pixel(
                self.viewport.x().saturating_add(x),
                self.viewport.y().saturating_add(y),
                color,
            );
        }
    }

    fn fill_rect(&mut self, rect: Rect, color: Color) {
        let local = Rect::new(0, 0, self.width(), self.height()).intersect(rect);
        if local.is_empty() {
            return;
        }
        let translated = Rect::new(
            self.viewport.x().saturating_add(local.x()),
            self.viewport.y().saturating_add(local.y()),
            local.width(),
            local.height(),
        );
        self.origin.fill_rect(translated, color);
    }

    fn blit_row(&mut self, x: u32, y: u32, pixels: &[u32]) {
        if pixels.is_empty() || y >= self.height() || x >= self.width() {
            return;
        }
        let count = pixels.len().min((self.width() - x) as usize);
        self.origin.blit_row(
            self.viewport.x().saturating_add(x),
            self.viewport.y().saturating_add(y),
            &pixels[..count],
        );
    }
}

/// Immutable integer HiDPI display scale factor (`1×`, `2×`, or `3×`) mapping logical UI
/// coordinates onto crisp integer physical pixel blocks without blurry fractional scaling.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DisplayScale {
    factor: u32,
}

impl DisplayScale {
    /// Minimum physical width for automatic `2×` HiDPI scaling (covers Surface Go `1800×1200`,
    /// Surface 3 `1920×1280`, Surface Pro 3 `2160×1440`, QHD `2560×1440`, Surface Pro 4+
    /// `2736×1824`, and Retina displays while keeping standard `1920×1080` at `1×`).
    pub const HIDPI_MIN_WIDTH: u32 = 1800;
    /// Minimum physical height paired with [`Self::HIDPI_MIN_WIDTH`] for automatic `2×` scaling.
    pub const HIDPI_MIN_HEIGHT: u32 = 1200;
    /// Minimum physical width for automatic `3×` ultra-HiDPI scaling (e.g. 4K `3840×2160`).
    pub const ULTRA_HIDPI_MIN_WIDTH: u32 = 3600;
    /// Minimum physical height paired with [`Self::ULTRA_HIDPI_MIN_WIDTH`] for `3×` scaling.
    pub const ULTRA_HIDPI_MIN_HEIGHT: u32 = 2100;

    /// Code-free primary constructor (values `< 1` clamp safely to `1`).
    #[must_use]
    pub const fn new(factor: u32) -> Self {
        Self {
            factor: if factor < 1 { 1 } else { factor },
        }
    }

    /// Standard `1×` native display scale.
    #[must_use]
    pub const fn native() -> Self {
        Self::new(1)
    }

    /// Automatically selects a crisp integer display scale from physical framebuffer dimensions.
    #[must_use]
    pub const fn for_dimensions(width: u32, height: u32) -> Self {
        if width >= Self::ULTRA_HIDPI_MIN_WIDTH && height >= Self::ULTRA_HIDPI_MIN_HEIGHT {
            Self::new(3)
        } else if width >= Self::HIDPI_MIN_WIDTH && height >= Self::HIDPI_MIN_HEIGHT {
            Self::new(2)
        } else {
            Self::native()
        }
    }

    /// Integer pixel magnification factor (`>= 1`).
    #[must_use]
    pub const fn factor(self) -> u32 {
        self.factor
    }

    /// Converts a physical length to logical UI pixels (truncating sub-block remainder).
    #[must_use]
    pub const fn to_logical_len(self, physical: u32) -> u32 {
        physical / self.factor
    }

    /// Converts a physical pointer/touch coordinate `(x, y)` to logical UI coordinates.
    #[must_use]
    pub const fn to_logical_point(self, x: u32, y: u32) -> (u32, u32) {
        (x / self.factor, y / self.factor)
    }

    /// Aligns a physical length down to an exact multiple of [`Self::factor`] so adjacent
    /// viewports leave zero unrendered remainder rows or columns.
    #[must_use]
    pub const fn align_down(self, physical: u32) -> u32 {
        (physical / self.factor).saturating_mul(self.factor)
    }

    /// Projects a logical rectangle into physical framebuffer pixel bounds.
    #[must_use]
    pub const fn to_physical_rect(self, logical: Rect) -> Rect {
        Rect::new(
            logical.x().saturating_mul(self.factor),
            logical.y().saturating_mul(self.factor),
            logical.width().saturating_mul(self.factor),
            logical.height().saturating_mul(self.factor),
        )
    }
}

impl Default for DisplayScale {
    fn default() -> Self {
        Self::native()
    }
}

/// Stack chunk capacity (in physical pixels) used by [`ScaledFramebuffer`]'s `blit_row` expansion.
const SCALED_ROW_CHUNK_CAP: usize = 256;

/// [`Framebuffer`] decorator exposing a physical surface at a logical integer [`DisplayScale`],
/// expanding every logical pixel write into a crisp `factor × factor` physical block (`R14`, `R15`).
pub struct ScaledFramebuffer<F> {
    origin: F,
    scale: DisplayScale,
}

impl<F> ScaledFramebuffer<F> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: F, scale: DisplayScale) -> Self {
        Self { origin, scale }
    }

    /// Active integer [`DisplayScale`].
    #[must_use]
    pub const fn scale(&self) -> DisplayScale {
        self.scale
    }

    /// Borrows the wrapped physical [`Framebuffer`].
    #[must_use]
    pub const fn origin(&self) -> &F {
        &self.origin
    }
}

impl<F: Framebuffer> Framebuffer for ScaledFramebuffer<F> {
    fn width(&self) -> u32 {
        self.scale.to_logical_len(self.origin.width())
    }

    fn height(&self) -> u32 {
        self.scale.to_logical_len(self.origin.height())
    }

    fn put_pixel(&mut self, x: u32, y: u32, color: Color) {
        if x >= self.width() || y >= self.height() {
            return;
        }
        let f = self.scale.factor();
        if f == 1 {
            self.origin.put_pixel(x, y, color);
            return;
        }
        let px = x.saturating_mul(f);
        let py = y.saturating_mul(f);
        for dy in 0..f {
            for dx in 0..f {
                self.origin
                    .put_pixel(px.saturating_add(dx), py.saturating_add(dy), color);
            }
        }
    }

    fn get_pixel(&self, x: u32, y: u32) -> Color {
        if x >= self.width() || y >= self.height() {
            return Color::TRANSPARENT;
        }
        let f = self.scale.factor();
        self.origin
            .get_pixel(x.saturating_mul(f), y.saturating_mul(f))
    }

    fn blend_pixel(&mut self, x: u32, y: u32, color: Color) {
        if color.alpha() == 0 || x >= self.width() || y >= self.height() {
            return;
        }
        if color.alpha() == 255 {
            self.put_pixel(x, y, color);
            return;
        }
        let dst = self.get_pixel(x, y);
        self.put_pixel(x, y, color.blend_over(dst));
    }

    fn fill_rect(&mut self, rect: Rect, color: Color) {
        let local = Rect::new(0, 0, self.width(), self.height()).intersect(rect);
        if local.is_empty() || color.alpha() == 0 {
            return;
        }
        self.origin
            .fill_rect(self.scale.to_physical_rect(local), color);
    }

    fn blit_row(&mut self, x: u32, y: u32, pixels: &[u32]) {
        if pixels.is_empty() || x >= self.width() || y >= self.height() {
            return;
        }
        let f = self.scale.factor();
        let count = pixels.len().min((self.width() - x) as usize);
        if f == 1 {
            self.origin.blit_row(x, y, &pixels[..count]);
            return;
        }
        let f_usize = f as usize;
        let max_src_per_chunk = (SCALED_ROW_CHUNK_CAP / f_usize).max(1);
        let mut expanded = [0u32; SCALED_ROW_CHUNK_CAP];
        let phys_y = y.saturating_mul(f);
        let mut offset = 0usize;
        while offset < count {
            let chunk_len = (count - offset).min(max_src_per_chunk);
            let mut out_len = 0usize;
            for &raw in &pixels[offset..offset + chunk_len] {
                for _ in 0..f_usize {
                    if out_len < SCALED_ROW_CHUNK_CAP {
                        expanded[out_len] = raw;
                        out_len += 1;
                    }
                }
            }
            let phys_x = x.saturating_add(offset as u32).saturating_mul(f);
            for dy in 0..f {
                self.origin
                    .blit_row(phys_x, phys_y.saturating_add(dy), &expanded[..out_len]);
            }
            offset += chunk_len;
        }
    }
}

/// [`Framebuffer`] decorator tracking the minimal dirty bounding [`Rect`] modified since the
/// last flush (enabling minimal `virtio-gpu` / HDMI damage uploads).
pub struct DirtyTrackedFramebuffer<F> {
    origin: F,
    dirty: Option<Rect>,
    pixels_written: u64,
}

impl<F> DirtyTrackedFramebuffer<F> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: F) -> Self {
        Self {
            origin,
            dirty: None,
            pixels_written: 0,
        }
    }

    /// Minimal bounding rectangle covering all writes since the last `reset_dirty`.
    #[must_use]
    pub const fn dirty_rect(&self) -> Option<Rect> {
        self.dirty
    }

    /// Total pixel writes recorded since the last `reset_dirty`.
    #[must_use]
    pub const fn pixels_written(&self) -> u64 {
        self.pixels_written
    }

    /// Clears the accumulated dirty rectangle after flushing to hardware.
    pub fn reset_dirty(&mut self) {
        self.dirty = None;
        self.pixels_written = 0;
    }

    /// Borrows the wrapped [`Framebuffer`].
    #[must_use]
    pub const fn origin(&self) -> &F {
        &self.origin
    }

    fn mark(&mut self, rect: Rect) {
        if rect.is_empty() {
            return;
        }
        self.dirty = Some(match self.dirty {
            Some(existing) => existing.union(rect),
            None => rect,
        });
    }
}

impl<F: Framebuffer> Framebuffer for DirtyTrackedFramebuffer<F> {
    fn width(&self) -> u32 {
        self.origin.width()
    }

    fn height(&self) -> u32 {
        self.origin.height()
    }

    fn put_pixel(&mut self, x: u32, y: u32, color: Color) {
        if x < self.origin.width() && y < self.origin.height() {
            self.origin.put_pixel(x, y, color);
            self.mark(Rect::new(x, y, 1, 1));
            self.pixels_written = self.pixels_written.saturating_add(1);
        }
    }

    fn get_pixel(&self, x: u32, y: u32) -> Color {
        self.origin.get_pixel(x, y)
    }

    fn blend_pixel(&mut self, x: u32, y: u32, color: Color) {
        if color.alpha() > 0 && x < self.origin.width() && y < self.origin.height() {
            self.origin.blend_pixel(x, y, color);
            self.mark(Rect::new(x, y, 1, 1));
            self.pixels_written = self.pixels_written.saturating_add(1);
        }
    }

    fn fill_rect(&mut self, rect: Rect, color: Color) {
        let bounds = Rect::new(0, 0, self.origin.width(), self.origin.height()).intersect(rect);
        if bounds.is_empty() || color.alpha() == 0 {
            return;
        }
        self.origin.fill_rect(bounds, color);
        self.mark(bounds);
        let area = u64::from(bounds.width()).saturating_mul(u64::from(bounds.height()));
        self.pixels_written = self.pixels_written.saturating_add(area);
    }

    fn blit_row(&mut self, x: u32, y: u32, pixels: &[u32]) {
        if y >= self.origin.height() || x >= self.origin.width() || pixels.is_empty() {
            return;
        }
        let count = pixels.len().min((self.origin.width() - x) as usize);
        if count == 0 {
            return;
        }
        self.origin.blit_row(x, y, &pixels[..count]);
        self.mark(Rect::new(x, y, count as u32, 1));
        self.pixels_written = self.pixels_written.saturating_add(count as u64);
    }
}

/// [`Framebuffer`] decorator counting pixel and rectangle draw calls for telemetry & tests.
pub struct CountedFramebuffer<F> {
    origin: F,
    pixel_calls: u64,
    rect_calls: u64,
}

impl<F> CountedFramebuffer<F> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: F) -> Self {
        Self {
            origin,
            pixel_calls: 0,
            rect_calls: 0,
        }
    }

    /// Number of `put_pixel` / `blend_pixel` invocations.
    #[must_use]
    pub const fn pixel_calls(&self) -> u64 {
        self.pixel_calls
    }

    /// Number of `fill_rect` invocations.
    #[must_use]
    pub const fn rect_calls(&self) -> u64 {
        self.rect_calls
    }

    /// Borrows the wrapped [`Framebuffer`].
    #[must_use]
    pub const fn origin(&self) -> &F {
        &self.origin
    }
}

impl<F: Framebuffer> Framebuffer for CountedFramebuffer<F> {
    fn width(&self) -> u32 {
        self.origin.width()
    }

    fn height(&self) -> u32 {
        self.origin.height()
    }

    fn put_pixel(&mut self, x: u32, y: u32, color: Color) {
        self.pixel_calls = self.pixel_calls.saturating_add(1);
        self.origin.put_pixel(x, y, color);
    }

    fn get_pixel(&self, x: u32, y: u32) -> Color {
        self.origin.get_pixel(x, y)
    }

    fn blend_pixel(&mut self, x: u32, y: u32, color: Color) {
        self.pixel_calls = self.pixel_calls.saturating_add(1);
        self.origin.blend_pixel(x, y, color);
    }

    fn fill_rect(&mut self, rect: Rect, color: Color) {
        self.rect_calls = self.rect_calls.saturating_add(1);
        self.origin.fill_rect(rect, color);
    }

    fn blit_row(&mut self, x: u32, y: u32, pixels: &[u32]) {
        self.rect_calls = self.rect_calls.saturating_add(1);
        self.origin.blit_row(x, y, pixels);
    }
}

/// Minimal 1-method polymorphic contract for any immutable visual primitive or composed surface
/// that can draw itself onto a [`Framebuffer`].
pub trait Drawable {
    /// Renders this drawable onto `fb`.
    fn draw<F: Framebuffer>(&self, fb: &mut F);
}

/// Immutable FNV-1a 64-bit checksum over an ARGB8888 pixel slice.
#[derive(Clone, Copy, Debug)]
pub struct PixelChecksum<'a> {
    pixels: &'a [u32],
}

impl<'a> PixelChecksum<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(pixels: &'a [u32]) -> Self {
        Self { pixels }
    }

    /// Computes the deterministic FNV-1a 64-bit digest of the wrapped pixel slice.
    #[must_use]
    pub fn value(&self) -> u64 {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for &px in self.pixels {
            for b in px.to_le_bytes() {
                hash ^= u64::from(b);
                hash = hash.wrapping_mul(0x0100_0000_01b3);
            }
        }
        hash
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stacked_framebuffer_decorators_clip_track_dirty_rect_and_count_ops() {
        let fb = FakeFramebuffer::<64>::new(8, 8).unwrap();
        let dirty = DirtyTrackedFramebuffer::new(fb);
        let counted = CountedFramebuffer::new(dirty);
        let mut clipped = ClippedFramebuffer::new(counted, Rect::new(2, 2, 4, 4));

        // Attempt to fill entire 8x8 surface -> clipped strictly to (2, 2, 4, 4)
        clipped.fill_rect(Rect::new(0, 0, 8, 8), Color::rgb(0x3b, 0x82, 0xf6));

        assert_eq!(clipped.origin().rect_calls(), 1);
        assert_eq!(
            clipped.origin().origin().dirty_rect(),
            Some(Rect::new(2, 2, 4, 4))
        );
        assert_eq!(clipped.origin().origin().pixels_written(), 16);
        assert_eq!(clipped.get_pixel(0, 0), Color::TRANSPARENT);
        assert_eq!(clipped.get_pixel(3, 3), Color::rgb(0x3b, 0x82, 0xf6));
    }

    #[test]
    fn alpha_blending_and_lerp_produce_expected_intermediate_colors() {
        let white = Color::rgb(255, 255, 255);
        let black = Color::rgb(0, 0, 0);
        let mid = black.lerp(white, 1, 2);
        assert_eq!(mid, Color::rgb(127, 127, 127));

        let semi = Color::argb(128, 255, 0, 0);
        let blended = semi.blend_over(Color::rgb(0, 0, 255));
        assert!(blended.red() > 120 && blended.blue() > 120);
    }

    #[test]
    fn viewport_framebuffer_projects_local_coordinates_and_clamps_bounds() {
        let mut fb = FakeFramebuffer::<64>::new(8, 8).unwrap();
        let accent = Color::rgb(0x10, 0x80, 0xF0);
        {
            let mut vp = ViewportFramebuffer::new(&mut fb, Rect::new(2, 1, 4, 5));
            assert_eq!(vp.width(), 4);
            assert_eq!(vp.height(), 5);
            vp.fill_rect(Rect::new(0, 0, 10, 10), accent);
            assert_eq!(vp.get_pixel(0, 0), accent);
            assert_eq!(vp.get_pixel(4, 0), Color::TRANSPARENT);
        }
        assert_eq!(fb.get_pixel(1, 1), Color::TRANSPARENT);
        assert_eq!(fb.get_pixel(2, 1), accent);
        assert_eq!(fb.get_pixel(5, 5), accent);
        assert_eq!(fb.get_pixel(6, 5), Color::TRANSPARENT);
        assert_eq!(fb.get_pixel(2, 6), Color::TRANSPARENT);
    }

    #[test]
    fn display_scale_selects_crisp_integer_factors_for_hidpi_tablets_and_standard_panels() {
        assert_eq!(DisplayScale::new(0).factor(), 1);
        assert_eq!(DisplayScale::default().factor(), 1);
        assert_eq!(DisplayScale::for_dimensions(1024, 600).factor(), 1);
        assert_eq!(DisplayScale::for_dimensions(1280, 720).factor(), 1);
        assert_eq!(DisplayScale::for_dimensions(1920, 1080).factor(), 1);
        assert_eq!(DisplayScale::for_dimensions(1800, 1200).factor(), 2);
        assert_eq!(DisplayScale::for_dimensions(1920, 1280).factor(), 2);
        assert_eq!(DisplayScale::for_dimensions(2160, 1440).factor(), 2);
        assert_eq!(DisplayScale::for_dimensions(2736, 1824).factor(), 2);
        assert_eq!(DisplayScale::for_dimensions(3840, 2160).factor(), 3);

        let scale = DisplayScale::for_dimensions(2160, 1440);
        assert_eq!(scale.to_logical_point(401, 203), (200, 101));
        assert_eq!(scale.align_down(893), 892);
        assert_eq!(
            scale.to_physical_rect(Rect::new(10, 20, 30, 40)),
            Rect::new(20, 40, 60, 80)
        );
    }

    #[test]
    fn scaled_framebuffer_expands_pixels_rects_blends_and_rows_by_integer_factor() {
        let mut fb = FakeFramebuffer::<256>::new(16, 16).unwrap();
        let blue = Color::rgb(0x3b, 0x82, 0xf6);
        let red = Color::rgb(0xff, 0x20, 0x20);
        let green = Color::rgb(0x20, 0xd0, 0x60);
        {
            let mut scaled = ScaledFramebuffer::new(&mut fb, DisplayScale::new(2));
            assert_eq!(scaled.width(), 8);
            assert_eq!(scaled.height(), 8);

            scaled.fill_rect(Rect::new(1, 1, 2, 2), blue);
            scaled.put_pixel(4, 3, red);
            scaled.blend_pixel(1, 1, Color::argb(128, 255, 255, 255));
            scaled.blit_row(0, 6, &[red.raw(), green.raw(), blue.raw()]);
        }

        // fill_rect(1,1,2,2) -> physical (2..6, 2..6), with (1,1) blended at physical (2..4, 2..4)
        assert_eq!(fb.get_pixel(4, 4), blue);
        assert_eq!(fb.get_pixel(5, 5), blue);
        let blended = fb.get_pixel(2, 2);
        assert_eq!(blended, fb.get_pixel(3, 3));
        assert!(blended.red() > blue.red());

        // put_pixel(4, 3) -> physical (8..10, 6..8)
        assert_eq!(fb.get_pixel(8, 6), red);
        assert_eq!(fb.get_pixel(9, 7), red);
        assert_eq!(fb.get_pixel(10, 6), Color::TRANSPARENT);

        // blit_row(0, 6, [red, green, blue]) -> physical y=12..14, x=0..6
        assert_eq!(fb.get_pixel(0, 12), red);
        assert_eq!(fb.get_pixel(1, 13), red);
        assert_eq!(fb.get_pixel(2, 12), green);
        assert_eq!(fb.get_pixel(3, 13), green);
        assert_eq!(fb.get_pixel(4, 12), blue);
        assert_eq!(fb.get_pixel(5, 13), blue);
    }
}
