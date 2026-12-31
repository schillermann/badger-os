//! Pure `#![no_std]`, zero-heap retro pixel-art (`320 × 180`) renderer for the Badger Arcade
//! Kirmes (German Funfair / Volksfest) screensaver:
//! - Twilight-to-midnight summer sky with twinkling stars, crescent moon, and sweeping spotlights
//! - Giant rotating illuminated Ferris wheel (*Riesenrad*) with 12 upright glowing gondolas
//! - Classic red-and-cream striped carousel (*Karussell*) with bobbing horses & freefall tower
//! - Illuminated background rollercoaster ridge (*Achterbahn*) and overhead fairy-light garlands
//! - Midway stalls (Zuckerwatte, Badger Prize Booth / Losbude, Bratwurst & Brezel grill with steam)
//! - Strolling visitors with cotton candy & balloons plus waving Badger mascot cameos.

use badger_compositor::{Color, Framebuffer};

use crate::kirmes_screensaver::{GrillPuff, KirmesEvent, KirmesScene, MidwayVisitor, VisitorProp};
use crate::screensaver::{VIRTUAL_HEIGHT, VIRTUAL_WIDTH};

use super::screensaver::{scale_color, PixelCanvas};

/// Deep twilight-to-midnight fairground night sky gradient (`y = 0..112`, 8 bands of 14 px).
const SKY_BANDS: [Color; 8] = [
    Color::rgb(0x07, 0x08, 0x18),
    Color::rgb(0x0A, 0x0C, 0x22),
    Color::rgb(0x0F, 0x11, 0x2E),
    Color::rgb(0x16, 0x16, 0x3C),
    Color::rgb(0x1E, 0x1A, 0x46),
    Color::rgb(0x28, 0x1E, 0x4C),
    Color::rgb(0x34, 0x22, 0x4E),
    Color::rgb(0x40, 0x26, 0x4C),
];

/// Twinkling summer night stars `(x, y, phase)`.
const STARS: [(i32, i32, u32); 20] = [
    (12, 10, 0),
    (36, 20, 4),
    (62, 8, 9),
    (96, 14, 2),
    (128, 10, 7),
    (152, 22, 11),
    (176, 12, 5),
    (204, 18, 13),
    (234, 9, 3),
    (262, 20, 8),
    (294, 12, 14),
    (310, 28, 6),
    (22, 38, 10),
    (142, 36, 1),
    (194, 34, 12),
    (248, 36, 4),
    (168, 48, 9),
    (216, 46, 2),
    (132, 56, 7),
    (306, 48, 15),
];

/// 64-step unit circle cosine table scaled by 256 (`cos(2π·i/64) * 256`).
const COS_64: [i32; 64] = [
    256, 255, 251, 245, 237, 226, 213, 198, 181, 162, 142, 121, 98, 74, 50, 25, 0, -25, -50, -74,
    -98, -121, -142, -162, -181, -198, -213, -226, -237, -245, -251, -255, -256, -255, -251, -245,
    -237, -226, -213, -198, -181, -162, -142, -121, -98, -74, -50, -25, 0, 25, 50, 74, 98, 121,
    142, 162, 181, 198, 213, 226, 237, 245, 251, 255,
];

/// Festive fairground marquee & fairy-light bulb palette.
const BULB_PALETTE: [Color; 6] = [
    Color::rgb(0xFF, 0xD8, 0x38), // Warm Gold
    Color::rgb(0xFF, 0x3B, 0x62), // Ruby Red
    Color::rgb(0x28, 0xEE, 0xFF), // Electric Cyan
    Color::rgb(0x4C, 0xFF, 0x7A), // Emerald Green
    Color::rgb(0xFF, 0x66, 0xDC), // Cotton-Candy Pink
    Color::rgb(0xFF, 0x8E, 0x26), // Warm Amber
];

/// Gondola shell colors for the 12 Ferris wheel cabins.
const GONDOLA_COLORS: [Color; 6] = [
    Color::rgb(0xE8, 0x30, 0x52),
    Color::rgb(0x24, 0xB8, 0xE8),
    Color::rgb(0xF5, 0xB8, 0x24),
    Color::rgb(0x36, 0xC8, 0x6A),
    Color::rgb(0xD8, 0x44, 0xC4),
    Color::rgb(0xFF, 0x72, 0x28),
];

/// Visitor jacket colors for the strolling fairground crowd.
const VISITOR_JACKETS: [Color; 6] = [
    Color::rgb(0xE6, 0x3E, 0x5A),
    Color::rgb(0x2C, 0x9C, 0xE8),
    Color::rgb(0xF0, 0xB4, 0x28),
    Color::rgb(0x38, 0xB8, 0x6E),
    Color::rgb(0xB8, 0x52, 0xE0),
    Color::rgb(0xF0, 0x70, 0x34),
];

/// Precomputed 12-ray unit circle directions for Volksfest sparkler bursts.
const SPARK_DIRS_12: [(i32, i32); 12] = [
    (256, 0),
    (222, 128),
    (128, 222),
    (0, 256),
    (-128, 222),
    (-222, 128),
    (-256, 0),
    (-222, -128),
    (-128, -222),
    (0, -256),
    (128, -222),
    (222, -128),
];

