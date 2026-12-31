//! Fixed-point integer trigonometry, screen wrap-around math, and deterministic PRNG
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float).

/// Logical playfield surface width in pixels.
pub const SURFACE_WIDTH: u32 = 320;
/// Logical playfield surface height in pixels.
pub const SURFACE_HEIGHT: u32 = 240;

/// Fractional bits in fixed-point world coordinates (`1 << 8 = 256` subpixels per pixel).
pub const FP_SHIFT: u32 = 8;
/// One pixel in fixed-point units (`256`).
pub const FP_ONE: i32 = 1 << FP_SHIFT;

/// World width in fixed-point units (`320 * 256`).
pub const WORLD_W_FP: i32 = (SURFACE_WIDTH as i32) << FP_SHIFT;
/// World height in fixed-point units (`240 * 256`).
pub const WORLD_H_FP: i32 = (SURFACE_HEIGHT as i32) << FP_SHIFT;

/// Number of discrete headings around the full circle (`360 / 32 = 11.25 deg` per step).
pub const ANGLE_STEPS: u8 = 32;

/// 32-entry sine lookup table scaled by `256` (`round(256 * sin(2 * pi * k / 32))`).
const SIN_TABLE: [i16; 32] = [
    0, 50, 98, 142, 181, 213, 237, 251, 256, 251, 237, 213, 181, 142, 98, 50, 0, -50, -98, -142,
    -181, -213, -237, -251, -256, -251, -237, -213, -181, -142, -98, -50,
];

/// Returns `round(256 * sin(angle))` for discrete heading `angle & 31`.
#[must_use]
#[inline]
pub const fn sin_fp(angle: u8) -> i32 {
    SIN_TABLE[(angle & 31) as usize] as i32
}

/// Returns `round(256 * cos(angle))` for discrete heading `angle & 31`.
#[must_use]
#[inline]
pub const fn cos_fp(angle: u8) -> i32 {
    SIN_TABLE[((angle.wrapping_add(8)) & 31) as usize] as i32
}

/// Unit forward direction vector `(dx, dy)` in `Q8` fixed-point for `angle`.
///
/// Heading `0` points straight up `(0, -256)`; increasing angles rotate clockwise.
#[must_use]
#[inline]
pub const fn heading_vec(angle: u8) -> (i32, i32) {
    (sin_fp(angle), -cos_fp(angle))
}

/// Wraps a fixed-point X coordinate into `[0, WORLD_W_FP)`.
#[must_use]
#[inline]
pub const fn wrap_x(x: i32) -> i32 {
    let mut v = x % WORLD_W_FP;
    if v < 0 {
        v += WORLD_W_FP;
    }
    v
}

/// Wraps a fixed-point Y coordinate into `[0, WORLD_H_FP)`.
#[must_use]
#[inline]
pub const fn wrap_y(y: i32) -> i32 {
    let mut v = y % WORLD_H_FP;
    if v < 0 {
        v += WORLD_H_FP;
    }
    v
}

/// Converts a fixed-point coordinate to whole pixels (rounded to nearest).
#[must_use]
#[inline]
pub const fn fp_to_px(v: i32) -> i32 {
    (v + (FP_ONE / 2)) >> FP_SHIFT
}

/// Shortest signed toroidal delta along an axis of length `span` (in pixels).
#[must_use]
#[inline]
pub const fn torus_delta_px(a: i32, b: i32, span: i32) -> i32 {
    let mut d = a - b;
    let half = span / 2;
    if d > half {
        d -= span;
    } else if d < -half {
        d += span;
    }
    d
}

/// Squared toroidal pixel distance between two fixed-point world positions.
#[must_use]
#[inline]
pub const fn torus_dist_sq_px(x1: i32, y1: i32, x2: i32, y2: i32) -> i32 {
    let dx = torus_delta_px(fp_to_px(x1), fp_to_px(x2), SURFACE_WIDTH as i32);
    let dy = torus_delta_px(fp_to_px(y1), fp_to_px(y2), SURFACE_HEIGHT as i32);
    dx * dx + dy * dy
}

/// Clamps velocity vector `(vx, vy)` so its squared speed does not exceed `max_speed^2`.
#[must_use]
#[inline]
pub const fn clamp_speed(vx: i32, vy: i32, max_speed: i32) -> (i32, i32) {
    let sq = vx.saturating_mul(vx).saturating_add(vy.saturating_mul(vy));
    let max_sq = max_speed.saturating_mul(max_speed);
    if sq <= max_sq {
        return (vx, vy);
    }
    // Scale both components down proportionally using integer square-root approximation.
    let speed = isqrt_u32(sq as u32) as i32;
    if speed == 0 {
        (0, 0)
    } else {
        ((vx * max_speed) / speed, (vy * max_speed) / speed)
    }
}

/// Integer square root of a `u32` (exact floor).
#[must_use]
pub const fn isqrt_u32(n: u32) -> u32 {
    if n < 2 {
        return n;
    }
    let mut x = n;
    let mut y = x.div_ceil(2);
    while y < x {
        x = y;
        y = (x + n / x) / 2;
    }
    x
}

/// Compact deterministic xorshift32 PRNG for asteroids, sparks, hyperspace, and UFO spawns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rng {
    state: u32,
}

impl Rng {
    /// Creates a new deterministic PRNG from `seed` (zero seeds are remapped to a non-zero constant).
    #[must_use]
    pub const fn new(seed: u32) -> Self {
        Self {
            state: if seed == 0 { 0xA570_BAD6 } else { seed },
        }
    }

    /// Generates the next pseudo-random `u32`.
    pub fn next_u32(&mut self) -> u32 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.state = x;
        x
    }

    /// Generates a pseudo-random integer in `0..bound` (returns `0` if `bound == 0`).
    pub fn next_range(&mut self, bound: u32) -> u32 {
        if bound == 0 {
            0
        } else {
            self.next_u32() % bound
        }
    }

    /// Generates a signed integer in `-half..=half`.
    pub fn next_signed(&mut self, half: i32) -> i32 {
        if half <= 0 {
            return 0;
        }
        let span = (half as u32) * 2 + 1;
        self.next_range(span) as i32 - half
    }
}
