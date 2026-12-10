//! UEFI Graphics Output Protocol (GOP) framebuffer adapter ([`GopFramebuffer`]),
//! deterministic test fake ([`FkGopFramebuffer`]), and composable *Elegant Objects*
//! decorators ([`ClippedGopFramebuffer`], [`BgrSwizzledFramebuffer`],
//! [`CountedGopFramebuffer`]) bridging [`UefiFramebufferInfo`] onto
//! `badger-compositor`'s hardware-blind [`Framebuffer`] contract.
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

use core::fmt;

use badger_compositor::{Color, Framebuffer, Rect};

use crate::uefi::UefiFramebufferInfo;

/// Typed fault emitted when constructing a UEFI GOP framebuffer adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GopFault {
    /// Width or height is zero.
    ZeroDimensions,
    /// Row stride in pixels is smaller than the visible width.
    InvalidStride { width: u32, stride: u32 },
    /// Backing pixel buffer has fewer elements than `stride_pixels * height`.
    BufferTooSmall { required: usize, provided: usize },
}

impl fmt::Display for GopFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZeroDimensions => f.write_str("UEFI GOP width and height must be non-zero"),
            Self::InvalidStride { width, stride } => {
                write!(f, "UEFI GOP stride ({stride}) smaller than width ({width})")
            }
            Self::BufferTooSmall { required, provided } => {
                write!(
                    f,
                    "UEFI GOP pixel buffer too small: need {required} pixels, got {provided}"
                )
            }
        }
    }
}

/// Immutable R↔B channel-swizzled color projection converting `0xAA_RR_GG_BB` ↔ `0xAA_BB_GG_RR`
/// for UEFI `PixelRedGreenBlueReserved8BitPerColor` (`Rgbx8888`) scanout buffers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SwizzledColor {
    color: Color,
}

impl SwizzledColor {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(color: Color) -> Self {
        Self { color }
    }

    /// Returns the [`Color`] with Red and Blue channels swapped while preserving Alpha and Green.
    #[must_use]
    pub const fn swapped(self) -> Color {
        Color::argb(
            self.color.alpha(),
            self.color.blue(),
            self.color.green(),
            self.color.red(),
        )
    }
}

/// Deterministic FNV-1a 64-bit visible-pixel checksum over any [`Framebuffer`]
/// (stride-padding independent so identical frames hash identically across different GOP pitches).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GopSnapshotHash {
    digest: u64,
}

impl GopSnapshotHash {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;

    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(digest: u64) -> Self {
        Self { digest }
    }

    /// Hashes all visible pixels `(0..width, 0..height)` of `fb` in row-major order.
    #[must_use]
    pub fn of_framebuffer<F: Framebuffer + ?Sized>(fb: &F) -> Self {
        let mut h = Self::FNV_OFFSET;
        for y in 0..fb.height() {
            for x in 0..fb.width() {
                let raw = fb.get_pixel(x, y).raw();
                for byte in raw.to_le_bytes() {
                    h ^= u64::from(byte);
                    h = h.wrapping_mul(Self::FNV_PRIME);
                }
            }
        }
        Self::new(h)
    }

    /// Raw 64-bit FNV-1a digest.
    #[must_use]
    pub const fn digest(self) -> u64 {
        self.digest
    }
}

/// Validated UEFI GOP linear framebuffer geometry helper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ValidatedGopGeometry {
    info: UefiFramebufferInfo,
    required_pixels: usize,
}

impl ValidatedGopGeometry {
    const fn from_parts(info: UefiFramebufferInfo, required_pixels: usize) -> Self {
        Self {
            info,
            required_pixels,
        }
    }

    const fn validate(info: UefiFramebufferInfo, provided: usize) -> Result<Self, GopFault> {
        if info.width() == 0 || info.height() == 0 {
            return Err(GopFault::ZeroDimensions);
        }
        if info.stride_pixels() < info.width() {
            return Err(GopFault::InvalidStride {
                width: info.width(),
                stride: info.stride_pixels(),
            });
        }
        let required = (info.stride_pixels() as usize).saturating_mul(info.height() as usize);
        if provided < required {
            return Err(GopFault::BufferTooSmall { required, provided });
        }
        Ok(Self::from_parts(info, required))
    }

    const fn pixel_index(self, x: u32, y: u32) -> Option<usize> {
        if x < self.info.width() && y < self.info.height() {
            Some((y as usize) * (self.info.stride_pixels() as usize) + (x as usize))
        } else {
            None
        }
    }
}

