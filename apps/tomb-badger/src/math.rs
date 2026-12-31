//! Pure-integer Q8 fixed-point 3D vector math, trigonometry, and RGB565 color packing for
//! Tomb Badger (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float).

use badger_compositor::Color;

/// Native 16:9 widescreen render width (`320 px`, exact 2× integer scale to `640×360` on Pi Zero).
pub const SURFACE_WIDTH: u32 = 320;
/// Native 16:9 widescreen render height (`180 px`, exact 2× integer scale to `640×360` on Pi Zero).
pub const SURFACE_HEIGHT: u32 = 180;

/// Q8 fixed-point unit (`1.0` world block = `256` units).
pub const Q8_ONE: i32 = 256;

/// 64-entry quarter-wave sine table in Q8 (`0..=256`), representing angles `0..90` degrees.
const SIN_QUARTER_Q8: [u16; 65] = [
    0, 6, 13, 19, 25, 31, 38, 44, 50, 56, 62, 68, 74, 80, 86, 92, 98, 104, 109, 115, 121, 126, 132,
    137, 142, 147, 152, 157, 162, 167, 172, 177, 181, 185, 190, 194, 198, 202, 206, 209, 213, 216,
    220, 223, 226, 229, 231, 234, 237, 239, 241, 243, 245, 247, 248, 250, 251, 252, 253, 254, 255,
    255, 256, 256, 256,
];

/// Returns `sin(angle)` in Q8 (`-256..=256`), where `angle` spans `0..256` for a full circle.
#[inline]
#[must_use]
pub const fn sin_q8(angle: u8) -> i32 {
    let q = angle >> 6;
    let i = (angle & 63) as usize;
    match q {
        0 => SIN_QUARTER_Q8[i] as i32,
        1 => SIN_QUARTER_Q8[64 - i] as i32,
        2 => -(SIN_QUARTER_Q8[i] as i32),
        _ => -(SIN_QUARTER_Q8[64 - i] as i32),
    }
}

/// Returns `cos(angle)` in Q8 (`-256..=256`), where `angle` spans `0..256` for a full circle.
#[inline]
#[must_use]
pub const fn cos_q8(angle: u8) -> i32 {
    sin_q8(angle.wrapping_add(64))
}

/// Immutable 3D vector in Q8 fixed-point world units (`256 = 1.0` block).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Vec3 {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl Vec3 {
    /// Zero vector.
    pub const ZERO: Self = Self::new(0, 0, 0);

    /// Code-free primary constructor.
    #[inline]
    #[must_use]
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }

    /// Component-wise addition.
    #[inline]
    #[must_use]
    pub const fn add(self, rhs: Self) -> Self {
        Self::new(self.x + rhs.x, self.y + rhs.y, self.z + rhs.z)
    }

    /// Component-wise subtraction.
    #[inline]
    #[must_use]
    pub const fn sub(self, rhs: Self) -> Self {
        Self::new(self.x - rhs.x, self.y - rhs.y, self.z - rhs.z)
    }

    /// Rotates `(x, z)` around the Y axis by `yaw` (`0..256` = full circle).
    #[inline]
    #[must_use]
    pub const fn rotate_y(self, yaw: u8) -> Self {
        let s = sin_q8(yaw);
        let c = cos_q8(yaw);
        let rx = (self.x * c + self.z * s) >> 8;
        let rz = (-self.x * s + self.z * c) >> 8;
        Self::new(rx, self.y, rz)
    }
}

/// Packs an 8-bit `(r, g, b)` color into compact 16-bit RGB565 for small projected triangles.
#[inline]
#[must_use]
pub const fn pack_rgb565(r: u8, g: u8, b: u8) -> u16 {
    (((r as u16) & 0xF8) << 8) | (((g as u16) & 0xFC) << 3) | ((b as u16) >> 3)
}

/// Unpacks a 16-bit RGB565 value back into an opaque [`Color`].
#[inline]
#[must_use]
pub const fn unpack_rgb565(raw: u16) -> Color {
    let r5 = ((raw >> 11) & 0x1F) as u8;
    let g6 = ((raw >> 5) & 0x3F) as u8;
    let b5 = (raw & 0x1F) as u8;
    Color::rgb(
        (r5 << 3) | (r5 >> 2),
        (g6 << 2) | (g6 >> 4),
        (b5 << 3) | (b5 >> 2),
    )
}

/// Shades an RGB base color by an integer brightness factor `shade_q8` (`256 = 1.0`) and blends
/// toward a temple fog color by `fog_q8` (`0 = no fog`, `256 = full fog`), returning RGB565.
#[inline]
#[must_use]
pub const fn shade_and_fog_rgb565(
    base: (u8, u8, u8),
    shade_q8: i32,
    fog: (u8, u8, u8),
    fog_q8: i32,
) -> u16 {
    let s = if shade_q8 < 40 {
        40
    } else if shade_q8 > 340 {
        340
    } else {
        shade_q8
    };
    let f = if fog_q8 < 0 {
        0
    } else if fog_q8 > 256 {
        256
    } else {
        fog_q8
    };
    let inv_f = 256 - f;

    let lr = ((base.0 as i32) * s) >> 8;
    let lg = ((base.1 as i32) * s) >> 8;
    let lb = ((base.2 as i32) * s) >> 8;

    let cr = if lr > 255 { 255 } else { lr };
    let cg = if lg > 255 { 255 } else { lg };
    let cb = if lb > 255 { 255 } else { lb };

    let fr = ((cr * inv_f + (fog.0 as i32) * f) >> 8) as u8;
    let fg = ((cg * inv_f + (fog.1 as i32) * f) >> 8) as u8;
    let fb = ((cb * inv_f + (fog.2 as i32) * f) >> 8) as u8;
    pack_rgb565(fr, fg, fb)
}

/// Fast integer square root for 32-bit unsigned values.
#[inline]
#[must_use]
pub const fn isqrt_u32(mut n: u32) -> u32 {
    let mut bit = 1u32 << 30;
    while bit > n {
        bit >>= 2;
    }
    let mut res = 0u32;
    while bit != 0 {
        if n >= res + bit {
            n -= res + bit;
            res = (res >> 1) + bit;
        } else {
            res >>= 1;
        }
        bit >>= 2;
    }
    res
}
