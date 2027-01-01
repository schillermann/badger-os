//! Twilight-to-golden-hour Indian palace backdrop for the Bollywood Palace Dance screensaver:
//! - Multi-band royal twilight sky ([`SkyBands`]), twinkling stars ([`Starfield`]), glowing moon,
//!   and distant purple mountain silhouettes
//! - Iconic ivory Mughal marble palace with central onion dome, golden *kalash* spire, twin
//!   *chhatri* pavilions, slender minarets, glowing arched alcoves, cypress gardens, and swaying
//!   marigold flower garlands (*torans*)
//! - Shimmering reflecting pool mirroring the palace dome with drifting floating lotus diyas
//! - Foreground patterned marble & sandstone courtyard with a central Rangoli medallion, sweeping
//!   festival spotlights, and twin brass incense braziers emitting shared [`RisingPuff`] plumes.

use badger_compositor::{Color, Framebuffer};

use super::super::super::canvas::{
    scale_color, PixelCanvas, SkyBands, Starfield, Wave16, VIRTUAL_WIDTH,
};
use super::super::{BollywoodScene, LEFT_BRAZIER_ORIGIN, RIGHT_BRAZIER_ORIGIN};

/// Lush twilight-to-golden-hour Indian sky gradient (`y = 0..100`, 10 bands of 10 px).
const PALACE_SKY_BANDS: [Color; 10] = [
    Color::rgb(0x10, 0x0A, 0x2E), // Royal zenith indigo
    Color::rgb(0x1C, 0x10, 0x42), // Deep twilight violet
    Color::rgb(0x2E, 0x16, 0x54), // Dusk plum
    Color::rgb(0x48, 0x1E, 0x62), // Royal amethyst
    Color::rgb(0x6A, 0x26, 0x68), // Warm magenta dusk
    Color::rgb(0x90, 0x32, 0x64), // Rose twilight
    Color::rgb(0xBA, 0x48, 0x5A), // Crimson coral glow
    Color::rgb(0xDC, 0x6A, 0x4E), // Saffron dusk
    Color::rgb(0xF2, 0x94, 0x4C), // Golden apricot
    Color::rgb(0xFA, 0xBC, 0x66), // Warm palace horizon gold
];

/// Twinkling twilight stars `(x, y, phase)` placed cleanly above the palace domes.
const STARS: [(i32, i32, u32); 18] = [
    (12, 7, 0),
    (28, 15, 5),
    (74, 8, 9),
    (96, 16, 2),
    (118, 6, 12),
    (142, 9, 4),
    (180, 7, 14),
    (204, 13, 7),
    (226, 8, 1),
    (248, 15, 11),
    (272, 9, 3),
    (294, 16, 8),
    (310, 7, 15),
    (18, 28, 6),
    (84, 24, 10),
    (238, 25, 13),
    (286, 27, 4),
    (306, 22, 9),
];

/// Royal Mughal palace sky, moon, distant hills, marble palace, reflecting pool, and courtyard.
pub(super) struct PalaceBackdrop<'a> {
    scene: &'a BollywoodScene,
}

impl<'a> PalaceBackdrop<'a> {
    pub(super) const fn new(scene: &'a BollywoodScene) -> Self {
        Self { scene }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        self.draw_sky_and_hills(canvas);
        self.draw_spotlights(canvas);
        self.draw_garden_silhouettes(canvas);
        self.draw_mughal_palace(canvas);
        self.draw_marigold_garlands(canvas);
        self.draw_reflecting_pool(canvas);
        self.draw_marble_courtyard(canvas);
        self.draw_incense_braziers(canvas);
    }

    fn draw_sky_and_hills<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        SkyBands::new(0, 10, &PALACE_SKY_BANDS).draw(canvas);
        Starfield::new(
            &STARS,
            Color::rgb(0xFF, 0xF8, 0xDC),
            Color::rgb(0xE8, 0xC6, 0xD8),
            Color::rgb(0x78, 0x58, 0x8E),
        )
        .draw(canvas, self.scene.frame);