#[inline]
const fn cos64(idx: usize) -> i32 {
    COS_64[idx & 63]
}

#[inline]
const fn sin64(idx: usize) -> i32 {
    COS_64[idx.wrapping_sub(16) & 63]
}

/// Stateless per-frame pixel renderer for [`KirmesScene`].
pub(super) struct KirmesRenderer<'a, 'fb, F: Framebuffer> {
    canvas: &'a mut PixelCanvas<'fb, F>,
    frame: u32,
}

impl<'a, 'fb, F: Framebuffer> KirmesRenderer<'a, 'fb, F> {
    pub(super) const fn new(canvas: &'a mut PixelCanvas<'fb, F>, scene: &KirmesScene) -> Self {
        Self {
            canvas,
            frame: scene.frame(),
        }
    }

    pub(super) fn draw(&mut self, scene: &KirmesScene) {
        self.canvas.clear_black();
        self.draw_sky_and_spotlights();
        self.draw_coaster_ridge(scene.active_event());
        if let Some(KirmesEvent::SparklerBurst {
            cx,
            cy,
            age,
            palette,
        }) = scene.active_event()
        {
            self.draw_sparkler_burst(cx, cy, age, palette);
        }
        self.draw_ferris_wheel();
        self.draw_carousel();
        self.draw_drop_tower(scene.drop_tower_height());
        self.draw_string_lights();
        self.draw_midway_stalls(scene.grill_puffs());
        self.draw_midway_ground();
        self.draw_visitors(scene.visitors());
        match scene.active_event() {
            Some(KirmesEvent::BadgerStroll {
                x,
                from_left,
                wave_ticks,
            }) => self.draw_badger_mascot(x, from_left, wave_ticks),
            Some(KirmesEvent::BalloonRelease { base_x, y, age }) => {
                self.draw_balloon_cluster(base_x, y, age);
            }
            _ => {}
        }
    }

    fn draw_sky_and_spotlights(&mut self) {
        for (i, &color) in SKY_BANDS.iter().enumerate() {
            self.canvas
                .rect(0, (i as i32) * 14, VIRTUAL_WIDTH as i32, 14, color);
        }

        // Warm fairground horizon glow (`y = 104..122`).
        self.canvas.rect(
            0,
            104,
            VIRTUAL_WIDTH as i32,
            18,
            Color::rgb(0x4C, 0x28, 0x4A),
        );

        // Sweeping fairground searchlight beams rising from behind the rides.
        let sweep_a = ((self.frame / 2) as usize) & 63;
        let sweep_b = ((self.frame / 2 + 24) as usize) & 63;
        let dx_a = (cos64(sweep_a) * 44) / 256;
        let dx_b = (cos64(sweep_b) * 48) / 256;
        for step in 0..48 {
            let y = 106 - step * 2;
            if y < 0 {
                break;
            }
            let width = 2 + step / 7;
            let xa = 148 + (dx_a * step) / 28;
            let xb = 212 + (dx_b * step) / 28;
            let c_a = if step < 26 {
                Color::rgb(0x36, 0x48, 0x6A)
            } else {
                Color::rgb(0x22, 0x30, 0x4E)
            };
            let c_b = if step < 26 {
                Color::rgb(0x4E, 0x32, 0x5C)
            } else {
                Color::rgb(0x32, 0x22, 0x44)
            };
            self.canvas.rect(xa - width / 2, y, width, 2, c_a);
            self.canvas.rect(xb - width / 2, y, width, 2, c_b);
        }

        // Twinkling stars in upper night sky.
        for &(sx, sy, phase) in &STARS {
            let twinkle = (self.frame / 5 + phase) % 10;
            let color = match twinkle {
                0 => Color::rgb(0xFF, 0xFA, 0xE2),
                1 | 2 => Color::rgb(0xB8, 0xC8, 0xF0),
                _ => Color::rgb(0x66, 0x72, 0xA4),
            };
            self.canvas.px(sx, sy, color);
        }

        // Warm golden crescent moon on upper right sky (`x = 248, y = 16`).
        let moon = Color::rgb(0xFF, 0xEA, 0x9C);
        self.canvas.rect(246, 14, 7, 7, moon);
        self.canvas.rect(247, 13, 5, 9, moon);
        self.canvas.rect(245, 15, 9, 5, moon);
        // Bite out the crescent shadow using the matching sky band color.
        self.canvas.rect(249, 13, 5, 6, SKY_BANDS[1]);
        self.canvas.rect(250, 14, 5, 5, SKY_BANDS[1]);
    }

    /// Background rollercoaster track height `y` for a given `x` (`0..320`).
    #[inline]
    fn coaster_y(x: i32) -> i32 {
        let idx = ((x.clamp(0, 320) * 64) / 140) as usize;
        92 + (sin64(idx) * 14) / 256
    }

