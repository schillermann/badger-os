//! Pure `#![no_std]`, zero-heap, fixed-point Signed Distance Field (SDF) geometry and analytical
//! anti-aliasing in Elegant Objects style.
//!
//! Shapes live in normalized integer coordinates (`[-SHAPE_UNIT, +SHAPE_UNIT]`) and compose via
//! immutable decorators ([`Union`], [`Intersection`], [`Difference`], [`Stroke`], [`Rotated45`]).
//! [`AntiAliased`] adapts any [`Shape`] into a resolution-independent [`Drawable`] with smooth
//! alpha-blended edges and true transparency (no background-color cutout hacks).

use crate::surface::{Color, Drawable, Framebuffer, Rect};

/// Normalized half-extent of the canonical shape coordinate space (`[-1024, +1024]`).
pub const SHAPE_UNIT: i32 = 1024;

/// Fixed-point approximation of `SHAPE_UNIT / sqrt(2)` (`1024 / 1.41421356 ≈ 724`).
const INV_SQRT2_UNIT: i64 = 724;

/// Immutable exact integer square root (`floor(sqrt(value))`) in pure `const` integer arithmetic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct IntSqrt {
    radicand: u64,
}

impl IntSqrt {
    const fn new(radicand: u64) -> Self {
        Self { radicand }
    }

    const fn value(self) -> u32 {
        if self.radicand == 0 {
            return 0;
        }
        let mut x = 1u64 << ((64 - self.radicand.leading_zeros()).div_ceil(2));
        loop {
            let next = (x + self.radicand / x) >> 1;
            if next >= x {
                return x as u32;
            }
            x = next;
        }
    }
}

/// Immutable 2D integer vector length (`floor(sqrt(dx^2 + dy^2))`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct VectorLength {
    dx: i64,
    dy: i64,
}

impl VectorLength {
    const fn new(dx: i64, dy: i64) -> Self {
        Self { dx, dy }
    }

    const fn value(self) -> i32 {
        IntSqrt::new((self.dx * self.dx + self.dy * self.dy) as u64).value() as i32
    }
}

/// Polymorphic contract for a resolution-independent 2D signed distance field.
///
/// Distances are expressed in normalized fixed-point units ([`SHAPE_UNIT`] = `1024`):
/// negative inside the shape, zero on the boundary, positive outside.
pub trait Shape {
    /// Evaluates the signed distance from `(x, y)` to the shape boundary.
    fn signed_distance(&self, x: i32, y: i32) -> i32;
}

/// Immutable filled circle in normalized shape coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Disc {
    cx: i32,
    cy: i32,
    radius: i32,
}

impl Disc {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(cx: i32, cy: i32, radius: i32) -> Self {
        Self { cx, cy, radius }
    }
}

impl Shape for Disc {
    #[inline]
    fn signed_distance(&self, x: i32, y: i32) -> i32 {
        VectorLength::new(
            i64::from(x.saturating_sub(self.cx)),
            i64::from(y.saturating_sub(self.cy)),
        )
        .value()
        .saturating_sub(self.radius)
    }
}

/// Immutable circular ring centered at `(cx, cy)` with centerline `radius` and stroke `half_width`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ring {
    cx: i32,
    cy: i32,
    radius: i32,
    half_width: i32,
}

impl Ring {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(cx: i32, cy: i32, radius: i32, half_width: i32) -> Self {
        Self {
            cx,
            cy,
            radius,
            half_width,
        }
    }
}

impl Shape for Ring {
    #[inline]
    fn signed_distance(&self, x: i32, y: i32) -> i32 {
        let radial = VectorLength::new(
            i64::from(x.saturating_sub(self.cx)),
            i64::from(y.saturating_sub(self.cy)),
        )
        .value()
        .saturating_sub(self.radius);
        radial.saturating_abs().saturating_sub(self.half_width)
    }
}

/// Immutable rounded line segment (capsule) from `(ax, ay)` to `(bx, by)` with stroke `half_width`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capsule {
    ax: i32,
    ay: i32,
    bx: i32,
    by: i32,
    half_width: i32,
}

