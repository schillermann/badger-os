//! Fixed-point integer math, deterministic PRNG, and surface dimensions for `badger-alpine`
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float).

/// Native gameplay surface width in pixels (crisp 16:10 3D arcade viewport).
pub const SURFACE_WIDTH: u32 = 320;
/// Native gameplay surface height in pixels.
pub const SURFACE_HEIGHT: u32 = 200;

/// Fixed-point shift for `Q8` values (`1.0 == 256`).
pub const Q8_SHIFT: i32 = 8;
/// Fixed-point unity (`1.0` in `Q8`).
pub const Q8_ONE: i32 = 1 << Q8_SHIFT;

/// 32-entry quarter-wave-derived integer sine table in `Q8` (`-256..=256`).
const SIN32: [i16; 32] = [
    0, 50, 98, 142, 181, 213, 237, 251, 256, 251, 237, 213, 181, 142, 98, 50, 0, -50, -98, -142,
    -181, -213, -237, -251, -256, -251, -237, -213, -181, -142, -98, -50,
];

/// Integer sine for angle in `0..256` (full circle = 256 units), returning `Q8` (`-256..=256`).
#[must_use]
pub const fn sin_q8(angle: i32) -> i32 {
    let idx = ((angle >> 3) & 31) as usize;
    let next = (idx + 1) & 31;
    let frac = angle & 7;
    let a = SIN32[idx] as i32;
    let b = SIN32[next] as i32;
    a + (((b - a) * frac) >> 3)
}

/// Integer cosine for angle in `0..256` (full circle = 256 units), returning `Q8` (`-256..=256`).
#[must_use]
pub const fn cos_q8(angle: i32) -> i32 {
    sin_q8(angle + 64)
}

/// Deterministic Xorshift32 PRNG (zero-heap, `Copy`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rng {
    state: u32,
}

impl Rng {
    /// Code-free primary constructor (maps `0` to a non-zero fallback seed).
    #[must_use]
    pub const fn new(seed: u32) -> Self {
        Self {
            state: if seed == 0 { 0xA1B2_C3D4 } else { seed },
        }
    }

    /// Advances the PRNG and returns the next pseudo-random `u32`.
    #[must_use]
    pub fn next_u32(&mut self) -> u32 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.state = x;
        x
    }

    /// Returns a deterministic value in `0..bound` (returns `0` if `bound == 0`).
    #[must_use]
    pub fn next_bounded(&mut self, bound: u32) -> u32 {
        if bound == 0 {
            return 0;
        }
        self.next_u32() % bound
    }

    /// Returns a deterministic signed value in `min..=max`.
    #[must_use]
    pub fn next_range_i32(&mut self, min: i32, max: i32) -> i32 {
        if max <= min {
            return min;
        }
        let span = (max - min) as u32 + 1;
        min + self.next_bounded(span) as i32
    }
}
