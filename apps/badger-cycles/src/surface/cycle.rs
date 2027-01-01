//! Top-down light cycle sprites, headlight beams, spawn beacons, crash sparks, and player badges.

use badger_compositor::Color;

use crate::arena::{player_palette, Cycle, Direction, CELL_SIZE, SURFACE_WIDTH};

const HEADLIGHT_WHITE: Color = Color::rgb(0xFF, 0xFF, 0xFF);
const VISOR_DARK: Color = Color::rgb(0x09, 0x0E, 0x20);
const TIRE_DARK: Color = Color::rgb(0x14, 0x18, 0x26);
const CHROME_BAR: Color = Color::rgb(0xD8, 0xE6, 0xF8);
const GRIP_DARK: Color = Color::rgb(0x1A, 0x1E, 0x30);
const RIDER_SUIT: Color = Color::rgb(0x1C, 0x22, 0x38);
const EXHAUST_METAL: Color = Color::rgb(0x70, 0x7E, 0x96);
const TURBO_FLAME: Color = Color::rgb(0xFF, 0xD4, 0x38);
const BADGE_BG: Color = Color::rgb(0x08, 0x0A, 0x1C);
const SPARK_WHITE: Color = Color::rgb(0xFF, 0xFC, 0xF0);
const SPARK_GOLD: Color = Color::rgb(0xFF, 0xC8, 0x2A);

/// Top-down `16×11` futuristic motorcycle + rider sprite and its forward headlight beam.
pub(super) struct LightCycle<'a> {
    cycle: &'a Cycle,
}

impl<'a> LightCycle<'a> {
    pub(super) const fn new(cycle: &'a Cycle) -> Self {
        Self { cycle }
    }

    /// Transforms world pixel `(x, y)` into cycle-local `(fx, fy)` coordinates where
    /// `+fx` points forward along `cycle.dir()` and `fy` is lateral (`0` = centerline).
    fn local_coords(&self, x: u32, y: u32) -> (i32, i32) {
        let cx = (self.cycle.col() as i32) * (CELL_SIZE as i32) + 2;
        let cy = (self.cycle.row() as i32) * (CELL_SIZE as i32) + 2;
        let dx = x as i32 - cx;
        let dy = y as i32 - cy;
        match self.cycle.dir() {
            Direction::Right => (dx, dy),
            Direction::Left => (-dx, -dy),
            Direction::Down => (dy, -dx),
            Direction::Up => (-dy, dx),
        }
    }

