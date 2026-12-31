//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap retro pixel-art renderer for the
//! Badger Arcade Hawaiian Ukulele Beach screensaver:
//! - Golden tropical sunset sky with pastel Hawaiian rainbow, glowing setting sun, and distant
//!   volcano silhouette
//! - Shimmering Pacific lagoon waves lapping onto a warm sandy beach flanked by swaying coconut
//!   palm trees and a flickering beachside tiki torch
//! - Centerpiece cheerful plump man in a floral aloha shirt and flower lei sitting cross-legged
//!   on a beach mat, happily strumming a wooden soprano ukulele with floating musical notes.

use badger_compositor::{Color, Framebuffer};

use crate::screensaver::VIRTUAL_WIDTH;
use crate::ukulele_screensaver::{DolphinJump, FloatingNote, IslandEvent, StrumPose, UkuleleScene};

use super::screensaver::{scale_color, PixelCanvas};

/// 16-entry smooth integer wave (`-4..=4`) for palm sway, ocean shimmer, and musical bobbing.
const WAVE_16: [i32; 16] = [0, 2, 3, 4, 4, 4, 3, 2, 0, -2, -3, -4, -4, -4, -3, -2];

/// Warm Hawaiian golden-hour sunset sky gradient (`y = 0..92`, ~8 px per band).
const TROPICAL_SKY: [Color; 12] = [
    Color::rgb(0x18, 0x16, 0x42), // Upper dusk indigo
    Color::rgb(0x28, 0x1E, 0x56), // Twilight plum
    Color::rgb(0x42, 0x26, 0x66), // Soft island violet
    Color::rgb(0x64, 0x30, 0x6C), // Orchid dusk
    Color::rgb(0x8C, 0x3C, 0x68), // Hibiscus rose
    Color::rgb(0xB8, 0x4C, 0x5C), // Sunset coral
    Color::rgb(0xDC, 0x64, 0x4C), // Papaya orange
    Color::rgb(0xF2, 0x82, 0x42), // Mango glow
    Color::rgb(0xFA, 0xA2, 0x46), // Golden hour tangerine
    Color::rgb(0xFF, 0xBE, 0x54), // Warm honey gold
    Color::rgb(0xFF, 0xD6, 0x6E), // Sunlit horizon amber
    Color::rgb(0xFF, 0xE6, 0x94), // Bright golden horizon rim
];

/// Pacific sunset ocean bands (`y = 92..130`).
const OCEAN_BANDS: [Color; 5] = [
    Color::rgb(0x26, 0x4A, 0x6E), // Deep horizon lagoon blue
    Color::rgb(0x1E, 0x5C, 0x7A), // Tropical teal blue
    Color::rgb(0x1C, 0x72, 0x86), // Mid lagoon turquoise
    Color::rgb(0x24, 0x8C, 0x94), // Shallow reef aqua
    Color::rgb(0x38, 0xA8, 0xA4), // Sunlit shoreline surf aqua
];

/// Pastel Hawaiian rainbow colors (outer to inner arc).
const RAINBOW_COLORS: [Color; 5] = [
    Color::rgb(0xFF, 0x6E, 0x76), // Hibiscus pink-red
    Color::rgb(0xFF, 0xBE, 0x58), // Mango gold
    Color::rgb(0x96, 0xE8, 0x7A), // Palm lime
    Color::rgb(0x64, 0xD8, 0xF8), // Lagoon cyan
    Color::rgb(0xB4, 0x8A, 0xF8), // Orchid lavender
];

/// Colors for floating musical notes rising from the ukulele.
const NOTE_COLORS: [Color; 4] = [
    Color::rgb(0xFF, 0xEE, 0x7A), // Warm gold
    Color::rgb(0x78, 0xF4, 0xFF), // Lagoon cyan
    Color::rgb(0xFF, 0x9E, 0xB8), // Hibiscus pink
    Color::rgb(0xFF, 0xFA, 0xE8), // Pearl cream
];

/// Stateless per-frame pixel renderer for [`UkuleleScene`].
pub(super) struct UkuleleRenderer<'a, 'fb, F: Framebuffer> {
    canvas: &'a mut PixelCanvas<'fb, F>,
    frame: u32,
}

impl<'a, 'fb, F: Framebuffer> UkuleleRenderer<'a, 'fb, F> {
    pub(super) const fn new(canvas: &'a mut PixelCanvas<'fb, F>, scene: &UkuleleScene) -> Self {
        Self {
            canvas,
            frame: scene.frame(),
        }
    }

    pub(super) fn draw(&mut self, scene: &UkuleleScene) {
        self.canvas.clear_black();
        self.draw_sunset_sky();
        self.draw_rainbow(scene.event());
        self.draw_setting_sun();
        self.draw_clouds();
        self.draw_volcano_island();
        self.draw_tropical_birds(scene.event());
        self.draw_ocean(scene.event());
        self.draw_dolphins(scene.dolphins());
        self.draw_sandy_beach();
        self.draw_beach_crab();
        self.draw_tiki_torch(scene.event());
        self.draw_palm_trees(scene.event());
        self.draw_beach_mat();
        self.draw_ukulele_man(scene.strum_pose());
        self.draw_floating_notes(scene.notes());
        self.draw_breeze_petals(scene.event());
    }

    fn draw_sunset_sky(&mut self) {
        let w = VIRTUAL_WIDTH as i32;
        for (i, &color) in TROPICAL_SKY.iter().enumerate() {
            let y = (i as i32) * 8;
            let h = if i == TROPICAL_SKY.len() - 1 { 4 } else { 8 };
            self.canvas.rect(0, y, w, h, color);
        }
    }

