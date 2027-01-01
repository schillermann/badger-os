//! Big-top tent architecture, bunting garlands, overhead trapeze, Artists' Entrance curtain,
//! oval sawdust circus ring (`Zirkusmanege`), and sweeping golden spotlight cones.

use badger_compositor::{Color, Framebuffer};

use super::super::super::canvas::{PixelCanvas, Wave16, VIRTUAL_WIDTH};
use super::{
    FESTIVE_COLORS, SAWDUST_BASE, SAWDUST_DEEP, SKIN_TONES, TENT_CREAM, TENT_CREAM_SHADE,
    TENT_GOLD, TENT_GOLD_DARK, TENT_RED, TENT_RED_DARK,
};

// Tent Interior & Manege Palette
const ARENA_WALL_DARK: Color = Color::rgb(0x28, 0x0E, 0x1A);
const ARENA_WALL_MID: Color = Color::rgb(0x3C, 0x16, 0x26);
const SAWDUST_MID: Color = Color::rgb(0xD0, 0x9A, 0x48);
const SAWDUST_LIT: Color = Color::rgb(0xF8, 0xD8, 0x88);
const CURB_RED: Color = Color::rgb(0xD6, 0x22, 0x32);
const CURB_CREAM: Color = Color::rgb(0xF8, 0xEE, 0xD8);
const CURB_SHADOW: Color = Color::rgb(0x6C, 0x14, 0x1C);
const CARPET_RED: Color = Color::rgb(0xB4, 0x18, 0x2A);

/// Big-top tent interior combining canopy, arena walls, bunting, trapeze, and Artists' Entrance.
pub(super) struct BigTop {
    frame: u32,
}

impl BigTop {
    pub(super) const fn new(frame: u32) -> Self {
        Self { frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        TentCanopy.draw(canvas);
        ArenaBackdrop.draw(canvas);
        BuntingGarlands::new(self.frame).draw(canvas);
        Trapeze::new(self.frame).draw(canvas);
        ArtistsEntrance::new(self.frame).draw(canvas);
    }
}

/// Classic radial red-and-ivory striped big-top tent roof (`y = 0..54`) with scalloped valance.
struct TentCanopy;

impl TentCanopy {
    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let w = VIRTUAL_WIDTH as i32;
        for y in 0..50i32 {
            // Stripes widen gracefully as they radiate downward from the central peak (x = 160).
            let stripe_w = 10 + (y * 16) / 50;
            for x in (0..w).step_by(2) {
                let dx = x - 160;
                let idx = dx.div_euclid(stripe_w);
                let is_red = (idx & 1) == 0;
                let edge_shade = (dx.rem_euclid(stripe_w) < 2) || (y < 6);
                let color = match (is_red, edge_shade) {
                    (true, true) => TENT_RED_DARK,
                    (true, false) => TENT_RED,
                    (false, true) => TENT_CREAM_SHADE,
                    (false, false) => TENT_CREAM,
                };
                canvas.rect(x, y, 2, 1, color);
            }
        }

        // Golden central big-top peak finial.
        canvas.rect(152, 0, 16, 4, TENT_GOLD_DARK);
        canvas.rect(155, 0, 10, 3, TENT_GOLD);
        canvas.rect(158, 3, 4, 4, TENT_GOLD);

        // Scalloped red-and-ivory canopy valance along y = 48..55 with gold trim.
        canvas.rect(0, 48, w, 2, TENT_GOLD);
        for seg in 0..20i32 {
            let sx = seg * 16;
            let color = if seg % 2 == 0 { TENT_RED } else { TENT_CREAM };
            let shade = if seg % 2 == 0 {
                TENT_RED_DARK
            } else {
                TENT_CREAM_SHADE
            };
            canvas.rect(sx + 1, 50, 14, 2, color);
            canvas.rect(sx + 2, 52, 12, 2, color);
            canvas.rect(sx + 4, 54, 8, 1, shade);
            canvas.px(sx + 7, 55, TENT_GOLD);
            canvas.px(sx + 8, 55, TENT_GOLD);
        }
    }
}

/// Warm dark burgundy amphitheater interior wall & striped wooden tent support poles.
struct ArenaBackdrop;

impl ArenaBackdrop {
    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let w = VIRTUAL_WIDTH as i32;
        canvas.rect(0, 55, w, 20, ARENA_WALL_DARK);
        canvas.rect(0, 75, w, 46, ARENA_WALL_MID);