    /// Samples the `16×11` pixel top-down motorcycle + rider sprite centered on `cycle`:
    /// front & rear tires with neon rims, wide chrome handlebars with grips, rider helmet + visor +
    /// arms gripping the bars, sculpted neon fairing, headlight, and twin rear exhaust pipes.
    pub(super) fn sample_sprite(&self, x: u32, y: u32) -> Option<Color> {
        let (fx, fy) = self.local_coords(x, y);
        if !(-11..=4).contains(&fx) || !(-5..=5).contains(&fy) {
            return None;
        }

        let ay = fy.abs();
        let pal = player_palette(self.cycle.id());

        // Front tire (`fx = +2..+4`, `ay <= 1`) with glowing neon rim center.
        if fx == 4 && ay == 0 {
            return Some(TIRE_DARK);
        }
        if fx == 3 && ay <= 1 {
            return Some(if ay == 0 { pal.neon } else { TIRE_DARK });
        }
        if fx == 2 && ay <= 1 {
            return Some(TIRE_DARK);
        }

        // Front nose: bright headlight lens (`fx = +1, ay = 0`), chrome forks (`ay = 1`), fairing tip (`ay = 2`).
        if fx == 1 {
            return match ay {
                0 => Some(HEADLIGHT_WHITE),
                1 => Some(CHROME_BAR),
                2 => Some(pal.glow),
                _ => None,
            };
        }

        // Wide motorcycle handlebars (`fx = 0`): rubber grips at tips (`ay = 5`), chrome bars (`ay = 3..=4`),
        // front fairing & tank highlight (`ay = 0..=2`).
        if fx == 0 {
            return match ay {
                0 => Some(pal.core),
                1 | 2 => Some(pal.neon),
                3 | 4 => Some(CHROME_BAR),
                5 => Some(GRIP_DARK),
                _ => None,
            };
        }

        // Rider arms reaching forward (`fx = -1`, `ay = 3..=4`) + fuel tank (`ay = 0..=2`).
        if fx == -1 {
            return match ay {
                0 | 1 => Some(pal.core),
                2 => Some(pal.neon),
                3 | 4 => Some(RIDER_SUIT),
                _ => None,
            };
        }

        // Rider helmet visor facing forward (`fx = -2`, `ay <= 1`), fairing (`ay = 2`), arms (`ay = 3`).
        if fx == -2 {
            return match ay {
                0 | 1 => Some(VISOR_DARK),
                2 => Some(pal.neon),
                3 => Some(RIDER_SUIT),
                _ => None,
            };
        }

        // Rider helmet crown (`fx = -3`, `ay <= 1`) + dark racing shoulders (`ay = 2..=3`).
        if fx == -3 {
            return match ay {
                0 => Some(HEADLIGHT_WHITE),
                1 => Some(pal.core),
                2 | 3 => Some(RIDER_SUIT),
                _ => None,
            };
        }

        // Back of helmet (`fx = -4`, `ay = 0`) + fairing & rider shoulders (`ay = 1..=2`).
        if fx == -4 {
            return match ay {
                0 => Some(pal.core),
                1 => Some(pal.neon),
                2 => Some(RIDER_SUIT),
                _ => None,
            };
        }

        // Seat & mid-chassis fairing (`fx = -5`).
        if fx == -5 {
            return match ay {
                0 | 1 => Some(pal.neon),
                2 => Some(pal.glow),
                _ => None,
            };
        }

        // Rear tail cowling (`fx = -7..=-6`).
        if fx == -6 {
            return match ay {
                0 | 1 => Some(pal.core),
                2 => Some(pal.neon),
                _ => None,
            };
        }
        if fx == -7 {
            return match ay {
                0 => Some(pal.core),
                1 | 2 => Some(pal.neon),
                _ => None,
            };
        }

        // Rear tire (`fx = -10..=-8`, `ay <= 1`) with neon rim + twin metallic exhaust pipes (`ay = 2`).
        if fx == -8 {
            return match ay {
                0 | 1 => Some(TIRE_DARK),
                2 => Some(pal.glow),
                _ => None,
            };
        }
        if fx == -9 {
            return match ay {
                0 => Some(pal.neon),
                1 => Some(TIRE_DARK),
                2 => Some(EXHAUST_METAL),
                _ => None,
            };
        }
        if fx == -10 {
            return match ay {
                0 | 1 => Some(TIRE_DARK),
                2 => Some(EXHAUST_METAL),
                _ => None,
            };
        }

        // Twin turbo afterburner flames shooting from the rear exhaust pipes (`fx = -11, ay = 2`).
        if fx == -11 && ay == 2 && self.cycle.is_turbo_active() {
            return Some(TURBO_FLAME);
        }

        None
    }

    /// Samples a subtle forward headlight beam glow on empty floor cells ahead of the front tire.
    pub(super) fn sample_headlight_beam(&self, x: u32, y: u32) -> Option<Color> {
        let (fx, fy) = self.local_coords(x, y);
        if !(5..=8).contains(&fx) {
            return None;
        }
        let ay = fy.abs();
        let max_spread = if fx <= 6 { 1 } else { 2 };
        if ay > max_spread {
            return None;
        }
        let pal = player_palette(self.cycle.id());
        if fx == 5 && ay == 0 {
            Some(pal.core)
        } else if fx <= 6 || (fx + ay) % 2 == 0 {
            Some(pal.glow)
        } else {
            None
        }
    }
}

/// Opening pulsing lock-on target beacon around a human-controlled motorcycle at round start.
pub(super) struct SpawnBeacon<'a> {
    cycle: &'a Cycle,
    round_ticks: u16,
}