    fn draw_coaster_ridge(&mut self, active_event: Option<KirmesEvent>) {
        let track_steel = Color::rgb(0x36, 0x3C, 0x62);
        let pillar_color = Color::rgb(0x26, 0x2A, 0x4A);

        // Support pillars every 16 px.
        let mut px = 8;
        while px < VIRTUAL_WIDTH as i32 {
            let ty = Self::coaster_y(px);
            self.canvas.rect(px, ty, 2, 122 - ty, pillar_color);
            px += 16;
        }

        // Sinusoidal rollercoaster rail + chasing neon track bulbs.
        let mut x = 0;
        while x < VIRTUAL_WIDTH as i32 {
            let ty = Self::coaster_y(x);
            self.canvas.rect(x, ty, 2, 2, track_steel);
            if (x % 8) == 0 {
                let bulb_idx = ((x as u32 / 8) + self.frame / 4) as usize % BULB_PALETTE.len();
                self.canvas
                    .px(x, ty - 1, scale_color(BULB_PALETTE[bulb_idx], 190));
            }
            x += 2;
        }

        // Illuminated 4-car rollercoaster train when active!
        if let Some(KirmesEvent::RollercoasterPass {
            x: head_x,
            from_left,
        }) = active_event
        {
            let dir = if from_left { -1 } else { 1 };
            for car in 0..4 {
                let cx = head_x + dir * car * 9;
                if cx < -10 || cx > VIRTUAL_WIDTH as i32 + 10 {
                    continue;
                }
                let cy = Self::coaster_y(cx) - 4;
                let car_color = GONDOLA_COLORS[(car as usize) % GONDOLA_COLORS.len()];
                self.canvas.rect(cx - 3, cy, 7, 4, car_color);
                self.canvas
                    .rect(cx - 2, cy - 1, 5, 1, Color::rgb(0xFF, 0xF0, 0xB8));
                // Glowing headlight on the lead car.
                if car == 0 {
                    let hl_x = if from_left { cx + 4 } else { cx - 5 };
                    self.canvas
                        .rect(hl_x, cy + 1, 2, 2, Color::rgb(0xFF, 0xFA, 0xC4));
                }
            }
        }
    }

    fn draw_sparkler_burst(&mut self, cx: i32, cy: i32, age: u16, palette: u8) {
        let primary = BULB_PALETTE[(palette as usize) % BULB_PALETTE.len()];
        let secondary = BULB_PALETTE[((palette as usize) + 1) % BULB_PALETTE.len()];
        let age_i = i32::from(age);
        let dist = (age_i * (80 - age_i)) / 42;
        let gravity = (age_i * age_i) / 48;
        let brightness: u16 = if age < 22 {
            256
        } else {
            ((40u16.saturating_sub(age)) * 256) / 18
        };

        if age <= 3 {
            let r = 3 - age_i;
            self.canvas.rect(
                cx - r,
                cy - r,
                r * 2 + 1,
                r * 2 + 1,
                Color::rgb(0xFF, 0xFF, 0xE8),
            );
        }

        for (idx, &(dx, dy)) in SPARK_DIRS_12.iter().enumerate() {
            let base = if idx % 2 == 0 { primary } else { secondary };
            let sx = cx + (dx * dist) / 256;
            let sy = cy + (dy * dist) / 256 + gravity;
            let tx = cx + (dx * (dist - 3).max(0)) / 256;
            let ty = cy + (dy * (dist - 3).max(0)) / 256 + gravity;
            self.canvas.px(tx, ty, scale_color(base, brightness / 2));
            self.canvas.rect(
                sx,
                sy,
                if age < 14 { 2 } else { 1 },
                if age < 14 { 2 } else { 1 },
                scale_color(base, brightness),
            );
        }
    }

