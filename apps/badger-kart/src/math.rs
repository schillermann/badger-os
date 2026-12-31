//! Pure integer fixed-point trigonometry, square root, and deterministic PRNG for Mode-7
//! projection and kart physics (`#![no_std]`, zero-float, zero-heap).

/// Fixed-point shift for world coordinates (`1 << 8 = 256` sub-units per texel).
pub const POS_SHIFT: i32 = 8;
/// One texel in world fixed-point units (`256`).
pub const POS_ONE: i32 = 1 << POS_SHIFT;

/// Fixed-point shift for trigonometric values (`1 << 10 = 1024`).
pub const TRIG_SHIFT: i32 = 10;
/// `1.0` in `Q10` fixed-point trigonometric units (`1024`).
pub const TRIG_ONE: i32 = 1 << TRIG_SHIFT;

/// Quarter-wave sine table for angles `0..=64` (where `64` = 90 degrees, `256` = 360 degrees),
/// scaled by `TRIG_ONE` (`1024`).
const QUARTER_SIN_Q10: [i16; 65] = [
    0, 25, 50, 75, 100, 125, 150, 175, 200, 224, 249, 273, 297, 321, 345, 369, 392, 415, 438, 460,
    483, 505, 526, 548, 569, 590, 610, 630, 650, 669, 688, 706, 724, 742, 759, 776, 792, 807, 823,
    837, 851, 865, 878, 891, 903, 915, 926, 936, 946, 955, 964, 972, 980, 987, 993, 999, 1004,
    1009, 1013, 1017, 1019, 1022, 1023, 1024, 1024,
];

/// Returns `sin(angle * 2*pi / 256) * 1024` in `-1024..=1024`.
#[must_use]
pub const fn sin_q10(angle: u8) -> i32 {
    let q = angle >> 6;
    let idx = (angle & 63) as usize;
    match q {
        0 => QUARTER_SIN_Q10[idx] as i32,
        1 => QUARTER_SIN_Q10[64 - idx] as i32,
        2 => -(QUARTER_SIN_Q10[idx] as i32),
        _ => -(QUARTER_SIN_Q10[64 - idx] as i32),
    }
}

/// Returns `cos(angle * 2*pi / 256) * 1024` in `-1024..=1024`.
#[must_use]
pub const fn cos_q10(angle: u8) -> i32 {
    sin_q10(angle.wrapping_add(64))
}

/// Returns `sin` for a 16-bit angle (`angle_q8 >> 8` = `0..256`) with linear interpolation.
#[must_use]
pub const fn sin_q10_fine(angle_q8: u16) -> i32 {
    let base = (angle_q8 >> 8) as u8;
    let frac = (angle_q8 & 0xFF) as i32;
    let a = sin_q10(base);
    let b = sin_q10(base.wrapping_add(1));
    a + (((b - a) * frac) >> 8)
}

/// Returns `cos` for a 16-bit angle (`angle_q8 >> 8` = `0..256`) with linear interpolation.
#[must_use]
pub const fn cos_q10_fine(angle_q8: u16) -> i32 {
    sin_q10_fine(angle_q8.wrapping_add(64 << 8))
}

/// Signed shortest angular difference `target - current` in `-128..=127`.
#[must_use]
pub const fn angle_diff_i8(target: u8, current: u8) -> i32 {
    target.wrapping_sub(current) as i8 as i32
}

/// Integer square root of `n`.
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

/// Approximates `atan2(dy, dx)` into an 8-bit angle (`0..256`, where `0` = `+X`, `64` = `+Y`).
#[must_use]
pub fn atan2_u8(dy: i32, dx: i32) -> u8 {
    if dx == 0 && dy == 0 {
        return 0;
    }
    let ax = dx.unsigned_abs();
    let ay = dy.unsigned_abs();
    let octant_angle: u8 = if ax >= ay {
        // 0..=32 (0..=45 deg)
        let ratio = ((u64::from(ay) * 32) / u64::from(ax.max(1))) as u8;
        // Slight polynomial correction for tangent linearity.
        let corr = (u16::from(ratio) * u16::from(32u8.saturating_sub(ratio))) / 128;
        ratio.saturating_add(corr as u8).min(32)
    } else {
        let ratio = ((u64::from(ax) * 32) / u64::from(ay.max(1))) as u8;
        let corr = (u16::from(ratio) * u16::from(32u8.saturating_sub(ratio))) / 128;
        64u8.saturating_sub(ratio.saturating_add(corr as u8).min(32))
    };

    match (dx >= 0, dy >= 0) {
        (true, true) => octant_angle,
        (false, true) => 128u8.wrapping_sub(octant_angle),
        (false, false) => 128u8.wrapping_add(octant_angle),
        (true, false) => 256u16.wrapping_sub(u16::from(octant_angle)) as u8,
    }
}

/// Deterministic 32-bit LCG PRNG (zero-heap, `no_std`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LcgRng {
    state: u32,
}

impl LcgRng {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(seed: u32) -> Self {
        Self {
            state: if seed == 0 { 0x6D2B_79F5 } else { seed },
        }
    }

    /// Advances the PRNG and returns the next 32-bit value.
    pub fn next_u32(&mut self) -> u32 {
        self.state = self
            .state
            .wrapping_mul(1_664_525)
            .wrapping_add(1_013_904_223);
        self.state
    }

    /// Returns a value in `0..bound`.
    pub fn next_bounded(&mut self, bound: u32) -> u32 {
        if bound <= 1 {
            0
        } else {
            (self.next_u32() >> 8) % bound
        }
    }
}