impl Capsule {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(ax: i32, ay: i32, bx: i32, by: i32, half_width: i32) -> Self {
        Self {
            ax,
            ay,
            bx,
            by,
            half_width,
        }
    }
}

impl Shape for Capsule {
    #[inline]
    fn signed_distance(&self, x: i32, y: i32) -> i32 {
        let pax = (x - self.ax) as i64;
        let pay = (y - self.ay) as i64;
        let bax = (self.bx - self.ax) as i64;
        let bay = (self.by - self.ay) as i64;
        let denom = bax * bax + bay * bay;
        let (dx, dy) = if denom == 0 {
            (pax, pay)
        } else {
            let dot = pax * bax + pay * bay;
            let h_fp = ((dot << 10) / denom).clamp(0, 1024);
            (pax - ((bax * h_fp) >> 10), pay - ((bay * h_fp) >> 10))
        };
        let dist = VectorLength::new(dx, dy).value();
        dist.saturating_sub(self.half_width)
    }
}

/// Immutable axis-aligned rounded rectangle centered at `(cx, cy)` with half-extents and corner
/// `radius`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoundedRectShape {
    cx: i32,
    cy: i32,
    half_w: i32,
    half_h: i32,
    radius: i32,
}

impl RoundedRectShape {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(cx: i32, cy: i32, half_w: i32, half_h: i32, radius: i32) -> Self {
        Self {
            cx,
            cy,
            half_w,
            half_h,
            radius,
        }
    }
}

impl Shape for RoundedRectShape {
    #[inline]
    fn signed_distance(&self, x: i32, y: i32) -> i32 {
        let min_half = if self.half_w < self.half_h {
            self.half_w
        } else {
            self.half_h
        };
        let r = self.radius.clamp(0, min_half.max(0));
        let qx = x
            .saturating_sub(self.cx)
            .saturating_abs()
            .saturating_sub(self.half_w.saturating_sub(r));
        let qy = y
            .saturating_sub(self.cy)
            .saturating_abs()
            .saturating_sub(self.half_h.saturating_sub(r));
        let outside = VectorLength::new(i64::from(qx.max(0)), i64::from(qy.max(0))).value();
        let inside = qx.max(qy).min(0);
        outside.saturating_add(inside).saturating_sub(r)
    }
}

/// Immutable upward 90-degree cone with apex `(cx, cy)` (opening toward negative `y`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpwardFan {
    cx: i32,
    cy: i32,
}

impl UpwardFan {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(cx: i32, cy: i32) -> Self {
        Self { cx, cy }
    }
}

impl Shape for UpwardFan {
    #[inline]
    fn signed_distance(&self, x: i32, y: i32) -> i32 {
        let dx = x.saturating_sub(self.cx).saturating_abs() as i64;
        let dy = y.saturating_sub(self.cy) as i64;
        if dx - dy < 0 {
            return VectorLength::new(dx, dy).value();
        }
        (((dx + dy) * INV_SQRT2_UNIT) >> 10) as i32
    }
}

/// [`Shape`] decorator representing the set union (`A ∪ B`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Union<A, B> {
    first: A,
    second: B,
}

impl<A, B> Union<A, B> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(first: A, second: B) -> Self {
        Self { first, second }
    }
}

impl<A: Shape, B: Shape> Shape for Union<A, B> {
    #[inline]
    fn signed_distance(&self, x: i32, y: i32) -> i32 {
        self.first
            .signed_distance(x, y)
            .min(self.second.signed_distance(x, y))
    }
}

/// [`Shape`] decorator representing the set intersection (`A ∩ B`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Intersection<A, B> {
    first: A,
    second: B,
}

impl<A, B> Intersection<A, B> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(first: A, second: B) -> Self {
        Self { first, second }
    }
}

impl<A: Shape, B: Shape> Shape for Intersection<A, B> {
    #[inline]
    fn signed_distance(&self, x: i32, y: i32) -> i32 {
        self.first
            .signed_distance(x, y)
            .max(self.second.signed_distance(x, y))
    }
}