        // Left & right vertical striped wooden tent support poles.
        for pole_x in [4i32, w - 10] {
            canvas.rect(pole_x, 48, 6, 78, TENT_RED_DARK);
            for y in (50..124).step_by(8) {
                canvas.rect(pole_x, y, 6, 4, TENT_CREAM_SHADE);
            }
            canvas.rect(pole_x + 1, 48, 1, 78, TENT_GOLD);
        }
    }
}

/// Catenary bunting garlands (`Wimpelketten`) & twinkling fairy-light bulbs across the tent.
struct BuntingGarlands {
    frame: u32,
}

impl BuntingGarlands {
    const fn new(frame: u32) -> Self {
        Self { frame }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let twinkle = (self.frame / 4) as usize;
        for (idx, x) in (12..309i32).step_by(12).enumerate() {
            // Two graceful sagging garlands: left (0..160) and right (160..320).
            let local = if x < 160 { x - 80 } else { x - 240 };
            let sag = 10 - (local * local) / 680;
            let gy = 18 + sag;

            // Garland string segment.
            canvas.rect(x - 6, gy, 12, 1, TENT_GOLD_DARK);

            // Colorful triangular circus pennant flag.
            let flag_color = FESTIVE_COLORS[idx % FESTIVE_COLORS.len()];
            canvas.rect(x - 3, gy + 1, 7, 2, flag_color);
            canvas.rect(x - 2, gy + 3, 5, 2, flag_color);
            canvas.rect(x - 1, gy + 5, 3, 1, flag_color);
            canvas.px(x, gy + 6, flag_color);

            // Warm twinkling fairy bulb between flags.
            let bright = (idx + twinkle) % 3 != 0;
            let bulb = if bright {
                Color::rgb(0xFF, 0xFA, 0xB0)
            } else {
                Color::rgb(0xB8, 0x84, 0x38)
            };
            canvas.rect(x + 5, gy + 1, 2, 2, bulb);
        }
    }
}

/// Overhead swinging trapeze bar & tiny acrobat swaying near the big-top peak.
struct Trapeze {
    frame: u32,
}

impl Trapeze {
    const fn new(frame: u32) -> Self {
        Self { frame }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let swing = Wave16::STANDARD.at((self.frame / 2) as usize) * 4;
        let bar_x = 160 + swing;
        let bar_y = 32 - (swing.abs() / 5);

        // Twin suspension ropes from peak (152, 6) & (168, 6).
        for step in 0..=10i32 {
            let lx = 152 + ((bar_x - 8 - 152) * step) / 10;
            let rx = 168 + ((bar_x + 8 - 168) * step) / 10;
            let ry = 6 + ((bar_y - 6) * step) / 10;
            canvas.px(lx, ry, TENT_CREAM_SHADE);
            canvas.px(rx, ry, TENT_CREAM_SHADE);
        }

        // Golden trapeze bar.
        canvas.rect(bar_x - 9, bar_y, 18, 2, TENT_GOLD);

        // Tiny trapeze acrobat holding onto the bar & swinging legs.
        let acrobat_suit = Color::rgb(0x28, 0xD8, 0xF4);
        let skin = SKIN_TONES[0];
        let leg_shift = swing / 4;
        canvas.rect(bar_x - 4, bar_y + 1, 2, 3, skin); // Left arm
        canvas.rect(bar_x + 2, bar_y + 1, 2, 3, skin); // Right arm
        canvas.rect(bar_x - 2, bar_y + 2, 4, 3, skin); // Head
        canvas.rect(bar_x - 3, bar_y + 5, 6, 5, acrobat_suit); // Leotard
        canvas.rect(bar_x - 2 + leg_shift, bar_y + 10, 2, 4, TENT_GOLD);
        canvas.rect(bar_x + 1 + leg_shift, bar_y + 10, 2, 4, TENT_GOLD);
    }
}

/// Grand royal velvet Artists' Entrance curtain (`Artisteneingang`) at center back.
struct ArtistsEntrance {
    frame: u32,
}

