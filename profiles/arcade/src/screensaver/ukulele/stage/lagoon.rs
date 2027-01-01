//! Pacific sunset ocean bands, shimmering sun reflection path, frothy shoreline surf, and
//! playful leaping dolphins with takeoff and re-entry splash crowns.

use badger_compositor::{Color, Framebuffer};

use super::super::super::canvas::{PixelCanvas, Wave16, VIRTUAL_WIDTH};
use super::super::{DolphinJump, IslandEvent};

/// Pacific sunset ocean bands (`y = 92..130`).
const OCEAN_BANDS: [Color; 5] = [
    Color::rgb(0x26, 0x4A, 0x6E), // Deep horizon lagoon blue
    Color::rgb(0x1E, 0x5C, 0x7A), // Tropical teal blue
    Color::rgb(0x1C, 0x72, 0x86), // Mid lagoon turquoise
    Color::rgb(0x24, 0x8C, 0x94), // Shallow reef aqua
    Color::rgb(0x38, 0xA8, 0xA4), // Sunlit shoreline surf aqua
];

/// Pacific lagoon waters with golden sun shimmer, wave glints, and rolling shoreline surf.
pub(super) struct PacificOcean {
    frame: u32,
    event: IslandEvent,
}

impl PacificOcean {
    pub(super) const fn new(frame: u32, event: IslandEvent) -> Self {
        Self { frame, event }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let w = VIRTUAL_WIDTH as i32;
        for (i, &color) in OCEAN_BANDS.iter().enumerate() {
            let y = 92 + (i as i32) * 8;
            let h = if i == OCEAN_BANDS.len() - 1 { 6 } else { 8 };
            canvas.rect(0, y, w, h, color);
        }

        // Shimmering golden sun reflection path dancing across the water under x = 232.
        let sun_x = 232i32;
        for row in 0..18i32 {
            let y = 93 + row * 2;
            let half_w = 18 - (row / 2).min(12) + (row % 3);
            let sway = Wave16::STANDARD.at((self.frame / 3) as usize + (row as usize) * 2) / 2;
            let col = if row < 6 {
                Color::rgb(0xFF, 0xE6, 0x84)
            } else if row < 12 {
                Color::rgb(0xFF, 0xB8, 0x52)
            } else {
                Color::rgb(0xF0, 0x90, 0x48)
            };
            canvas.rect(sun_x - half_w + sway, y, half_w * 2, 1, col);
        }

        // Subtle horizontal lagoon wave glints.
        let glint_col = Color::rgb(0x64, 0xBE, 0xC0);
        for i in 0..9i32 {
            let wx = ((i * 39 + (self.frame as i32 / 2)) % (w - 16)) + 8;
            let wy = 98 + (i % 4) * 7;
            canvas.rect(wx, wy, 7, 1, glint_col);
        }

        // Rolling frothy white shoreline surf waves lapping onto the beach (y = 126..132).
        let breeze_extra = if matches!(self.event, IslandEvent::OceanBreeze { .. }) {
            2
        } else {
            0
        };
        let surf_phase = Wave16::STANDARD.at((self.frame / 4) as usize) / 2;
        let foam_y = 128 + (surf_phase / 2);
        let foam_bright = Color::rgb(0xE8, 0xFA, 0xF8);
        let foam_soft = Color::rgb(0x98, 0xD8, 0xD4);
        for x in (0..w).step_by(8) {
            let local = Wave16::STANDARD.at((x / 8) as usize + (self.frame / 5) as usize) / 3;
            canvas.rect(x, foam_y + local, 7, 2 + breeze_extra / 2, foam_bright);
            canvas.rect(x + 2, foam_y + local + 2, 5, 1, foam_soft);
        }
    }
}

impl DolphinJump {
    pub(super) fn draw<F: Framebuffer>(self, canvas: &mut PixelCanvas<'_, F>) {
        if !self.is_active() {
            return;
        }

        let t = i32::from(self.age);
        let max_t = i32::from(self.max_age.max(1));
        let start_x = i32::from(self.start_x);
        let water_y = i32::from(self.water_y);
        let arc_dx = i32::from(self.arc_dx);
        let arc_h = i32::from(self.arc_height);
        let dir = if arc_dx >= 0 { 1 } else { -1 };

        // Smooth parabolic trajectory arching out of the turquoise lagoon and back in.
        let cx = start_x + (arc_dx * t) / max_t;
        let lift = (4 * arc_h * t * (max_t - t)) / (max_t * max_t);
        let cy = water_y - lift;

        // Draw takeoff splash droplets when breaching out of the water.
        if t < 10 {
            DolphinSplash::new(start_x, water_y, t).draw(canvas);
        }
        // Draw re-entry splash crown when diving back into the lagoon.
        if t + 10 >= max_t {
            let dive_t = (t - (max_t - 10)).max(0);
            DolphinSplash::new(start_x + arc_dx, water_y, dive_t).draw(canvas);
        }

        let back = Color::rgb(0x28, 0x44, 0x62);
        let sun_rim = Color::rgb(0x7C, 0xA8, 0xC4);
        let belly = Color::rgb(0xC2, 0xDE, 0xE8);

        let mut plot = |ox: i32, oy: i32, col: Color| {
            let px = cx + ox * dir;
            let py = cy + oy;
            if py <= water_y {
                canvas.px(px, py, col);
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
}

/// Expanding lagoon foam ripple and arcing spray droplets for a dolphin breach or dive.
struct DolphinSplash {
    x: i32,
    water_y: i32,
    age: i32,
}

impl DolphinSplash {
    const fn new(x: i32, water_y: i32, age: i32) -> Self {
        Self { x, water_y, age }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let foam = Color::rgb(0xEC, 0xFC, 0xFF);
        let aqua = Color::rgb(0x88, 0xDC, 0xE6);
        let spread = 3 + self.age / 2;

        // Expanding foam ripple on the lagoon surface.
        canvas.rect(self.x - spread, self.water_y, spread * 2 + 1, 1, aqua);
        canvas.rect(self.x - spread / 2, self.water_y, spread + 1, 1, foam);

        // Arcing white spray droplets popping upward and falling back.
        let drop_h = (5 - (self.age - 4).abs()).max(0);
        if drop_h > 0 {
            canvas.px(self.x - spread + 1, self.water_y - drop_h, foam);
            canvas.px(self.x + spread - 1, self.water_y - drop_h, foam);
            canvas.px(self.x - 1, self.water_y - drop_h - 1, foam);
            canvas.px(self.x + 2, self.water_y - drop_h - 1, aqua);
        }
    }
}