    fn draw_rainbow(&mut self, event: IslandEvent) {
        // Gentle Hawaiian rainbow arching across the sky; shimmers brighter during RainbowShimmer.
        let shimmer_boost: u16 = match event {
            IslandEvent::RainbowShimmer { age, max_age } => {
                let half = max_age / 2;
                let dist = age.abs_diff(half);
                let fade = half.saturating_sub(dist);
                155 + ((fade * 95) / half.max(1))
            }
            _ => 115,
        };

        let cx = 148i32;
        let cy = 114i32;
        let inner_r = 76i32;
        let outer_r = 91i32;

        // Sample every 2 virtual pixels horizontally for a soft, translucent retro dithered arc.
        let mut y = 16i32;
        while y < 90 {
            let dy = y - cy;
            let dy2 = dy * dy;
            let mut x = 36i32;
            while x < 260 {
                if ((x + y) & 1) == 0 {
                    let dx = x - cx;
                    let d2 = dx * dx + dy2;
                    if d2 >= inner_r * inner_r && d2 <= outer_r * outer_r {
                        // Approximate band index from squared distance without floating point.
                        let span = outer_r * outer_r - inner_r * inner_r;
                        let pos = outer_r * outer_r - d2;
                        let band = ((pos * (RAINBOW_COLORS.len() as i32)) / span.max(1))
                            .clamp(0, (RAINBOW_COLORS.len() - 1) as i32)
                            as usize;
                        let col = scale_color(RAINBOW_COLORS[band], shimmer_boost);
                        self.canvas.px(x, y, col);
                    }
                }
                x += 1;
            }
            y += 1;
        }

        if let IslandEvent::RainbowShimmer { age, .. } = event {
            // Subtle twinkling rainbow sparkles along the crest of the arc.
            let sparkles = [(104, 34), (132, 26), (160, 25), (188, 32), (212, 46)];
            for (idx, &(sx, sy)) in sparkles.iter().enumerate() {
                if ((age as usize / 4 + idx) % 3) == 0 {
                    self.canvas.px(sx, sy, Color::rgb(0xFF, 0xFC, 0xDC));
                }
            }
        }
    }

    fn draw_setting_sun(&mut self) {
        let cx = 232i32;
        let cy = 80i32;
        let r = 18i32;

        // Soft outer golden halo ring (dithered).
        for dy in -(r + 5)..=(r + 5) {
            let py = cy + dy;
            if py >= 92 {
                continue;
            }
            for dx in -(r + 5)..=(r + 5) {
                let d2 = dx * dx + dy * dy;
                if d2 > r * r
                    && d2 <= (r + 5) * (r + 5)
                    && ((dx + dy + (self.frame as i32 / 8)) & 1) == 0
                {
                    self.canvas.px(cx + dx, py, Color::rgb(0xFF, 0xCC, 0x62));
                }
            }
        }

        // Main sun disc with warm top-to-bottom sunset gradient and subtle retro horizon scanlines.
        for dy in -r..=r {
            let py = cy + dy;
            if py >= 92 {
                continue;
            }
            // Classic retro sunset horizontal cut lines near the bottom of the sun.
            if (dy == 6 || dy == 9) && ((self.frame / 16) % 2 == 0 || dy == 9) {
                continue;
            }
            let row_color = if dy < -6 {
                Color::rgb(0xFF, 0xFA, 0xB8)
            } else if dy < 2 {
                Color::rgb(0xFF, 0xDC, 0x64)
            } else if dy < 8 {
                Color::rgb(0xFF, 0xA8, 0x3E)
            } else {
                Color::rgb(0xF8, 0x6E, 0x36)
            };
            for dx in -r..=r {
                if dx * dx + dy * dy <= r * r {
                    self.canvas.px(cx + dx, py, row_color);
                }
            }
        }
    }

    fn draw_clouds(&mut self) {
        let drift = (self.frame / 6) as i32;
        let clouds = [(44, 26, 26), (168, 20, 32), (264, 34, 24)];
        for &(base_x, y, width) in &clouds {
            let cx = ((base_x + drift) % (VIRTUAL_WIDTH as i32 + 64)) - 32;
            let top_col = Color::rgb(0xFF, 0xB8, 0x86);
            let body_col = Color::rgb(0xD8, 0x6E, 0x74);
            let under_col = Color::rgb(0x8A, 0x3E, 0x64);
            self.canvas.rect(cx + 4, y - 3, width - 8, 3, top_col);
            self.canvas.rect(cx, y, width, 4, body_col);
            self.canvas.rect(cx + 2, y + 4, width - 4, 2, under_col);
        }
    }

    fn draw_volcano_island(&mut self) {
        // Distant Maui / Diamond Head volcanic ridge silhouette on the left horizon.
        let dark = Color::rgb(0x36, 0x1E, 0x46);
        let mid = Color::rgb(0x4C, 0x2A, 0x56);
        let sunlit_rim = Color::rgb(0xA6, 0x4E, 0x5C);

        for x in 0..138i32 {
            // Two gentle volcanic peaks sloping down to the lagoon.
            let h = if x < 42 {
                12 + (x * 16) / 42
            } else if x < 64 {
                28 - ((x - 42) * 8) / 22
            } else if x < 88 {
                20 + ((x - 64) * 5) / 24
            } else {
                25 - ((x - 88) * 25) / 50
            };
            if h > 0 {
                let top_y = 92 - h;
                self.canvas.rect(x, top_y, 1, h, dark);
                if h > 5 {
                    self.canvas.rect(x, top_y + 1, 1, 2, mid);
                }
                // Warm golden sunset rim highlight on right-facing slopes.
                if (42..64).contains(&x) || x >= 88 {
                    self.canvas.px(x, top_y, sunlit_rim);
                }
            }
        }
    }

    fn draw_tropical_birds(&mut self, event: IslandEvent) {
        let IslandEvent::TropicalBirds {
            age,
            max_age,
            from_left,
        } = event
        else {
            return;
        };

        let progress = (i32::from(age) * (VIRTUAL_WIDTH as i32 + 56)) / i32::from(max_age.max(1));
        let lead_x = if from_left {
            progress - 28
        } else {
            (VIRTUAL_WIDTH as i32 + 28) - progress
        };
        let wing_up = ((self.frame / 4) % 2) == 0;
        let bird_col = Color::rgb(0x28, 0x16, 0x34);

        let offsets = [(0, 0), (-10, 4), (-19, -3), (-28, 6)];
        let dir = if from_left { 1 } else { -1 };
        for (idx, &(ox, oy)) in offsets.iter().enumerate() {
            let bx = lead_x + ox * dir;
            let by = 36 + oy + WAVE_16[((self.frame / 5) as usize + idx * 3) % 16] / 2;
            let flap = if (idx % 2 == 0) == wing_up { -1 } else { 1 };
            self.canvas.px(bx, by, bird_col);
            self.canvas.px(bx - 1, by + flap, bird_col);
            self.canvas.px(bx + 1, by + flap, bird_col);
            self.canvas.px(bx - 2, by + flap * 2, bird_col);
            self.canvas.px(bx + 2, by + flap * 2, bird_col);
        }
    }