    fn draw_ferris_wheel(&mut self) {
        let cx = 82;
        let cy = 68;
        let radius = 42;
        let inner_r = 25;
        let angle_base = ((self.frame / 2) as usize) & 63;

        // Steel A-frame support legs down to the fairground base (`y = 118`).
        let leg_color = Color::rgb(0x3A, 0x42, 0x62);
        let leg_hi = Color::rgb(0x5C, 0x66, 0x8A);
        for dy in 0..52 {
            let spread = 4 + (dy * 24) / 52;
            self.canvas.rect(cx - spread, cy + dy, 3, 1, leg_color);
            self.canvas.rect(cx + spread - 2, cy + dy, 3, 1, leg_color);
            if dy % 2 == 0 {
                self.canvas.px(cx - spread + 1, cy + dy, leg_hi);
                self.canvas.px(cx + spread - 1, cy + dy, leg_hi);
            }
        }
        // Horizontal boarding platform bar.
        self.canvas
            .rect(cx - 32, 115, 64, 4, Color::rgb(0x48, 0x4E, 0x72));

        // 12 rotating spokes + illuminated inner/outer rings.
        let spoke_color = Color::rgb(0x70, 0x7E, 0xA8);
        for spoke in 0..12 {
            let a = (angle_base + (spoke * 64) / 12) & 63;
            let dx = cos64(a);
            let dy = sin64(a);
            // Draw dotted/solid spoke line from hub to rim.
            for r in (4..=radius).step_by(2) {
                let x = cx + (dx * r) / 256;
                let y = cy + (dy * r) / 256;
                let col = if r == inner_r || r == radius - 2 {
                    BULB_PALETTE[(spoke + (self.frame as usize / 6)) % BULB_PALETTE.len()]
                } else {
                    spoke_color
                };
                self.canvas.px(x, y, col);
            }
        }

        // Chasing neon rim ring (32 points around circumference).
        for step in 0..32 {
            let a = (angle_base + step * 2) & 63;
            let rx = cx + (cos64(a) * radius) / 256;
            let ry = cy + (sin64(a) * radius) / 256;
            let ix = cx + (cos64(a) * inner_r) / 256;
            let iy = cy + (sin64(a) * inner_r) / 256;
            let rim_col = if ((step + (self.frame as usize / 3)) % 2) == 0 {
                Color::rgb(0xFF, 0xE2, 0x6A)
            } else {
                BULB_PALETTE[(step + (self.frame as usize / 5)) % BULB_PALETTE.len()]
            };
            self.canvas.rect(rx, ry, 2, 2, rim_col);
            self.canvas.px(
                ix,
                iy,
                scale_color(
                    BULB_PALETTE[(step + 2 + (self.frame as usize / 4)) % BULB_PALETTE.len()],
                    210,
                ),
            );
        }

        // 12 upright hanging passenger gondolas!
        for spoke in 0..12 {
            let a = (angle_base + (spoke * 64) / 12) & 63;
            let gx = cx + (cos64(a) * radius) / 256;
            let gy = cy + (sin64(a) * radius) / 256;
            let shell = GONDOLA_COLORS[spoke % GONDOLA_COLORS.len()];
            // Hanger pin
            self.canvas.px(gx, gy + 1, Color::rgb(0xD8, 0xDE, 0xEC));
            // Cabin roof & body (always hangs upright!)
            self.canvas.rect(gx - 3, gy + 2, 7, 2, shell);
            self.canvas
                .rect(gx - 2, gy + 4, 5, 2, Color::rgb(0xFF, 0xF2, 0xA8)); // Warm lit window
            self.canvas.rect(gx - 3, gy + 6, 7, 2, shell);
        }

        // Glowing golden hub star at the Ferris wheel center.
        let hub_pulse = if (self.frame / 6) % 2 == 0 {
            Color::rgb(0xFF, 0xF4, 0x9E)
        } else {
            Color::rgb(0xFF, 0xB8, 0x30)
        };
        self.canvas
            .rect(cx - 4, cy - 4, 9, 9, Color::rgb(0xD6, 0x32, 0x5E));
        self.canvas.rect(cx - 3, cy - 3, 7, 7, hub_pulse);
        self.canvas
            .rect(cx - 1, cy - 1, 3, 3, Color::rgb(0xFF, 0xFF, 0xFF));
    }

    fn draw_carousel(&mut self) {
        let left = 186;
        let width = 70;
        let center_x = left + width / 2;
        let base_y = 122;

        // Back wall warm golden glow inside the carousel stage.
        self.canvas
            .rect(left + 6, 98, width - 12, 22, Color::rgb(0x4A, 0x26, 0x3A));
        // Center mirror column.
        self.canvas
            .rect(center_x - 5, 96, 10, 24, Color::rgb(0xE8, 0xA8, 0x32));
        self.canvas
            .rect(center_x - 3, 96, 6, 24, Color::rgb(0xFF, 0xDC, 0x72));

        // 4 animated painted carousel horses gliding across & bobbing on brass poles!
        let horse_colors = [
            Color::rgb(0xFF, 0xF6, 0xE8),
            Color::rgb(0xF5, 0x8A, 0xB8),
            Color::rgb(0x64, 0xDC, 0xFF),
            Color::rgb(0xFF, 0xD2, 0x5A),
        ];
        for (h, &horse_color) in horse_colors.iter().enumerate() {
            let phase = ((self.frame as usize) * 2 + h * 16) & 63;
            let offset_x = (cos64(phase) * 25) / 256;
            let hx = center_x + offset_x;
            let bob = (sin64((phase * 2) & 63) * 3) / 256;
            let hy = 109 + bob;

            // Brass pole from canopy to platform.
            self.canvas
                .rect(hx, 96, 1, 24, Color::rgb(0xF5, 0xCA, 0x4C));

            // Painted horse silhouette (only brightly lit when on the front half).
            let on_front = sin64(phase) >= -40;
            let col = if on_front {
                horse_color
            } else {
                scale_color(horse_color, 130)
            };
            self.canvas.rect(hx - 4, hy, 8, 4, col); // Body
            self.canvas.rect(hx + 2, hy - 3, 3, 4, col); // Neck/head
            self.canvas
                .rect(hx - 2, hy + 1, 4, 2, Color::rgb(0xD8, 0x2A, 0x4C)); // Saddle
            self.canvas.px(hx - 3, hy + 4, col); // Back leg
            self.canvas.px(hx + 2, hy + 4, col); // Front leg
        }

        // Striped conical dome canopy (`y = 76..94`).
        let red = Color::rgb(0xE8, 0x2A, 0x4A);
        let cream = Color::rgb(0xFF, 0xF2, 0xD8);
        for row in 0..18 {
            let half_w = 4 + (row * (width / 2 - 2)) / 17;
            let y = 76 + row;
            for x in (center_x - half_w)..(center_x + half_w) {
                let stripe = ((x - center_x + half_w) / 6) % 2;
                self.canvas.px(x, y, if stripe == 0 { red } else { cream });
            }
        }
        // Golden pinnacle finial & tiny waving pennant at the top.
        self.canvas
            .rect(center_x - 1, 70, 2, 6, Color::rgb(0xFF, 0xD4, 0x38));
        let flag_wave = if (self.frame / 6) % 2 == 0 { 0 } else { 1 };
        self.canvas.rect(
            center_x + 1,
            70 + flag_wave,
            5,
            2,
            Color::rgb(0xFF, 0x3B, 0x62),
        );

        // Illuminated frieze marquee with chasing bulbs (`y = 93..98`).
        self.canvas
            .rect(left + 1, 93, width - 2, 5, Color::rgb(0x32, 0x1A, 0x44));
        for bx in (left + 3..left + width - 3).step_by(5) {
            let lit = (((bx as u32) / 5 + self.frame / 3) % 2) == 0;
            self.canvas.rect(
                bx,
                94,
                2,
                2,
                if lit {
                    Color::rgb(0xFF, 0xEA, 0x64)
                } else {
                    Color::rgb(0xFF, 0x52, 0x8A)
                },
            );
        }

        // Raised circular base platform.
        self.canvas.rect(
            left + 2,
            base_y - 2,
            width - 4,
            4,
            Color::rgb(0xC8, 0x2C, 0x4C),
        );
        self.canvas.rect(
            left + 4,
            base_y - 1,
            width - 8,
            2,
            Color::rgb(0xFF, 0xD4, 0x58),
        );
    }

