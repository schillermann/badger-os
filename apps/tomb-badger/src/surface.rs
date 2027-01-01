//! Zero-heap, zero-float scanline Z-buffer [`MediaSurfaceSource`] surface and declarative
//! [`GameHud`] publisher for [`TombBadgerSession`] (`#![no_std]`, `#![forbid(unsafe_code)]`).

use badger_abi::LanguageTag;
use badger_compositor::{Color, GameHud, HudOverlay, HudText, MediaSurfaceSource};

use crate::engine::{GamePhase, TombBadgerSession};
use crate::math::{unpack_rgb565, SURFACE_HEIGHT, SURFACE_WIDTH};
use crate::scene_cache::ScreenTri;

/// Stable [`MediaSurfaceSource`] surface identifier for Tomb Badger (`"TOMB"`).
pub const TOMB_BADGER_SURFACE_ID: u32 = 0x544F_4D42;

const FALLBACK_BG: Color = Color::rgb(0x0A, 0x0C, 0x14);
const ACCENT_GOLD: Color = Color::rgb(0xFF, 0xCC, 0x38);
const ACCENT_TEAL: Color = Color::rgb(0x38, 0xD8, 0xC8);
const ACCENT_RED: Color = Color::rgb(0xFF, 0x48, 0x48);

/// Vertical temple-vault sky-to-fog backdrop gradient.
#[derive(Clone, Copy)]
struct VaultBackdrop {
    sky_top: (u8, u8, u8),
    fog: (u8, u8, u8),
}

impl VaultBackdrop {
    #[inline]
    const fn new(sky_top: (u8, u8, u8), fog: (u8, u8, u8)) -> Self {
        Self { sky_top, fog }
    }

    #[inline]
    const fn color_at_row(self, py: i32) -> Color {
        let t = (py * 256) / (SURFACE_HEIGHT as i32);
        let inv = 256 - t;
        Color::rgb(
            ((self.sky_top.0 as i32 * inv + self.fog.0 as i32 * t) >> 8) as u8,
            ((self.sky_top.1 as i32 * inv + self.fog.1 as i32 * t) >> 8) as u8,
            ((self.sky_top.2 as i32 * inv + self.fog.2 as i32 * t) >> 8) as u8,
        )
    }
}

/// Screen-space triangle vertex with integer depth `z`.
#[derive(Clone, Copy)]
struct ScanlineVertex {
    x: i32,
    y: i32,
    z: i32,
}

impl ScanlineVertex {
    #[inline]
    const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }
}

/// Directed screen-space triangle edge supporting linear `(x, z)` interpolation at scanline `y`.
#[derive(Clone, Copy)]
struct ScanlineEdge {
    a: ScanlineVertex,
    b: ScanlineVertex,
}

impl ScanlineEdge {
    #[inline]
    const fn new(a: ScanlineVertex, b: ScanlineVertex) -> Self {
        Self { a, b }
    }

    #[inline]
    const fn sample_at(self, y: i32) -> (i32, i32) {
        let dy = self.b.y - self.a.y;
        if dy <= 0 {
            return (self.a.x, self.a.z);
        }
        let t = y - self.a.y;
        let x = self.a.x + ((self.b.x - self.a.x) * t) / dy;
        let z = self.a.z + ((self.b.z - self.a.z) * t) / dy;
        (x, z)
    }
}

/// Single horizontal scanline paired with its stack-allocated 16-bit Z-buffer.
struct ZBufferedScanline<'a> {
    py: i32,
    x_begin: i32,
    x_end: i32,
    out: &'a mut [Color],
    zbuf: &'a mut [u16; SURFACE_WIDTH as usize],
}

impl<'a> ZBufferedScanline<'a> {
    fn new(
        py: i32,
        x_start: u32,
        bg: Color,
        out: &'a mut [Color],
        zbuf: &'a mut [u16; SURFACE_WIDTH as usize],
    ) -> Self {
        for slot in out.iter_mut() {
            *slot = bg;
        }
        let x_begin = x_start as i32;
        let x_end = x_begin + out.len() as i32;
        Self {
            py,
            x_begin,
            x_end,
            out,
            zbuf,
        }
    }