    fn draw_ocean(&mut self, event: IslandEvent) {
        let w = VIRTUAL_WIDTH as i32;
        for (i, &color) in OCEAN_BANDS.iter().enumerate() {
            let y = 92 + (i as i32) * 8;
            let h = if i == OCEAN_BANDS.len() - 1 { 6 } else { 8 };
            self.canvas.rect(0, y, w, h, color);
        }

        // Shimmering golden sun reflection path dancing across the water under x = 232.
        let sun_x = 232i32;
        for row in 0..18i32 {
            let y = 93 + row * 2;
            let half_w = 18 - (row / 2).min(12) + (row % 3);
            let sway = WAVE_16[((self.frame / 3) as usize + (row as usize) * 2) % 16] / 2;
            let col = if row < 6 {
                Color::rgb(0xFF, 0xE6, 0x84)
            } else if row < 12 {
                Color::rgb(0xFF, 0xB8, 0x52)
            } else {
                Color::rgb(0xF0, 0x90, 0x48)
            };
            self.canvas
                .rect(sun_x - half_w + sway, y, half_w * 2, 1, col);
        }

        // Subtle horizontal lagoon wave glints.
        let glint_col = Color::rgb(0x64, 0xBE, 0xC0);
        for i in 0..9i32 {
            let wx = ((i * 39 + (self.frame as i32 / 2)) % (w - 16)) + 8;
            let wy = 98 + (i % 4) * 7;
            self.canvas.rect(wx, wy, 7, 1, glint_col);
        }

        // Rolling frothy white shoreline surf waves lapping onto the beach (y = 126..132).
        let breeze_extra = if matches!(event, IslandEvent::OceanBreeze { .. }) {
            2
        } else {
            0
        };
        let surf_phase = WAVE_16[((self.frame / 4) as usize) % 16] / 2;
        let foam_y = 128 + (surf_phase / 2);
        let foam_bright = Color::rgb(0xE8, 0xFA, 0xF8);
        let foam_soft = Color::rgb(0x98, 0xD8, 0xD4);
        for x in (0..w).step_by(8) {
            let local = WAVE_16[((x / 8) as usize + (self.frame / 5) as usize) % 16] / 3;
            self.canvas
                .rect(x, foam_y + local, 7, 2 + breeze_extra / 2, foam_bright);
            self.canvas.rect(x + 2, foam_y + local + 2, 5, 1, foam_soft);
        }
    }

    fn draw_dolphins(&mut self, dolphins: &[DolphinJump]) {
        for dolphin in dolphins {
            if !dolphin.is_active() {
                continue;
            }
            self.draw_dolphin_jump(*dolphin);
        }
    }

    fn draw_dolphin_jump(&mut self, dolphin: DolphinJump) {
        let t = i32::from(dolphin.age);
        let max_t = i32::from(dolphin.max_age.max(1));
        let start_x = i32::from(dolphin.start_x);
        let water_y = i32::from(dolphin.water_y);
        let arc_dx = i32::from(dolphin.arc_dx);
        let arc_h = i32::from(dolphin.arc_height);
        let dir = if arc_dx >= 0 { 1 } else { -1 };

        // Smooth parabolic trajectory arching out of the turquoise lagoon and back in.
        let cx = start_x + (arc_dx * t) / max_t;
        let lift = (4 * arc_h * t * (max_t - t)) / (max_t * max_t);
        let cy = water_y - lift;

        // Draw takeoff splash droplets when breaching out of the water.
        if t < 10 {
            self.draw_dolphin_splash(start_x, water_y, t);
        }
        // Draw re-entry splash crown when diving back into the lagoon.
        if t + 10 >= max_t {
            let dive_t = (t - (max_t - 10)).max(0);
            self.draw_dolphin_splash(start_x + arc_dx, water_y, dive_t);
        }

        let back = Color::rgb(0x28, 0x44, 0x62);
        let sun_rim = Color::rgb(0x7C, 0xA8, 0xC4);
        let belly = Color::rgb(0xC2, 0xDE, 0xE8);

        let mut plot = |ox: i32, oy: i32, col: Color| {
            let px = cx + ox * dir;
            let py = cy + oy;
            if py <= water_y {
                self.canvas.px(px, py, col);
            }
        };

        if t * 3 < max_t {
            // Phase 1: Rising out of the lagoon, nose angled skyward.
            let body: &[(i32, i32, Color)] = &[
                // Snout & head
                (7, -5, back),
                (6, -4, back),
                (5, -4, sun_rim),
                (4, -4, sun_rim),
                (5, -3, back),
                (4, -3, back),
                (4, -2, belly),
                // Arched torso
                (3, -3, sun_rim),
                (2, -3, sun_rim),
                (3, -2, back),
                (2, -2, back),
                (1, -2, back),
                (3, -1, belly),
                (2, -1, belly),
                (1, -1, back),
                (0, -1, back),
                (1, 0, belly),
                (0, 0, back),
                (-1, 0, back),
                (0, 1, belly),
                (-1, 1, back),
                (-2, 1, back),
                (-1, 2, belly),
                (-2, 2, back),
                // Dorsal fin & pectoral flipper
                (0, -3, back),
                (-1, -2, back),
                (1, 1, back),
                // Tail stock & forked flukes
                (-3, 2, back),
                (-3, 3, back),
                (-4, 3, back),
                (-5, 2, back),
                (-5, 4, back),
            ];
            for &(ox, oy, col) in body {
                plot(ox, oy, col);
            }
        } else if t * 3 < max_t * 2 {
            // Phase 2: Graceful horizontal arch at the apex against the golden sunset.
            let body: &[(i32, i32, Color)] = &[
                // Snout & melon head
                (8, 0, back),
                (7, 0, back),
                (6, -1, sun_rim),
                (5, -2, sun_rim),
                (6, 0, back),
                (5, -1, back),
                (5, 0, belly),
                // Sleek arched torso
                (4, -2, sun_rim),
                (3, -2, sun_rim),
                (2, -2, sun_rim),
                (1, -2, sun_rim),
                (0, -2, sun_rim),
                (-1, -2, sun_rim),
                (4, -1, back),
                (3, -1, back),
                (2, -1, back),
                (1, -1, back),
                (0, -1, back),
                (-1, -1, back),
                (-2, -1, back),
                (4, 0, belly),
                (3, 0, belly),
                (2, 0, belly),
                (1, 0, belly),
                (0, 0, back),
                (-1, 0, back),
                (-2, 0, back),
                // Curved dorsal fin & pectoral flipper
                (0, -4, back),
                (0, -3, back),
                (1, -3, back),
                (-1, -3, back),
                (2, 1, back),
                (1, 1, back),
                // Tail peduncle & forked flukes
                (-3, 0, back),
                (-4, 0, back),
                (-5, 1, back),
                (-6, 0, back),
                (-6, 2, back),
            ];
            for &(ox, oy, col) in body {
                plot(ox, oy, col);
            }
        } else {
            // Phase 3: Diving cleanly nose-first back into the turquoise water.
            let body: &[(i32, i32, Color)] = &[
                // Snout & head plunging downward
                (7, 5, back),
                (6, 4, back),
                (5, 3, back),
                (5, 4, belly),
                (4, 2, sun_rim),
                (4, 3, back),
                (4, 4, belly),
                // Arched torso
                (3, 1, sun_rim),
                (2, 0, sun_rim),
                (3, 2, back),
                (2, 1, back),
                (1, 0, back),
                (3, 3, belly),
                (2, 2, belly),
                (1, 1, belly),
                (0, -1, sun_rim),
                (0, 0, back),
                (-1, -1, back),
                (-1, 0, belly),
                (-2, -2, back),
                (-2, -1, back),
                // Dorsal fin & pectoral flipper
                (1, -2, back),
                (2, -1, back),
                (1, 2, back),
                // Tail stock & forked flukes high in the air
                (-3, -2, back),
                (-3, -3, back),
                (-4, -3, back),
                (-5, -4, back),
                (-5, -2, back),
            ];
            for &(ox, oy, col) in body {
                plot(ox, oy, col);
            }
        }
    }