impl<'a> SpawnBeacon<'a> {
    pub(super) const fn new(cycle: &'a Cycle, round_ticks: u16) -> Self {
        Self { cycle, round_ticks }
    }

    pub(super) fn sample(&self, x: u32, y: u32) -> Option<Color> {
        let cx = (self.cycle.col() as i32) * (CELL_SIZE as i32) + 2;
        let cy = (self.cycle.row() as i32) * (CELL_SIZE as i32) + 2;
        let dx = (x as i32 - cx).abs();
        let dy = (y as i32 - cy).abs();
        let max_d = dx.max(dy);

        // Pulse radius smoothly between 12 and 17 pixels.
        let phase = (self.round_ticks % 12) as i32;
        let pulse = if phase < 6 { phase } else { 11 - phase };
        let radius = 12 + pulse;

        if max_d != radius {
            return None;
        }

        // Draw crisp corner target brackets rather than a solid box so the arena stays readable.
        let min_d = dx.min(dy);
        if min_d < radius - 4 {
            return None;
        }

        let pal = player_palette(self.cycle.id());
        if (self.round_ticks & 2) == 0 {
            Some(HEADLIGHT_WHITE)
        } else {
            Some(pal.neon)
        }
    }
}

/// Expanding spark burst centered on a recently crashed cycle.
pub(super) struct CrashSpark<'a> {
    cycle: &'a Cycle,
}

impl<'a> CrashSpark<'a> {
    pub(super) const fn new(cycle: &'a Cycle) -> Self {
        Self { cycle }
    }

    pub(super) fn sample(&self, x: u32, y: u32) -> Option<Color> {
        let ticks = self.cycle.crash_ticks();
        if ticks == 0 {
            return None;
        }
        let cx = (self.cycle.col() as i32) * (CELL_SIZE as i32) + 2;
        let cy = (self.cycle.row() as i32) * (CELL_SIZE as i32) + 2;
        let dx = (x as i32 - cx).abs();
        let dy = (y as i32 - cy).abs();
        let max_d = dx.max(dy);

        let radius = 3 + ((16 - ticks) as i32) / 2;
        if max_d > radius {
            return None;
        }

        let on_ray = dx == 0 || dy == 0 || dx == dy;
        if !on_ray {
            return None;
        }

        let pal = player_palette(self.cycle.id());
        if max_d <= 2 {
            Some(SPARK_WHITE)
        } else if max_d + 2 >= radius {
            Some(if (ticks & 1) == 0 {
                SPARK_GOLD
            } else {
                pal.neon
            })
        } else if (max_d + ticks as i32) % 2 == 0 {
            Some(pal.core)
        } else {
            None
        }
    }
}

/// Compact floating player-ID badge (`"DU"` / `"YOU"` in single-player, `"P1"`..`"P4"`
/// in multi-player) with a pointer chevron aimed directly at the human player's motorcycle.
pub(super) struct HumanBadge<'a> {
    cycle: &'a Cycle,
    single_human: bool,
    is_de: bool,
}

impl<'a> HumanBadge<'a> {
    pub(super) const fn new(cycle: &'a Cycle, single_human: bool, is_de: bool) -> Self {
        Self {
            cycle,
            single_human,
            is_de,
        }
    }