impl ArtistsEntrance {
    const fn new(frame: u32) -> Self {
        Self { frame }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let ex = 136i32;
        let ey = 58i32;
        let ew = 48i32;
        let eh = 48i32;

        // Golden ornamental arch & marquee crest.
        canvas.rect(ex - 2, ey - 2, ew + 4, eh + 2, TENT_GOLD_DARK);
        canvas.rect(ex - 1, ey - 1, ew + 2, eh + 1, TENT_GOLD);

        // Dark starry backstage opening.
        canvas.rect(ex + 2, ey + 6, ew - 4, eh - 6, Color::rgb(0x16, 0x0A, 0x16));
        canvas.px(ex + 20, ey + 16, TENT_GOLD);
        canvas.px(ex + 28, ey + 24, TENT_CREAM);

        // Marquee banner header with twinkling chase bulbs.
        canvas.rect(ex, ey, ew, 7, TENT_RED_DARK);
        canvas.rect(ex + 2, ey + 1, ew - 4, 5, TENT_RED);
        let phase = (self.frame / 3) as i32;
        for bx in (ex + 3..ex + ew - 2).step_by(6) {
            let lit = ((bx + phase) % 12) < 6;
            let bulb = if lit {
                Color::rgb(0xFF, 0xFA, 0xA8)
            } else {
                TENT_GOLD_DARK
            };
            canvas.rect(bx, ey + 2, 2, 2, bulb);
        }

        // Parted royal crimson velvet curtains with gold tiebacks.
        for row in 0..(eh - 7) {
            let pinch = if row < 18 {
                (row * 5) / 18
            } else {
                ((eh - 7 - row) * 4) / 23
            };
            let curtain_w = (12 - pinch).max(5);
            let fold = if row % 4 < 2 { TENT_RED } else { TENT_RED_DARK };
            // Left curtain
            canvas.rect(ex + 2, ey + 7 + row, curtain_w, 1, fold);
            canvas.px(ex + 2 + curtain_w, ey + 7 + row, TENT_GOLD_DARK);
            // Right curtain
            let rx = ex + ew - 2 - curtain_w;
            canvas.rect(rx, ey + 7 + row, curtain_w, 1, fold);
            canvas.px(rx - 1, ey + 7 + row, TENT_GOLD_DARK);
        }
        // Gold tassels at mid-height.
        canvas.rect(ex + 8, ey + 25, 4, 2, TENT_GOLD);
        canvas.rect(ex + ew - 12, ey + 25, 4, 2, TENT_GOLD);
    }
}

/// Grand oval Circus Ring (`Zirkusmanege`) with red-and-white gold-trimmed curb & sawdust.
pub(super) struct SawdustRing {
    frame: u32,
    finale_glow: bool,
}