    fn draw_dolphin_splash(&mut self, x: i32, water_y: i32, age: i32) {
        let foam = Color::rgb(0xEC, 0xFC, 0xFF);
        let aqua = Color::rgb(0x88, 0xDC, 0xE6);
        let spread = 3 + age / 2;

        // Expanding foam ripple on the lagoon surface.
        self.canvas
            .rect(x - spread, water_y, spread * 2 + 1, 1, aqua);
        self.canvas
            .rect(x - spread / 2, water_y, spread + 1, 1, foam);

        // Arcing white spray droplets popping upward and falling back.
        let drop_h = (5 - (age - 4).abs()).max(0);
        if drop_h > 0 {
            self.canvas.px(x - spread + 1, water_y - drop_h, foam);
            self.canvas.px(x + spread - 1, water_y - drop_h, foam);
            self.canvas.px(x - 1, water_y - drop_h - 1, foam);
            self.canvas.px(x + 2, water_y - drop_h - 1, aqua);
        }
    }

    fn draw_sandy_beach(&mut self) {
        let w = VIRTUAL_WIDTH as i32;
        // Wet darker sand near the surf line, warming into golden sunset sand in foreground.
        self.canvas.rect(0, 130, w, 6, Color::rgb(0xB8, 0x8E, 0x5A));
        self.canvas
            .rect(0, 136, w, 12, Color::rgb(0xD8, 0xAA, 0x6A));
        self.canvas
            .rect(0, 148, w, 16, Color::rgb(0xE6, 0xB8, 0x74));
        self.canvas
            .rect(0, 164, w, 16, Color::rgb(0xD4, 0xA2, 0x60));

        // Subtle warm sand grain speckles and seashells.
        let speckle = Color::rgb(0xC6, 0x92, 0x52);
        let shell = Color::rgb(0xFF, 0xEC, 0xDC);
        let speckles = [
            (22, 146),
            (48, 162),
            (84, 152),
            (102, 170),
            (222, 156),
            (248, 168),
            (278, 148),
            (304, 164),
        ];
        for &(sx, sy) in &speckles {
            self.canvas.rect(sx, sy, 2, 1, speckle);
        }
        self.canvas.rect(92, 144, 3, 2, shell);
        self.canvas.rect(236, 152, 3, 2, shell);
        self.canvas.px(237, 151, Color::rgb(0xFF, 0x9C, 0xA8));
    }

    fn draw_beach_crab(&mut self) {
        // Tiny cheerful coral beach crab scuttling back and forth on the right side of the sand.
        let cycle = (self.frame / 4) % 80;
        let offset = if cycle < 40 {
            cycle as i32
        } else {
            (80 - cycle) as i32
        };
        let cx = 242 + offset / 2;
        let cy = 144;
        let crab = Color::rgb(0xE8, 0x42, 0x34);
        let claw = Color::rgb(0xFF, 0x68, 0x48);
        let leg_step = ((self.frame / 3) & 1) as i32;

        self.canvas.rect(cx - 2, cy, 5, 3, crab);
        self.canvas.px(cx - 3, cy - 1, claw);
        self.canvas.px(cx + 3, cy - 1, claw);
        self.canvas.px(cx - 1, cy - 1, Color::rgb(0x18, 0x14, 0x18));
        self.canvas.px(cx + 1, cy - 1, Color::rgb(0x18, 0x14, 0x18));
        self.canvas.px(cx - 3, cy + 2 + leg_step, crab);
        self.canvas.px(cx + 3, cy + 3 - leg_step, crab);
    }