    fn draw_drop_tower(&mut self, height_offset: i32) {
        let tx = 290;
        let top_y = 24;
        let base_y = 122;

        // Vertical steel lattice mast.
        self.canvas.rect(
            tx - 4,
            top_y,
            9,
            base_y - top_y,
            Color::rgb(0x2A, 0x30, 0x4E),
        );
        self.canvas.rect(
            tx - 2,
            top_y,
            5,
            base_y - top_y,
            Color::rgb(0x18, 0x1C, 0x34),
        );

        // Chasing vertical neon light ladder along the tower!
        for y in (top_y + 4..base_y - 4).step_by(5) {
            let idx = ((y as u32 / 5) + self.frame / 2) as usize % BULB_PALETTE.len();
            let col = BULB_PALETTE[idx];
            self.canvas.px(tx - 3, y, col);
            self.canvas.px(tx + 3, y, col);
        }

        // Glowing neon crown at tower top.
        let crown_col = if (self.frame / 4) % 2 == 0 {
            Color::rgb(0x28, 0xF0, 0xFF)
        } else {
            Color::rgb(0xFF, 0xD8, 0x38)
        };
        self.canvas
            .rect(tx - 6, top_y - 3, 13, 4, Color::rgb(0xE8, 0x2E, 0x62));
        self.canvas.rect(tx - 4, top_y - 5, 9, 3, crown_col);
        self.canvas
            .rect(tx - 1, top_y - 8, 3, 3, Color::rgb(0xFF, 0xFF, 0xFF));

        // Rising/dropping illuminated passenger ring carriage!
        let car_y = (base_y - 10) - height_offset;
        let at_summit = height_offset >= 72;
        let ring_col = if at_summit && (self.frame / 2) % 2 == 0 {
            Color::rgb(0xFF, 0x3B, 0x4E)
        } else {
            Color::rgb(0xFF, 0xE0, 0x4A)
        };
        self.canvas
            .rect(tx - 9, car_y, 19, 5, Color::rgb(0xE8, 0x38, 0x5A));
        self.canvas.rect(tx - 8, car_y + 1, 17, 2, ring_col);
        // Tiny silhouettes of thrilled riders.
        for rx in [tx - 6, tx - 2, tx + 2, tx + 6] {
            self.canvas
                .rect(rx, car_y - 2, 2, 2, Color::rgb(0x16, 0x16, 0x24));
        }
    }

    fn draw_string_lights(&mut self) {
        // Two gently sagging catenary fairy-light garlands across the midway.
        let wire = Color::rgb(0x30, 0x28, 0x46);
        let mut x = 0;
        while x < VIRTUAL_WIDTH as i32 {
            // Left garland: x = 0..160, Right garland: x = 160..320.
            let local = (x % 160) - 80;
            let sag = 14 - (local * local) / 480;
            let y = 96 + sag;
            self.canvas.px(x, y, wire);
            if (x % 9) == 0 {
                let idx = ((x as u32 / 9) + self.frame / 8) as usize % BULB_PALETTE.len();
                let col = BULB_PALETTE[idx];
                self.canvas.rect(x, y + 1, 2, 2, col);
                self.canvas.px(x, y + 3, scale_color(col, 110));
            }
            x += 1;
        }
    }