/// [`Shape`] decorator subtracting `cutout` from `base` (`base \ cutout`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Difference<A, B> {
    base: A,
    cutout: B,
}

impl<A, B> Difference<A, B> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(base: A, cutout: B) -> Self {
        Self { base, cutout }
    }
}

impl<A: Shape, B: Shape> Shape for Difference<A, B> {
    #[inline]
    fn signed_distance(&self, x: i32, y: i32) -> i32 {
        self.base
            .signed_distance(x, y)
            .max(self.cutout.signed_distance(x, y).saturating_neg())
    }
}

/// [`Shape`] decorator turning the boundary of `inner` into an outline of `2 * half_width`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stroke<S> {
    inner: S,
    half_width: i32,
}

impl<S> Stroke<S> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: S, half_width: i32) -> Self {
        Self { inner, half_width }
    }
}

impl<S: Shape> Shape for Stroke<S> {
    #[inline]
    fn signed_distance(&self, x: i32, y: i32) -> i32 {
        self.inner
            .signed_distance(x, y)
            .saturating_abs()
            .saturating_sub(self.half_width)
    }
}

/// [`Shape`] decorator rotating `inner` by 45 degrees around the origin `(0, 0)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rotated45<S> {
    inner: S,
}

impl<S> Rotated45<S> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: S) -> Self {
        Self { inner }
    }
}

impl<S: Shape> Shape for Rotated45<S> {
    #[inline]
    fn signed_distance(&self, x: i32, y: i32) -> i32 {
        let rx = (((x as i64 + y as i64) * INV_SQRT2_UNIT) >> 10) as i32;
        let ry = (((y as i64 - x as i64) * INV_SQRT2_UNIT) >> 10) as i32;
        self.inner.signed_distance(rx, ry)
    }
}

/// [`Drawable`] decorator rasterizing any [`Shape`] into `bounds` with analytical anti-aliasing.
///
/// Maps the canonical `[-SHAPE_UNIT, +SHAPE_UNIT]` square uniformly onto
/// `min(bounds.width(), bounds.height())` centered inside `bounds` so aspect ratios are preserved
/// at every display resolution.
#[derive(Clone, Copy, Debug)]
pub struct AntiAliased<S> {
    shape: S,
    bounds: Rect,
    color: Color,
}

impl<S> AntiAliased<S> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(shape: S, bounds: Rect, color: Color) -> Self {
        Self {
            shape,
            bounds,
            color,
        }
    }
}