/// UEFI GOP linear framebuffer adapter implementing `badger-compositor`'s [`Framebuffer`]
/// contract with full row-stride support (`stride_pixels >= width`).
pub struct GopFramebuffer<'a> {
    geometry: ValidatedGopGeometry,
    pixels: &'a mut [u32],
}

impl<'a> GopFramebuffer<'a> {
    const fn from_validated(geometry: ValidatedGopGeometry, pixels: &'a mut [u32]) -> Self {
        Self { geometry, pixels }
    }

    /// Validates `info` against `pixels.len()` and wraps the linear GOP buffer.
    pub fn new(info: UefiFramebufferInfo, pixels: &'a mut [u32]) -> Result<Self, GopFault> {
        let geometry = ValidatedGopGeometry::validate(info, pixels.len())?;
        Ok(Self::from_validated(geometry, pixels))
    }

    /// Underlying UEFI GOP descriptor.
    #[must_use]
    pub const fn info(&self) -> UefiFramebufferInfo {
        self.geometry.info
    }

    /// Read-only view of the active GOP pixel slice (`stride_pixels * height`).
    #[must_use]
    pub fn pixels(&self) -> &[u32] {
        &self.pixels[..self.geometry.required_pixels]
    }

    /// Computes a stride-independent FNV-1a snapshot hash of all visible pixels.
    #[must_use]
    pub fn snapshot_hash(&self) -> GopSnapshotHash {
        GopSnapshotHash::of_framebuffer(self)
    }
}

impl Framebuffer for GopFramebuffer<'_> {
    fn width(&self) -> u32 {
        self.geometry.info.width()
    }

    fn height(&self) -> u32 {
        self.geometry.info.height()
    }

    fn put_pixel(&mut self, x: u32, y: u32, color: Color) {
        if let Some(idx) = self.geometry.pixel_index(x, y) {
            self.pixels[idx] = color.raw();
        }
    }

    fn get_pixel(&self, x: u32, y: u32) -> Color {
        match self.geometry.pixel_index(x, y) {
            Some(idx) => Color::from_argb_u32(self.pixels[idx]),
            None => Color::TRANSPARENT,
        }
    }

    fn fill_rect(&mut self, rect: Rect, color: Color) {
        let bounds = Rect::new(0, 0, self.width(), self.height()).intersect(rect);
        if bounds.is_empty() || color.alpha() == 0 {
            return;
        }
        if color.alpha() == 255 {
            let raw = color.raw();
            let stride = self.geometry.info.stride_pixels() as usize;
            for py in bounds.y()..bounds.bottom() {
                let start = (py as usize) * stride + (bounds.x() as usize);
                let end = start + (bounds.width() as usize);
                self.pixels[start..end].fill(raw);
            }
        } else {
            for py in bounds.y()..bounds.bottom() {
                for px in bounds.x()..bounds.right() {
                    self.blend_pixel(px, py, color);
                }
            }
        }
    }
}

/// Deterministic zero-heap stack-allocated UEFI GOP [`Framebuffer`] fake with configurable stride.
pub struct FkGopFramebuffer<const PIXELS: usize> {
    geometry: ValidatedGopGeometry,
    pixels: [u32; PIXELS],
}

impl<const PIXELS: usize> FkGopFramebuffer<PIXELS> {
    const fn from_validated(geometry: ValidatedGopGeometry, pixels: [u32; PIXELS]) -> Self {
        Self { geometry, pixels }
    }

    /// Creates a zero-initialized [`FkGopFramebuffer`] validated against `info`.
    pub const fn new(info: UefiFramebufferInfo) -> Result<Self, GopFault> {
        match ValidatedGopGeometry::validate(info, PIXELS) {
            Ok(geometry) => Ok(Self::from_validated(geometry, [0u32; PIXELS])),
            Err(fault) => Err(fault),
        }
    }

    /// Underlying UEFI GOP descriptor.
    #[must_use]
    pub const fn info(&self) -> UefiFramebufferInfo {
        self.geometry.info
    }

    /// Read-only view of raw backing pixels including stride padding.
    #[must_use]
    pub fn raw_pixels(&self) -> &[u32] {
        &self.pixels[..self.geometry.required_pixels]
    }

    /// Computes a stride-independent FNV-1a snapshot hash of all visible pixels.
    #[must_use]
    pub fn snapshot_hash(&self) -> GopSnapshotHash {
        GopSnapshotHash::of_framebuffer(self)
    }
}

impl<const PIXELS: usize> Framebuffer for FkGopFramebuffer<PIXELS> {
    fn width(&self) -> u32 {
        self.geometry.info.width()
    }

    fn height(&self) -> u32 {
        self.geometry.info.height()
    }

