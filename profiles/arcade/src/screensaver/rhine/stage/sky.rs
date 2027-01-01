//! Dynamic Day -> Sunset -> Night -> Dawn sky, sun/moon, twinkling [`Starfield`], drifting clouds,
//! and iconic far Rhine bank (*Rheinufer*) with rolling vineyard hills, twin-spired cathedral
//! silhouette, riverside houses, and hilltop castle whose windows glow warmly at night.

use badger_compositor::{Color, Framebuffer};

use super::super::super::canvas::{
    lerp_color, scale_color, PixelCanvas, SkyBands, Starfield, Wave16, VIRTUAL_WIDTH,
};
use super::super::{RhineScene, DAY_CYCLE_FRAMES};

/// Bright summer afternoon Rhine sky (`y = 0..88`, 8 bands of 11 px).
const DAY_SKY: [Color; 8] = [
    Color::rgb(0x28, 0x74, 0xC8),
    Color::rgb(0x38, 0x88, 0xD8),
    Color::rgb(0x4E, 0x9C, 0xE2),
    Color::rgb(0x68, 0xB0, 0xEC),
    Color::rgb(0x84, 0xC4, 0xF2),
    Color::rgb(0xA0, 0xD6, 0xF8),
    Color::rgb(0xBC, 0xE4, 0xFC),
    Color::rgb(0xD8, 0xEE, 0xFC),
];

/// Warm golden-coral Rhine sunset / sunrise sky.
const TWILIGHT_SKY: [Color; 8] = [
    Color::rgb(0x26, 0x1A, 0x4E),
    Color::rgb(0x44, 0x22, 0x5E),
    Color::rgb(0x6E, 0x2C, 0x62),
    Color::rgb(0xA2, 0x3E, 0x5A),
    Color::rgb(0xD0, 0x5A, 0x4E),
    Color::rgb(0xEC, 0x80, 0x46),
    Color::rgb(0xF8, 0xAA, 0x54),
    Color::rgb(0xFC, 0xCE, 0x74),
];

/// Deep starry Rhineland night sky.
const NIGHT_SKY: [Color; 8] = [
    Color::rgb(0x06, 0x0A, 0x1C),
    Color::rgb(0x0A, 0x10, 0x28),
    Color::rgb(0x0E, 0x16, 0x34),
    Color::rgb(0x14, 0x1E, 0x40),
    Color::rgb(0x1A, 0x26, 0x4C),
    Color::rgb(0x20, 0x2E, 0x58),
    Color::rgb(0x26, 0x36, 0x62),
    Color::rgb(0x2E, 0x40, 0x6E),
];

/// Twinkling night-sky stars `(x, y, phase)` above the Rhine horizon.
const RHINE_STARS: [(i32, i32, u32); 20] = [
    (14, 8, 0),
    (36, 16, 4),
    (62, 7, 9),
    (88, 18, 2),
    (112, 10, 13),
    (138, 6, 7),
    (164, 15, 11),
    (190, 9, 3),
    (216, 17, 15),
    (242, 8, 6),
    (268, 14, 10),
    (294, 7, 1),
    (310, 19, 8),
    (26, 30, 5),
    (74, 28, 12),
    (128, 26, 14),
    (178, 32, 4),
    (228, 29, 9),
    (276, 27, 2),
    (304, 34, 11),
];

/// Sky, celestial bodies, clouds, and far Rhine riverbank view.
pub(super) struct RhineSky<'a> {
    scene: &'a RhineScene,
}

impl<'a> RhineSky<'a> {
    pub(super) const fn new(scene: &'a RhineScene) -> Self {
        Self { scene }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let night = self.scene.night_factor();
        let twilight = self.scene.twilight_factor();

        // Blend sky bands smoothly across Day -> Twilight -> Night -> Twilight -> Day.
        let mut bands = [Color::rgb(0, 0, 0); 8];
        for i in 0..8 {
            let base = lerp_color(DAY_SKY[i], NIGHT_SKY[i], night);
            bands[i] = lerp_color(base, TWILIGHT_SKY[i], twilight);
        }
        SkyBands::new(0, 11, &bands).draw(canvas);

        // Twinkling Starfield fades in smoothly as night falls.
        if night > 72 {
            let star_vis = ((u32::from(night - 72) * 256) / 184).min(256) as u16;
            Starfield::new(
                &RHINE_STARS,
                scale_color(Color::rgb(0xFF, 0xFC, 0xE6), star_vis),
                scale_color(Color::rgb(0xC8, 0xDA, 0xF8), star_vis),
                scale_color(Color::rgb(0x64, 0x7A, 0xA8), star_vis),
            )
            .draw(canvas, self.scene.frame);
        }

        self.draw_celestial_body(canvas, night, twilight);
        self.draw_clouds(canvas, night, twilight);
        self.draw_far_rhine_bank(canvas, night, twilight);
    }