    fn draw_tiki_torch(&mut self, event: IslandEvent) {
        let tx = 66i32;
        let base_y = 154i32;

        // Soft warm firelight glow cast onto the sand below.
        let glow_r = 12 + (((self.frame / 4) & 1) as i32);
        self.canvas.rect(
            tx - glow_r,
            base_y - 1,
            glow_r * 2 + 2,
            4,
            Color::rgb(0xE8, 0xA8, 0x52),
        );

        // Bamboo pole & woven tiki basket cup.
        self.canvas
            .rect(tx, 108, 3, base_y - 108, Color::rgb(0x6C, 0x42, 0x22));
        self.canvas
            .rect(tx + 1, 108, 1, base_y - 108, Color::rgb(0x94, 0x60, 0x34));
        self.canvas
            .rect(tx - 2, 102, 7, 7, Color::rgb(0x7A, 0x4A, 0x24));
        self.canvas
            .rect(tx - 1, 103, 5, 5, Color::rgb(0xA4, 0x6C, 0x38));
        self.canvas
            .rect(tx - 2, 104, 7, 1, Color::rgb(0x4E, 0x2C, 0x14));

        // Animated flickering flame.
        let flick = WAVE_16[((self.frame / 2) as usize) % 16] / 2;
        let tall = 6 + (((self.frame / 3) % 3) as i32);
        self.canvas
            .rect(tx - 1, 102 - tall, 5, tall, Color::rgb(0xFF, 0x5E, 0x1E));
        self.canvas.rect(
            tx + (flick / 2),
            102 - tall - 2,
            3,
            tall,
            Color::rgb(0xFF, 0xB8, 0x2E),
        );
        self.canvas
            .rect(tx + 1, 99, 2, 3, Color::rgb(0xFF, 0xFA, 0xC8));

        // Swirling glowing embers during TikiSparks event.
        if let IslandEvent::TikiSparks { age, seed, .. } = event {
            for i in 0..6u32 {
                let life = (u32::from(age) + i * 9) % 36;
                let sx =
                    tx + 1 + (((seed.wrapping_add(i * 19) % 15) as i32) - 7) + (life as i32) / 5;
                let sy = 96 - (life as i32);
                let col = if life < 14 {
                    Color::rgb(0xFF, 0xF2, 0x9C)
                } else {
                    Color::rgb(0xFF, 0x86, 0x28)
                };
                self.canvas.px(sx, sy, col);
            }
        }
    }

    fn draw_palm_trees(&mut self, event: IslandEvent) {
        let sway_mult = if matches!(event, IslandEvent::OceanBreeze { .. }) {
            2
        } else {
            1
        };
        let sway = (WAVE_16[((self.frame / 5) as usize) % 16] * sway_mult) / 2;

        // Left curving palm tree framing the beach.
        self.draw_palm(18, 166, 1, sway);
        // Right curving palm tree framing the sunset.
        self.draw_palm(302, 168, -1, sway);
    }

    fn draw_palm(&mut self, base_x: i32, base_y: i32, lean_dir: i32, sway: i32) {
        let trunk_dark = Color::rgb(0x4E, 0x2E, 0x1A);
        let trunk_light = Color::rgb(0x78, 0x4A, 0x2A);

        // Curving segmented trunk rising 108 px.
        let mut top_x = base_x;
        let top_y = base_y - 108;
        for step in 0..27i32 {
            let y = base_y - step * 4;
            let curve = (step * step * lean_dir) / 28 + (sway * step) / 36;
            let x = base_x + curve;
            let w = if step < 8 {
                7
            } else if step < 18 {
                6
            } else {
                5
            };
            self.canvas.rect(x - w / 2, y - 4, w, 4, trunk_dark);
            self.canvas
                .rect(x - w / 2 + 1, y - 3, (w - 2).max(1), 2, trunk_light);
            top_x = x;
        }

        // Cluster of coconuts tucked beneath the palm crown.
        let coco = Color::rgb(0x5C, 0x36, 0x1A);
        let coco_hi = Color::rgb(0x8A, 0x56, 0x2C);
        self.canvas.rect(top_x - 4, top_y + 2, 4, 4, coco);
        self.canvas.rect(top_x + 1, top_y + 3, 4, 4, coco);
        self.canvas.px(top_x - 3, top_y + 3, coco_hi);
        self.canvas.px(top_x + 2, top_y + 4, coco_hi);

        // 5 graceful drooping tropical palm fronds.
        let frond_dark = Color::rgb(0x14, 0x52, 0x28);
        let frond_mid = Color::rgb(0x22, 0x7A, 0x36);
        let frond_sun = Color::rgb(0x56, 0xA8, 0x42);

        let fronds: [(i32, i32, i32); 5] = [
            (-36, -6, 16),
            (-28, -20, 10),
            (0, -24, 8),
            (28, -18, 12),
            (38, -4, 18),
        ];

        for &(dx_end, dy_arch, droop) in &fronds {
            let steps = 14i32;
            for s in 0..=steps {
                let fx = top_x + ((dx_end + sway) * s) / steps;
                let fy = top_y + (dy_arch * s) / steps + (droop * s * s) / (steps * steps);
                let thickness = if s < 5 {
                    4
                } else if s < 10 {
                    3
                } else {
                    2
                };
                self.canvas.rect(fx - 1, fy, 3, thickness, frond_dark);
                self.canvas
                    .rect(fx, fy, 2, (thickness - 1).max(1), frond_mid);
                if s < 11 {
                    self.canvas.px(fx, fy, frond_sun);
                }
            }
        }
    }

    fn draw_beach_mat(&mut self) {
        // Colorful striped Hawaiian woven beach mat beneath the seated ukulele player.
        let mx = 112i32;
        let my = 152i32;
        let mw = 96i32;
        let mh = 20i32;

        // Soft shadow on the sand.
        self.canvas
            .rect(mx + 2, my + 2, mw, mh, Color::rgb(0x9E, 0x72, 0x40));
        // Main woven mat base.
        self.canvas
            .rect(mx, my, mw, mh, Color::rgb(0xF6, 0xE6, 0xC4));
        // Tropical turquoise & coral woven stripes.
        self.canvas
            .rect(mx, my + 3, mw, 3, Color::rgb(0x1E, 0xA8, 0xB4));
        self.canvas
            .rect(mx, my + 8, mw, 2, Color::rgb(0xF2, 0x5A, 0x52));
        self.canvas
            .rect(mx, my + 12, mw, 3, Color::rgb(0x1E, 0xA8, 0xB4));
        self.canvas
            .rect(mx, my + 17, mw, 2, Color::rgb(0xF2, 0xB8, 0x38));

        // Little woven side fringes.
        for fy in (my + 1..my + mh).step_by(3) {
            self.canvas
                .rect(mx - 3, fy, 3, 1, Color::rgb(0xFA, 0xEE, 0xD2));
            self.canvas
                .rect(mx + mw, fy, 3, 1, Color::rgb(0xFA, 0xEE, 0xD2));
        }
    }