impl<S: Shape> Drawable for AntiAliased<S> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        if self.bounds.is_empty() || self.color.alpha() == 0 {
            return;
        }
        let clip = Rect::new(0, 0, fb.width(), fb.height()).intersect(self.bounds);
        if clip.is_empty() {
            return;
        }
        let side = self.bounds.width().min(self.bounds.height()).max(1) as i64;
        let half_px = ((SHAPE_UNIT as i64) / side).max(1) as i32;
        let span = (half_px as i64) * 2;
        let cx_doubled = (self.bounds.x() as i64) * 2 + (self.bounds.width() as i64);
        let cy_doubled = (self.bounds.y() as i64) * 2 + (self.bounds.height() as i64);
        let base_a = u32::from(self.color.alpha());
        let r = self.color.red();
        let g = self.color.green();
        let b = self.color.blue();

        for py in clip.y()..clip.bottom() {
            let ny = (((py as i64 * 2 + 1) - cy_doubled) * (SHAPE_UNIT as i64) / side) as i32;
            for px in clip.x()..clip.right() {
                let nx = (((px as i64 * 2 + 1) - cx_doubled) * (SHAPE_UNIT as i64) / side) as i32;
                let dist = self.shape.signed_distance(nx, ny);
                if dist >= half_px {
                    continue;
                }
                let coverage = if dist <= -half_px {
                    255u32
                } else {
                    ((((half_px - dist) as i64) * 255 + (span / 2)) / span).clamp(0, 255) as u32
                };
                if coverage == 0 {
                    continue;
                }
                let alpha = ((base_a * coverage + 127) / 255) as u8;
                if alpha > 0 {
                    fb.blend_pixel(px, py, Color::argb(alpha, r, g, b));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::surface::SliceFramebuffer;

    #[test]
    fn isqrt_matches_exact_boundaries() {
        assert_eq!(IntSqrt::new(0).value(), 0);
        assert_eq!(IntSqrt::new(1).value(), 1);
        assert_eq!(IntSqrt::new(3).value(), 1);
        assert_eq!(IntSqrt::new(4).value(), 2);
        assert_eq!(IntSqrt::new(1024 * 1024).value(), 1024);
        assert_eq!(IntSqrt::new(1024 * 1024 - 1).value(), 1023);
    }

    #[test]
    fn anti_aliased_disc_blends_smooth_edges_and_preserves_solid_interior() {
        let bg = Color::rgb(0xFF, 0xFF, 0xFF);
        let ink = Color::rgb(0x00, 0x00, 0x00);
        let mut buf = [bg.raw(); 32 * 32];
        let mut fb = SliceFramebuffer::new(&mut buf, 32, 32).unwrap();

        AntiAliased::new(Disc::new(0, 0, 768), Rect::new(0, 0, 32, 32), ink).draw(&mut fb);

        assert_eq!(fb.get_pixel(16, 16), ink, "center must be solid ink");
        assert_eq!(fb.get_pixel(0, 0), bg, "corner must stay untouched");
        let has_aa_gray = buf.iter().any(|&raw| {
            let c = Color::from_argb_u32(raw);
            c != bg && c != ink
        });
        assert!(
            has_aa_gray,
            "curved edge must emit smooth anti-aliased intermediate pixels"
        );
    }

    #[test]
    fn difference_cutout_leaves_underlying_background_genuinely_transparent() {
        let bg_a = Color::rgb(0x20, 0x60, 0xA0);
        let bg_b = Color::rgb(0xE0, 0x90, 0x30);
        let ink = Color::rgb(0x10, 0x10, 0x10);
        let mut buf = [0u32; 32 * 32];
        for y in 0..32 {
            for x in 0..32 {
                buf[y * 32 + x] = if x < 16 { bg_a.raw() } else { bg_b.raw() };
            }
        }
        let mut fb = SliceFramebuffer::new(&mut buf, 32, 32).unwrap();

        let hollow = Difference::new(Disc::new(0, 0, 820), Disc::new(0, 0, 400));
        AntiAliased::new(hollow, Rect::new(0, 0, 32, 32), ink).draw(&mut fb);

        assert_eq!(
            fb.get_pixel(15, 16),
            bg_a,
            "left half of cutout must preserve underlying gradient pixel"
        );
        assert_eq!(
            fb.get_pixel(16, 16),
            bg_b,
            "right half of cutout must preserve underlying gradient pixel"
        );
        assert_eq!(fb.get_pixel(16, 6), ink, "ring wall must paint solid ink");
    }

    #[test]
    fn shape_scales_proportionally_across_resolutions() {
        let bg = Color::rgb(0xF0, 0xF0, 0xF0);
        let ink = Color::rgb(0x10, 0x40, 0xC0);
        let ring = Ring::new(0, 0, 720, 140);

        let mut small = [bg.raw(); 16 * 16];
        {
            let mut fb = SliceFramebuffer::new(&mut small, 16, 16).unwrap();
            AntiAliased::new(ring, Rect::new(0, 0, 16, 16), ink).draw(&mut fb);
        }
        let mut large = [bg.raw(); 64 * 64];
        {
            let mut fb = SliceFramebuffer::new(&mut large, 64, 64).unwrap();
            AntiAliased::new(ring, Rect::new(0, 0, 64, 64), ink).draw(&mut fb);
        }

        let small_lit = small.iter().filter(|&&p| p != bg.raw()).count();
        let large_lit = large.iter().filter(|&&p| p != bg.raw()).count();
        assert!(small_lit > 20, "16x16 icon must be clearly visible");
        assert!(
            large_lit > small_lit * 10,
            "64x64 icon must scale smoothly with target resolution"
        );
    }
}
