//! UEFI Graphics Output Protocol (GOP) framebuffer adapter ([`GopFramebuffer`]),
//! flicker-free double-buffered diff presenter ([`DoubleBufferedFramebuffer`], [`PresentReport`]),
//! deterministic test fake ([`FakeGopFramebuffer`]), and composable *Elegant Objects*
//! decorators ([`ClippedGopFramebuffer`], [`BgrSwizzledFramebuffer`],
//! [`CountedGopFramebuffer`]) bridging [`UefiFramebuffer`] onto
//! `badger-compositor`'s hardware-blind [`Framebuffer`] contract.
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

use core::fmt;

use badger_compositor::{Color, Framebuffer, Rect};

use crate::uefi::UefiFramebuffer;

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
    info: UefiFramebuffer,
    required_pixels: usize,
}

impl ValidatedGopGeometry {
    const fn from_parts(info: UefiFramebuffer, required_pixels: usize) -> Self {
        Self {
            info,
            required_pixels,
        }
    }

    const fn validate(info: UefiFramebuffer, provided: usize) -> Result<Self, GopFault> {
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
    pub fn new(info: UefiFramebuffer, pixels: &'a mut [u32]) -> Result<Self, GopFault> {
        let geometry = ValidatedGopGeometry::validate(info, pixels.len())?;
        Ok(Self::from_validated(geometry, pixels))
    }

    /// Underlying UEFI GOP descriptor.
    #[must_use]
    pub const fn info(&self) -> UefiFramebuffer {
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

    fn blit_row(&mut self, x: u32, y: u32, pixels: &[u32]) {
        if y >= self.height() || x >= self.width() || pixels.is_empty() {
            return;
        }
        let count = pixels.len().min((self.width() - x) as usize);
        let stride = self.geometry.info.stride_pixels() as usize;
        let start = (y as usize) * stride + (x as usize);
        self.pixels[start..start + count].copy_from_slice(&pixels[..count]);
    }
}

/// Deterministic zero-heap stack-allocated UEFI GOP [`Framebuffer`] fake with configurable stride.
pub struct FakeGopFramebuffer<const PIXELS: usize> {
    geometry: ValidatedGopGeometry,
    pixels: [u32; PIXELS],
}

impl<const PIXELS: usize> FakeGopFramebuffer<PIXELS> {
    const fn from_validated(geometry: ValidatedGopGeometry, pixels: [u32; PIXELS]) -> Self {
        Self { geometry, pixels }
    }

    /// Creates a zero-initialized [`FakeGopFramebuffer`] validated against `info`.
    pub const fn new(info: UefiFramebuffer) -> Result<Self, GopFault> {
        match ValidatedGopGeometry::validate(info, PIXELS) {
            Ok(geometry) => Ok(Self::from_validated(geometry, [0u32; PIXELS])),
            Err(fault) => Err(fault),
        }
    }

    /// Underlying UEFI GOP descriptor.
    #[must_use]
    pub const fn info(&self) -> UefiFramebuffer {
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

impl<const PIXELS: usize> Framebuffer for FakeGopFramebuffer<PIXELS> {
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

    fn blit_row(&mut self, x: u32, y: u32, pixels: &[u32]) {
        if y >= self.height() || x >= self.width() || pixels.is_empty() {
            return;
        }
        let count = pixels.len().min((self.width() - x) as usize);
        let stride = self.geometry.info.stride_pixels() as usize;
        let start = (y as usize) * stride + (x as usize);
        self.pixels[start..start + count].copy_from_slice(&pixels[..count]);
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

    fn blit_row(&mut self, x: u32, y: u32, pixels: &[u32]) {
        if y >= self.height() || x >= self.width() || pixels.is_empty() {
            return;
        }
        const CHUNK: usize = 256;
        let mut tmp = [0u32; CHUNK];
        let total = pixels.len().min((self.width() - x) as usize);
        let mut offset = 0usize;
        while offset < total {
            let len = (total - offset).min(CHUNK);
            for (dst, &src) in tmp[..len].iter_mut().zip(&pixels[offset..offset + len]) {
                *dst = SwizzledColor::new(Color::from_argb_u32(src))
                    .swapped()
                    .raw();
            }
            self.origin.blit_row(x + offset as u32, y, &tmp[..len]);
            offset += len;
        }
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

    fn blit_row(&mut self, x: u32, y: u32, pixels: &[u32]) {
        if y < self.origin.height() && x < self.origin.width() && !pixels.is_empty() {
            let count = pixels.len().min((self.origin.width() - x) as usize);
            self.origin.blit_row(x, y, &pixels[..count]);
            self.pixels_written = self.pixels_written.saturating_add(count as u64);
        }
    }
}

/// Immutable telemetry summary emitted by [`DoubleBufferedFramebuffer::present`] and
/// [`DoubleBufferedFramebuffer::present_region`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PresentReport {
    dirty: Option<Rect>,
    pixels_flushed: u64,
    spans_flushed: u64,
}

impl PresentReport {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(dirty: Option<Rect>, pixels_flushed: u64, spans_flushed: u64) -> Self {
        Self {
            dirty,
            pixels_flushed,
            spans_flushed,
        }
    }

    /// Empty presentation report when no pixels differed from the live frontbuffer.
    #[must_use]
    pub const fn empty() -> Self {
        Self::new(None, 0, 0)
    }

    /// Minimal bounding rectangle covering all spans flushed to the hardware frontbuffer.
    #[must_use]
    pub const fn dirty(self) -> Option<Rect> {
        self.dirty
    }

    /// Exact number of pixels transferred to the hardware frontbuffer.
    #[must_use]
    pub const fn pixels_flushed(self) -> u64 {
        self.pixels_flushed
    }

    /// Number of contiguous horizontal `blit_row` transfers issued to the hardware frontbuffer.
    #[must_use]
    pub const fn spans_flushed(self) -> u64 {
        self.spans_flushed
    }
}

/// Maximum run of unchanged pixels absorbed inside a single horizontal VRAM burst (`32` bytes),
/// keeping writes cache-line / write-combining friendly while skipping large untouched regions.
const DIFF_SPAN_MERGE_GAP: usize = 8;

/// Typed synchronization phase of [`DoubleBufferedFramebuffer`] (no naked `bool` flag).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SyncState {
    Unsynced,
    Synced,
}

/// Immutable horizontal column interval `[start..end)` returned by [`RowDiffCursor`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ColumnSpan {
    start: usize,
    end: usize,
}

impl ColumnSpan {
    const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    const fn len(self) -> usize {
        self.end - self.start
    }

    const fn rect_at(self, base_x: u32, y: u32) -> Rect {
        Rect::new(base_x + self.start as u32, y, self.len() as u32, 1)
    }
}

/// Pure, side-effect-free scanner yielding coalesced [`ColumnSpan`]s where `back` differs from
/// `prev` along one horizontal row, keeping [`DoubleBufferedFramebuffer::present_region`] flat.
struct RowDiffCursor {
    col: usize,
}

impl RowDiffCursor {
    const fn new() -> Self {
        Self { col: 0 }
    }

    fn next_in(&mut self, back: &[u32], prev: &[u32]) -> Option<ColumnSpan> {
        let len = back.len().min(prev.len());
        while self.col < len && back[self.col] == prev[self.col] {
            self.col += 1;
        }
        if self.col >= len {
            return None;
        }
        let span_start = self.col;
        let mut span_end = self.col + 1;
        self.col += 1;
        while self.col < len {
            if back[self.col] != prev[self.col] {
                span_end = self.col + 1;
                self.col += 1;
            } else if self.col - span_end < DIFF_SPAN_MERGE_GAP {
                self.col += 1;
            } else {
                break;
            }
        }
        Some(ColumnSpan::new(span_start, span_end))
    }
}

/// Flicker-free double-buffered [`Framebuffer`] decorator rendering all compositor passes and
/// software cursor overlays into cached system RAM (`back`) and flushing strictly changed
/// horizontal pixel spans against `presented` into the live hardware scanout `front` (`R8`,
/// `R14`, `R15`).
///
/// Eliminates visible multi-layer redraw flicker (e.g., background gradient overwriting active
/// cards or Intent overlays on every keystroke) and avoids slow MMIO/VRAM reads during alpha
/// blending.
pub struct DoubleBufferedFramebuffer<'a, F> {
    front: F,
    back: &'a mut [u32],
    presented: &'a mut [u32],
    bounds: Rect,
    sync: SyncState,
}

impl<'a, F: Framebuffer> DoubleBufferedFramebuffer<'a, F> {
    const fn from_parts(
        front: F,
        back: &'a mut [u32],
        presented: &'a mut [u32],
        bounds: Rect,
    ) -> Self {
        Self {
            front,
            back,
            presented,
            bounds,
            sync: SyncState::Unsynced,
        }
    }

    /// Validates `front` dimensions against `back` and `presented` capacities (`>= width * height`)
    /// and binds a flicker-free double-buffered surface.
    pub fn new(front: F, back: &'a mut [u32], presented: &'a mut [u32]) -> Result<Self, GopFault> {
        let width = front.width();
        let height = front.height();
        if width == 0 || height == 0 {
            return Err(GopFault::ZeroDimensions);
        }
        let required = (width as usize).saturating_mul(height as usize);
        if back.len() < required {
            return Err(GopFault::BufferTooSmall {
                required,
                provided: back.len(),
            });
        }
        if presented.len() < required {
            return Err(GopFault::BufferTooSmall {
                required,
                provided: presented.len(),
            });
        }
        Ok(Self::from_parts(
            front,
            &mut back[..required],
            &mut presented[..required],
            Rect::new(0, 0, width, height),
        ))
    }

    /// Forces the next presentation to perform a full-screen synchronization into `front`.
    pub fn invalidate(&mut self) {
        self.sync = SyncState::Unsynced;
    }

    /// Computes a stride-independent FNV-1a snapshot hash directly over the live hardware `front`
    /// without exposing raw internal references.
    #[must_use]
    pub fn front_snapshot_hash(&self) -> GopSnapshotHash {
        GopSnapshotHash::of_framebuffer(&self.front)
    }

    /// Consumes this double buffer and returns exclusive ownership of the wrapped hardware `front`.
    #[must_use]
    pub fn into_inner(self) -> F {
        self.front
    }

    /// Presents all modified pixel spans from the offscreen RAM backbuffer to `front`.
    pub fn present(&mut self) -> PresentReport {
        self.present_region(self.bounds)
    }

    /// Presents modified pixel spans clipped to `region` (or performs a full-screen sync on the
    /// initial presentation prior to synchronization).
    pub fn present_region(&mut self, region: Rect) -> PresentReport {
        if self.sync == SyncState::Unsynced {
            return self.present_full_sync();
        }
        let clipped = self.bounds.intersect(region);
        if clipped.is_empty() {
            return PresentReport::empty();
        }

        let width = self.bounds.width() as usize;
        let x0 = clipped.x() as usize;
        let x1 = clipped.right() as usize;
        let mut dirty: Option<Rect> = None;
        let mut pixels_flushed = 0u64;
        let mut spans_flushed = 0u64;

        for y in clipped.y()..clipped.bottom() {
            let row_base = (y as usize) * width;
            let back_row = &self.back[row_base + x0..row_base + x1];
            let prev_row = &mut self.presented[row_base + x0..row_base + x1];
            if back_row == prev_row {
                continue;
            }
            let mut cursor = RowDiffCursor::new();
            while let Some(span) = cursor.next_in(back_row, prev_row) {
                let slice = &back_row[span.start..span.end];
                self.front
                    .blit_row(clipped.x() + span.start as u32, y, slice);
                prev_row[span.start..span.end].copy_from_slice(slice);

                let span_rect = span.rect_at(clipped.x(), y);
                dirty = Some(match dirty {
                    Some(existing) => existing.union(span_rect),
                    None => span_rect,
                });
                pixels_flushed = pixels_flushed.saturating_add(span.len() as u64);
                spans_flushed = spans_flushed.saturating_add(1);
            }
        }

        PresentReport::new(dirty, pixels_flushed, spans_flushed)
    }

    fn present_full_sync(&mut self) -> PresentReport {
        let width = self.bounds.width() as usize;
        let height = self.bounds.height() as usize;
        for y in 0..height {
            let start = y * width;
            let end = start + width;
            let row = &self.back[start..end];
            self.front.blit_row(0, y as u32, row);
            self.presented[start..end].copy_from_slice(row);
        }
        self.sync = SyncState::Synced;
        PresentReport::new(
            Some(self.bounds),
            (width as u64).saturating_mul(height as u64),
            height as u64,
        )
    }

    const fn back_index(&self, x: u32, y: u32) -> Option<usize> {
        if x < self.bounds.width() && y < self.bounds.height() {
            Some((y as usize) * (self.bounds.width() as usize) + (x as usize))
        } else {
            None
        }
    }
}

impl<F: Framebuffer> Framebuffer for DoubleBufferedFramebuffer<'_, F> {
    fn width(&self) -> u32 {
        self.bounds.width()
    }

    fn height(&self) -> u32 {
        self.bounds.height()
    }

    fn put_pixel(&mut self, x: u32, y: u32, color: Color) {
        if let Some(idx) = self.back_index(x, y) {
            self.back[idx] = color.raw();
        }
    }

    fn get_pixel(&self, x: u32, y: u32) -> Color {
        match self.back_index(x, y) {
            Some(idx) => Color::from_argb_u32(self.back[idx]),
            None => Color::TRANSPARENT,
        }
    }

    fn blend_pixel(&mut self, x: u32, y: u32, color: Color) {
        if color.alpha() == 255 {
            self.put_pixel(x, y, color);
        } else if color.alpha() > 0 {
            if let Some(idx) = self.back_index(x, y) {
                let dst = Color::from_argb_u32(self.back[idx]);
                self.back[idx] = color.blend_over(dst).raw();
            }
        }
    }

    fn fill_rect(&mut self, rect: Rect, color: Color) {
        let bounds = self.bounds.intersect(rect);
        if bounds.is_empty() || color.alpha() == 0 {
            return;
        }
        let stride = self.bounds.width() as usize;
        if color.alpha() == 255 {
            let raw = color.raw();
            for py in bounds.y()..bounds.bottom() {
                let start = (py as usize) * stride + (bounds.x() as usize);
                let end = start + (bounds.width() as usize);
                self.back[start..end].fill(raw);
            }
        } else {
            for py in bounds.y()..bounds.bottom() {
                let start = (py as usize) * stride + (bounds.x() as usize);
                let end = start + (bounds.width() as usize);
                for dst in &mut self.back[start..end] {
                    *dst = color.blend_over(Color::from_argb_u32(*dst)).raw();
                }
            }
        }
    }

    fn blit_row(&mut self, x: u32, y: u32, pixels: &[u32]) {
        if y >= self.bounds.height() || x >= self.bounds.width() || pixels.is_empty() {
            return;
        }
        let count = pixels.len().min((self.bounds.width() - x) as usize);
        let start = (y as usize) * (self.bounds.width() as usize) + (x as usize);
        self.back[start..start + count].copy_from_slice(&pixels[..count]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uefi::GopPixelFormat;

    #[test]
    fn gop_framebuffer_respects_stride_padding_and_preserves_sentinel_pixels() {
        // 8x4 visible display with 12-pixel hardware row stride (4 padding pixels/row).
        let info = UefiFramebuffer::new(0xE000_0000, 8, 4, 12);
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
        let info = UefiFramebuffer::with_format(0xE000_0000, 16, 16, 20, GopPixelFormat::Rgbx8888);
        let base = FakeGopFramebuffer::<{ 20 * 16 }>::new(info).unwrap();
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
        let tight_info = UefiFramebuffer::new(0xE000_0000, 10, 6, 10);
        let padded_info = UefiFramebuffer::new(0xE000_0000, 10, 6, 16);
        let mut tight = FakeGopFramebuffer::<60>::new(tight_info).unwrap();
        let mut padded = FakeGopFramebuffer::<96>::new(padded_info).unwrap();

        let blue = Color::rgb(0x20, 0x60, 0xF0);
        tight.fill_rect(Rect::new(2, 1, 6, 4), blue);
        padded.fill_rect(Rect::new(2, 1, 6, 4), blue);

        assert_eq!(tight.snapshot_hash(), padded.snapshot_hash());
    }

    #[test]
    fn gop_framebuffer_rejects_invalid_stride_and_undersized_buffers() {
        let bad_stride = UefiFramebuffer::new(0xE000_0000, 16, 8, 8);
        let mut buf = [0u32; 256];
        assert_eq!(
            GopFramebuffer::new(bad_stride, &mut buf).err(),
            Some(GopFault::InvalidStride {
                width: 16,
                stride: 8
            })
        );

        let small_info = UefiFramebuffer::new(0xE000_0000, 16, 16, 20);
        let mut tiny = [0u32; 64];
        assert_eq!(
            GopFramebuffer::new(small_info, &mut tiny).err(),
            Some(GopFault::BufferTooSmall {
                required: 320,
                provided: 64
            })
        );
    }

    #[test]
    fn gop_blit_row_respects_stride_clipping_and_bgr_swizzle() {
        let info = UefiFramebuffer::with_format(0xE000_0000, 8, 4, 12, GopPixelFormat::Rgbx8888);
        let sentinel = 0xDEAD_BEEFu32;
        let mut raw = [sentinel; 12 * 4];
        let row = [
            Color::rgb(0x10, 0x20, 0x30).raw(),
            Color::rgb(0x40, 0x50, 0x60).raw(),
            Color::rgb(0x70, 0x80, 0x90).raw(),
            Color::rgb(0xA0, 0xB0, 0xC0).raw(),
        ];

        {
            let base = GopFramebuffer::new(info, &mut raw).unwrap();
            let swizzled = BgrSwizzledFramebuffer::new(base);
            let mut clipped = ClippedGopFramebuffer::new(swizzled, Rect::new(2, 1, 2, 2));
            clipped.blit_row(1, 1, &row);
            // Only indices 1..3 of `row` land at x=2,3 on y=1.
            assert_eq!(clipped.get_pixel(2, 1), Color::rgb(0x40, 0x50, 0x60));
            assert_eq!(clipped.get_pixel(3, 1), Color::rgb(0x70, 0x80, 0x90));
        }
        // Raw hardware memory stores R<->B swapped pixels only at x=2,3 and leaves stride padding intact.
        assert_eq!(raw[12 + 1], sentinel);
        assert_eq!(raw[12 + 2], Color::rgb(0x60, 0x50, 0x40).raw());
        assert_eq!(raw[12 + 3], Color::rgb(0x90, 0x80, 0x70).raw());
        assert_eq!(raw[12 + 4], sentinel);
        assert_eq!(raw[12 + 9], sentinel);
    }

    /// Test-only write-counting [`Framebuffer`] decorator reporting hardware writes through an
    /// injected `Cell<u64>` so [`DoubleBufferedFramebuffer`] never needs an `inner()` getter.
    struct SpyFramebuffer<'a, F> {
        origin: F,
        writes: &'a core::cell::Cell<u64>,
    }

    impl<'a, F> SpyFramebuffer<'a, F> {
        const fn new(origin: F, writes: &'a core::cell::Cell<u64>) -> Self {
            Self { origin, writes }
        }

        fn into_origin(self) -> F {
            self.origin
        }
    }

    impl<F: Framebuffer> Framebuffer for SpyFramebuffer<'_, F> {
        fn width(&self) -> u32 {
            self.origin.width()
        }

        fn height(&self) -> u32 {
            self.origin.height()
        }

        fn put_pixel(&mut self, x: u32, y: u32, color: Color) {
            self.origin.put_pixel(x, y, color);
            self.writes.set(self.writes.get().saturating_add(1));
        }

        fn get_pixel(&self, x: u32, y: u32) -> Color {
            self.origin.get_pixel(x, y)
        }

        fn fill_rect(&mut self, rect: Rect, color: Color) {
            let bounds = Rect::new(0, 0, self.width(), self.height()).intersect(rect);
            self.origin.fill_rect(bounds, color);
            let area = u64::from(bounds.width()).saturating_mul(u64::from(bounds.height()));
            self.writes.set(self.writes.get().saturating_add(area));
        }

        fn blit_row(&mut self, x: u32, y: u32, pixels: &[u32]) {
            if y < self.height() && x < self.width() && !pixels.is_empty() {
                let count = pixels.len().min((self.width() - x) as usize);
                self.origin.blit_row(x, y, &pixels[..count]);
                self.writes
                    .set(self.writes.get().saturating_add(count as u64));
            }
        }
    }

    #[test]
    fn double_buffered_framebuffer_isolates_intermediate_passes_and_flushes_only_changed_spans() {
        let info = UefiFramebuffer::new(0xE000_0000, 32, 16, 40);
        let front_writes = core::cell::Cell::new(0u64);
        let front = SpyFramebuffer::new(
            FakeGopFramebuffer::<{ 40 * 16 }>::new(info).unwrap(),
            &front_writes,
        );
        let mut back = [0u32; 32 * 16];
        let mut presented = [0u32; 32 * 16];
        let mut db = DoubleBufferedFramebuffer::new(front, &mut back, &mut presented).unwrap();

        let bg = Color::rgb(0xEE, 0xF2, 0xF8);
        let card = Color::rgb(0xFF, 0xFF, 0xFF);
        let overlay = Color::rgb(0x1E, 0x64, 0xD8);
        let text_a = Color::rgb(0x10, 0x18, 0x24);

        // Multi-pass frame 1: gradient/bg -> card -> overlay. Hardware frontbuffer stays untouched before present().
        db.fill_rect(Rect::new(0, 0, 32, 16), bg);
        db.fill_rect(Rect::new(2, 2, 28, 12), card);
        db.fill_rect(Rect::new(8, 3, 12, 6), overlay);
        assert_eq!(front_writes.get(), 0);

        let first = db.present();
        assert_eq!(first.dirty(), Some(Rect::new(0, 0, 32, 16)));
        assert_eq!(first.pixels_flushed(), 32 * 16);
        assert_eq!(front_writes.get(), 32 * 16);

        // Redrawing identical multi-pass frame must flush ZERO pixels to hardware VRAM.
        db.fill_rect(Rect::new(0, 0, 32, 16), bg);
        db.fill_rect(Rect::new(2, 2, 28, 12), card);
        db.fill_rect(Rect::new(8, 3, 12, 6), overlay);
        let same = db.present();
        assert_eq!(same, PresentReport::empty());
        assert_eq!(front_writes.get(), 32 * 16);

        // Typing a character inside the overlay redraws all layers in RAM, but hardware VRAM
        // only receives the tiny changed glyph span (never the erased background or card).
        db.fill_rect(Rect::new(0, 0, 32, 16), bg);
        db.fill_rect(Rect::new(2, 2, 28, 12), card);
        db.fill_rect(Rect::new(8, 3, 12, 6), overlay);
        db.fill_rect(Rect::new(10, 4, 3, 2), text_a);
        let typed = db.present();
        assert_eq!(typed.dirty(), Some(Rect::new(10, 4, 3, 2)));
        assert_eq!(typed.pixels_flushed(), 6);
        assert_eq!(typed.spans_flushed(), 2);
        assert_eq!(front_writes.get(), 32 * 16 + 6);

        let raw_front = db.into_inner().into_origin();
        assert_eq!(raw_front.get_pixel(10, 4), text_a);
        assert_eq!(raw_front.get_pixel(9, 4), overlay);
        assert_eq!(raw_front.get_pixel(0, 0), bg);
    }

    #[test]
    fn double_buffered_present_region_limits_scan_to_cursor_rect_and_handles_swizzle() {
        let info = UefiFramebuffer::with_format(0xE000_0000, 24, 12, 24, GopPixelFormat::Rgbx8888);
        let front =
            BgrSwizzledFramebuffer::new(FakeGopFramebuffer::<{ 24 * 12 }>::new(info).unwrap());
        let mut back = [0u32; 24 * 12];
        let mut presented = [0u32; 24 * 12];
        let mut db = DoubleBufferedFramebuffer::new(front, &mut back, &mut presented).unwrap();

        let coral = Color::rgb(0xE0, 0x40, 0x10);
        let cursor = Color::rgb(0xFF, 0xFF, 0xFF);
        db.fill_rect(Rect::new(0, 0, 24, 12), coral);
        let _ = db.present();

        // Paint cursor at (4, 4, 2x2) and flush only that region.
        db.fill_rect(Rect::new(4, 4, 2, 2), cursor);
        let report = db.present_region(Rect::new(4, 4, 2, 2));
        assert_eq!(report.dirty(), Some(Rect::new(4, 4, 2, 2)));
        assert_eq!(report.pixels_flushed(), 4);

        let swizzled_front = db.into_inner();
        assert_eq!(swizzled_front.get_pixel(4, 4), cursor);
        assert_eq!(swizzled_front.get_pixel(0, 0), coral);
        // Underlying raw Rgbx8888 memory received R<->B swapped coral (`0xFF10_40E0`).
        assert_eq!(swizzled_front.inner().get_pixel(0, 0).raw(), 0xFF10_40E0);
    }

    #[test]
    fn double_buffered_rejects_undersized_shadow_buffers() {
        let info = UefiFramebuffer::new(0xE000_0000, 8, 8, 8);
        let front = FakeGopFramebuffer::<64>::new(info).unwrap();
        let mut short_back = [0u32; 32];
        let mut ok_front = [0u32; 64];
        assert_eq!(
            DoubleBufferedFramebuffer::new(front, &mut short_back, &mut ok_front).err(),
            Some(GopFault::BufferTooSmall {
                required: 64,
                provided: 32
            })
        );
    }
}