    fn draw_ukulele_man(&mut self, pose: StrumPose) {
        // Rhythmic gentle sway & happy belly bounce in sync with the island strum.
        let sway_x = WAVE_16[((self.frame / 6) as usize) % 16] / 3;
        let bounce_y: i32 = match pose {
            StrumPose::DownStrum => 1,
            StrumPose::UpStrum => -1,
            StrumPose::JoyfulSing => WAVE_16[((self.frame / 4) as usize) % 16] / 4,
            StrumPose::SwayRest => 0,
        };

        let cx = 160 + sway_x;
        let hip_y = 148i32;
        let torso_y = 112 + bounce_y;
        let head_cy = 96 + bounce_y;

        // Warm skin tones, tropical floral aloha shirt, and board shorts palette.
        let skin = Color::rgb(0xD8, 0x94, 0x62);
        let skin_hi = Color::rgb(0xEC, 0xAE, 0x7A);
        let skin_shadow = Color::rgb(0xAC, 0x6C, 0x42);
        let shirt_base = Color::rgb(0xE0, 0x36, 0x3C); // Vibrant red-coral aloha shirt
        let shirt_shadow = Color::rgb(0xA8, 0x22, 0x2C);
        let shirt_hi = Color::rgb(0xF6, 0x58, 0x54);
        let shorts = Color::rgb(0x1E, 0x62, 0x8E);
        let shorts_hi = Color::rgb(0x2E, 0x82, 0xB2);

        // 1. Crossed legs, board shorts & bare feet (right foot tapping gently to the beat!).
        let tap = if matches!(pose, StrumPose::DownStrum) {
            -1
        } else {
            0
        };
        // Wide seated thighs / shorts.
        self.canvas.rect(cx - 32, hip_y - 4, 64, 14, shorts);
        self.canvas.rect(cx - 28, hip_y - 2, 56, 4, shorts_hi);
        // Crossed calves & bare feet.
        self.canvas.rect(cx - 34, hip_y + 4, 18, 9, skin);
        self.canvas.rect(cx + 16, hip_y + 4, 18, 9, skin);
        self.canvas.rect(cx - 20, hip_y + 9, 20, 6, skin_shadow);
        self.canvas.rect(cx + 2, hip_y + 9, 18, 6, skin);
        // Left bare foot resting on mat, right bare foot tapping!
        self.canvas.rect(cx - 36, hip_y + 8, 9, 6, skin_hi);
        self.canvas.rect(cx + 27, hip_y + 7 + tap, 9, 6, skin_hi);

        // 2. Big, round, cozy plump belly & broad shoulders in floral Hawaiian aloha shirt!
        let belly_cx = cx;
        let belly_cy = torso_y + 20;
        let rx = 27i32;
        let ry = 21i32;
        for dy in -ry..=ry {
            for dx in -rx..=rx {
                // Smooth wide plump ellipse (rx = 27, ry = 21).
                let norm = (dx * dx * 100) / (rx * rx) + (dy * dy * 100) / (ry * ry);
                if norm <= 100 {
                    let col = if dx < -12 || dy > 12 {
                        shirt_shadow
                    } else if dx > 10 && dy < 6 {
                        shirt_hi
                    } else {
                        shirt_base
                    };
                    self.canvas.px(belly_cx + dx, belly_cy + dy, col);
                }
            }
        }

        // Open aloha shirt collar & center button placket.
        self.canvas.rect(cx - 6, torso_y - 1, 12, 6, skin);
        self.canvas.rect(cx - 4, torso_y + 4, 8, 3, skin_shadow);
        self.canvas.rect(cx - 9, torso_y, 4, 6, shirt_hi);
        self.canvas.rect(cx + 5, torso_y, 4, 6, shirt_hi);

        // Cheerful yellow & white hibiscus floral prints across his wide round aloha shirt.
        let flowers = [
            (-16, 12),
            (-12, 26),
            (15, 10),
            (18, 24),
            (-4, 33),
            (8, 34),
            (-20, 20),
            (21, 16),
        ];
        for (idx, &(fx, fy)) in flowers.iter().enumerate() {
            let px = cx + fx;
            let py = torso_y + fy;
            let petal = if idx % 2 == 0 {
                Color::rgb(0xFF, 0xE2, 0x58)
            } else {
                Color::rgb(0xFF, 0xF8, 0xE4)
            };
            let center = Color::rgb(0xFF, 0x7A, 0x38);
            self.canvas.px(px, py - 1, petal);
            self.canvas.px(px, py + 1, petal);
            self.canvas.px(px - 1, py, petal);
            self.canvas.px(px + 1, py, petal);
            self.canvas.px(px, py, center);
            // Tiny green palm leaf next to each flower.
            self.canvas.px(px + 2, py + 1, Color::rgb(0x38, 0xB8, 0x58));
        }

        // Colorful Hawaiian flower lei garland draped around his broad neck & shoulders!
        let lei_colors = [
            Color::rgb(0xFF, 0x78, 0xB8),
            Color::rgb(0xFF, 0xE8, 0x58),
            Color::rgb(0xFF, 0xFA, 0xF0),
            Color::rgb(0xFF, 0x92, 0x54),
        ];
        let lei_pts = [
            (-12, 2),
            (-9, 6),
            (-6, 9),
            (-2, 11),
            (2, 11),
            (6, 9),
            (9, 6),
            (12, 2),
        ];
        for (i, &(lx, ly)) in lei_pts.iter().enumerate() {
            self.canvas.rect(
                cx + lx - 1,
                torso_y + ly,
                3,
                3,
                lei_colors[i % lei_colors.len()],
            );
        }

        // 3. Round, jovial head, curly island hair, hibiscus behind ear, and happy singing face.
        // Wide neck.
        self.canvas.rect(cx - 7, head_cy + 10, 14, 7, skin_shadow);
        self.canvas.rect(cx - 5, head_cy + 10, 10, 6, skin);

        // Fluffy dark curly hair silhouette behind & above the head.
        let hair_dark = Color::rgb(0x22, 0x16, 0x14);
        let hair_hi = Color::rgb(0x3E, 0x2A, 0x24);
        for dy in -15..=8i32 {
            for dx in -16..=16i32 {
                if dx * dx * 100 / (16 * 16) + dy * dy * 100 / (14 * 14) <= 100 {
                    let col = if (dx + dy) % 4 == 0 && dy < -2 {
                        hair_hi
                    } else {
                        hair_dark
                    };
                    self.canvas.px(cx + dx, head_cy + dy - 2, col);
                }
            }
        }
        // Extra wavy curls on both sides.
        self.canvas.rect(cx - 17, head_cy - 4, 4, 11, hair_dark);
        self.canvas.rect(cx + 13, head_cy - 4, 4, 11, hair_dark);

        // Round plump face with full cheeks and gentle double-chin curve.
        for dy in -10..=12i32 {
            for dx in -13..=13i32 {
                if dx * dx * 100 / (13 * 13) + dy * dy * 100 / (11 * 11) <= 100 {
                    let col = if dy > 8 {
                        skin_shadow
                    } else if dx > 4 && dy < 3 {
                        skin_hi
                    } else {
                        skin
                    };
                    self.canvas.px(cx + dx, head_cy + dy, col);
                }
            }
        }

        // Cute ears + bright coral hibiscus flower tucked behind his right ear!
        self.canvas.rect(cx - 14, head_cy - 1, 3, 5, skin);
        self.canvas.rect(cx + 11, head_cy - 1, 3, 5, skin_hi);
        self.canvas
            .rect(cx + 12, head_cy - 5, 4, 4, Color::rgb(0xFF, 0x4E, 0x7A));
        self.canvas
            .px(cx + 13, head_cy - 4, Color::rgb(0xFF, 0xEC, 0x5E));

        // Rosy happy cheeks.
        self.canvas
            .rect(cx - 9, head_cy + 2, 3, 2, Color::rgb(0xEC, 0x78, 0x6E));
        self.canvas
            .rect(cx + 6, head_cy + 2, 3, 2, Color::rgb(0xEC, 0x78, 0x6E));

        // Happy eyes (blissfully closed `^ ^` while singing or during periodic blinks).
        let eye_col = Color::rgb(0x1E, 0x14, 0x12);
        let blinking = (self.frame % 90) >= 86;
        if pose == StrumPose::JoyfulSing || blinking {
            // Happy arched closed eyes.
            self.canvas.px(cx - 6, head_cy - 2, eye_col);
            self.canvas.px(cx - 5, head_cy - 3, eye_col);
            self.canvas.px(cx - 4, head_cy - 2, eye_col);
            self.canvas.px(cx + 4, head_cy - 2, eye_col);
            self.canvas.px(cx + 5, head_cy - 3, eye_col);
            self.canvas.px(cx + 6, head_cy - 2, eye_col);
        } else {
            self.canvas.rect(cx - 6, head_cy - 3, 2, 2, eye_col);
            self.canvas.rect(cx + 4, head_cy - 3, 2, 2, eye_col);
            self.canvas
                .px(cx - 6, head_cy - 3, Color::rgb(0xFF, 0xFF, 0xFF));
            self.canvas
                .px(cx + 4, head_cy - 3, Color::rgb(0xFF, 0xFF, 0xFF));
        }

        // Friendly rounded nose.
        self.canvas.rect(cx - 1, head_cy, 3, 2, skin_shadow);

        // Big warm smile (opens joyfully when singing along!).
        if pose == StrumPose::JoyfulSing {
            self.canvas
                .rect(cx - 4, head_cy + 4, 8, 4, Color::rgb(0x7A, 0x22, 0x28));
            self.canvas
                .rect(cx - 3, head_cy + 4, 6, 1, Color::rgb(0xFF, 0xFC, 0xF4));
        } else {
            self.canvas
                .rect(cx - 4, head_cy + 5, 8, 2, Color::rgb(0xFF, 0xFC, 0xF4));
            self.canvas.px(cx - 5, head_cy + 4, eye_col);
            self.canvas.px(cx + 4, head_cy + 4, eye_col);
        }

        // 4. Left arm (sleeves + forearm) reaching to cradle the ukulele neck.
        let fret_shift = (((self.frame / 24) % 3) as i32) - 1;
        // Left aloha sleeve.
        self.canvas.rect(cx - 33, torso_y + 4, 10, 12, shirt_base);
        self.canvas.rect(cx - 33, torso_y + 4, 3, 12, shirt_shadow);
        // Left plump forearm curving up to the fretboard.
        self.canvas.rect(cx - 33, torso_y + 14, 9, 8, skin);
        self.canvas
            .rect(cx - 28 + fret_shift, torso_y + 11, 8, 6, skin_hi);

        // 5. Classic Wooden Soprano Ukulele cradled snugly across his big round belly!
        self.draw_ukulele(cx, torso_y + 20, pose);

        // 6. Left fretting fingers curled gently over the ukulele neck.
        self.canvas
            .rect(cx - 22 + fret_shift, torso_y + 9, 5, 4, skin_hi);
        self.canvas
            .rect(cx - 21 + fret_shift, torso_y + 10, 3, 2, skin);

        // 7. Right arm (sleeve + forearm) & animated strumming hand sweeping across the strings!
        self.canvas.rect(cx + 23, torso_y + 4, 10, 12, shirt_hi);
        self.canvas.rect(cx + 24, torso_y + 14, 9, 10, skin_hi);
        let strum_dy: i32 = match pose {
            StrumPose::DownStrum => 4,
            StrumPose::UpStrum => -3,
            StrumPose::JoyfulSing => {
                if (self.frame / 6) % 2 == 0 {
                    3
                } else {
                    -2
                }
            }
            StrumPose::SwayRest => 0,
        };
        // Forearm crossing over lower bout toward the sound hole.
        self.canvas
            .rect(cx + 12, torso_y + 20 + strum_dy / 2, 16, 6, skin);
        // Strumming hand right over the ukulele strings!
        self.canvas
            .rect(cx + 6, torso_y + 19 + strum_dy, 7, 5, skin_hi);
        self.canvas.px(cx + 5, torso_y + 21 + strum_dy, skin);
    }