    fn rasterize_tri(&mut self, tri: &ScreenTri) {
        let y0 = tri.y0 as i32;
        let y2 = tri.y2 as i32;
        if self.py < y0 || self.py > y2 {
            return;
        }
        let y1 = tri.y1 as i32;

        let v0 = ScanlineVertex::new(tri.x0 as i32, y0, tri.z0 as i32);
        let v1 = ScanlineVertex::new(tri.x1 as i32, y1, tri.z1 as i32);
        let v2 = ScanlineVertex::new(tri.x2 as i32, y2, tri.z2 as i32);

        // Long edge (0 -> 2) and active short edge (0 -> 1 or 1 -> 2).
        let (mut xl, mut zl) = ScanlineEdge::new(v0, v2).sample_at(self.py);
        let (mut xr, mut zr) = if self.py < y1 || y1 == y2 {
            ScanlineEdge::new(v0, v1).sample_at(self.py)
        } else {
            ScanlineEdge::new(v1, v2).sample_at(self.py)
        };

        if xl > xr {
            core::mem::swap(&mut xl, &mut xr);
            core::mem::swap(&mut zl, &mut zr);
        }

        let span_start = xl.max(self.x_begin).max(0);
        let span_end = (xr + 1).min(self.x_end).min(SURFACE_WIDTH as i32);
        if span_start >= span_end {
            return;
        }

        let color = unpack_rgb565(tri.color565);
        let dx = (xr - xl).max(1);
        let dz_q8 = ((zr - zl) << 8) / dx;
        let mut z_q8 = (zl << 8) + dz_q8 * (span_start - xl);

        for sx in span_start..span_end {
            let z = (z_q8 >> 8).clamp(0, 65_535) as u16;
            let zi = sx as usize;
            if z < self.zbuf[zi] {
                self.zbuf[zi] = z;
                self.out[(sx - self.x_begin) as usize] = color;
            }
            z_q8 += dz_q8;
        }
    }
}

/// Localized phase banner overlay published through [`GameHud`].
#[derive(Clone, Copy)]
struct PhaseBanner {
    phase: GamePhase,
    language: LanguageTag,
}

impl PhaseBanner {
    #[inline]
    const fn new(phase: GamePhase, language: LanguageTag) -> Self {
        Self { phase, language }
    }

    fn overlay(self) -> Option<HudOverlay> {
        let is_de = self.language == LanguageTag::DE;
        match self.phase {
            GamePhase::Paused => Some(HudOverlay::Banner {
                title: HudText::from_str_lossy(if is_de { "PAUSE" } else { "PAUSED" }),
                accent: ACCENT_TEAL,
            }),
            GamePhase::ChamberClear => Some(HudOverlay::Banner {
                title: HudText::from_str_lossy(if is_de {
                    "KAMMER FREI!"
                } else {
                    "CHAMBER CLEAR!"
                }),
                accent: ACCENT_GOLD,
            }),
            GamePhase::GameOver => Some(HudOverlay::Banner {
                title: HudText::from_str_lossy(if is_de { "GEFALLEN!" } else { "FALLEN!" }),
                accent: ACCENT_RED,
            }),
            GamePhase::Playing => None,
        }
    }
}

impl MediaSurfaceSource for TombBadgerSession {
    fn sample(&self, surface_id: u32, x: u32, y: u32) -> Color {
        let mut px = [Color::rgb(0, 0, 0)];
        self.sample_row(surface_id, x, y, &mut px);
        px[0]
    }

    fn sample_row(&self, surface_id: u32, x_start: u32, y: u32, out: &mut [Color]) {
        if surface_id != TOMB_BADGER_SURFACE_ID || y >= SURFACE_HEIGHT {
            for slot in out.iter_mut() {
                *slot = FALLBACK_BG;
            }
            return;
        }

        let scene = self.scene_cache();
        let py = y as i32;

        // 1. Fill cavernous temple vault gradient background + initialize 640-byte stack Z-buffer!
        let bg_rgb = VaultBackdrop::new(scene.sky_top(), scene.fog()).color_at_row(py);
        let mut zbuf = [u16::MAX; SURFACE_WIDTH as usize];
        let mut scanline = ZBufferedScanline::new(py, x_start, bg_rgb, out, &mut zbuf);

        // 2. Scanline Z-buffered flat-shaded polygon rasterization (zero heap, zero float!).
        for tri in scene.tris() {
            scanline.rasterize_tri(tri);
        }
    }

    fn game_hud(&self, surface_id: u32) -> Option<GameHud> {
        if surface_id != TOMB_BADGER_SURFACE_ID {
            return None;
        }
        let hud = GameHud::empty().with_sidebar(self.hud_sidebar());
        Some(
            match PhaseBanner::new(self.phase(), self.language()).overlay() {
                Some(overlay) => hud.with_overlay(overlay),
                None => hud,
            },
        )
    }
}