        // Warm glowing golden full moon in the upper-left twilight sky (`x = 46, y = 20`).
        let mx = 46;
        let my = 20;
        canvas.rect(mx - 8, my - 7, 17, 15, Color::rgb(0x3C, 0x20, 0x5A));
        canvas.rect(mx - 6, my - 6, 13, 13, Color::rgb(0x6E, 0x42, 0x6A));
        canvas.rect(mx - 4, my - 5, 9, 11, Color::rgb(0xFF, 0xEE, 0xB8));
        canvas.rect(mx - 5, my - 4, 11, 9, Color::rgb(0xFF, 0xEE, 0xB8));
        canvas.rect(mx - 3, my - 3, 6, 6, Color::rgb(0xFF, 0xFA, 0xDC));

        // Distant hazy purple-rose mountain ridge framing the horizon (`y = 74..98`).
        let hill_far = Color::rgb(0x52, 0x26, 0x58);
        let hill_near = Color::rgb(0x3A, 0x1A, 0x46);
        for x in 0..(VIRTUAL_WIDTH as i32) {
            let h1 = 84 + Wave16::STANDARD.at(((x / 10) as usize) & 15) * 2;
            canvas.rect(x, h1, 1, 98 - h1, hill_far);
            let h2 = 90 + Wave16::GENTLE.at((((x + 36) / 7) as usize) & 15);
            canvas.rect(x, h2, 1, 98 - h2, hill_near);
        }
    }

    fn draw_spotlights<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        // Gentle sweeping festive festival beams rising behind the palace wings.
        let sway = Wave16::STANDARD.at((self.scene.frame / 5) as usize);
        let beam_gold = Color::rgb(0xC8, 0x7A, 0x4A);
        let beam_rose = Color::rgb(0xB4, 0x46, 0x78);

        for step in 0..10 {
            let y = 88 - step * 7;
            let spread = 2 + step;
            let lx = 52 + step * 3 + sway * 2;
            let rx = 268 - step * 3 - sway * 2;
            let alpha = (140u16).saturating_sub((step as u16) * 10);
            canvas.rect(lx, y, spread, 5, scale_color(beam_gold, alpha));
            canvas.rect(rx - spread, y, spread, 5, scale_color(beam_rose, alpha));
        }
    }

    fn draw_garden_silhouettes<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        // Flanking lush Mughal garden cypress trees & silhouetted royal palms.
        let tree_dark = Color::rgb(0x16, 0x26, 0x2E);
        let tree_mid = Color::rgb(0x22, 0x3C, 0x3E);
        let tree_hi = Color::rgb(0x36, 0x58, 0x4C);

        let cypress_xs = [14, 34, 52, 268, 286, 306];
        for (i, &cx) in cypress_xs.iter().enumerate() {
            let h = if (i & 1) == 0 { 26 } else { 20 };
            let top = 98 - h;
            canvas.rect(cx - 1, top, 3, 4, tree_mid);
            canvas.rect(cx - 3, top + 4, 7, h - 8, tree_dark);
            canvas.rect(cx - 2, top + 5, 3, h - 10, tree_mid);
            canvas.rect(cx - 1, top + 6, 1, h - 14, tree_hi);
            canvas.rect(cx - 1, 94, 3, 4, Color::rgb(0x28, 0x1A, 0x24));
        }

        // Gently swaying palm fronds framing the far-left and far-right edges.
        let sway = Wave16::GENTLE.at((self.scene.frame / 7) as usize) / 2;
        for &(px, dir) in &[(4, 1), (315, -1)] {
            canvas.rect(px, 64, 3, 36, Color::rgb(0x2A, 0x18, 0x26));
            canvas.rect(px + dir * 2, 62 + sway, 10 * dir.abs(), 2, tree_mid);
            canvas.rect(
                if dir > 0 { px } else { px - 12 },
                58 + sway,
                12,
                3,
                tree_dark,
            );
            canvas.rect(
                if dir > 0 { px + 2 } else { px - 10 },
                64 + sway,
                9,
                2,
                tree_hi,
            );
        }
    }

    fn draw_mughal_palace<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let marble = Color::rgb(0xF6, 0xEC, 0xDC);
        let marble_hi = Color::rgb(0xFF, 0xF8, 0xEC);
        let marble_shade = Color::rgb(0xD8, 0xC2, 0xB4);
        let marble_deep = Color::rgb(0xB4, 0x98, 0x94);
        let gold = Color::rgb(0xFF, 0xCC, 0x44);
        let gold_bright = Color::rgb(0xFF, 0xF2, 0x9C);
        let arch_glow = Color::rgb(0xFF, 0xAE, 0x42);
        let arch_inner = Color::rgb(0xE0, 0x6E, 0x2C);
        let arch_dark = Color::rgb(0x6E, 0x2C, 0x34);

        // Raised marble plinth (`x = 64..256`, `y = 92..98`).
        canvas.rect(64, 92, 192, 6, marble_shade);
        canvas.rect(64, 92, 192, 1, marble_hi);
        canvas.rect(64, 97, 192, 1, marble_deep);

        // Four slender corner minarets (`x = 68, 92, 228, 252`).
        for &(mx, tall) in &[(68, true), (90, false), (230, false), (252, true)] {
            let top_y = if tall { 40 } else { 50 };
            let h = 92 - top_y;
            canvas.rect(mx - 3, top_y + 6, 7, h - 6, marble);
            canvas.rect(mx - 3, top_y + 6, 2, h - 6, marble_hi);
            canvas.rect(mx + 2, top_y + 6, 2, h - 6, marble_shade);
            // Minaret balconies.
            canvas.rect(mx - 4, top_y + 18, 9, 2, marble_deep);
            canvas.rect(mx - 4, top_y + 34, 9, 2, marble_deep);
            // Cupola dome & golden finial.
            canvas.rect(mx - 3, top_y + 2, 7, 4, marble_hi);
            canvas.rect(mx - 2, top_y, 5, 2, marble);
            canvas.rect(mx, top_y - 4, 1, 4, gold);
            canvas.px(mx, top_y - 5, gold_bright);
            // Warm glowing lantern inside the cupola.
            canvas.rect(mx - 1, top_y + 7, 3, 4, arch_glow);
        }

        // Main palace marble body (`x = 96..224`, `y = 56..92`).
        canvas.rect(96, 56, 128, 36, marble);
        canvas.rect(96, 56, 128, 2, marble_hi);
        canvas.rect(96, 58, 128, 1, gold);
        canvas.rect(218, 58, 6, 34, marble_shade);

        // Central grand pishtaq (tall arched gateway frame, `x = 138..182`, `y = 48..92`).
        canvas.rect(138, 48, 44, 44, marble_hi);
        canvas.rect(138, 48, 44, 2, gold);
        canvas.rect(140, 50, 40, 42, marble);
        canvas.rect(178, 50, 4, 42, marble_shade);

        // Iconic central Mughal onion dome (`x = 136..184`, `y = 22..48`).
        let dome_rows: [(i32, i32, i32); 11] = [
            (22, 159, 2),
            (24, 156, 8),
            (26, 152, 16),
            (28, 148, 24),
            (30, 144, 32),
            (33, 141, 38),
            (36, 140, 40),
            (39, 141, 38),
            (42, 143, 34),
            (45, 146, 28),
            (47, 148, 24),
        ];
        for &(dy, dx, dw) in &dome_rows {
            canvas.rect(dx, dy, dw, 3, marble);
            canvas.rect(dx, dy, (dw / 3).max(2), 3, marble_hi);
            canvas.rect(
                dx + dw - (dw / 4).max(2),
                dy,
                (dw / 4).max(2),
                3,
                marble_shade,
            );
        }
        // Golden lotus finial (*kalash*) atop the central dome.
        canvas.rect(159, 15, 2, 7, gold);
        canvas.rect(158, 18, 4, 2, gold_bright);
        canvas.px(159, 14, gold_bright);
        canvas.px(160, 14, gold_bright);

        // Twin flanking *chhatri* domes (`x = 114` and `x = 206`).
        for &cx in &[114, 206] {
            canvas.rect(cx - 8, 44, 16, 12, marble);
            canvas.rect(cx - 9, 46, 18, 6, marble_hi);
            canvas.rect(cx - 6, 41, 12, 4, marble);
            canvas.rect(cx - 3, 39, 6, 2, marble_hi);
            canvas.rect(cx, 35, 1, 4, gold);
            canvas.px(cx, 34, gold_bright);
            canvas.rect(cx - 4, 50, 8, 6, arch_dark);
            canvas.rect(cx - 2, 51, 4, 5, arch_glow);
        }

        // Grand central glowing Mughal arch (`x = 148..172`, `y = 58..92`).
        let pulse = if (self.scene.frame / 8) % 2 == 0 {
            255
        } else {
            228
        };
        canvas.rect(148, 62, 24, 30, arch_dark);
        canvas.rect(150, 59, 20, 4, arch_dark);
        canvas.rect(154, 56, 12, 4, arch_dark);
        canvas.rect(151, 64, 18, 28, scale_color(arch_inner, pulse));
        canvas.rect(154, 68, 12, 24, scale_color(arch_glow, pulse));
        canvas.rect(157, 74, 6, 18, gold_bright);

        // Flanking two-story arched palace alcoves (*jharokhas*).
        for &ax in &[104, 122, 188, 206] {
            for &ay in &[62, 78] {
                canvas.rect(ax, ay + 2, 10, 10, arch_dark);
                canvas.rect(ax + 2, ay, 6, 2, arch_dark);
                canvas.rect(ax + 2, ay + 3, 6, 9, scale_color(arch_glow, pulse));
                canvas.rect(ax + 4, ay + 5, 2, 5, gold_bright);
            }
        }

        // Row of twinkling festive clay diyas lining the marble palace plinth.
        for i in 0..15 {
            let dx = 72 + i * 12;
            let flicker = ((self.scene.frame / 4 + i as u32) & 1) == 0;
            canvas.rect(dx, 91, 2, 1, Color::rgb(0xC8, 0x52, 0x24));
            canvas.px(dx, 90, if flicker { gold_bright } else { gold });
        }
    }

    fn draw_marigold_garlands<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        // Festive orange & yellow marigold garlands (*torans*) draped across the upper courtyard frame.
        let marigold_orange = Color::rgb(0xFF, 0x7A, 0x18);
        let marigold_gold = Color::rgb(0xFF, 0xCE, 0x24);
        let rose_magenta = Color::rgb(0xF2, 0x2E, 0x78);
        let leaf_green = Color::rgb(0x28, 0x8E, 0x44);

        let sway = Wave16::GENTLE.at((self.scene.frame / 6) as usize) / 2;

        // Three graceful catenary festoon arcs across the top (`x = 0..108`, `108..212`, `212..320`).
        let spans: [(i32, i32); 3] = [(0, 108), (108, 212), (212, 320)];
        for (span_idx, &(x0, x1)) in spans.iter().enumerate() {
            let mid = (x0 + x1) / 2;
            let half = ((x1 - x0) / 2).max(1);
            for x in (x0..x1).step_by(4) {
                let d = (x - mid).abs();
                let sag = ((half * half - d * d) * 14) / (half * half);
                let y = 3 + sag + if (span_idx & 1) == 0 { sway } else { -sway };
                let col = match ((x / 4) as usize) % 3 {
                    0 => marigold_orange,
                    1 => marigold_gold,
                    _ => rose_magenta,
                };
                canvas.rect(x, y, 3, 3, col);
                canvas.px(x + 1, y - 1, leaf_green);
            }
        }

        // Hanging brass lanterns (*fanoos*) suspended at the two garland meeting points.
        let lantern_glow = if (self.scene.frame / 5) % 2 == 0 {
            Color::rgb(0xFF, 0xE6, 0x7A)
        } else {
            Color::rgb(0xFF, 0xB8, 0x42)
        };
        for &lx in &[108, 212] {
            canvas.rect(lx, 0, 1, 10, Color::rgb(0xA8, 0x78, 0x2C));
            canvas.rect(lx - 2, 10, 5, 2, Color::rgb(0xD8, 0x9C, 0x34));
            canvas.rect(lx - 3, 12, 7, 7, Color::rgb(0xB8, 0x52, 0x24));
            canvas.rect(lx - 2, 13, 5, 5, lantern_glow);
            canvas.rect(lx - 1, 19, 3, 2, Color::rgb(0xD8, 0x9C, 0x34));
        }
    }

    fn draw_reflecting_pool<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        // Royal garden walkways flanking the central reflecting pool (`y = 98..120`).
        canvas.rect(
            0,
            98,
            VIRTUAL_WIDTH as i32,
            22,
            Color::rgb(0x28, 0x38, 0x3C),
        );
        canvas.rect(0, 98, VIRTUAL_WIDTH as i32, 2, Color::rgb(0xC8, 0xB2, 0x9C));

        // Central turquoise-indigo marble reflecting pool (`x = 56..264`, `y = 100..118`).
        canvas.rect(54, 99, 212, 20, Color::rgb(0xD8, 0xC4, 0xB0));
        canvas.rect(56, 100, 208, 18, Color::rgb(0x16, 0x3A, 0x62));
        canvas.rect(56, 100, 208, 5, Color::rgb(0x24, 0x4C, 0x76));
        canvas.rect(56, 113, 208, 5, Color::rgb(0x12, 0x2C, 0x4E));

        // Rippling golden reflection of the central Mughal dome & glowing arch.
        for row in 0..8 {
            let y = 101 + row * 2;
            let ripple = Wave16::GENTLE.at(((self.scene.frame / 4) as usize) + (row as usize));
            let w = 44 - row * 3;
            let rx = 160 - w / 2 + ripple;
            let ref_col = if row < 3 {
                Color::rgb(0xD8, 0x9C, 0x5E)
            } else {
                Color::rgb(0x98, 0x74, 0x6A)
            };
            canvas.rect(rx, y, w, 1, ref_col);
            canvas.rect(155 + ripple, y, 10, 1, Color::rgb(0xFF, 0xCA, 0x66));
        }

        // Drifting floating lotus diyas glowing warmly on the water surface.
        for diya in &self.scene.diyas {
            let dx = diya.x();
            let dy = diya.y();
            let bob =
                Wave16::GENTLE.at(((self.scene.frame / 8) as usize) + diya.phase() as usize) / 3;
            let fy = dy + bob;
            // Warm water shimmer underneath the diya.
            canvas.rect(dx - 4, fy + 2, 9, 1, Color::rgb(0x88, 0x6A, 0x48));
            // Pink lotus petal bowl.
            canvas.rect(dx - 2, fy + 1, 5, 1, Color::rgb(0xF0, 0x4A, 0x88));
            canvas.rect(dx - 1, fy, 3, 1, Color::rgb(0xFF, 0x88, 0xB4));
            // Flickering golden flame.
            let bright = ((self.scene.frame / 3 + u32::from(diya.phase())) & 1) == 0;
            canvas.px(
                dx,
                fy - 1,
                if bright {
                    Color::rgb(0xFF, 0xF6, 0xAE)
                } else {
                    Color::rgb(0xFF, 0xAE, 0x34)
                },
            );
        }
    }

    fn draw_marble_courtyard<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        // Ornate carved marble terrace balustrade separating the pool from the dance courtyard.
        canvas.rect(
            0,
            118,
            VIRTUAL_WIDTH as i32,
            4,
            Color::rgb(0xE8, 0xD6, 0xC0),
        );
        canvas.rect(
            0,
            118,
            VIRTUAL_WIDTH as i32,
            1,
            Color::rgb(0xFF, 0xF4, 0xE2),
        );
        canvas.rect(
            0,
            121,
            VIRTUAL_WIDTH as i32,
            1,
            Color::rgb(0x9A, 0x7A, 0x6A),
        );

        // Warm sandstone & ivory marble dance courtyard (`y = 122..180`).
        let tile_light = Color::rgb(0xD6, 0xAE, 0x8C);
        let tile_warm = Color::rgb(0xC2, 0x92, 0x74);
        let tile_rose = Color::rgb(0xA6, 0x6E, 0x5E);
        let tile_line = Color::rgb(0x88, 0x54, 0x4C);

        canvas.rect(0, 122, VIRTUAL_WIDTH as i32, 58, tile_warm);
        for row in 0..6 {
            let y = 122 + row * 10;
            let row_col = if (row & 1) == 0 {
                tile_light
            } else {
                tile_warm
            };
            canvas.rect(0, y, VIRTUAL_WIDTH as i32, 9, row_col);
            canvas.rect(0, y + 9, VIRTUAL_WIDTH as i32, 1, tile_line);

            // Subtle sandstone inlay checkerboard accents.
            let step = 24 + row * 2;
            let offset = if (row & 1) == 0 { 0 } else { step / 2 };
            let mut x = offset;
            while x < VIRTUAL_WIDTH as i32 {
                canvas.rect(x, y + 1, 10, 7, tile_rose);
                x += step;
            }
        }

        // Festive ornate circular Rangoli medallion painted on the center dance floor (`x = 160, y = 156`).
        let rx = 160;
        let ry = 156;
        canvas.rect(rx - 44, ry - 9, 88, 18, Color::rgb(0x9E, 0x24, 0x56));
        canvas.rect(rx - 38, ry - 7, 76, 14, Color::rgb(0xE8, 0x5A, 0x28));
        canvas.rect(rx - 30, ry - 5, 60, 10, Color::rgb(0xFF, 0xC6, 0x36));
        canvas.rect(rx - 20, ry - 3, 40, 6, Color::rgb(0x28, 0x9C, 0x96));
        canvas.rect(rx - 10, ry - 2, 20, 4, Color::rgb(0xFF, 0xF0, 0xB8));
    }

    fn draw_incense_braziers<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let brass = Color::rgb(0xD8, 0x9C, 0x32);
        let brass_hi = Color::rgb(0xFF, 0xDC, 0x6A);
        let brass_dark = Color::rgb(0x88, 0x58, 0x1E);
        let ember = if (self.scene.frame / 4) % 2 == 0 {
            Color::rgb(0xFF, 0x84, 0x24)
        } else {
            Color::rgb(0xFF, 0xCC, 0x44)
        };
        let smoke_tint = Color::rgb(0xEC, 0xD8, 0xE8);

        for &(bx, by) in &[LEFT_BRAZIER_ORIGIN, RIGHT_BRAZIER_ORIGIN] {
            // Ornate brass tripod pedestal & bowl.
            canvas.rect(bx - 5, by + 10, 11, 2, brass_dark);
            canvas.rect(bx - 2, by + 4, 5, 6, brass);
            canvas.rect(bx - 1, by + 4, 2, 6, brass_hi);
            canvas.rect(bx - 6, by, 13, 4, brass);
            canvas.rect(bx - 5, by + 1, 11, 2, brass_hi);
            canvas.rect(bx - 4, by - 1, 9, 2, ember);
        }

        // Fragrant incense smoke plumes via shared RisingPuff!
        for puff in &self.scene.left_incense {
            puff.draw(canvas, smoke_tint, 18);
        }
        for puff in &self.scene.right_incense {
            puff.draw(canvas, smoke_tint, 18);
        }
    }
}