    fn draw_midway_stalls(&mut self, grill_puffs: &[GrillPuff]) {
        // 1. Left Stall: Zuckerwatte & Gebrannte Mandeln (`x = 12..82, y = 114..148`).
        self.draw_striped_stall(
            12,
            114,
            70,
            34,
            Color::rgb(0xFF, 0x5E, 0xAE),
            Color::rgb(0xFF, 0xF4, 0xF8),
            Color::rgb(0x6E, 0x26, 0x52),
        );
        // Fluffy glowing pink/blue cotton candy puffs displayed in the stall window.
        let puff_bob = if (self.frame / 10) % 2 == 0 { 0 } else { 1 };
        for (px, col) in [
            (24, Color::rgb(0xFF, 0x86, 0xC8)),
            (34, Color::rgb(0x78, 0xE6, 0xFF)),
            (44, Color::rgb(0xFF, 0x9C, 0xD4)),
            (66, Color::rgb(0xFF, 0xD6, 0x62)),
        ] {
            self.canvas.rect(px, 130 + puff_bob, 6, 5, col);
            self.canvas
                .rect(px + 2, 135 + puff_bob, 2, 4, Color::rgb(0xF5, 0xE8, 0xD0));
        }

        // 2. Center Stall: Badger Losbude / Prize Booth (`x = 116..204, y = 110..148`).
        self.draw_striped_stall(
            116,
            110,
            88,
            38,
            Color::rgb(0x1E, 0x6E, 0xE8),
            Color::rgb(0xFF, 0xD4, 0x38),
            Color::rgb(0x28, 0x2A, 0x58),
        );
        // Blinking marquee signboard above the Badger Prize Booth.
        self.canvas
            .rect(126, 102, 68, 9, Color::rgb(0x24, 0x16, 0x42));
        self.canvas
            .rect(128, 104, 64, 5, Color::rgb(0xD8, 0x26, 0x58));
        for bx in (128..192).step_by(6) {
            let lit = (((bx as u32) / 6 + self.frame / 4) % 2) == 0;
            self.canvas.px(
                bx,
                103,
                if lit {
                    Color::rgb(0xFF, 0xF0, 0x70)
                } else {
                    Color::rgb(0xFF, 0x64, 0x98)
                },
            );
            self.canvas.px(
                bx + 2,
                109,
                if !lit {
                    Color::rgb(0x38, 0xF2, 0xFF)
                } else {
                    Color::rgb(0xFF, 0xD8, 0x48)
                },
            );
        }
        // Dangling prize plushies inside the booth (including a tiny pixel Badger plushie!).
        for (px, col) in [
            (126, Color::rgb(0xFF, 0x78, 0x9A)),
            (140, Color::rgb(0x52, 0xE0, 0x96)),
            (178, Color::rgb(0xFF, 0xC8, 0x44)),
            (190, Color::rgb(0x88, 0xA8, 0xFF)),
        ] {
            self.canvas.rect(px, 124, 6, 7, col);
            self.canvas.px(px + 1, 126, Color::rgb(0x18, 0x18, 0x24));
            self.canvas.px(px + 4, 126, Color::rgb(0x18, 0x18, 0x24));
        }
        // Center hanging Badger plushie prize!
        self.canvas
            .rect(156, 124, 8, 7, Color::rgb(0xF4, 0xF6, 0xFC));
        self.canvas
            .rect(157, 124, 2, 6, Color::rgb(0x20, 0x22, 0x2E));
        self.canvas
            .rect(161, 124, 2, 6, Color::rgb(0x20, 0x22, 0x2E));
        self.canvas
            .rect(159, 128, 2, 2, Color::rgb(0x18, 0x18, 0x24));

        // Friendly booth vendor behind the counter waving slightly.
        let wave = if (self.frame / 12) % 2 == 0 { 0 } else { -1 };
        self.canvas
            .rect(156, 132, 8, 6, Color::rgb(0xF5, 0xC8, 0x9E));
        self.canvas
            .rect(154, 138, 12, 5, Color::rgb(0xE8, 0x3A, 0x56));
        self.canvas
            .rect(166, 135 + wave, 3, 4, Color::rgb(0xF5, 0xC8, 0x9E));

        // 3. Right Stall: Bratwurst & Brezel Grill (`x = 224..304, y = 114..148`).
        self.draw_striped_stall(
            224,
            114,
            80,
            34,
            Color::rgb(0xDC, 0x34, 0x2A),
            Color::rgb(0xFF, 0xC8, 0x42),
            Color::rgb(0x52, 0x22, 0x1E),
        );
        // Glowing charcoal grill grate & sizzling sausages.
        let ember = if (self.frame / 4) % 2 == 0 {
            Color::rgb(0xFF, 0x72, 0x22)
        } else {
            Color::rgb(0xFF, 0xA8, 0x30)
        };
        self.canvas.rect(244, 136, 28, 4, ember);
        for sx in [247, 254, 261, 267] {
            self.canvas
                .rect(sx, 135, 4, 2, Color::rgb(0xC8, 0x5A, 0x28));
        }
        // Golden hanging pretzels on the left of the grill booth.
        for bx in [232, 284, 293] {
            self.canvas
                .rect(bx, 128, 5, 4, Color::rgb(0xD8, 0x86, 0x28));
            self.canvas.px(bx + 2, 129, Color::rgb(0xFF, 0xF4, 0xDC));
        }

        // Rising savory steam puffs from the Bratwurst grill!
        for puff in grill_puffs {
            let col = scale_color(Color::rgb(0xF2, 0xEA, 0xDC), puff.alpha());
            self.canvas.rect(puff.x(), puff.y(), 3, 2, col);
            self.canvas.px(puff.x() + 1, puff.y() - 1, col);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_striped_stall(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        stripe_a: Color,
        stripe_b: Color,
        base_color: Color,
    ) {
        // Warm illuminated interior backdrop.
        self.canvas
            .rect(x + 2, y + 8, w - 4, h - 10, Color::rgb(0x3E, 0x28, 0x38));
        self.canvas
            .rect(x + 4, y + 10, w - 8, h - 16, Color::rgb(0x64, 0x42, 0x3C));

        // Striped awning roof (`h = 9`).
        for sx in 0..w {
            let col = if ((sx / 6) % 2) == 0 {
                stripe_a
            } else {
                stripe_b
            };
            self.canvas.rect(x + sx, y, 1, 9, col);
        }
        // Awning scallop shadow & warm under-awning lamp strip.
        self.canvas
            .rect(x + 2, y + 9, w - 4, 2, Color::rgb(0xFF, 0xEA, 0x9C));

        // Lower wooden counter & trim.
        let counter_y = y + h - 10;
        self.canvas.rect(x, counter_y, w, 10, base_color);
        self.canvas
            .rect(x - 1, counter_y, w + 2, 2, Color::rgb(0xFF, 0xD8, 0x84));
        // Side pillars.
        self.canvas.rect(x, y + 9, 3, h - 9, base_color);
        self.canvas.rect(x + w - 3, y + 9, 3, h - 9, base_color);
    }

    fn draw_midway_ground(&mut self) {
        // Dark cobblestone promenade (`y = 148..180`).
        self.canvas.rect(
            0,
            148,
            VIRTUAL_WIDTH as i32,
            VIRTUAL_HEIGHT as i32 - 148,
            Color::rgb(0x1C, 0x1A, 0x2E),
        );
        self.canvas.rect(
            0,
            148,
            VIRTUAL_WIDTH as i32,
            2,
            Color::rgb(0x36, 0x30, 0x50),
        );

        // Soft colorful neon reflection pools shimmering across the cobblestones.
        let shimmer = ((self.frame / 5) % 4) as i32;
        let pools = [
            (22, 48, Color::rgb(0x52, 0x26, 0x48)),
            (126, 68, Color::rgb(0x38, 0x36, 0x62)),
            (236, 56, Color::rgb(0x54, 0x2E, 0x2A)),
        ];
        for (px, pw, col) in pools {
            self.canvas.rect(px + shimmer, 152, pw, 3, col);
            self.canvas
                .rect(px + 6 - shimmer, 159, pw - 12, 2, scale_color(col, 190));
            self.canvas
                .rect(px + 10 + shimmer, 166, pw - 20, 2, scale_color(col, 140));
        }
    }

    fn draw_visitors(&mut self, visitors: &[MidwayVisitor]) {
        for visitor in visitors {
            let x = visitor.x();
            let y = visitor.y();
            if x < -12 || x > VIRTUAL_WIDTH as i32 + 12 {
                continue;
            }
            let walk = ((self.frame + u32::from(visitor.phase())) / 6) % 2;
            let jacket = VISITOR_JACKETS[(visitor.palette_idx() as usize) % VISITOR_JACKETS.len()];
            let skin = Color::rgb(0xF2, 0xC2, 0x9C);
            let pants = Color::rgb(0x28, 0x32, 0x52);

            // Head & hair
            self.canvas.rect(x - 1, y - 10, 4, 4, skin);
            self.canvas
                .rect(x - 1, y - 11, 4, 2, Color::rgb(0x36, 0x24, 0x1A));
            // Jacket torso
            self.canvas.rect(x - 2, y - 6, 6, 6, jacket);
            // Walking legs
            let leg_l = if walk == 0 { 0 } else { -1 };
            let leg_r = if walk == 0 { -1 } else { 0 };
            self.canvas.rect(x - 1, y, 2, 4 + leg_l, pants);
            self.canvas.rect(x + 1, y, 2, 4 + leg_r, pants);

            // Fairground prop (glowing pink cotton candy or floating helium balloon!)
            let prop_x = if visitor.moving_right() { x + 5 } else { x - 5 };
            match visitor.prop() {
                VisitorProp::CottonCandy => {
                    self.canvas
                        .rect(prop_x, y - 6, 1, 5, Color::rgb(0xF0, 0xE6, 0xD2));
                    self.canvas
                        .rect(prop_x - 2, y - 11, 5, 5, Color::rgb(0xFF, 0x80, 0xC4));
                    self.canvas
                        .rect(prop_x - 1, y - 12, 3, 2, Color::rgb(0xFF, 0xB8, 0xDE));
                }
                VisitorProp::Balloon => {
                    let sway = if ((self.frame / 7) + u32::from(visitor.phase())) % 2 == 0 {
                        0
                    } else {
                        1
                    };
                    let b_col =
                        BULB_PALETTE[(visitor.palette_idx() as usize + 1) % BULB_PALETTE.len()];
                    self.canvas
                        .rect(prop_x, y - 16, 1, 12, Color::rgb(0xD4, 0xD8, 0xE8));
                    self.canvas.rect(prop_x - 2 + sway, y - 22, 5, 6, b_col);
                    self.canvas
                        .px(prop_x - 1 + sway, y - 21, Color::rgb(0xFF, 0xFF, 0xFF));
                }
                VisitorProp::None => {}
            }
        }
    }

    fn draw_badger_mascot(&mut self, x: i32, from_left: bool, wave_ticks: u16) {
        let y = 160;
        let step = if wave_ticks > 0 && wave_ticks < 28 {
            0
        } else {
            ((self.frame / 5) % 2) as i32
        };
        let white = Color::rgb(0xF6, 0xF8, 0xFC);
        let charcoal = Color::rgb(0x1E, 0x22, 0x2E);
        let vest = Color::rgb(0xE8, 0x36, 0x52);

        // Badger mascot feet & legs.
        self.canvas.rect(x - 3, y + 2, 3, 4 - step, charcoal);
        self.canvas.rect(x + 1, y + 2, 3, 4 - (1 - step), charcoal);

        // Festive Kirmes vest & plump badger body.
        self.canvas.rect(x - 5, y - 6, 11, 9, charcoal);
        self.canvas.rect(x - 4, y - 5, 9, 7, vest);
        self.canvas
            .rect(x - 1, y - 5, 3, 7, Color::rgb(0xFF, 0xD8, 0x48));

        // Recognizable black-and-white striped Badger head + round ears!
        self.canvas.rect(x - 5, y - 15, 11, 9, white);
        self.canvas.rect(x - 5, y - 17, 3, 3, charcoal); // Left ear
        self.canvas.rect(x + 3, y - 17, 3, 3, charcoal); // Right ear
        self.canvas.px(x - 4, y - 16, white);
        self.canvas.px(x + 4, y - 16, white);
        // Signature badger eye stripes
        self.canvas.rect(x - 4, y - 14, 3, 6, charcoal);
        self.canvas.rect(x + 2, y - 14, 3, 6, charcoal);
        // Bright cheerful eyes & little black snout
        self.canvas.px(x - 3, y - 12, white);
        self.canvas.px(x + 3, y - 12, white);
        self.canvas.rect(x - 1, y - 9, 3, 2, charcoal);

        // Waving paw when paused at center!
        let waving = wave_ticks > 0 && wave_ticks < 28;
        let arm_y = if waving && (self.frame / 4) % 2 == 0 {
            y - 10
        } else {
            y - 6
        };
        let wave_x = if from_left { x - 7 } else { x + 6 };
        let candy_x = if from_left { x + 7 } else { x - 8 };
        self.canvas.rect(wave_x, arm_y, 2, 5, charcoal);

        // Giant pink Kirmes cotton candy cloud held in the other paw!
        self.canvas
            .rect(candy_x, y - 8, 1, 6, Color::rgb(0xF6, 0xEE, 0xDC));
        self.canvas
            .rect(candy_x - 3, y - 15, 7, 7, Color::rgb(0xFF, 0x7A, 0xC6));
        self.canvas
            .rect(candy_x - 2, y - 16, 5, 2, Color::rgb(0xFF, 0xB6, 0xE2));
    }

    fn draw_balloon_cluster(&mut self, base_x: i32, y: i32, age: u16) {
        let sway = (sin64((age as usize) & 63) * 5) / 256;
        let offsets = [
            (-8 + sway, 2, Color::rgb(0xFF, 0x3B, 0x62)),
            (sway / 2, -4, Color::rgb(0xFF, 0xD8, 0x38)),
            (8 + sway, 0, Color::rgb(0x28, 0xEE, 0xFF)),
        ];
        for (dx, dy, col) in offsets {
            let bx = base_x + dx;
            let by = y + dy;
            self.canvas
                .rect(bx, by + 6, 1, 10, Color::rgb(0xD8, 0xDE, 0xEC));
            self.canvas.rect(bx - 2, by, 5, 6, col);
            self.canvas.rect(bx - 1, by - 1, 3, 8, col);
            self.canvas.px(bx - 1, by + 1, Color::rgb(0xFF, 0xFF, 0xFF));
        }
    }
}
