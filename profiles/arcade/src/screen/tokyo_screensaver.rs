//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap retro pixel-art renderer for the
//! Badger Arcade Tokyo Rain & Neon Ramen Stand screensaver:
//! - Rainy midnight indigo sky with distant Shinjuku skyline & elevated Shinkansen viaduct
//! - Narrow Tokyo neon alleyway buildings with glowing vertical Japanese signs & power lines
//! - Cozy warm-lit wooden ramen yatai (street stall) with swaying red chochin paper lanterns,
//!   fluttering crimson noren curtains, animated ramen chef, steaming broth pot & bowls, and
//!   a late-night customer on a wooden stool
//! - Playful stray alley cat & little Badger mascot visitor cameos sniffing the ramen counter,
//!   pedestrians walking past under colorful umbrellas, shimmering neon reflections on wet
//!   asphalt with puddle ripples, and slanted two-layer rain streaks.

use badger_compositor::{Color, Framebuffer};

use crate::screensaver::{VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
use crate::tokyo_screensaver::{AlleyEvent, ChefPose, PuddleRipple, SteamPuff, TokyoScene};

use super::screensaver::{scale_color, PixelCanvas};

/// 16-entry smooth integer wave (`-3..=3`) for lantern sway, noren flutter, and reflections.
const SWAY_16: [i32; 16] = [0, 1, 2, 3, 3, 3, 2, 1, 0, -1, -2, -3, -3, -3, -2, -1];

/// Deep rainy midnight Tokyo sky gradient (`y = 0..72`, 8 bands of 9 px).
const NIGHT_SKY: [Color; 8] = [
    Color::rgb(0x07, 0x09, 0x16), // Upper midnight indigo
    Color::rgb(0x0A, 0x0E, 0x20), // Deep rain cloud navy
    Color::rgb(0x0E, 0x14, 0x2B), // Wet night slate
    Color::rgb(0x13, 0x1A, 0x36), // City mist blue
    Color::rgb(0x19, 0x20, 0x42), // Shinjuku haze indigo
    Color::rgb(0x21, 0x24, 0x4C), // Distant neon violet haze
    Color::rgb(0x28, 0x26, 0x52), // Horizon magenta-indigo mist
    Color::rgb(0x2E, 0x28, 0x56), // Low alley glow
];

/// Colorful umbrella canopies for passing late-night pedestrians.
const UMBRELLA_COLORS: [(Color, Color); 4] = [
    (Color::rgb(0xF0, 0x34, 0x58), Color::rgb(0xFF, 0x8A, 0xA0)), // Crimson red
    (Color::rgb(0xF6, 0xC6, 0x2E), Color::rgb(0xFF, 0xEC, 0x8C)), // Warm taxi yellow
    (Color::rgb(0x24, 0xD8, 0xD2), Color::rgb(0x96, 0xFA, 0xF6)), // Electric teal
    (Color::rgb(0xE8, 0x58, 0xD8), Color::rgb(0xFF, 0xAE, 0xF6)), // Shibuya pink
];

/// Stateless per-frame pixel renderer for [`TokyoScene`].
pub(super) struct TokyoRenderer<'a, 'fb, F: Framebuffer> {
    canvas: &'a mut PixelCanvas<'fb, F>,
    frame: u32,
}

impl<'a, 'fb, F: Framebuffer> TokyoRenderer<'a, 'fb, F> {
    pub(super) const fn new(canvas: &'a mut PixelCanvas<'fb, F>, scene: &TokyoScene) -> Self {
        Self {
            canvas,
            frame: scene.frame(),
        }
    }

    pub(super) fn draw(&mut self, scene: &TokyoScene) {
        self.canvas.clear_black();
        self.draw_night_sky();
        self.draw_distant_skyline();
        self.draw_elevated_viaduct(scene.event());
        self.draw_alley_buildings();
        self.draw_power_lines();
        self.draw_wet_street(scene.ripples());
        self.draw_ramen_stall(scene.chef_pose(), scene.event());
        self.draw_steam_puffs(scene.steam(), scene.event());
        self.draw_counter_visitor(scene.event());
        self.draw_umbrella_pedestrian(scene.event());
        self.draw_rain_streaks();
    }

    fn draw_night_sky(&mut self) {
        let w = VIRTUAL_WIDTH as i32;
        for (i, &color) in NIGHT_SKY.iter().enumerate() {
            self.canvas.rect(0, (i as i32) * 9, w, 9, color);
        }
        // Dark rainy backdrop behind the alleyway down to street level.
        self.canvas.rect(0, 72, w, 74, Color::rgb(0x12, 0x15, 0x28));
    }

    fn draw_distant_skyline(&mut self) {
        // Silhouetted Shinjuku towers behind the elevated viaduct (`x = 68..252`).
        let towers: [(i32, i32, i32, Color); 9] = [
            (70, 22, 18, Color::rgb(0x14, 0x18, 0x30)),
            (86, 14, 22, Color::rgb(0x18, 0x1C, 0x38)),
            (106, 26, 16, Color::rgb(0x12, 0x16, 0x2C)),
            (122, 18, 24, Color::rgb(0x1A, 0x1E, 0x3C)),
            (148, 12, 20, Color::rgb(0x16, 0x1A, 0x34)),
            (170, 20, 26, Color::rgb(0x1C, 0x20, 0x40)),
            (198, 15, 22, Color::rgb(0x15, 0x19, 0x32)),
            (220, 24, 18, Color::rgb(0x19, 0x1D, 0x3A)),
            (236, 18, 18, Color::rgb(0x14, 0x18, 0x30)),
        ];

        for (idx, &(tx, ty, tw, col)) in towers.iter().enumerate() {
            self.canvas.rect(tx, ty, tw, 56 - ty, col);

            // Blinking red aviation warning light on taller rooftops.
            if idx % 2 == 1 {
                let blink = ((self.frame / 12) + idx as u32) % 3 == 0;
                let beacon = if blink {
                    Color::rgb(0xFF, 0x32, 0x48)
                } else {
                    Color::rgb(0x64, 0x18, 0x24)
                };
                self.canvas
                    .px(tx + tw / 2, ty - 2, Color::rgb(0x28, 0x30, 0x4A));
                self.canvas
                    .px(tx + tw / 2, ty - 1, Color::rgb(0x28, 0x30, 0x4A));
                self.canvas.px(tx + tw / 2, ty - 3, beacon);
            }

            // Lit distant skyscraper windows (warm amber + cool cyan).
            let mut wy = ty + 4;
            let mut row = 0usize;
            while wy < 48 {
                let mut wx = tx + 3;
                let mut col_i = 0usize;
                while wx < tx + tw - 3 {
                    let hash = (idx * 17 + row * 11 + col_i * 7) % 9;
                    if hash < 3 {
                        let win_col = if hash == 0 {
                            Color::rgb(0xE8, 0xBA, 0x62)
                        } else if hash == 1 {
                            Color::rgb(0x4E, 0xC8, 0xE8)
                        } else {
                            Color::rgb(0xD8, 0x64, 0xB8)
                        };
                        self.canvas.rect(wx, wy, 2, 2, win_col);
                    }
                    wx += 4;
                    col_i += 1;
                }
                wy += 5;
                row += 1;
            }
        }
    }

    fn draw_elevated_viaduct(&mut self, event: AlleyEvent) {
        let w = VIRTUAL_WIDTH as i32;
        // Concrete rail deck & guardrail across the mid-background (`y = 50..62`).
        self.canvas.rect(0, 58, w, 5, Color::rgb(0x22, 0x26, 0x3A));
        self.canvas.rect(0, 57, w, 1, Color::rgb(0x36, 0x3E, 0x58));
        self.canvas.rect(0, 63, w, 2, Color::rgb(0x14, 0x18, 0x28));

        // Viaduct support pillars.
        let mut px = 78;
        while px < 248 {
            self.canvas
                .rect(px, 64, 6, 16, Color::rgb(0x1A, 0x1E, 0x30));
            px += 42;
        }

        // Passing illuminated Shinkansen / Tokyo monorail when active!
        if let AlleyEvent::ElevatedTrain { x, from_left } = event {
            let train_y = 48;
            let car_count = 4;
            let car_w = 28;
            let gap = 2;
            let total_w = car_count * (car_w + gap);

            // Soft headlight beam cone ahead of the train.
            if from_left {
                let nose_x = x + total_w;
                self.canvas
                    .rect(nose_x, train_y + 3, 14, 4, Color::rgb(0x64, 0x7A, 0x8A));
                self.canvas
                    .rect(nose_x, train_y + 4, 24, 2, Color::rgb(0x46, 0x5A, 0x6E));
            } else {
                self.canvas
                    .rect(x - 14, train_y + 3, 14, 4, Color::rgb(0x64, 0x7A, 0x8A));
                self.canvas
                    .rect(x - 24, train_y + 4, 24, 2, Color::rgb(0x46, 0x5A, 0x6E));
            }

            for c in 0..car_count {
                let cx = x + c * (car_w + gap);
                // Sleek silver-white Shinkansen body with iconic electric blue stripe.
                self.canvas
                    .rect(cx, train_y, car_w, 9, Color::rgb(0xA8, 0xB8, 0xCC));
                self.canvas
                    .rect(cx, train_y, car_w, 1, Color::rgb(0xD6, 0xE2, 0xF0));
                self.canvas
                    .rect(cx, train_y + 7, car_w, 2, Color::rgb(0x1E, 0x7A, 0xD8));

                // Warm glowing passenger windows.
                let mut wx = cx + 3;
                while wx < cx + car_w - 4 {
                    self.canvas
                        .rect(wx, train_y + 2, 4, 4, Color::rgb(0xFF, 0xDF, 0x84));
                    wx += 6;
                }

                // Bright nose headlamp / red tail lamp.
                if (from_left && c == car_count - 1) || (!from_left && c == 0) {
                    let head_x = if from_left { cx + car_w - 2 } else { cx };
                    self.canvas
                        .rect(head_x, train_y + 4, 2, 2, Color::rgb(0xFF, 0xFA, 0xD4));
                }
                if (from_left && c == 0) || (!from_left && c == car_count - 1) {
                    let tail_x = if from_left { cx } else { cx + car_w - 2 };
                    self.canvas
                        .rect(tail_x, train_y + 5, 2, 2, Color::rgb(0xFF, 0x2E, 0x48));
                }
            }
        }
    }

    fn draw_alley_buildings(&mut self) {
        // Left alley building facade (`x = 0..74`, `y = 0..146`).
        self.canvas
            .rect(0, 0, 74, 146, Color::rgb(0x13, 0x16, 0x26));
        self.canvas
            .rect(68, 0, 6, 146, Color::rgb(0x1D, 0x22, 0x38));
        // Right alley building facade (`x = 246..320`, `y = 0..146`).
        self.canvas
            .rect(246, 0, 74, 146, Color::rgb(0x13, 0x16, 0x26));
        self.canvas
            .rect(246, 0, 6, 146, Color::rgb(0x1D, 0x22, 0x38));

        // Subtle AC units & pipes on alley walls.
        self.canvas
            .rect(52, 86, 14, 10, Color::rgb(0x28, 0x2E, 0x44));
        self.canvas.rect(54, 88, 6, 6, Color::rgb(0x16, 0x1A, 0x2A));
        self.canvas
            .rect(254, 92, 14, 10, Color::rgb(0x28, 0x2E, 0x44));
        self.canvas
            .rect(256, 94, 6, 6, Color::rgb(0x16, 0x1A, 0x2A));

        // Subtle occasional neon tube flicker on one sign.
        let flicker_dim = (self.frame % 97) == 0 || (self.frame % 97) == 2;

        // Left vertical neon signs: Hot Magenta, Electric Cyan, Warm Amber.
        self.draw_vertical_neon_sign(
            10,
            14,
            16,
            52,
            Color::rgb(0xFF, 0x2E, 0x9C),
            Color::rgb(0xFF, 0xB8, 0xE6),
            false,
        );
        self.draw_vertical_neon_sign(
            32,
            26,
            18,
            56,
            Color::rgb(0x14, 0xE4, 0xFF),
            Color::rgb(0xB8, 0xFA, 0xFF),
            flicker_dim,
        );
        self.draw_vertical_neon_sign(
            54,
            18,
            13,
            40,
            Color::rgb(0xFF, 0xA8, 0x24),
            Color::rgb(0xFF, 0xEA, 0xA8),
            false,
        );

        // Glowing warm izakaya window on lower left wall.
        self.canvas
            .rect(12, 98, 32, 26, Color::rgb(0x36, 0x20, 0x16));
        self.canvas
            .rect(14, 100, 28, 22, Color::rgb(0xD8, 0x7A, 0x28));
        // Wooden shoji lattice bars.
        self.canvas
            .rect(22, 100, 2, 22, Color::rgb(0x36, 0x20, 0x16));
        self.canvas
            .rect(32, 100, 2, 22, Color::rgb(0x36, 0x20, 0x16));
        self.canvas
            .rect(14, 110, 28, 2, Color::rgb(0x36, 0x20, 0x16));

        // Right vertical neon signs: Electric Cyan, Neon Rose, Acid Emerald.
        self.draw_vertical_neon_sign(
            254,
            12,
            14,
            44,
            Color::rgb(0xFF, 0x3C, 0x6E),
            Color::rgb(0xFF, 0xB8, 0xCC),
            false,
        );
        self.draw_vertical_neon_sign(
            274,
            22,
            18,
            58,
            Color::rgb(0x28, 0xF0, 0xB4),
            Color::rgb(0xB8, 0xFF, 0xEA),
            false,
        );
        self.draw_vertical_neon_sign(
            296,
            14,
            16,
            50,
            Color::rgb(0x9E, 0x54, 0xFF),
            Color::rgb(0xE0, 0xC4, 0xFF),
            false,
        );

        // Glowing blue-white Tokyo vending machine on lower right alley (`x = 266..302`, `y = 104..144`).
        self.canvas
            .rect(268, 106, 32, 38, Color::rgb(0x22, 0x34, 0x52));
        self.canvas
            .rect(270, 108, 28, 18, Color::rgb(0x88, 0xE6, 0xFF));
        // Tiny colorful drink cans inside vending display.
        let can_colors = [
            Color::rgb(0xFF, 0x3E, 0x50),
            Color::rgb(0x36, 0xC8, 0x64),
            Color::rgb(0xFF, 0xC4, 0x28),
            Color::rgb(0x28, 0x90, 0xFF),
        ];
        for row in 0..2 {
            for col in 0..4 {
                let cx = 272 + col * 6;
                let cy = 111 + row * 7;
                self.canvas
                    .rect(cx, cy, 4, 5, can_colors[(row * 2 + col) as usize % 4]);
            }
        }
        // Pickup slot at bottom of vending machine.
        self.canvas
            .rect(272, 132, 24, 8, Color::rgb(0x0E, 0x14, 0x22));
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_vertical_neon_sign(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        border_col: Color,
        glyph_col: Color,
        dimmed: bool,
    ) {
        let scale = if dimmed { 110 } else { 255 };
        let glow = scale_color(border_col, scale / 3);
        let border = scale_color(border_col, scale);
        let glyph = scale_color(glyph_col, scale);

        // Soft outer neon halo.
        self.canvas.rect(x - 1, y - 1, w + 2, h + 2, glow);
        // Sign housing & neon border.
        self.canvas.rect(x, y, w, h, Color::rgb(0x10, 0x12, 0x22));
        self.canvas.rect(x, y, w, 1, border);
        self.canvas.rect(x, y + h - 1, w, 1, border);
        self.canvas.rect(x, y, 1, h, border);
        self.canvas.rect(x + w - 1, y, 1, h, border);

        // Stylized Japanese katakana/kanji-inspired pixel glyphs stacked vertically.
        let mut gy = y + 4;
        let mut idx = 0i32;
        while gy + 7 < y + h - 2 {
            let gx = x + 3;
            let gw = (w - 6).max(4);
            match idx % 4 {
                0 => {
                    // Horizontal top + vertical stem + bottom bar (like ラ / 〒).
                    self.canvas.rect(gx, gy, gw, 1, glyph);
                    self.canvas.rect(gx + gw / 2, gy, 2, 6, glyph);
                    self.canvas.rect(gx + 1, gy + 3, gw - 2, 1, glyph);
                }
                1 => {
                    // Boxy kanji frame (like 口 / 日).
                    self.canvas.rect(gx + 1, gy, gw - 2, 1, glyph);
                    self.canvas.rect(gx + 1, gy + 5, gw - 2, 1, glyph);
                    self.canvas.rect(gx + 1, gy, 1, 6, glyph);
                    self.canvas.rect(gx + gw - 2, gy, 1, 6, glyph);
                    self.canvas.rect(gx + 2, gy + 3, gw - 4, 1, glyph);
                }
                2 => {
                    // Katakana-like diagonal sweep (like メ / ノ).
                    self.canvas.rect(gx + 1, gy + 1, gw - 2, 1, glyph);
                    self.canvas.rect(gx + gw - 3, gy, 2, 4, glyph);
                    self.canvas.rect(gx + 2, gy + 4, gw - 4, 2, glyph);
                }
                _ => {
                    // Stacked bars (like 三 / ニ).
                    self.canvas.rect(gx + 1, gy, gw - 2, 1, glyph);
                    self.canvas.rect(gx, gy + 3, gw, 1, glyph);
                    self.canvas.rect(gx + 1, gy + 5, gw - 2, 1, glyph);
                }
            }
            gy += 10;
            idx += 1;
        }
    }

    fn draw_power_lines(&mut self) {
        let sway = SWAY_16[((self.frame / 8) as usize) & 15] / 2;
        let wire_col = Color::rgb(0x0B, 0x0E, 0x1A);
        for x in 72..248 {
            let dx = x - 160;
            let sag = 10 - (dx * dx) / 850;
            self.canvas.px(x, 12 + sag + sway, wire_col);
            self.canvas.px(x, 22 + sag, wire_col);
        }
    }

    fn draw_wet_street(&mut self, ripples: &[PuddleRipple]) {
        let w = VIRTUAL_WIDTH as i32;
        // Dark wet asphalt base (`y = 144..180`).
        self.canvas.rect(
            0,
            144,
            w,
            (VIRTUAL_HEIGHT as i32) - 144,
            Color::rgb(0x0D, 0x10, 0x1E),
        );
        self.canvas.rect(0, 144, w, 2, Color::rgb(0x1C, 0x22, 0x36));

        // Vertical shimmering neon & warm lantern reflections across the wet pavement.
        let shimmer = SWAY_16[((self.frame / 3) as usize) & 15];
        let reflections: [(i32, i32, Color); 7] = [
            (12, 16, Color::rgb(0x9C, 0x20, 0x62)),  // Left magenta neon
            (34, 16, Color::rgb(0x12, 0x86, 0xA8)),  // Left cyan neon
            (88, 12, Color::rgb(0xB8, 0x30, 0x26)),  // Left red lantern
            (116, 88, Color::rgb(0x9E, 0x66, 0x24)), // Warm golden ramen stall glow
            (220, 12, Color::rgb(0xB8, 0x30, 0x26)), // Right red lantern
            (256, 16, Color::rgb(0xA4, 0x28, 0x4C)), // Right rose neon
            (276, 18, Color::rgb(0x1A, 0x9A, 0x78)), // Right emerald neon
        ];

        for (i, &(rx, rw, col)) in reflections.iter().enumerate() {
            let mut ry = 148;
            let mut band = 0i32;
            while ry < VIRTUAL_HEIGHT as i32 - 2 {
                let jitter = ((shimmer + band + i as i32) % 3) - 1;
                let fade = 190u16.saturating_sub(((ry - 148) as u16) * 4);
                self.canvas
                    .rect(rx + jitter, ry, rw, 2, scale_color(col, fade));
                ry += 4;
                band += 1;
            }
        }

        // Expanding concentric raindrop puddle ripples.
        for ripple in ripples {
            let r = ripple.radius();
            let col = scale_color(Color::rgb(0x9E, 0xD4, 0xF8), ripple.alpha());
            let cx = ripple.x();
            let cy = ripple.y();
            self.canvas.rect(cx - r, cy, r * 2, 1, col);
            if r >= 2 {
                self.canvas.rect(cx - r + 1, cy - 1, (r - 1) * 2, 1, col);
                self.canvas.rect(cx - r + 1, cy + 1, (r - 1) * 2, 1, col);
            }
        }
    }

    fn draw_ramen_stall(&mut self, chef_pose: ChefPose, event: AlleyEvent) {
        let sx = 86;
        let sw = 148;

        // Warm golden interior backdrop (extra glow during WokFlare).
        let flare_boost = matches!(event, AlleyEvent::WokFlare { .. });
        let interior_bg = if flare_boost {
            Color::rgb(0x6E, 0x42, 0x1A)
        } else {
            Color::rgb(0x52, 0x30, 0x14)
        };
        let wall_light = if flare_boost {
            Color::rgb(0xF6, 0xB8, 0x4E)
        } else {
            Color::rgb(0xD8, 0x94, 0x38)
        };

        // Wooden stall back & warm glowing interior (`x = 92..228`, `y = 82..144`).
        self.canvas.rect(sx + 6, 82, sw - 12, 62, interior_bg);
        self.canvas.rect(sx + 10, 86, sw - 20, 34, wall_light);

        // Warm menu wooden plaques hanging on the back wall.
        for i in 0..4 {
            let mx = sx + 18 + i * 12;
            self.canvas
                .rect(mx, 90, 7, 15, Color::rgb(0xF2, 0xDF, 0xB4));
            self.canvas
                .rect(mx + 2, 92, 3, 10, Color::rgb(0x2E, 0x1E, 0x14));
        }

        // Warm hanging pendant light bulb inside the stall.
        self.canvas
            .rect(159, 84, 2, 6, Color::rgb(0x24, 0x18, 0x10));
        self.canvas
            .rect(156, 90, 8, 3, Color::rgb(0xFF, 0xF4, 0xB8));

        // Animated Ramen Chef standing behind the counter (`cx = 160`).
        self.draw_ramen_chef(164, 96, chef_pose);

        // Simmering metallic tonkotsu broth pot on the counter burner (`x = 134..154`, `y = 109..121`).
        self.canvas
            .rect(134, 110, 20, 11, Color::rgb(0x76, 0x80, 0x8E));
        self.canvas
            .rect(136, 110, 16, 2, Color::rgb(0xB8, 0xC4, 0xD4));
        self.canvas
            .rect(135, 113, 4, 7, Color::rgb(0x98, 0xA4, 0xB4));
        // Subtle blue-orange gas flame under the pot.
        let flame = if (self.frame / 4) % 2 == 0 {
            Color::rgb(0x3C, 0xB8, 0xFF)
        } else {
            Color::rgb(0xFF, 0x9C, 0x2E)
        };
        self.canvas.rect(138, 121, 12, 1, flame);

        // Slanted Japanese tiled roof awning (`x = 80..240`, `y = 66..84`).
        for row in 0..16 {
            let expand = row / 2;
            let tile_col = if row % 3 == 0 {
                Color::rgb(0x2E, 0x36, 0x4E)
            } else {
                Color::rgb(0x1E, 0x24, 0x38)
            };
            self.canvas
                .rect(sx + 2 - expand, 66 + row, sw - 4 + expand * 2, 1, tile_col);
        }
        // Wooden awning fascia beam.
        self.canvas
            .rect(sx - 6, 81, sw + 12, 4, Color::rgb(0x5E, 0x38, 0x1E));
        self.canvas
            .rect(sx - 6, 81, sw + 12, 1, Color::rgb(0x8A, 0x56, 0x32));

        // Left & right wooden corner posts.
        self.canvas
            .rect(sx + 4, 85, 5, 61, Color::rgb(0x56, 0x32, 0x1A));
        self.canvas
            .rect(sx + sw - 9, 85, 5, 61, Color::rgb(0x56, 0x32, 0x1A));

        // Fluttering crimson Noren curtains hanging under the awning (`y = 85..97`).
        let noren_sway = SWAY_16[((self.frame / 6) as usize) & 15] / 2;
        for panel in 0..5 {
            let nx = sx + 12 + panel * 25;
            let nh = 12
                + if (panel + (self.frame as i32 / 10)) % 2 == 0 {
                    1
                } else {
                    0
                };
            self.canvas
                .rect(nx + noren_sway, 85, 22, nh, Color::rgb(0xA8, 0x1E, 0x2E));
            self.canvas
                .rect(nx + noren_sway, 85, 22, 2, Color::rgb(0x7C, 0x14, 0x22));
            // White circular Japanese crest emblem on each noren panel.
            self.canvas
                .rect(nx + 8 + noren_sway, 90, 6, 4, Color::rgb(0xF6, 0xEC, 0xDC));
            self.canvas
                .rect(nx + 9 + noren_sway, 91, 4, 2, Color::rgb(0xA8, 0x1E, 0x2E));
        }

        // Wooden ramen counter top (`y = 121..126`) and slatted wooden front base (`y = 126..145`).
        self.canvas
            .rect(sx + 2, 121, sw - 4, 5, Color::rgb(0xA8, 0x6E, 0x3B));
        self.canvas
            .rect(sx + 2, 121, sw - 4, 1, Color::rgb(0xD8, 0x9C, 0x5E));
        self.canvas
            .rect(sx + 6, 126, sw - 12, 19, Color::rgb(0x5A, 0x36, 0x1C));
        // Vertical wooden slats on stall front.
        let mut slat_x = sx + 12;
        while slat_x < sx + sw - 10 {
            self.canvas
                .rect(slat_x, 126, 2, 19, Color::rgb(0x42, 0x26, 0x12));
            slat_x += 10;
        }

        // Steaming ceramic ramen bowls & chopsticks on the wooden counter.
        self.draw_ramen_bowl(119, 117);
        self.draw_ramen_bowl(172, 117);
        // Red chopstick cup & ceramic sake bottle.
        self.canvas
            .rect(194, 115, 5, 6, Color::rgb(0xC8, 0x28, 0x30));
        self.canvas
            .rect(195, 112, 1, 3, Color::rgb(0xE8, 0xC8, 0x92));
        self.canvas
            .rect(197, 113, 1, 2, Color::rgb(0xE8, 0xC8, 0x92));
        self.canvas
            .rect(204, 116, 4, 5, Color::rgb(0xE6, 0xE2, 0xD6));
        self.canvas
            .rect(205, 114, 2, 2, Color::rgb(0xE6, 0xE2, 0xD6));

        // Wooden customer stools in front of the stall.
        for &stool_x in &[118, 158, 196] {
            self.canvas
                .rect(stool_x, 134, 14, 3, Color::rgb(0x96, 0x5E, 0x30));
            self.canvas
                .rect(stool_x + 2, 137, 2, 10, Color::rgb(0x64, 0x3C, 0x1E));
            self.canvas
                .rect(stool_x + 10, 137, 2, 10, Color::rgb(0x64, 0x3C, 0x1E));
        }

        // Cozy late-night customer sitting on the left stool enjoying steaming ramen.
        self.draw_customer(124, 106);

        // Twin glowing swaying red Chochin paper lanterns hanging on both corners.
        let lantern_sway = SWAY_16[((self.frame / 7) as usize) & 15] / 2;
        self.draw_chochin_lantern(sx - 2 + lantern_sway, 86);
        self.draw_chochin_lantern(sx + sw - 8 + lantern_sway, 86);
    }

    fn draw_ramen_chef(&mut self, cx: i32, cy: i32, pose: ChefPose) {
        let bob = if (self.frame / 8) % 2 == 0 { 0 } else { 1 };
        let head_y = cy + bob;

        // Dark indigo happi coat / apron torso.
        self.canvas
            .rect(cx - 8, head_y + 11, 16, 14, Color::rgb(0x20, 0x2C, 0x48));
        // White collar V-trim.
        self.canvas
            .rect(cx - 3, head_y + 11, 6, 3, Color::rgb(0xEE, 0xF0, 0xF4));

        // Chef's warm face & dark hair.
        self.canvas
            .rect(cx - 5, head_y + 2, 10, 9, Color::rgb(0xF0, 0xC2, 0x98));
        self.canvas
            .rect(cx - 5, head_y, 10, 3, Color::rgb(0x22, 0x1C, 0x24));
        // Iconic white Hachimaki chef headband with trailing knot.
        self.canvas
            .rect(cx - 6, head_y + 2, 12, 2, Color::rgb(0xF8, 0xF8, 0xFC));
        self.canvas
            .rect(cx + 6, head_y + 3, 2, 2, Color::rgb(0xE2, 0xE6, 0xF0));
        // Happy focused eyes & smile.
        self.canvas
            .px(cx - 2, head_y + 6, Color::rgb(0x24, 0x18, 0x14));
        self.canvas
            .px(cx + 2, head_y + 6, Color::rgb(0x24, 0x18, 0x14));
        self.canvas
            .rect(cx - 1, head_y + 9, 3, 1, Color::rgb(0xB8, 0x5E, 0x4A));

        // Animated arms based on current ChefPose.
        match pose {
            ChefPose::Stirring => {
                // Left arm reaching toward the simmering broth pot with wooden ladle.
                let stir = if (self.frame / 5) % 2 == 0 { 0 } else { 2 };
                self.canvas
                    .rect(cx - 14, head_y + 14, 6, 3, Color::rgb(0xF0, 0xC2, 0x98));
                self.canvas.rect(
                    cx - 16 + stir,
                    head_y + 10,
                    2,
                    8,
                    Color::rgb(0xC8, 0x90, 0x4A),
                );
            }
            ChefPose::LiftingNoodles => {
                // Raising golden steaming noodles high with chopsticks!
                self.canvas
                    .rect(cx - 12, head_y + 10, 4, 5, Color::rgb(0xF0, 0xC2, 0x98));
                self.canvas
                    .rect(cx - 15, head_y + 9, 6, 1, Color::rgb(0xE6, 0xC6, 0x86));
                self.canvas
                    .rect(cx - 14, head_y + 10, 3, 6, Color::rgb(0xFF, 0xDC, 0x62));
            }
            ChefPose::LadlingBroth => {
                // Ladling rich broth toward the counter bowls.
                self.canvas
                    .rect(cx + 8, head_y + 13, 6, 3, Color::rgb(0xF0, 0xC2, 0x98));
                self.canvas
                    .rect(cx + 12, head_y + 15, 3, 4, Color::rgb(0xD8, 0xA8, 0x54));
            }
            ChefPose::Nodding => {
                // Arms resting cheerfully on the counter.
                self.canvas
                    .rect(cx - 10, head_y + 16, 4, 3, Color::rgb(0xF0, 0xC2, 0x98));
                self.canvas
                    .rect(cx + 6, head_y + 16, 4, 3, Color::rgb(0xF0, 0xC2, 0x98));
            }
        }
    }

    fn draw_ramen_bowl(&mut self, x: i32, y: i32) {
        // Classic ceramic ramen bowl with golden broth & pink narutomaki garnish.
        self.canvas
            .rect(x, y + 1, 10, 3, Color::rgb(0xD6, 0x36, 0x32));
        self.canvas
            .rect(x + 1, y + 4, 8, 1, Color::rgb(0x9C, 0x20, 0x20));
        self.canvas
            .rect(x + 1, y, 8, 1, Color::rgb(0xF4, 0xC8, 0x54));
        self.canvas.px(x + 4, y, Color::rgb(0xFF, 0x98, 0xB4));
        self.canvas.px(x + 7, y, Color::rgb(0x4E, 0xC4, 0x52));
    }

    fn draw_customer(&mut self, cx: i32, cy: i32) {
        let nod = if (self.frame / 14) % 3 == 0 { 1 } else { 0 };
        // Silhouetted late-night salaryman / traveler in cozy trench coat sitting from behind.
        self.canvas
            .rect(cx - 5, cy + nod, 10, 9, Color::rgb(0x22, 0x1E, 0x28));
        self.canvas
            .rect(cx - 7, cy + 9, 14, 17, Color::rgb(0x30, 0x42, 0x58));
        // Scarf accent.
        self.canvas
            .rect(cx - 6, cy + 9, 12, 3, Color::rgb(0xC8, 0x46, 0x3C));
        // Legs dangling by the stool.
        self.canvas
            .rect(cx - 5, cy + 26, 4, 14, Color::rgb(0x1E, 0x24, 0x34));
        self.canvas
            .rect(cx + 1, cy + 26, 4, 14, Color::rgb(0x1E, 0x24, 0x34));
    }

    fn draw_chochin_lantern(&mut self, x: i32, y: i32) {
        // Warm soft halo behind the paper lantern.
        self.canvas
            .rect(x - 2, y + 1, 14, 16, Color::rgb(0x64, 0x1E, 0x18));
        // Top & bottom black wooden caps.
        self.canvas
            .rect(x + 2, y, 6, 2, Color::rgb(0x1C, 0x16, 0x16));
        self.canvas
            .rect(x + 2, y + 16, 6, 2, Color::rgb(0x1C, 0x16, 0x16));
        // Glowing red-orange chochin paper body with horizontal ribs.
        self.canvas
            .rect(x, y + 2, 10, 14, Color::rgb(0xF0, 0x38, 0x28));
        self.canvas
            .rect(x + 2, y + 3, 6, 12, Color::rgb(0xFF, 0x7A, 0x38));
        self.canvas
            .rect(x + 3, y + 5, 4, 8, Color::rgb(0xFF, 0xC8, 0x62));
        // Dark paper ribs.
        self.canvas
            .rect(x, y + 6, 10, 1, Color::rgb(0xA8, 0x22, 0x18));
        self.canvas
            .rect(x, y + 11, 10, 1, Color::rgb(0xA8, 0x22, 0x18));
    }

    fn draw_steam_puffs(&mut self, steam: &[SteamPuff], event: AlleyEvent) {
        let boost = if matches!(event, AlleyEvent::WokFlare { .. }) {
            40u16
        } else {
            0u16
        };
        for puff in steam {
            let alpha = puff.alpha().saturating_add(boost).min(255);
            let col = scale_color(Color::rgb(0xE8, 0xEE, 0xF8), alpha);
            self.canvas.rect(puff.x(), puff.y(), 3, 2, col);
            if alpha > 120 {
                self.canvas.px(puff.x() + 1, puff.y() - 1, col);
            }
        }
    }

    fn draw_counter_visitor(&mut self, event: AlleyEvent) {
        let AlleyEvent::CounterVisitor {
            age,
            max_age,
            is_badger,
        } = event
        else {
            return;
        };

        // Trot in from right alley (`x = 250 -> 212`), sit & sniff by the ramen stall, then trot away.
        let vx = if age < 25 {
            250 - ((age as i32) * 38) / 25
        } else if age > max_age - 25 {
            let out = (age - (max_age - 25)) as i32;
            212 + (out * 38) / 25
        } else {
            212
        };
        let vy = 136;
        let sniff_bob = if age >= 25 && age <= max_age - 25 && (self.frame / 6) % 2 == 0 {
            -1
        } else {
            0
        };

        if is_badger {
            // Cute little Badger OS mascot badger with iconic black-and-white facial stripes!
            self.canvas
                .rect(vx, vy + 3, 14, 8, Color::rgb(0x52, 0x56, 0x62));
            self.canvas
                .rect(vx + 2, vy + 2, 10, 2, Color::rgb(0x7E, 0x84, 0x92));
            // Head facing left toward the warm ramen stall.
            self.canvas.rect(
                vx - 5,
                vy + 1 + sniff_bob,
                8,
                6,
                Color::rgb(0xF2, 0xF4, 0xF8),
            );
            // Iconic black badger eye stripes.
            self.canvas.rect(
                vx - 4,
                vy + 2 + sniff_bob,
                6,
                2,
                Color::rgb(0x14, 0x16, 0x1E),
            );
            self.canvas
                .px(vx - 3, vy + 3 + sniff_bob, Color::rgb(0xFF, 0xE6, 0x84));
            // Little dark nose & stubby paws.
            self.canvas
                .px(vx - 6, vy + 4 + sniff_bob, Color::rgb(0x12, 0x12, 0x18));
            self.canvas
                .rect(vx + 1, vy + 10, 3, 2, Color::rgb(0x18, 0x1A, 0x22));
            self.canvas
                .rect(vx + 9, vy + 10, 3, 2, Color::rgb(0x18, 0x1A, 0x22));
        } else {
            // Cute ginger & cream Tokyo alley cat sitting & sniffing the ramen steam.
            self.canvas
                .rect(vx + 2, vy + 2, 10, 9, Color::rgb(0xE8, 0x8E, 0x3C));
            self.canvas
                .rect(vx + 3, vy + 6, 5, 5, Color::rgb(0xF8, 0xEC, 0xD8));
            // Cat head & pointy ears.
            self.canvas.rect(
                vx - 2,
                vy - 2 + sniff_bob,
                7,
                6,
                Color::rgb(0xE8, 0x8E, 0x3C),
            );
            self.canvas
                .px(vx - 2, vy - 3 + sniff_bob, Color::rgb(0xE8, 0x8E, 0x3C));
            self.canvas
                .px(vx + 3, vy - 3 + sniff_bob, Color::rgb(0xE8, 0x8E, 0x3C));
            self.canvas
                .px(vx - 1, vy + sniff_bob, Color::rgb(0x1A, 0x18, 0x18));
            // Gently curling tail.
            let tail_sway = if (self.frame / 8) % 2 == 0 { 0 } else { 1 };
            self.canvas.rect(
                vx + 12,
                vy + 4 + tail_sway,
                3,
                2,
                Color::rgb(0xE8, 0x8E, 0x3C),
            );
            self.canvas.rect(
                vx + 14,
                vy + 1 + tail_sway,
                2,
                4,
                Color::rgb(0xF8, 0xEC, 0xD8),
            );
        }
    }

    fn draw_umbrella_pedestrian(&mut self, event: AlleyEvent) {
        let AlleyEvent::UmbrellaWalk {
            x,
            from_left: _,
            color_idx,
        } = event
        else {
            return;
        };

        let (canopy, highlight) = UMBRELLA_COLORS[(color_idx as usize) % UMBRELLA_COLORS.len()];
        let step_bob = if (self.frame / 5) % 2 == 0 { 0 } else { 1 };
        let py = 122 + step_bob;

        // Pedestrian silhouette walking past in the rainy foreground alley.
        self.canvas
            .rect(x - 4, py + 12, 8, 16, Color::rgb(0x1C, 0x22, 0x34));
        let stride = if (self.frame / 5) % 2 == 0 { 2 } else { -2 };
        self.canvas
            .rect(x - 3 + stride, py + 28, 3, 10, Color::rgb(0x12, 0x16, 0x24));
        self.canvas
            .rect(x + 1 - stride, py + 28, 3, 10, Color::rgb(0x12, 0x16, 0x24));

        // Umbrella shaft.
        self.canvas
            .rect(x, py + 2, 1, 14, Color::rgb(0x88, 0x92, 0xA8));

        // Colorful glowing dome umbrella canopy.
        self.canvas.rect(x - 8, py + 2, 17, 3, canopy);
        self.canvas.rect(x - 11, py + 5, 23, 4, canopy);
        self.canvas.rect(x - 5, py, 11, 2, highlight);
        self.canvas.rect(x - 9, py + 5, 6, 1, highlight);
    }

    fn draw_rain_streaks(&mut self) {
        // Two deterministic depth layers of slanted Tokyo night rain streaks.
        let back_col = Color::rgb(0x46, 0x62, 0x8C);
        let front_col = Color::rgb(0x86, 0xB8, 0xE2);

        for i in 0..42i32 {
            let rx = ((i * 29 + (self.frame as i32) * 3) % (VIRTUAL_WIDTH as i32 + 16)) - 8;
            let ry = ((i * 47 + (self.frame as i32) * 9) % (VIRTUAL_HEIGHT as i32 + 12)) - 6;
            self.canvas.px(rx, ry, back_col);
            self.canvas.px(rx - 1, ry + 2, back_col);
            self.canvas.px(rx - 1, ry + 4, back_col);
        }

        for i in 0..24i32 {
            let rx = ((i * 43 + (self.frame as i32) * 5) % (VIRTUAL_WIDTH as i32 + 20)) - 10;
            let ry = ((i * 61 + (self.frame as i32) * 14) % (VIRTUAL_HEIGHT as i32 + 16)) - 8;
            self.canvas.px(rx, ry, front_col);
            self.canvas.px(rx - 1, ry + 2, front_col);
            self.canvas.px(rx - 2, ry + 5, front_col);
        }
    }
}
