//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap retro pixel-art renderer for the
//! Badger Arcade Big-Top Circus screensaver (`Zirkusmanege & begeisterte Zuschauer`):
//! - Classic red-and-ivory striped big-top tent canopy, colorful bunting garlands, fairy lights,
//!   and overhead swinging trapeze
//! - Curved 3-tier amphitheater grandstands packed with 36 lively, cheering spectators clapping,
//!   jumping, waving balloons/popcorn, and performing a sweeping La-Ola wave
//! - Grand oval sawdust circus ring (`Zirkusmanege`) with red-and-white gold-trimmed ring curb,
//!   velvet Artists' Entrance curtain, sweeping spotlights, and rotating live circus acts
//!   (Ringmaster, Juggling Clown, Circus Badger leaping through a flaming hoop, Unicycle act,
//!   and Grand Finale with confetti cannons).

use badger_compositor::{Color, Framebuffer};

use crate::circus_screensaver::{
    CheerBurst, CheerIcon, CircusAct, CircusScene, ConfettiPiece, MAX_CHEER_BURSTS, MAX_CONFETTI,
};
use crate::screensaver::VIRTUAL_WIDTH;

use super::screensaver::{scale_color, PixelCanvas};

/// 16-entry smooth integer wave (`-4..=4`) for trapeze swing, juggling arcs, and spotlight sweeps.
const WAVE_16: [i32; 16] = [0, 2, 3, 4, 4, 4, 3, 2, 0, -2, -3, -4, -4, -4, -3, -2];

// Big-Top Tent & Architecture Palette
const TENT_RED: Color = Color::rgb(0xC6, 0x1E, 0x2E);
const TENT_RED_DARK: Color = Color::rgb(0x98, 0x14, 0x22);
const TENT_CREAM: Color = Color::rgb(0xF6, 0xE8, 0xCA);
const TENT_CREAM_SHADE: Color = Color::rgb(0xDC, 0xC8, 0xA4);
const TENT_GOLD: Color = Color::rgb(0xFF, 0xCE, 0x3E);
const TENT_GOLD_DARK: Color = Color::rgb(0xC8, 0x8E, 0x1E);
const ARENA_WALL_DARK: Color = Color::rgb(0x28, 0x0E, 0x1A);
const ARENA_WALL_MID: Color = Color::rgb(0x3C, 0x16, 0x26);
const STAND_WOOD_DARK: Color = Color::rgb(0x4E, 0x24, 0x18);
const STAND_WOOD_MID: Color = Color::rgb(0x6E, 0x36, 0x22);
const STAND_RAIL_GOLD: Color = Color::rgb(0xC8, 0x92, 0x36);

// Manege (Circus Ring) Palette
const SAWDUST_BASE: Color = Color::rgb(0xDF, 0xAF, 0x5E);
const SAWDUST_MID: Color = Color::rgb(0xD0, 0x9A, 0x48);
const SAWDUST_DEEP: Color = Color::rgb(0xBA, 0x82, 0x36);
const SAWDUST_LIT: Color = Color::rgb(0xF8, 0xD8, 0x88);
const CURB_RED: Color = Color::rgb(0xD6, 0x22, 0x32);
const CURB_CREAM: Color = Color::rgb(0xF8, 0xEE, 0xD8);
const CURB_SHADOW: Color = Color::rgb(0x6C, 0x14, 0x1C);
const CARPET_RED: Color = Color::rgb(0xB4, 0x18, 0x2A);

/// Festive pennant / confetti / juggling ball colors.
const FESTIVE_COLORS: [Color; 6] = [
    Color::rgb(0xFF, 0x38, 0x4E), // Circus Crimson
    Color::rgb(0xFF, 0xD6, 0x36), // Spotlight Gold
    Color::rgb(0x24, 0xD8, 0xF4), // Electric Cyan
    Color::rgb(0x38, 0xE2, 0x6C), // Emerald Green
    Color::rgb(0xC8, 0x58, 0xFF), // Royal Violet
    Color::rgb(0xFF, 0x88, 0x24), // Carnival Orange
];

/// Diverse spectator outfit colors across the 3-tier amphitheater grandstands.
const CROWD_OUTFITS: [Color; 8] = [
    Color::rgb(0xE0, 0x3A, 0x4E), // Ruby jacket
    Color::rgb(0x2C, 0x84, 0xDC), // Cobalt sweater
    Color::rgb(0x34, 0xB8, 0x68), // Emerald hoodie
    Color::rgb(0xEC, 0xA8, 0x24), // Mustard cardigan
    Color::rgb(0x9C, 0x4E, 0xDC), // Plum coat
    Color::rgb(0x24, 0xAE, 0xBA), // Teal shirt
    Color::rgb(0xE8, 0x6E, 0x32), // Tangerine vest
    Color::rgb(0xE4, 0x5C, 0xA4), // Rose blouse
];

/// Diverse spectator skin tones.
const SKIN_TONES: [Color; 5] = [
    Color::rgb(0xF6, 0xC8, 0xA4),
    Color::rgb(0xE8, 0xB0, 0x86),
    Color::rgb(0xC8, 0x8A, 0x5E),
    Color::rgb(0x9A, 0x5E, 0x3C),
    Color::rgb(0xF0, 0xBA, 0x92),
];

/// Diverse spectator hair / hat colors.
const HAIR_COLORS: [Color; 6] = [
    Color::rgb(0x26, 0x1A, 0x14), // Espresso
    Color::rgb(0x6E, 0x3E, 0x20), // Chestnut
    Color::rgb(0xE8, 0xBC, 0x44), // Blonde
    Color::rgb(0xC4, 0x48, 0x26), // Auburn
    Color::rgb(0x22, 0x24, 0x34), // Midnight black
    Color::rgb(0xD8, 0xD4, 0xCC), // Silver
];

/// Stateless per-frame pixel renderer for [`CircusScene`].
pub(super) struct CircusRenderer<'a, 'fb, F: Framebuffer> {
    canvas: &'a mut PixelCanvas<'fb, F>,
    frame: u32,
}