    fn draw_celestial_body<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        night: u16,
        twilight: u16,
    ) {
        let t = self.scene.day_tick();

        // Sun visible during Day, Sunset, and late Dawn (`t < 192` or `t >= 328`).
        if !(192..328).contains(&t) {
            // Map day/twilight tick onto a smooth arc across `x = 46..274`.
            let sun_progress = if t >= 328 {
                t - 328
            } else {
                t + (DAY_CYCLE_FRAMES - 328)
            };
            let span = 192 + (DAY_CYCLE_FRAMES - 328); // 264 frames
            let sx = 44 + ((sun_progress as i32 * 232) / span as i32);
            let centered = (sun_progress as i32) - (span as i32 / 2);
            let arc = (centered * centered) / 360;
            let sy = (18 + arc).min(78);

            let halo_col = lerp_color(
                Color::rgb(0xFF, 0xF0, 0x9C),
                Color::rgb(0xFF, 0x86, 0x48),
                twilight,
            );
            let core_col = lerp_color(
                Color::rgb(0xFF, 0xFC, 0xD8),
                Color::rgb(0xFF, 0xCA, 0x6C),
                twilight,
            );

            canvas.rect(sx - 7, sy - 6, 15, 13, halo_col);
            canvas.rect(sx - 5, sy - 5, 11, 11, core_col);
            canvas.rect(sx - 3, sy - 3, 7, 7, Color::rgb(0xFF, 0xFE, 0xEA));
        }

        // Full glowing moon rises and arcs across the sky during dusk, night, and early dawn.
        if (156..364).contains(&t) {
            let local = (t - 156) as i32;
            let span = 208i32;
            let mx = 52 + (local * 216) / span;
            let centered = local - span / 2;
            let my = (18 + (centered * centered) / 260).min(74);
            let vis = night.max(64);
            let glow = scale_color(Color::rgb(0x46, 0x5C, 0x8A), vis);
            let moon = scale_color(Color::rgb(0xF6, 0xF2, 0xD8), vis);
            let bright = scale_color(Color::rgb(0xFF, 0xFD, 0xEE), vis);

            canvas.rect(mx - 7, my - 6, 15, 13, glow);
            canvas.rect(mx - 5, my - 4, 11, 9, moon);
            canvas.rect(mx - 4, my - 5, 9, 11, moon);
            canvas.rect(mx - 3, my - 3, 6, 6, bright);
        }
    }

    fn draw_clouds<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        night: u16,
        twilight: u16,
    ) {
        let day_cloud = Color::rgb(0xF4, 0xF8, 0xFF);
        let dusk_cloud = Color::rgb(0xFA, 0xB8, 0x84);
        let night_cloud = Color::rgb(0x28, 0x36, 0x58);
        let col = lerp_color(
            lerp_color(day_cloud, night_cloud, night),
            dusk_cloud,
            twilight,
        );
        let shade = scale_color(col, 210);

        let clouds = [(28, 22, 26), (132, 16, 32), (240, 26, 24)];
        for (idx, &(base_x, y, w)) in clouds.iter().enumerate() {
            let drift =
                (self.scene.frame as i32 / (4 + idx as i32)) % ((VIRTUAL_WIDTH as i32) + 48);
            let cx = ((base_x + drift) % ((VIRTUAL_WIDTH as i32) + 48)) - 24;
            canvas.rect(cx + 4, y - 3, w - 8, 3, col);
            canvas.rect(cx, y, w, 4, col);
            canvas.rect(cx + 2, y + 3, w - 4, 2, shade);
        }
    }

    fn draw_far_rhine_bank<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        night: u16,
        twilight: u16,
    ) {
        let hill_far = lerp_color(
            lerp_color(
                Color::rgb(0x4E, 0x82, 0x64),
                Color::rgb(0x16, 0x20, 0x3A),
                night,
            ),
            Color::rgb(0x64, 0x38, 0x58),
            twilight,
        );
        let hill_near = lerp_color(
            lerp_color(
                Color::rgb(0x38, 0x6C, 0x46),
                Color::rgb(0x10, 0x18, 0x2C),
                night,
            ),
            Color::rgb(0x48, 0x28, 0x44),
            twilight,
        );

        // Rolling Siebengebirge / Mittelrhein vineyard hills (`y = 66..92`).
        for x in 0..(VIRTUAL_WIDTH as i32) {
            let h1 = 74 + Wave16::STANDARD.at(((x / 12) as usize) & 15) * 2;
            canvas.rect(x, h1, 1, 92 - h1, hill_far);
            let h2 = 81 + Wave16::GENTLE.at((((x + 40) / 8) as usize) & 15);
            canvas.rect(x, h2, 1, 92 - h2, hill_near);
        }

        // Iconic twin-spired Rhine Cathedral silhouette (Kölner Dom homage) on the left bank (`x = 58`).
        let stone = lerp_color(
            lerp_color(
                Color::rgb(0x5A, 0x62, 0x6E),
                Color::rgb(0x18, 0x20, 0x34),
                night,
            ),
            Color::rgb(0x4A, 0x30, 0x48),
            twilight,
        );
        let stone_hi = lerp_color(stone, Color::rgb(0x8E, 0x96, 0xA4), 64);
        let cx = 56;
        // Main nave
        canvas.rect(cx - 10, 74, 24, 18, stone);
        // Twin Gothic towers & spires
        canvas.rect(cx - 8, 56, 6, 36, stone);
        canvas.rect(cx + 2, 56, 6, 36, stone);
        canvas.rect(cx - 7, 50, 4, 6, stone_hi);
        canvas.rect(cx + 3, 50, 4, 6, stone_hi);
        canvas.rect(cx - 6, 45, 2, 5, stone_hi);
        canvas.rect(cx + 4, 45, 2, 5, stone_hi);
        canvas.px(cx - 5, 43, stone_hi);
        canvas.px(cx + 5, 43, stone_hi);
        // Warm stained-glass rose window at dusk/night
        if self.scene.lights_on() {
            canvas.rect(cx - 1, 78, 3, 4, Color::rgb(0xFF, 0xC8, 0x66));
            canvas.px(cx - 6, 64, Color::rgb(0xFF, 0xD8, 0x80));
            canvas.px(cx + 4, 64, Color::rgb(0xFF, 0xD8, 0x80));
        }

        // Hilltop Rhine castle (Burg) on the right bank (`x = 252`).
        let bx = 252;
        canvas.rect(bx, 66, 16, 14, stone);
        canvas.rect(bx + 2, 58, 5, 10, stone_hi);
        canvas.rect(bx + 11, 61, 4, 7, stone);
        // Castle roof & battlement
        let roof = lerp_color(
            Color::rgb(0x88, 0x38, 0x34),
            Color::rgb(0x28, 0x16, 0x26),
            night,
        );
        canvas.rect(bx + 1, 56, 7, 2, roof);
        canvas.rect(bx + 3, 54, 3, 2, roof);
        if self.scene.lights_on() {
            canvas.px(bx + 4, 62, Color::rgb(0xFF, 0xD4, 0x72));
            canvas.rect(bx + 6, 71, 2, 2, Color::rgb(0xFF, 0xC2, 0x5C));
            canvas.px(bx + 12, 71, Color::rgb(0xFF, 0xD4, 0x72));
        }

        // Quaint riverside Rhine town houses along the embankment (`y = 82..92`).
        let house_specs = [
            (16, 12, 9, Color::rgb(0xD8, 0xC8, 0xA8)),
            (30, 10, 8, Color::rgb(0xC8, 0xA8, 0x98)),
            (88, 12, 9, Color::rgb(0xDC, 0xCE, 0xB4)),
            (102, 11, 8, Color::rgb(0xD0, 0xB4, 0x9E)),
            (196, 13, 9, Color::rgb(0xD8, 0xC4, 0xA6)),
            (212, 11, 8, Color::rgb(0xCC, 0xAE, 0x96)),
            (278, 14, 9, Color::rgb(0xDC, 0xCA, 0xAC)),
            (294, 12, 8, Color::rgb(0xC8, 0xB2, 0x9E)),
        ];
        for (idx, &(hx, hw, hh, day_wall)) in house_specs.iter().enumerate() {
            let wall = lerp_color(day_wall, Color::rgb(0x1E, 0x26, 0x3A), night);
            let hy = 92 - hh;
            canvas.rect(hx, hy, hw, hh, wall);
            canvas.rect(hx - 1, hy - 2, hw + 2, 2, roof);
            if self.scene.lights_on() {
                let win_col = if (idx + (self.scene.frame as usize / 40)) % 3 == 0 {
                    Color::rgb(0xFF, 0xE2, 0x8A)
                } else {
                    Color::rgb(0xFF, 0xB8, 0x52)
                };
                canvas.rect(hx + 2, hy + 3, 2, 2, win_col);
                if hw >= 12 {
                    canvas.rect(hx + hw - 4, hy + 3, 2, 2, win_col);
                }
            }
        }

        // Stone riverside embankment wall at `y = 90..92`.
        let wall_col = lerp_color(
            Color::rgb(0x6E, 0x72, 0x78),
            Color::rgb(0x1C, 0x22, 0x34),
            night,
        );
        canvas.rect(0, 90, VIRTUAL_WIDTH as i32, 2, wall_col);
    }
}