    fn put_pixel(&mut self, x: u32, y: u32, color: Color) {
        if let Some(idx) = self.geometry.pixel_index(x, y) {
            self.pixels[idx] = color.raw();
        }
    }

    fn get_pixel(&self, x: u32, y: u32) -> Color {
        match self.geometry.pixel_index(x, y) {
            Some(idx) => Color::from_argb_u32(self.pixels[idx]),
            None => Color::TRANSPARENT,
        }
    }
}

/// [`Framebuffer`] decorator confining all GOP writes and fills strictly to `clip`.
pub struct ClippedGopFramebuffer<F> {
    origin: F,
    clip: Rect,
}

impl<F> ClippedGopFramebuffer<F> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: F, clip: Rect) -> Self {
        Self { origin, clip }
    }

    /// Active clip rectangle.
    #[must_use]
    pub const fn clip(&self) -> Rect {
        self.clip
    }

    /// Borrows the wrapped [`Framebuffer`].
    #[must_use]
    pub const fn inner(&self) -> &F {
        &self.origin
    }

    /// Mutably borrows the wrapped [`Framebuffer`].
    pub fn inner_mut(&mut self) -> &mut F {
        &mut self.origin
    }
}

impl<F: Framebuffer> Framebuffer for ClippedGopFramebuffer<F> {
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
        if self.clip.contains(x, y) {
            self.origin.get_pixel(x, y)
        } else {
            Color::TRANSPARENT
        }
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
}

/// [`Framebuffer`] decorator swapping Red and Blue channels (`0xAARRGGBB` ↔ `0xAABBGGRR`)
/// so unmodified `badger-compositor` scenes render with accurate colors on UEFI
/// `PixelRedGreenBlueReserved8BitPerColor` (`Rgbx8888`) displays.
pub struct BgrSwizzledFramebuffer<F> {
    origin: F,
}

impl<F> BgrSwizzledFramebuffer<F> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: F) -> Self {
        Self { origin }
    }

    /// Borrows the wrapped [`Framebuffer`].
    #[must_use]
    pub const fn inner(&self) -> &F {
        &self.origin
    }

    /// Mutably borrows the wrapped [`Framebuffer`].
    pub fn inner_mut(&mut self) -> &mut F {
        &mut self.origin
    }
}

impl<F: Framebuffer> Framebuffer for BgrSwizzledFramebuffer<F> {
    fn width(&self) -> u32 {
        self.origin.width()
    }

    fn height(&self) -> u32 {
        self.origin.height()
    }

    fn put_pixel(&mut self, x: u32, y: u32, color: Color) {
        self.origin
            .put_pixel(x, y, SwizzledColor::new(color).swapped());
    }

    fn get_pixel(&self, x: u32, y: u32) -> Color {
        SwizzledColor::new(self.origin.get_pixel(x, y)).swapped()
    }

    fn blend_pixel(&mut self, x: u32, y: u32, color: Color) {
        self.origin
            .blend_pixel(x, y, SwizzledColor::new(color).swapped());
    }

    fn fill_rect(&mut self, rect: Rect, color: Color) {
        self.origin
            .fill_rect(rect, SwizzledColor::new(color).swapped());
    }
}

/// [`Framebuffer`] decorator counting pixel writes, alpha blends, and rectangle fills
/// without altering rendering output.
pub struct CountedGopFramebuffer<F> {
    origin: F,
    pixels_written: u64,
    blends: u64,
    rects_filled: u64,
}

impl<F> CountedGopFramebuffer<F> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: F) -> Self {
        Self {
            origin,
            pixels_written: 0,
            blends: 0,
            rects_filled: 0,
        }
    }

    /// Total `put_pixel` calls forwarded.
    #[must_use]
    pub const fn pixels_written(&self) -> u64 {
        self.pixels_written
    }

    /// Total `blend_pixel` calls forwarded.
    #[must_use]
    pub const fn blends(&self) -> u64 {
        self.blends
    }

    /// Total `fill_rect` calls forwarded.
    #[must_use]
    pub const fn rects_filled(&self) -> u64 {
        self.rects_filled
    }

    /// Borrows the wrapped [`Framebuffer`].
    #[must_use]
    pub const fn inner(&self) -> &F {
        &self.origin
    }

    /// Mutably borrows the wrapped [`Framebuffer`].
    pub fn inner_mut(&mut self) -> &mut F {
        &mut self.origin
    }
}

impl<F: Framebuffer> Framebuffer for CountedGopFramebuffer<F> {
    fn width(&self) -> u32 {
        self.origin.width()
    }

    fn height(&self) -> u32 {
        self.origin.height()
    }

