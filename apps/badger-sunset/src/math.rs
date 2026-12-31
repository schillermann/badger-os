//! Integer fixed-point math, surface dimensions, and deterministic PRNG for `badger-sunset`
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float).

/// Internal virtual surface width in pixels (16:10 widescreen retro arcade).
pub const SURFACE_WIDTH: u32 = 320;
/// Internal virtual surface height in pixels.
pub const SURFACE_HEIGHT: u32 = 200;
/// Fixed-point Q8 unit (`1.0 == 256`).
pub const Q8_ONE: i32 = 256;

/// Quarter-wave sine table (`0..=64` maps to `0..=90°`, Q8 range `0..=256`).
const SIN_QUARTER: [i16; 65] = [
    0, 6, 13, 19, 25, 31, 38, 44, 50, 56, 62, 68, 74, 80, 86, 92, 98, 104, 109, 115, 121, 126, 132,
    137, 142, 147, 152, 157, 162, 167, 172, 177, 181, 185, 190, 194, 198, 202, 206, 209, 213, 216,
    220, 223, 226, 229, 231, 234, 237, 239, 241, 243, 245, 247, 248, 250, 251, 252, 253, 254, 255,
    255, 256, 256, 256,
];

/// Returns `sin(angle) * 256` where `angle` wraps every `256` units (`256 == 360°`).
#[must_use]
pub const fn sin_q8(angle: u8) -> i32 {
    let idx = angle as usize;
    if idx <= 64 {
        SIN_QUARTER[idx] as i32
    } else if idx <= 128 {
        SIN_QUARTER[128 - idx] as i32
    } else if idx <= 192 {
        -(SIN_QUARTER[idx - 128] as i32)
    } else {
        -(SIN_QUARTER[256 - idx] as i32)
    }
}

/// Returns `cos(angle) * 256` where `angle` wraps every `256` units (`256 == 360°`).
#[must_use]
pub const fn cos_q8(angle: u8) -> i32 {
    sin_q8(angle.wrapping_add(64))
}

/// Deterministic zero-heap xorshift32 PRNG for traffic & roadside prop spawning.
#[derive(Clone, Copy, Debug)]
pub struct Rng32 {
    state: u32,
}

impl Rng32 {
    /// Code-free primary constructor (ensures non-zero seed).
    #[must_use]
    pub const fn new(seed: u32) -> Self {
        Self {
            state: if seed == 0 { 0x5EED_5007 } else { seed },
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
    pub fn range(&mut self, bound: u32) -> u32 {
        if bound == 0 {
            return 0;
        }
        self.next_u32() % bound
    }
}