    pub(super) fn sample(&self, x: u32, y: u32) -> Option<Color> {
        let cx = (self.cycle.col() as i32) * (CELL_SIZE as i32) + 2;
        let cy = (self.cycle.row() as i32) * (CELL_SIZE as i32) + 2;

        // 3 glyphs for "YOU" (15px wide), 2 glyphs for "DU" / "P1..P4" (11px wide).
        let is_three_char = self.single_human && !self.is_de;
        let badge_w: i32 = if is_three_char { 15 } else { 11 };
        let badge_h: i32 = 9;
        let half_w = badge_w / 2;

        let bx = cx.clamp(half_w + 3, SURFACE_WIDTH as i32 - half_w - 4);
        let above = cy > 23;
        let top_y = if above { cy - 19 } else { cy + 11 };

        let px = x as i32;
        let py = y as i32;
        let pal = player_palette(self.cycle.id());

        // Small 2-row pointer chevron between the badge and the motorcycle.
        let arrow_y0 = if above { top_y + badge_h } else { top_y - 1 };
        let arrow_y1 = if above {
            top_y + badge_h + 1
        } else {
            top_y - 2
        };
        if py == arrow_y0 && (px - bx).abs() <= 1 {
            return Some(pal.neon);
        }
        if py == arrow_y1 && px == bx {
            return Some(HEADLIGHT_WHITE);
        }

        let lx = px - (bx - half_w);
        let ly = py - top_y;
        if !(0..badge_w).contains(&lx) || !(0..badge_h).contains(&ly) {
            return None;
        }

        // 1-pixel neon pill border (rounded corners omitted for crispness).
        let on_edge_x = lx == 0 || lx == badge_w - 1;
        let on_edge_y = ly == 0 || ly == badge_h - 1;
        if on_edge_x && on_edge_y {
            return None;
        }
        if on_edge_x || on_edge_y {
            return Some(pal.neon);
        }

        // Inner 3×5 pixel glyphs starting at (lx = 2, ly = 2).
        if (2..=6).contains(&ly) && (2..=badge_w - 3).contains(&lx) {
            let gx = lx - 2;
            let gy = (ly - 2) as u8;
            let lit = if self.single_human {
                if self.is_de {
                    BadgeFont.sample_pair(b'D', b'U', gx, gy)
                } else {
                    BadgeFont.sample_triple(b'Y', b'O', b'U', gx, gy)
                }
            } else {
                let digit = b'1' + (self.cycle.id() % 4);
                BadgeFont.sample_pair(b'P', digit, gx, gy)
            };
            if lit {
                return Some(HEADLIGHT_WHITE);
            }
        }

        Some(BADGE_BG)
    }
}

/// Compact `3×5` bitmap font for floating human-player arena badges (`DU`, `YOU`, `P1..P4`).
struct BadgeFont;

impl BadgeFont {
    fn sample_pair(&self, c0: u8, c1: u8, gx: i32, gy: u8) -> bool {
        if (0..3).contains(&gx) {
            self.sample_glyph(c0, gx as u8, gy)
        } else if (4..7).contains(&gx) {
            self.sample_glyph(c1, (gx - 4) as u8, gy)
        } else {
            false
        }
    }

    fn sample_triple(&self, c0: u8, c1: u8, c2: u8, gx: i32, gy: u8) -> bool {
        if (0..3).contains(&gx) {
            self.sample_glyph(c0, gx as u8, gy)
        } else if (4..7).contains(&gx) {
            self.sample_glyph(c1, (gx - 4) as u8, gy)
        } else if (8..11).contains(&gx) {
            self.sample_glyph(c2, (gx - 8) as u8, gy)
        } else {
            false
        }
    }

    fn sample_glyph(&self, ch: u8, gx: u8, gy: u8) -> bool {
        let rows: [u8; 5] = match ch {
            b'D' => [0b110, 0b101, 0b101, 0b101, 0b110],
            b'U' => [0b101, 0b101, 0b101, 0b101, 0b111],
            b'Y' => [0b101, 0b101, 0b010, 0b010, 0b010],
            b'O' => [0b111, 0b101, 0b101, 0b101, 0b111],
            b'P' => [0b111, 0b101, 0b111, 0b100, 0b100],
            b'1' => [0b010, 0b110, 0b010, 0b010, 0b111],
            b'2' => [0b111, 0b001, 0b111, 0b100, 0b111],
            b'3' => [0b111, 0b001, 0b111, 0b001, 0b111],
            b'4' => [0b101, 0b101, 0b111, 0b001, 0b001],
            _ => [0; 5],
        };
        if gy >= 5 || gx >= 3 {
            return false;
        }
        ((rows[gy as usize] >> (2 - gx)) & 1) != 0
    }
}