    fn draw_ukulele(&mut self, cx: i32, uke_y: i32, pose: StrumPose) {
        let wood_dark = Color::rgb(0x88, 0x4A, 0x1E);
        let wood_mid = Color::rgb(0xC8, 0x7A, 0x32);
        let wood_light = Color::rgb(0xE8, 0xA4, 0x4E);
        let binding = Color::rgb(0xF8, 0xE6, 0xB8);
        let fretboard = Color::rgb(0x46, 0x28, 0x18);
        let hole = Color::rgb(0x2A, 0x14, 0x0C);
        let string_col = if matches!(pose, StrumPose::DownStrum | StrumPose::UpStrum) {
            Color::rgb(0xFF, 0xFC, 0xDC)
        } else {
            Color::rgb(0xE8, 0xDC, 0xBE)
        };

        // Diagonal wooden neck & fretboard extending up-left from the body.
        for i in 0..22i32 {
            let nx = cx - 8 - i;
            let ny = uke_y - 2 - (i / 3);
            self.canvas.rect(nx, ny, 2, 5, fretboard);
            self.canvas.px(nx, ny + 4, wood_dark);
            if i % 4 == 2 {
                self.canvas.px(nx, ny + 2, Color::rgb(0xD8, 0xD2, 0xC4)); // Fret marker
            }
        }

        // Headstock & 4 tiny pearl tuning pegs at the top-left of the neck.
        let hx = cx - 35;
        let hy = uke_y - 11;
        self.canvas.rect(hx, hy, 7, 7, wood_dark);
        self.canvas.rect(hx + 1, hy + 1, 5, 5, wood_mid);
        self.canvas.px(hx + 1, hy - 1, binding);
        self.canvas.px(hx + 4, hy - 1, binding);
        self.canvas.px(hx + 1, hy + 7, binding);
        self.canvas.px(hx + 4, hy + 7, binding);

        // Classic figure-8 ukulele body (upper bout + waist + larger lower bout).
        // Upper bout (left side of body).
        for dy in -6..=6i32 {
            for dx in -6..=6i32 {
                if dx * dx + dy * dy <= 38 {
                    let col = if dx * dx + dy * dy >= 28 {
                        wood_dark
                    } else if dy < 0 {
                        wood_light
                    } else {
                        wood_mid
                    };
                    self.canvas.px(cx - 3 + dx, uke_y + dy, col);
                }
            }
        }
        // Lower bout (right side of body, slightly larger).
        for dy in -8..=8i32 {
            for dx in -8..=8i32 {
                if dx * dx + dy * dy <= 66 {
                    let col = if dx * dx + dy * dy >= 52 {
                        wood_dark
                    } else if dy < -1 {
                        wood_light
                    } else {
                        wood_mid
                    };
                    self.canvas.px(cx + 8 + dx, uke_y + 2 + dy, col);
                }
            }
        }
        // Cream rosette ring & dark round sound hole.
        self.canvas.rect(cx - 2, uke_y - 2, 7, 7, binding);
        self.canvas.rect(cx - 1, uke_y - 1, 5, 5, hole);

        // Wooden bridge on the lower bout.
        self.canvas.rect(cx + 9, uke_y - 1, 3, 7, fretboard);

        // Four fine nylon strings running from headstock across sound hole to bridge.
        for s in 0..4i32 {
            let sy_end = uke_y + s;
            let sy_start = hy + 2 + (s / 2);
            let steps = 16i32;
            for k in 0..=steps {
                let px = (hx + 5) + ((cx + 9 - (hx + 5)) * k) / steps;
                let py = sy_start + ((sy_end - sy_start) * k) / steps;
                if (k & 1) == 0 {
                    self.canvas.px(px, py, string_col);
                }
            }
        }
    }