    fn put_pixel(&mut self, x: u32, y: u32, color: Color) {
        self.origin.put_pixel(x, y, color);
        self.pixels_written = self.pixels_written.saturating_add(1);
    }

    fn get_pixel(&self, x: u32, y: u32) -> Color {
        self.origin.get_pixel(x, y)
    }

    fn blend_pixel(&mut self, x: u32, y: u32, color: Color) {
        self.origin.blend_pixel(x, y, color);
        self.blends = self.blends.saturating_add(1);
    }

    fn fill_rect(&mut self, rect: Rect, color: Color) {
        self.origin.fill_rect(rect, color);
        self.rects_filled = self.rects_filled.saturating_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uefi::GopPixelFormat;

    #[test]
    fn gop_framebuffer_respects_stride_padding_and_preserves_sentinel_pixels() {
        // 8x4 visible display with 12-pixel hardware row stride (4 padding pixels/row).
        let info = UefiFramebufferInfo::new(0xE000_0000, 8, 4, 12);
        let sentinel = 0xDEAD_BEEFu32;
        let mut buf = [sentinel; 12 * 4];
        let mut fb = GopFramebuffer::new(info, &mut buf).unwrap();
        let fill = Color::rgb(0x11, 0x22, 0x33);
        fb.fill_rect(Rect::new(0, 0, 8, 4), fill);

        for y in 0..4 {
            for x in 0..8 {
                assert_eq!(fb.get_pixel(x, y), fill);
            }
            for pad_x in 8..12 {
                assert_eq!(fb.pixels()[(y as usize) * 12 + (pad_x as usize)], sentinel);
            }
        }
    }

    #[test]
    fn gop_decorators_compose_clipping_bgr_swizzle_and_counters() {
        let info =
            UefiFramebufferInfo::with_format(0xE000_0000, 16, 16, 20, GopPixelFormat::Rgbx8888);
        let base = FkGopFramebuffer::<{ 20 * 16 }>::new(info).unwrap();
        let swizzled = BgrSwizzledFramebuffer::new(base);
        let clipped = ClippedGopFramebuffer::new(swizzled, Rect::new(4, 4, 8, 8));
        let mut counted = CountedGopFramebuffer::new(clipped);

        let coral = Color::rgb(0xE0, 0x40, 0x10);
        counted.put_pixel(1, 1, coral); // outside clip
        counted.put_pixel(6, 6, coral); // inside clip
        counted.fill_rect(Rect::new(0, 0, 16, 16), coral);

        assert_eq!(counted.pixels_written(), 2);
        assert_eq!(counted.rects_filled(), 1);
        // Logical read through swizzled + clipped returns original ARGB color.
        assert_eq!(counted.get_pixel(6, 6), coral);
        assert_eq!(counted.get_pixel(1, 1), Color::TRANSPARENT);
        // Raw backing buffer holds R↔B swapped word (0xFF_10_40_E0) only inside clip.
        let raw_inside = counted.inner().inner().inner().get_pixel(6, 6).raw();
        assert_eq!(raw_inside, 0xFF10_40E0);
        assert_eq!(counted.inner().inner().inner().get_pixel(1, 1).raw(), 0);
    }

    #[test]
    fn gop_snapshot_hash_is_independent_of_hardware_stride() {
        let tight_info = UefiFramebufferInfo::new(0xE000_0000, 10, 6, 10);
        let padded_info = UefiFramebufferInfo::new(0xE000_0000, 10, 6, 16);
        let mut tight = FkGopFramebuffer::<60>::new(tight_info).unwrap();
        let mut padded = FkGopFramebuffer::<96>::new(padded_info).unwrap();

        let blue = Color::rgb(0x20, 0x60, 0xF0);
        tight.fill_rect(Rect::new(2, 1, 6, 4), blue);
        padded.fill_rect(Rect::new(2, 1, 6, 4), blue);

        assert_eq!(tight.snapshot_hash(), padded.snapshot_hash());
    }

    #[test]
    fn gop_framebuffer_rejects_invalid_stride_and_undersized_buffers() {
        let bad_stride = UefiFramebufferInfo::new(0xE000_0000, 16, 8, 8);
        let mut buf = [0u32; 256];
        assert_eq!(
            GopFramebuffer::new(bad_stride, &mut buf).err(),
            Some(GopFault::InvalidStride {
                width: 16,
                stride: 8
            })
        );

        let small_info = UefiFramebufferInfo::new(0xE000_0000, 16, 16, 20);
        let mut tiny = [0u32; 64];
        assert_eq!(
            GopFramebuffer::new(small_info, &mut tiny).err(),
            Some(GopFault::BufferTooSmall {
                required: 320,
                provided: 64
            })
        );
    }
}