impl SawdustRing {
    pub(super) const fn new(frame: u32, finale_glow: bool) -> Self {
        Self { frame, finale_glow }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let w = VIRTUAL_WIDTH as i32;
        // Deep arena floor around the outside of the ring.
        canvas.rect(0, 110, w, 70, Color::rgb(0x2E, 0x10, 0x1A));

        let cx = 160i32;
        let cy = 146i32;
        let outer_rx = 152i32;
        let outer_ry = 34i32;
        let inner_rx = 140i32;
        let inner_ry = 27i32;

        // Draw oval ring scanline-by-scanline (zero floating-point, fast integer spans).
        let outer_rx2 = outer_rx * outer_rx;
        let outer_ry2 = outer_ry * outer_ry;
        let inner_rx2 = inner_rx * inner_rx;
        let inner_ry2 = inner_ry * inner_ry;

        // 1) Outer dark shadow rim & beveled red/ivory wooden ring curb (`Manegenrand`).
        for dy in -outer_ry..=outer_ry {
            let y = cy + dy;
            if !(108..180).contains(&y) {
                continue;
            }
            let num = (outer_ry2 - dy * dy) * outer_rx2;
            let half_w = Self::isqrt(num / outer_ry2);
            let x0 = (cx - half_w).max(0);
            let x1 = (cx + half_w).min(w - 1);

            // Paint red/ivory alternating curb panels along the outer ring rim.
            let mut x = x0;
            while x <= x1 {
                let seg = (x + (dy / 4)) / 14;
                let color = if dy > 22 {
                    CURB_SHADOW
                } else if seg % 2 == 0 {
                    CURB_RED
                } else {
                    CURB_CREAM
                };
                let span = (14 - ((x + (dy / 4)).rem_euclid(14))).min(x1 - x + 1);
                canvas.rect(x, y, span, 1, color);
                x += span;
            }
        }

        // 2) Bright gold top trim ring just inside the outer edge.
        for dy in -(inner_ry + 2)..=(inner_ry + 2) {
            let y = cy + dy;
            if !(108..180).contains(&y) {
                continue;
            }
            let rx = inner_rx + 3;
            let ry = inner_ry + 2;
            let num = (ry * ry - dy * dy) * (rx * rx);
            let half_w = Self::isqrt(num / (ry * ry));
            canvas.rect(cx - half_w, y, half_w * 2, 1, TENT_GOLD);
        }

        // 3) Golden sawdust arena floor (`Sägemehl`) with subtle concentric raked texture.
        let (spot_l_x, spot_r_x) = SpotlightBeams::targets(self.frame);

        for dy in -inner_ry..=inner_ry {
            let y = cy + dy;
            if !(108..180).contains(&y) {
                continue;
            }
            let num = (inner_ry2 - dy * dy) * inner_rx2;
            let half_w = Self::isqrt(num / inner_ry2);
            let base_color = if dy.abs() > 21 {
                SAWDUST_DEEP
            } else if (dy + 40) % 6 < 2 {
                SAWDUST_MID
            } else {
                SAWDUST_BASE
            };
            canvas.rect(cx - half_w, y, half_w * 2, 1, base_color);

            // Warm spotlight pool brightening on the sawdust floor.
            for &sx in &[spot_l_x, spot_r_x] {
                let sdy = dy - 2;
                if sdy.abs() < 13 {
                    let sw = 28 - sdy.abs() * 2;
                    let lx = (sx - sw).max(cx - half_w);
                    let rx = (sx + sw).min(cx + half_w);
                    if rx > lx {
                        let pool = if self.finale_glow {
                            Color::rgb(0xFF, 0xE6, 0xA2)
                        } else {
                            SAWDUST_LIT
                        };
                        canvas.rect(lx, y, rx - lx, 1, pool);
                    }
                }
            }
        }

        // 4) Royal red entrance carpet runner leading from the Artists' Entrance into the ring.
        canvas.rect(146, 106, 28, 18, CARPET_RED);
        canvas.rect(148, 106, 1, 18, TENT_GOLD);
        canvas.rect(171, 106, 1, 18, TENT_GOLD);
    }

    /// Fast `#![no_std]` integer square root for crisp oval ring scanline spans.
    #[inline]
    const fn isqrt(n: i32) -> i32 {
        if n <= 0 {
            return 0;
        }
        let mut x = n;
        let mut y = (x + 1) / 2;
        while y < x {
            x = y;
            y = (x + n / x) / 2;
        }
        x
    }
}

/// Twin sweeping golden circus spotlight cones from the upper tent toward the ring.
pub(super) struct SpotlightBeams {
    frame: u32,
}

impl SpotlightBeams {
    pub(super) const fn new(frame: u32) -> Self {
        Self { frame }
    }

    fn targets(frame: u32) -> (i32, i32) {
        let spot_l_x = 128 + Wave16::STANDARD.at((frame / 3) as usize) * 5;
        let spot_r_x = 192 - Wave16::STANDARD.at((frame / 3 + 4) as usize) * 5;
        (spot_l_x, spot_r_x)
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let (spot_l_x, spot_r_x) = Self::targets(self.frame);
        let beam_color = Color::rgb(0xFF, 0xEC, 0xA6);

        for &(src_x, dst_x) in &[(76i32, spot_l_x), (244i32, spot_r_x)] {
            // Draw spotlight lamp housing on the upper tent valance.
            canvas.rect(src_x - 3, 47, 6, 4, Color::rgb(0x30, 0x2A, 0x38));
            canvas.rect(src_x - 2, 50, 4, 2, beam_color);

            // Subtle dithered light shafts sweeping down toward the Manege.
            for step in (0..22i32).step_by(2) {
                let y = 52 + step * 4;
                let cx = src_x + ((dst_x - src_x) * step) / 22;
                let half = 2 + (step * 7) / 10;
                // Dithered edge dots so the beam stays luminous without obscuring spectators.
                for x in (cx - half..=cx + half).step_by(6) {
                    canvas.px(x + ((step + self.frame as i32) & 1), y, beam_color);
                }
            }
        }
    }
}