impl<'a, 'fb, F: Framebuffer> CircusRenderer<'a, 'fb, F> {
    pub(super) const fn new(canvas: &'a mut PixelCanvas<'fb, F>, scene: &CircusScene) -> Self {
        Self {
            canvas,
            frame: scene.frame(),
        }
    }

    pub(super) fn draw(&mut self, scene: &CircusScene) {
        self.canvas.clear_black();
        self.draw_big_top_canopy();
        self.draw_arena_backdrop();
        self.draw_bunting_and_lights();
        self.draw_trapeze();
        self.draw_artists_entrance();
        self.draw_grandstands_and_spectators(scene);
        self.draw_manege(scene);
        self.draw_spotlight_beams();
        self.draw_ring_performers(scene.act());
        self.draw_cheer_bursts(scene.cheers());
        self.draw_confetti(scene.confetti());
    }

    /// 1. Classic radial red-and-ivory striped big-top tent roof (`y = 0..54`).
    fn draw_big_top_canopy(&mut self) {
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
                self.canvas.rect(x, y, 2, 1, color);
            }
        }

        // Golden central big-top peak finial.
        self.canvas.rect(152, 0, 16, 4, TENT_GOLD_DARK);
        self.canvas.rect(155, 0, 10, 3, TENT_GOLD);
        self.canvas.rect(158, 3, 4, 4, TENT_GOLD);

        // Scalloped red-and-ivory canopy valance along y = 48..55 with gold trim.
        self.canvas.rect(0, 48, w, 2, TENT_GOLD);
        for seg in 0..20i32 {
            let sx = seg * 16;
            let color = if seg % 2 == 0 { TENT_RED } else { TENT_CREAM };
            let shade = if seg % 2 == 0 {
                TENT_RED_DARK
            } else {
                TENT_CREAM_SHADE
            };
            self.canvas.rect(sx + 1, 50, 14, 2, color);
            self.canvas.rect(sx + 2, 52, 12, 2, color);
            self.canvas.rect(sx + 4, 54, 8, 1, shade);
            self.canvas.px(sx + 7, 55, TENT_GOLD);
            self.canvas.px(sx + 8, 55, TENT_GOLD);
        }
    }

    /// 2. Warm dark burgundy amphitheater interior wall & striped tent poles (`y = 55..118`).
    fn draw_arena_backdrop(&mut self) {
        let w = VIRTUAL_WIDTH as i32;
        self.canvas.rect(0, 55, w, 20, ARENA_WALL_DARK);
        self.canvas.rect(0, 75, w, 46, ARENA_WALL_MID);

        // Left & right vertical striped wooden tent support poles.
        for pole_x in [4i32, w - 10] {
            self.canvas.rect(pole_x, 48, 6, 78, TENT_RED_DARK);
            for y in (50..124).step_by(8) {
                self.canvas.rect(pole_x, y, 6, 4, TENT_CREAM_SHADE);
            }
            self.canvas.rect(pole_x + 1, 48, 1, 78, TENT_GOLD);
        }
    }

    /// 3. Catenary bunting garlands (`Wimpelketten`) & twinkling fairy-light bulbs across the tent.
    fn draw_bunting_and_lights(&mut self) {
        let twinkle = (self.frame / 4) as usize;
        for (idx, x) in (12..309i32).step_by(12).enumerate() {
            // Two graceful sagging garlands: left (0..160) and right (160..320).
            let local = if x < 160 { x - 80 } else { x - 240 };
            let sag = 10 - (local * local) / 680;
            let gy = 18 + sag;

            // Garland string segment.
            self.canvas.rect(x - 6, gy, 12, 1, TENT_GOLD_DARK);

            // Colorful triangular circus pennant flag.
            let flag_color = FESTIVE_COLORS[idx % FESTIVE_COLORS.len()];
            self.canvas.rect(x - 3, gy + 1, 7, 2, flag_color);
            self.canvas.rect(x - 2, gy + 3, 5, 2, flag_color);
            self.canvas.rect(x - 1, gy + 5, 3, 1, flag_color);
            self.canvas.px(x, gy + 6, flag_color);

            // Warm twinkling fairy bulb between flags.
            let bright = (idx + twinkle) % 3 != 0;
            let bulb = if bright {
                Color::rgb(0xFF, 0xFA, 0xB0)
            } else {
                Color::rgb(0xB8, 0x84, 0x38)
            };
            self.canvas.rect(x + 5, gy + 1, 2, 2, bulb);
        }
    }

    /// 4. Overhead swinging trapeze bar & tiny acrobat swaying near the big-top peak.
    fn draw_trapeze(&mut self) {
        let swing = WAVE_16[((self.frame / 2) as usize) % WAVE_16.len()] * 4;
        let bar_x = 160 + swing;
        let bar_y = 32 - (swing.abs() / 5);

        // Twin suspension ropes from peak (152, 6) & (168, 6).
        for step in 0..=10i32 {
            let lx = 152 + ((bar_x - 8 - 152) * step) / 10;
            let rx = 168 + ((bar_x + 8 - 168) * step) / 10;
            let ry = 6 + ((bar_y - 6) * step) / 10;
            self.canvas.px(lx, ry, TENT_CREAM_SHADE);
            self.canvas.px(rx, ry, TENT_CREAM_SHADE);
        }

        // Golden trapeze bar.
        self.canvas.rect(bar_x - 9, bar_y, 18, 2, TENT_GOLD);

        // Tiny trapeze acrobat holding onto the bar & swinging legs.
        let acrobat_suit = Color::rgb(0x28, 0xD8, 0xF4);
        let skin = SKIN_TONES[0];
        let leg_shift = swing / 4;
        self.canvas.rect(bar_x - 4, bar_y + 1, 2, 3, skin); // Left arm
        self.canvas.rect(bar_x + 2, bar_y + 1, 2, 3, skin); // Right arm
        self.canvas.rect(bar_x - 2, bar_y + 2, 4, 3, skin); // Head
        self.canvas.rect(bar_x - 3, bar_y + 5, 6, 5, acrobat_suit); // Leotard
        self.canvas
            .rect(bar_x - 2 + leg_shift, bar_y + 10, 2, 4, TENT_GOLD);
        self.canvas
            .rect(bar_x + 1 + leg_shift, bar_y + 10, 2, 4, TENT_GOLD);
    }

    /// 5. Grand royal velvet Artists' Entrance curtain (`Artisteneingang`) at center back.
    fn draw_artists_entrance(&mut self) {
        let ex = 136i32;
        let ey = 58i32;
        let ew = 48i32;
        let eh = 48i32;

        // Golden ornamental arch & marquee crest.
        self.canvas
            .rect(ex - 2, ey - 2, ew + 4, eh + 2, TENT_GOLD_DARK);
        self.canvas.rect(ex - 1, ey - 1, ew + 2, eh + 1, TENT_GOLD);

        // Dark starry backstage opening.
        self.canvas
            .rect(ex + 2, ey + 6, ew - 4, eh - 6, Color::rgb(0x16, 0x0A, 0x16));
        self.canvas.px(ex + 20, ey + 16, TENT_GOLD);
        self.canvas.px(ex + 28, ey + 24, TENT_CREAM);

        // Marquee banner header with twinkling chase bulbs.
        self.canvas.rect(ex, ey, ew, 7, TENT_RED_DARK);
        self.canvas.rect(ex + 2, ey + 1, ew - 4, 5, TENT_RED);
        let phase = (self.frame / 3) as i32;
        for bx in (ex + 3..ex + ew - 2).step_by(6) {
            let lit = ((bx + phase) % 12) < 6;
            let bulb = if lit {
                Color::rgb(0xFF, 0xFA, 0xA8)
            } else {
                TENT_GOLD_DARK
            };
            self.canvas.rect(bx, ey + 2, 2, 2, bulb);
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
            self.canvas.rect(ex + 2, ey + 7 + row, curtain_w, 1, fold);
            self.canvas
                .px(ex + 2 + curtain_w, ey + 7 + row, TENT_GOLD_DARK);
            // Right curtain
            let rx = ex + ew - 2 - curtain_w;
            self.canvas.rect(rx, ey + 7 + row, curtain_w, 1, fold);
            self.canvas.px(rx - 1, ey + 7 + row, TENT_GOLD_DARK);
        }
        // Gold tassels at mid-height.
        self.canvas.rect(ex + 8, ey + 25, 4, 2, TENT_GOLD);
        self.canvas.rect(ex + ew - 12, ey + 25, 4, 2, TENT_GOLD);
    }

    /// 6. Tiered amphitheater grandstands & 36 enthusiastic spectators (`begeisterte Zuschauer`).
    fn draw_grandstands_and_spectators(&mut self, scene: &CircusScene) {
        // Wave crest sweeps left-to-right across the entire 320 px arena when active.
        let wave_x = if scene.is_wave_active() {
            ((self.frame * 9) % 360) as i32 - 20
        } else {
            -1000
        };
        let excited = scene.crowd_excitement() >= 76;

        // 3 stacked amphitheater rows (0 = top/back, 1 = mid, 2 = front ring-side).
        let row_configs: [(i32, i32); 3] = [(72, 0), (87, 1), (103, 2)];

        for &(base_y, row_idx) in &row_configs {
            // Left and right wooden bench tiers & risers.
            self.canvas.rect(11, base_y - 3, 123, 11, STAND_WOOD_DARK);
            self.canvas.rect(186, base_y - 3, 123, 11, STAND_WOOD_DARK);
            self.canvas.rect(11, base_y + 4, 123, 3, STAND_WOOD_MID);
            self.canvas.rect(186, base_y + 4, 123, 3, STAND_WOOD_MID);

            // 6 spectators on the left wing + 6 spectators on the right wing = 12 per row (36 total).
            for slot in 0..12i32 {
                let (sx, wing_curve) = if slot < 6 {
                    let x = 22 + slot * 20 + (row_idx % 2) * 3;
                    // Gentle amphitheater curve dipping slightly toward the outer edges.
                    let curve = (5 - slot) / 2;
                    (x, curve)
                } else {
                    let r = slot - 6;
                    let x = 196 + r * 20 - (row_idx % 2) * 3;
                    let curve = r / 2;
                    (x, curve)
                };

                let person_id = (row_idx * 13 + slot * 7) as usize;
                let dist_to_wave = (sx - wave_x).abs();
                let in_wave = dist_to_wave < 28;
                let wave_lift = if in_wave { 4 - (dist_to_wave / 8) } else { 0 };

                let beat_phase = (self.frame / 3 + (person_id as u32)) % 4;
                let bounce = if in_wave {
                    wave_lift
                } else if excited {
                    match beat_phase {
                        0 | 2 => 2,
                        1 => 1,
                        _ => 0,
                    }
                } else if beat_phase == 0 {
                    1
                } else {
                    0
                };

                let arms_up = in_wave || (excited && beat_phase != 3) || beat_phase == 0;
                let clapping = !in_wave && (beat_phase == 1 || beat_phase == 2);

                self.draw_spectator(
                    sx,
                    base_y + wing_curve - bounce,
                    person_id,
                    arms_up,
                    clapping,
                );
            }

            // Wooden safety rail with brass highlights in front of each row.
            self.canvas.rect(11, base_y + 5, 123, 2, STAND_WOOD_MID);
            self.canvas.rect(186, base_y + 5, 123, 2, STAND_WOOD_MID);
            self.canvas.rect(11, base_y + 5, 123, 1, STAND_RAIL_GOLD);
            self.canvas.rect(186, base_y + 5, 123, 1, STAND_RAIL_GOLD);
        }
    }

    /// Draws one enthusiastic cheering spectator with optional balloon, popcorn, or mini-flag.
    fn draw_spectator(&mut self, cx: i32, seat_y: i32, id: usize, arms_up: bool, clapping: bool) {
        let outfit = CROWD_OUTFITS[id % CROWD_OUTFITS.len()];
        let outfit_shade = scale_color(outfit, 190);
        let skin = SKIN_TONES[(id * 3) % SKIN_TONES.len()];
        let hair = HAIR_COLORS[(id * 5) % HAIR_COLORS.len()];

        // Torso & collar.
        self.canvas.rect(cx - 4, seat_y - 2, 8, 7, outfit);
        self.canvas.rect(cx - 4, seat_y + 3, 8, 2, outfit_shade);
        self.canvas.rect(cx - 1, seat_y - 2, 2, 2, TENT_CREAM);

        // Head, happy eyes & open cheering smile.
        self.canvas.rect(cx - 3, seat_y - 7, 6, 5, skin);
        self.canvas
            .px(cx - 2, seat_y - 5, Color::rgb(0x18, 0x14, 0x1E));
        self.canvas
            .px(cx + 1, seat_y - 5, Color::rgb(0x18, 0x14, 0x1E));
        if arms_up {
            // Open joyful cheering mouth!
            self.canvas
                .rect(cx - 1, seat_y - 3, 2, 1, Color::rgb(0x88, 0x18, 0x24));
        }

        // Hair or festive circus hat.
        match id % 4 {
            0 => {
                // Classic curly hair.
                self.canvas.rect(cx - 3, seat_y - 8, 6, 2, hair);
                self.canvas.px(cx - 4, seat_y - 7, hair);
                self.canvas.px(cx + 3, seat_y - 7, hair);
            }
            1 => {
                // Festive party cap!
                let cap = FESTIVE_COLORS[id % FESTIVE_COLORS.len()];
                self.canvas.rect(cx - 3, seat_y - 9, 6, 2, cap);
                self.canvas.rect(cx - 2, seat_y - 10, 4, 1, TENT_GOLD);
            }
            2 => {
                // Neat bob hair.
                self.canvas.rect(cx - 3, seat_y - 8, 6, 2, hair);
                self.canvas.rect(cx - 4, seat_y - 6, 1, 3, hair);
                self.canvas.rect(cx + 3, seat_y - 6, 1, 3, hair);
            }
            _ => {
                // Short spiky hair.
                self.canvas.rect(cx - 3, seat_y - 8, 6, 2, hair);
                self.canvas.px(cx - 2, seat_y - 9, hair);
                self.canvas.px(cx + 1, seat_y - 9, hair);
            }
        }

        // Animated cheering arms (raised high in joy, or clapping in front!).
        if arms_up {
            self.canvas.rect(cx - 6, seat_y - 7, 2, 6, outfit);
            self.canvas.rect(cx + 4, seat_y - 7, 2, 6, outfit);
            self.canvas.rect(cx - 6, seat_y - 9, 2, 2, skin);
            self.canvas.rect(cx + 4, seat_y - 9, 2, 2, skin);
        } else if clapping {
            self.canvas.rect(cx - 5, seat_y - 2, 2, 4, outfit);
            self.canvas.rect(cx + 3, seat_y - 2, 2, 4, outfit);
            self.canvas.rect(cx - 2, seat_y - 1, 4, 2, skin);
        } else {
            self.canvas.rect(cx - 5, seat_y - 1, 1, 5, outfit);
            self.canvas.rect(cx + 4, seat_y - 1, 1, 5, outfit);
        }

        // Occasional charming circus spectator props: bobbing balloon, mini flag, or popcorn!
        if id % 7 == 1 {
            // Floating circus balloon bobbing gently above the right hand.
            let sway = WAVE_16[((self.frame / 3 + id as u32) as usize) % WAVE_16.len()] / 2;
            let bx = cx + 6 + sway;
            let by = seat_y - 17;
            let balloon = FESTIVE_COLORS[(id + 2) % FESTIVE_COLORS.len()];
            self.canvas
                .rect(cx + 5, seat_y - 11, 1, 5, TENT_CREAM_SHADE);
            self.canvas.rect(bx - 2, by - 2, 5, 5, balloon);
            self.canvas.rect(bx - 1, by - 3, 3, 7, balloon);
            self.canvas.px(bx - 1, by - 1, TENT_CREAM); // Gloss highlight
        } else if id % 7 == 4 {
            // Waving miniature circus pennant flag!
            let wave = if (self.frame / 3 + id as u32) % 2 == 0 {
                0
            } else {
                1
            };
            self.canvas.rect(cx - 7, seat_y - 14, 1, 8, TENT_CREAM);
            self.canvas
                .rect(cx - 6, seat_y - 14 + wave, 5, 3, TENT_GOLD);
            self.canvas.rect(cx - 4, seat_y - 13 + wave, 3, 1, TENT_RED);
        } else if id % 9 == 2 && !arms_up {
            // Striped popcorn bucket!
            self.canvas.rect(cx + 3, seat_y + 1, 4, 4, TENT_CREAM);
            self.canvas.rect(cx + 4, seat_y + 1, 1, 4, TENT_RED);
            self.canvas.rect(cx + 3, seat_y, 4, 1, TENT_GOLD);
        }
    }

    /// 7. Grand oval Circus Ring (`Zirkusmanege`) with red-and-white gold-trimmed curb & sawdust.
    fn draw_manege(&mut self, scene: &CircusScene) {
        let w = VIRTUAL_WIDTH as i32;
        // Deep arena floor around the outside of the ring.
        self.canvas
            .rect(0, 110, w, 70, Color::rgb(0x2E, 0x10, 0x1A));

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
            let half_w = isqrt(num / outer_ry2);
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
                self.canvas.rect(x, y, span, 1, color);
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
            let half_w = isqrt(num / (ry * ry));
            self.canvas.rect(cx - half_w, y, half_w * 2, 1, TENT_GOLD);
        }

        // 3) Golden sawdust arena floor (`Sägemehl`) with subtle concentric raked texture.
        let spot_l_x = 128 + WAVE_16[((self.frame / 3) as usize) % WAVE_16.len()] * 5;
        let spot_r_x = 192 - WAVE_16[((self.frame / 3 + 4) as usize) % WAVE_16.len()] * 5;
        let finale_glow = matches!(scene.act(), CircusAct::GrandFinale { .. });

        for dy in -inner_ry..=inner_ry {
            let y = cy + dy;
            if !(108..180).contains(&y) {
                continue;
            }
            let num = (inner_ry2 - dy * dy) * inner_rx2;
            let half_w = isqrt(num / inner_ry2);
            let base_color = if dy.abs() > 21 {
                SAWDUST_DEEP
            } else if (dy + 40) % 6 < 2 {
                SAWDUST_MID
            } else {
                SAWDUST_BASE
            };
            self.canvas.rect(cx - half_w, y, half_w * 2, 1, base_color);

            // Warm spotlight pool brightening on the sawdust floor.
            for &sx in &[spot_l_x, spot_r_x] {
                let sdy = dy - 2;
                if sdy.abs() < 13 {
                    let sw = 28 - sdy.abs() * 2;
                    let lx = (sx - sw).max(cx - half_w);
                    let rx = (sx + sw).min(cx + half_w);
                    if rx > lx {
                        let pool = if finale_glow {
                            Color::rgb(0xFF, 0xE6, 0xA2)
                        } else {
                            SAWDUST_LIT
                        };
                        self.canvas.rect(lx, y, rx - lx, 1, pool);
                    }
                }
            }
        }

        // 4) Royal red entrance carpet runner leading from the Artists' Entrance into the ring.
        self.canvas.rect(146, 106, 28, 18, CARPET_RED);
        self.canvas.rect(148, 106, 1, 18, TENT_GOLD);
        self.canvas.rect(171, 106, 1, 18, TENT_GOLD);
    }

    /// 8. Twin sweeping golden circus spotlight cones from the upper tent toward the ring.
    fn draw_spotlight_beams(&mut self) {
        let spot_l_x = 128 + WAVE_16[((self.frame / 3) as usize) % WAVE_16.len()] * 5;
        let spot_r_x = 192 - WAVE_16[((self.frame / 3 + 4) as usize) % WAVE_16.len()] * 5;
        let beam_color = Color::rgb(0xFF, 0xEC, 0xA6);

        for &(src_x, dst_x) in &[(76i32, spot_l_x), (244i32, spot_r_x)] {
            // Draw spotlight lamp housing on the upper tent valance.
            self.canvas
                .rect(src_x - 3, 47, 6, 4, Color::rgb(0x30, 0x2A, 0x38));
            self.canvas.rect(src_x - 2, 50, 4, 2, beam_color);

            // Subtle dithered light shafts sweeping down toward the Manege.
            for step in (0..22i32).step_by(2) {
                let y = 52 + step * 4;
                let cx = src_x + ((dst_x - src_x) * step) / 22;
                let half = 2 + (step * 7) / 10;
                // Dithered edge dots so the beam stays luminous without obscuring spectators.
                for x in (cx - half..=cx + half).step_by(6) {
                    self.canvas
                        .px(x + ((step + self.frame as i32) & 1), y, beam_color);
                }
            }
        }
    }

    /// 9. Centerpiece circus performers inside the Manege.
    fn draw_ring_performers(&mut self, act: CircusAct) {
        match act {
            CircusAct::JugglingClown { age, .. } => {
                self.draw_ringmaster(78, 152, false);
                self.draw_juggling_clown(176, 154, age);
            }
            CircusAct::FlamingHoopLeap { age, .. } => {
                self.draw_ringmaster(62, 152, false);
                self.draw_flaming_hoop_act(age);
            }
            CircusAct::UnicycleBalance { age, .. } => {
                self.draw_ringmaster(66, 152, false);
                self.draw_unicycle_act(age);
            }
            CircusAct::GrandFinale { age, .. } => {
                let bowing = (age / 14) % 2 == 0;
                self.draw_ringmaster(102, 154, bowing);
                self.draw_juggling_clown(160, 156, age);
                self.draw_circus_badger(216, 154, bowing, 0);
                self.draw_confetti_cannons();
            }
        }
    }

    /// Dapper Ringmaster (`Zirkusdirektor`) in crimson tailcoat, gold epaulettes, and black top hat.
    fn draw_ringmaster(&mut self, cx: i32, feet_y: i32, bowing: bool) {
        let bow = if bowing { 2 } else { 0 };
        let gesture = WAVE_16[((self.frame / 3) as usize) % WAVE_16.len()] / 2;

        // Ground shadow on sawdust.
        self.canvas.rect(cx - 8, feet_y - 1, 16, 3, SAWDUST_DEEP);

        // Tall black riding boots & white trousers.
        self.canvas
            .rect(cx - 4, feet_y - 7, 3, 7, Color::rgb(0x1C, 0x1A, 0x24));
        self.canvas
            .rect(cx + 1, feet_y - 7, 3, 7, Color::rgb(0x1C, 0x1A, 0x24));
        self.canvas.rect(cx - 4, feet_y - 12, 3, 5, TENT_CREAM);
        self.canvas.rect(cx + 1, feet_y - 12, 3, 5, TENT_CREAM);

        // Crimson tailcoat, white waistcoat & brass buttons.
        let torso_y = feet_y - 24 + bow;
        self.canvas.rect(cx - 6, torso_y, 12, 12, TENT_RED);
        self.canvas.rect(cx - 2, torso_y + 1, 4, 9, TENT_CREAM);
        self.canvas.rect(cx - 6, torso_y, 3, 2, TENT_GOLD); // Left epaulette
        self.canvas.rect(cx + 3, torso_y, 3, 2, TENT_GOLD); // Right epaulette
        self.canvas.px(cx - 3, torso_y + 4, TENT_GOLD);
        self.canvas.px(cx + 2, torso_y + 4, TENT_GOLD);
        self.canvas.px(cx - 3, torso_y + 7, TENT_GOLD);
        self.canvas.px(cx + 2, torso_y + 7, TENT_GOLD);
        // Coat tails.
        self.canvas.rect(cx - 7, torso_y + 10, 3, 5, TENT_RED_DARK);
        self.canvas.rect(cx + 4, torso_y + 10, 3, 5, TENT_RED_DARK);

        // Right arm gesturing enthusiastically with golden presentation baton.
        self.canvas
            .rect(cx + 6, torso_y + 1 + gesture, 6, 3, TENT_RED);
        self.canvas
            .rect(cx + 11, torso_y + 1 + gesture, 2, 2, SKIN_TONES[0]);
        self.canvas
            .rect(cx + 12, torso_y - 5 + gesture, 2, 8, TENT_GOLD);

        // Left arm on hip or holding hat during bow.
        self.canvas.rect(cx - 9, torso_y + 3, 3, 6, TENT_RED);

        // Head, curled mustache & tall black top hat (`Zylinder`).
        let head_y = torso_y - 7;
        self.canvas.rect(cx - 3, head_y, 6, 7, SKIN_TONES[0]);
        self.canvas
            .px(cx - 2, head_y + 2, Color::rgb(0x1A, 0x16, 0x20));
        self.canvas
            .px(cx + 1, head_y + 2, Color::rgb(0x1A, 0x16, 0x20));
        // Classic curled mustache.
        self.canvas
            .rect(cx - 3, head_y + 4, 6, 1, Color::rgb(0x2E, 0x1A, 0x12));
        // Top hat.
        let hat_y = head_y - 8 - if bowing { 2 } else { 0 };
        self.canvas
            .rect(cx - 6, head_y - 1, 12, 2, Color::rgb(0x18, 0x16, 0x22));
        self.canvas
            .rect(cx - 4, hat_y, 8, 7, Color::rgb(0x22, 0x20, 0x2E));
        self.canvas.rect(cx - 4, head_y - 3, 8, 2, TENT_GOLD);
    }

    /// Cheerful polka-dot Circus Clown juggling 4 colorful balls in a parabolic arc.
    fn draw_juggling_clown(&mut self, cx: i32, feet_y: i32, age: u16) {
        let bounce = if (age / 4) % 2 == 0 { 1 } else { 0 };
        let cy = feet_y - bounce;

        // Ground shadow.
        self.canvas.rect(cx - 10, feet_y - 1, 20, 3, SAWDUST_DEEP);

        // Oversized red clown shoes!
        self.canvas.rect(cx - 10, feet_y - 3, 8, 3, TENT_RED);
        self.canvas.rect(cx + 2, feet_y - 3, 8, 3, TENT_RED);
        self.canvas.px(cx - 9, feet_y - 3, TENT_CREAM);
        self.canvas.px(cx + 8, feet_y - 3, TENT_CREAM);

        // Baggy polka-dot clown trousers & tunic.
        let suit = Color::rgb(0x24, 0x9E, 0xEC);
        self.canvas.rect(cx - 6, cy - 12, 5, 9, suit);
        self.canvas.rect(cx + 1, cy - 12, 5, 9, suit);
        self.canvas.rect(cx - 7, cy - 24, 14, 13, suit);
        // Polka dots & big pom-pom buttons!
        self.canvas.rect(cx - 5, cy - 20, 2, 2, TENT_GOLD);
        self.canvas.rect(cx + 3, cy - 18, 2, 2, FESTIVE_COLORS[0]);
        self.canvas.rect(cx - 4, cy - 14, 2, 2, FESTIVE_COLORS[3]);
        self.canvas.rect(cx - 1, cy - 21, 2, 2, TENT_RED);
        self.canvas.rect(cx - 1, cy - 16, 2, 2, TENT_GOLD);

        // Ruffled white clown collar.
        self.canvas.rect(cx - 6, cy - 26, 12, 3, TENT_CREAM);

        // Juggling arms moving rhythmically up & down.
        let arm_l = WAVE_16[(age as usize) % WAVE_16.len()] / 2;
        let arm_r = -arm_l;
        self.canvas.rect(cx - 12, cy - 22 + arm_l, 5, 3, suit);
        self.canvas.rect(cx - 14, cy - 23 + arm_l, 3, 3, TENT_CREAM);
        self.canvas.rect(cx + 7, cy - 22 + arm_r, 5, 3, suit);
        self.canvas.rect(cx + 11, cy - 23 + arm_r, 3, 3, TENT_CREAM);

        // White-painted clown face, bright red nose, happy grin & curly orange side wigs!
        let head_y = cy - 33;
        self.canvas.rect(cx - 4, head_y, 8, 7, TENT_CREAM);
        // Curly orange side-tufts wig.
        let wig = Color::rgb(0xFF, 0x6E, 0x1E);
        self.canvas.rect(cx - 7, head_y - 1, 3, 5, wig);
        self.canvas.rect(cx + 4, head_y - 1, 3, 5, wig);
        self.canvas.rect(cx - 6, head_y - 2, 2, 2, TENT_GOLD);
        self.canvas.rect(cx + 4, head_y - 2, 2, 2, TENT_GOLD);
        // Tiny tilted party hat.
        self.canvas
            .rect(cx - 2, head_y - 3, 4, 3, FESTIVE_COLORS[4]);
        self.canvas.px(cx, head_y - 4, TENT_GOLD);
        // Eyes, red nose, wide smile.
        self.canvas
            .px(cx - 2, head_y + 2, Color::rgb(0x18, 0x18, 0x26));
        self.canvas
            .px(cx + 2, head_y + 2, Color::rgb(0x18, 0x18, 0x26));
        self.canvas.rect(cx - 1, head_y + 3, 2, 2, TENT_RED);
        self.canvas.rect(cx - 2, head_y + 5, 4, 1, TENT_RED);

        // 4 colorful juggling balls orbiting smoothly in an arc overhead!
        for (b, &color) in FESTIVE_COLORS.iter().enumerate().take(4) {
            let phase = (age as usize + b * 4) % 16;
            let bx = cx + WAVE_16[phase] * 4;
            let arc_h = 20 - (WAVE_16[phase].abs() * 3);
            let by = cy - 26 - arc_h;
            self.canvas.rect(bx - 2, by - 2, 4, 4, color);
            self.canvas.px(bx - 1, by - 1, TENT_CREAM);
        }
    }

    /// Fearless Circus Badger leaping through a blazing ring of fire onto a circus podium!
    fn draw_flaming_hoop_act(&mut self, age: u16) {
        let hoop_x = 172i32;
        let hoop_y = 132i32;

        // Red-and-gold landing podium on the right.
        self.canvas.rect(224, 142, 28, 12, TENT_RED);
        self.canvas.rect(222, 140, 32, 3, TENT_GOLD);
        self.canvas.rect(230, 145, 16, 6, TENT_CREAM);
        self.canvas.rect(236, 146, 4, 4, TENT_GOLD); // Star emblem

        // Pedestal base for the flaming hoop.
        self.canvas.rect(hoop_x - 7, 151, 14, 4, TENT_GOLD_DARK);
        self.canvas.rect(hoop_x - 2, 145, 4, 7, TENT_GOLD);

        // Back half of the flaming hoop (drawn behind the leaping badger).
        self.draw_flaming_hoop_half(hoop_x, hoop_y, true);

        // Compute badger leap trajectory (repeats cleanly twice during the act).
        let cycle = (age % 56) as i32;
        let (bx, by, tilt) = if cycle < 16 {
            // Crouching & sprinting toward the flaming hoop!
            (114 + cycle * 2, 154 - (cycle % 2) * 2, 0)
        } else if cycle < 40 {
            // High heroic parabolic arc right through the flames!
            let t = cycle - 16; // 0..24
            let x = 146 + (t * 92) / 24;
            let arc = (t * (24 - t)) / 5;
            (x, 152 - arc, if t < 12 { -1 } else { 1 })
        } else {
            // Triumphant pose on top of the podium!
            (238, 140 - ((cycle / 4) % 2), 0)
        };
        self.draw_circus_badger(bx, by, false, tilt);

        // Front half of the flaming hoop so the badger visibly passes *through* the ring of fire!
        self.draw_flaming_hoop_half(hoop_x, hoop_y, false);
    }

    fn draw_flaming_hoop_half(&mut self, cx: i32, cy: i32, back_half: bool) {
        let flicker = (self.frame % 4) as i32;
        let flame_outer = Color::rgb(0xFF, 0x4E, 0x18);
        let flame_mid = Color::rgb(0xFF, 0xA8, 0x22);
        let flame_core = Color::rgb(0xFF, 0xF4, 0x8A);

        // 16 points around a vertical perspective ellipse (rx = 8, ry = 16).
        for idx in 0..16usize {
            let dx = WAVE_16[(idx + 4) % 16] * 2; // -8..=8
            let dy = WAVE_16[idx] * 4; // -16..=16
            if back_half && dx > 0 {
                continue;
            }
            if !back_half && dx <= 0 {
                continue;
            }
            let px = cx + dx;
            let py = cy + dy;
            // Iron/gold hoop ring.
            self.canvas.rect(px - 1, py - 1, 2, 2, TENT_GOLD);
            // Animated flickering flames rising off the hoop!
            let f_h = 2 + (((idx as i32) + flicker) % 3);
            self.canvas.rect(px - 1, py - 1 - f_h, 2, f_h, flame_outer);
            self.canvas.px(px, py - f_h, flame_mid);
            if ((idx as i32 + flicker) & 1) == 0 {
                self.canvas.px(px, py - 1, flame_core);
            }
        }
    }

    /// Adorable caped **Circus Badger** mascot (black & white striped face, crimson-gold cape).
    fn draw_circus_badger(&mut self, cx: i32, feet_y: i32, bowing: bool, leap_tilt: i32) {
        let bow = if bowing { 2 } else { 0 };
        let body_y = feet_y - 12 + bow;

        // Ground shadow when near the sawdust.
        if feet_y >= 150 {
            self.canvas.rect(cx - 8, feet_y - 1, 16, 3, SAWDUST_DEEP);
        }

        // Fluttering crimson-and-gold circus cape!
        let cape_flap = if (self.frame / 2) % 2 == 0 { 0 } else { -2 };
        self.canvas
            .rect(cx - 12, body_y - 1 + cape_flap + leap_tilt, 9, 7, TENT_RED);
        self.canvas
            .rect(cx - 12, body_y + 5 + cape_flap + leap_tilt, 9, 1, TENT_GOLD);

        // Plump silver-grey badger body & paws.
        let fur_grey = Color::rgb(0x64, 0x6A, 0x76);
        let fur_dark = Color::rgb(0x22, 0x24, 0x2C);
        self.canvas.rect(cx - 6, body_y, 12, 9, fur_grey);
        self.canvas.rect(cx - 5, body_y + 2, 10, 5, TENT_CREAM); // Belly
                                                                 // Paws.
        self.canvas.rect(cx - 5, feet_y - 3, 4, 3, fur_dark);
        self.canvas.rect(cx + 2, feet_y - 3, 4, 3, fur_dark);

        // Iconic black-and-white striped badger head!
        let hx = cx + 4;
        let hy = body_y - 6 + leap_tilt;
        self.canvas.rect(hx - 4, hy, 9, 7, TENT_CREAM);
        self.canvas.rect(hx - 3, hy, 3, 6, fur_dark); // Left eye stripe
        self.canvas.rect(hx + 2, hy, 3, 6, fur_dark); // Right eye stripe
        self.canvas.rect(hx, hy, 2, 7, TENT_CREAM); // Center white blaze
                                                    // Cute rounded ears with white tips.
        self.canvas.rect(hx - 4, hy - 2, 2, 2, fur_dark);
        self.canvas.px(hx - 4, hy - 2, TENT_CREAM);
        self.canvas.rect(hx + 3, hy - 2, 2, 2, fur_dark);
        self.canvas.px(hx + 4, hy - 2, TENT_CREAM);
        // Bright eyes & button nose.
        self.canvas.px(hx - 1, hy + 2, TENT_CREAM);
        self.canvas.px(hx + 3, hy + 2, TENT_CREAM);
        self.canvas.rect(hx + 4, hy + 4, 2, 2, fur_dark);
    }

    /// Agile acrobat riding a tall unicycle across the Manege while spinning golden plates.
    fn draw_unicycle_act(&mut self, age: u16) {
        let travel = WAVE_16[((age / 4) as usize) % WAVE_16.len()] * 14;
        let cx = 174 + travel;
        let wheel_y = 148i32;

        // Ground shadow.
        self.canvas.rect(cx - 7, 155, 14, 3, SAWDUST_DEEP);

        // Spinning unicycle wheel & tire.
        let tire = Color::rgb(0x22, 0x20, 0x2A);
        self.canvas.rect(cx - 6, wheel_y - 6, 12, 13, tire);
        self.canvas.rect(cx - 4, wheel_y - 4, 8, 9, SAWDUST_BASE);
        // Animated rotating wheel spokes.
        if (age / 2) % 2 == 0 {
            self.canvas.rect(cx, wheel_y - 4, 1, 9, TENT_CREAM);
            self.canvas.rect(cx - 4, wheel_y, 9, 1, TENT_CREAM);
        } else {
            for d in -3..=3i32 {
                self.canvas.px(cx + d, wheel_y + d, TENT_CREAM);
                self.canvas.px(cx + d, wheel_y - d, TENT_CREAM);
            }
        }
        self.canvas.rect(cx - 1, wheel_y - 1, 3, 3, TENT_GOLD);

        // Tall unicycle fork & saddle.
        self.canvas.rect(cx - 1, wheel_y - 18, 2, 18, TENT_RED);
        self.canvas.rect(cx - 4, wheel_y - 20, 8, 3, TENT_GOLD);

        // Acrobat seated on the unicycle.
        let suit = Color::rgb(0x20, 0xC8, 0xB8);
        let torso_y = wheel_y - 31;
        self.canvas.rect(cx - 4, torso_y, 8, 11, suit);
        self.canvas.rect(cx - 4, torso_y + 4, 8, 2, TENT_GOLD);
        // Head & feathered circus headband.
        self.canvas.rect(cx - 3, torso_y - 6, 6, 6, SKIN_TONES[1]);
        self.canvas.rect(cx - 3, torso_y - 7, 6, 2, TENT_RED);
        self.canvas.rect(cx - 1, torso_y - 10, 2, 3, TENT_GOLD);

        // Outstretched arms holding tall poles with spinning plates!
        let wobble = WAVE_16[(age as usize) % WAVE_16.len()] / 2;
        self.canvas.rect(cx - 13, torso_y + 2, 9, 2, suit);
        self.canvas.rect(cx + 4, torso_y + 2, 9, 2, suit);
        // Left & right spinning plate poles.
        for &(px, dir) in &[(cx - 13, 1i32), (cx + 13, -1i32)] {
            let py = torso_y - 14 + wobble * dir;
            self.canvas.rect(px, py, 1, 16, TENT_CREAM);
            // Spinning golden plate!
            self.canvas.rect(px - 4, py - 1, 9, 2, TENT_GOLD);
            self.canvas.rect(px - 2, py - 2, 5, 1, TENT_CREAM);
        }
    }

    /// Twin brass confetti cannons at the left & right edges of the Manege during the Grand Finale.
    fn draw_confetti_cannons(&mut self) {
        for &(cx, dir) in &[(42i32, 1i32), (278i32, -1i32)] {
            self.canvas.rect(cx - 4, 150, 8, 5, TENT_GOLD_DARK);
            self.canvas.rect(cx - 2, 144, 5, 7, TENT_GOLD);
            self.canvas.rect(cx + dir * 2, 141, 4, 4, TENT_RED);
            // Muzzle sparkle!
            if (self.frame / 2) % 2 == 0 {
                self.canvas
                    .rect(cx + dir * 5, 138, 3, 3, Color::rgb(0xFF, 0xFA, 0xB8));
            }
        }
    }

    /// 10. Floating spectator cheer bursts (`*`, `!`, ♥) rising above the grandstands.
    fn draw_cheer_bursts(&mut self, cheers: &[CheerBurst; MAX_CHEER_BURSTS]) {
        for burst in cheers {
            if !burst.is_active() {
                continue;
            }
            let x = i32::from(burst.x);
            let y = i32::from(burst.y) - (i32::from(burst.age) / 2);
            let color = FESTIVE_COLORS[(burst.color_idx as usize) % FESTIVE_COLORS.len()];

            match burst.icon {
                CheerIcon::Star => {
                    self.canvas.rect(x - 2, y, 5, 1, color);
                    self.canvas.rect(x, y - 2, 1, 5, color);
                    self.canvas.px(x, y, TENT_CREAM);
                }
                CheerIcon::Exclaim => {
                    self.canvas.rect(x, y - 3, 2, 4, color);
                    self.canvas.rect(x, y + 2, 2, 2, TENT_CREAM);
                }
                CheerIcon::Heart => {
                    let heart = Color::rgb(0xFF, 0x3E, 0x66);
                    self.canvas.px(x - 1, y - 1, heart);
                    self.canvas.px(x + 1, y - 1, heart);
                    self.canvas.rect(x - 2, y, 5, 2, heart);
                    self.canvas.rect(x - 1, y + 2, 3, 1, heart);
                    self.canvas.px(x, y + 3, heart);
                }
            }
        }
    }

    /// 11. Fluttering multi-color circus confetti pieces drifting across the big-top tent.
    fn draw_confetti(&mut self, confetti: &[ConfettiPiece; MAX_CONFETTI]) {
        for (idx, piece) in confetti.iter().enumerate() {
            if !piece.active {
                continue;
            }
            let x = piece.x_fp >> 8;
            let y = piece.y_fp >> 8;
            let color = FESTIVE_COLORS[(piece.color_idx as usize) % FESTIVE_COLORS.len()];
            let (w, h) = if ((self.frame as usize + idx) % 2) == 0 {
                (2, 1)
            } else {
                (1, 2)
            };
            self.canvas.rect(x, y, w, h, color);
        }
    }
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