    fn draw_floating_notes(&mut self, notes: &[FloatingNote]) {
        for note in notes {
            if !note.is_active() {
                continue;
            }
            let sway = WAVE_16[((self.frame / 4) as usize + usize::from(note.age / 3)) % 16] / 2;
            let nx = i32::from(note.x) + sway;
            let ny = i32::from(note.y);

            // Fade smoothly near the end of its rise.
            let rem = note.max_age.saturating_sub(note.age);
            let brightness: u16 = if rem < 12 { (rem * 256) / 12 } else { 256 };
            let base = NOTE_COLORS[(note.color_idx as usize) % NOTE_COLORS.len()];
            let col = scale_color(base, brightness);

            if note.double_note {
                // Beamed eighth note pair (`♫`).
                self.canvas.rect(nx, ny, 2, 2, col);
                self.canvas.rect(nx + 4, ny - 1, 2, 2, col);
                self.canvas.rect(nx + 1, ny - 4, 1, 5, col);
                self.canvas.rect(nx + 5, ny - 5, 1, 5, col);
                self.canvas.rect(nx + 1, ny - 5, 5, 1, col);
            } else {
                // Single flagged eighth note (`♪`).
                self.canvas.rect(nx, ny, 2, 2, col);
                self.canvas.rect(nx + 1, ny - 4, 1, 5, col);
                self.canvas.px(nx + 2, ny - 4, col);
                self.canvas.px(nx + 3, ny - 3, col);
            }
        }
    }

    fn draw_breeze_petals(&mut self, event: IslandEvent) {
        let IslandEvent::OceanBreeze { age, .. } = event else {
            return;
        };
        let petal_colors = [
            Color::rgb(0xFF, 0x7A, 0xA8),
            Color::rgb(0xFF, 0xEA, 0x74),
            Color::rgb(0xFF, 0xFA, 0xEC),
        ];
        for i in 0..8i32 {
            let px = (i * 43 + i32::from(age) * 3) % (VIRTUAL_WIDTH as i32);
            let py = 104 + (i * 11) % 58 + WAVE_16[((self.frame / 3) as usize + i as usize) % 16];
            let col = petal_colors[(i as usize) % petal_colors.len()];
            self.canvas.rect(px, py, 2, 1, col);
        }
    }
}
