//! Starry midnight Manhattan sky, crescent moon, sweeping Art-Deco premiere searchlights,
//! and distant cruising helicopter.

use badger_compositor::{Color, Framebuffer};

use super::super::super::canvas::{scale_color, PixelCanvas, SkyBands, Wave16, VIRTUAL_WIDTH};

/// Midnight Manhattan sky gradient (`y = 0..96`, 8 px per band).
const NYC_SKY_BANDS: [Color; 12] = [
    Color::rgb(0x04, 0x05, 0x12), // Zenith obsidian midnight
    Color::rgb(0x07, 0x09, 0x1C), // Deep Manhattan night
    Color::rgb(0x0B, 0x0E, 0x28), // Midnight navy
    Color::rgb(0x10, 0x14, 0x34), // Upper skyline indigo
    Color::rgb(0x16, 0x1A, 0x40), // Art-Deco twilight blue
    Color::rgb(0x1C, 0x20, 0x48), // High-rise mist
    Color::rgb(0x23, 0x24, 0x4C), // Midtown violet-navy
    Color::rgb(0x2B, 0x28, 0x4E), // Distant cloud haze
    Color::rgb(0x34, 0x2D, 0x4C), // Warm city light pollution
    Color::rgb(0x3E, 0x31, 0x46), // Amber skyline aura
    Color::rgb(0x46, 0x34, 0x3E), // Golden avenue glow
    Color::rgb(0x32, 0x25, 0x34), // Deep street canyon rim
];

/// Twinkling night sky stars `(x, y, phase)`.
const STARS: [(i32, i32, u32); 20] = [
    (12, 8, 0),
    (34, 16, 4),
    (56, 6, 9),
    (78, 22, 2),
    (96, 10, 11),
    (118, 18, 6),
    (138, 7, 13),
    (168, 12, 3),
    (186, 6, 8),
    (204, 20, 15),
    (222, 9, 5),
    (242, 14, 10),
    (258, 7, 1),
    (298, 12, 7),
    (310, 24, 12),
    (22, 32, 14),
    (68, 36, 3),
    (194, 34, 9),
    (248, 30, 6),
    (304, 38, 11),
];

/// Starry Manhattan midnight sky gradient with glowing Art-Deco crescent moon.
pub(super) struct MidnightSky {
    frame: u32,
}

impl MidnightSky {
    pub(super) const fn new(frame: u32) -> Self {
        Self { frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        SkyBands::new(0, 8, &NYC_SKY_BANDS).draw(canvas);

        // Twinkling midnight stars.
        for &(x, y, phase) in &STARS {
            let cyc = (self.frame / 5 + phase) % 16;
            let color = match cyc {
                0 => Color::rgb(0xFF, 0xFA, 0xE6),
                1 | 15 => Color::rgb(0x98, 0xA8, 0xD4),
                _ => Color::rgb(0x46, 0x52, 0x7A),
            };
            canvas.px(x, y, color);
        }

        // Glowing Art-Deco crescent moon in the upper right sky.
        let mx = 278;
        let my = 18;
        canvas.rect(mx - 6, my - 5, 13, 11, Color::rgb(0x1E, 0x22, 0x42));
        canvas.rect(mx - 4, my - 4, 9, 9, Color::rgb(0xF6, 0xEC, 0xC4));
        canvas.rect(mx - 3, my - 5, 7, 1, Color::rgb(0xF6, 0xEC, 0xC4));
        canvas.rect(mx - 3, my + 5, 7, 1, Color::rgb(0xF6, 0xEC, 0xC4));
        canvas.rect(mx - 5, my - 3, 1, 7, Color::rgb(0xF6, 0xEC, 0xC4));
        canvas.rect(mx + 5, my - 3, 1, 7, Color::rgb(0xF6, 0xEC, 0xC4));
        // Carve crescent shadow on the upper-left side of the moon.
        canvas.rect(mx - 4, my - 4, 6, 7, Color::rgb(0x0B, 0x0E, 0x28));
        canvas.rect(mx - 2, my - 5, 4, 2, Color::rgb(0x0B, 0x0E, 0x28));
    }
}

/// Pair of sweeping Art-Deco premiere searchlights crossing the Manhattan night sky.
pub(super) struct Searchlights {
    frame: u32,
}

impl Searchlights {
    pub(super) const fn new(frame: u32) -> Self {
        Self { frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let sway_a = Wave16::STANDARD.at((self.frame / 6) as usize) * 7;
        let sway_b = Wave16::STANDARD.at((self.frame / 7 + 6) as usize) * 8;
        SearchlightBeam::new(88, 66, 88 + sway_a, 0, Color::rgb(0x4E, 0x46, 0x62)).draw(canvas);
        SearchlightBeam::new(236, 66, 236 + sway_b, 0, Color::rgb(0x44, 0x48, 0x66)).draw(canvas);
    }
}

/// Single tapered atmospheric searchlight cone projecting upward from the skyline.
struct SearchlightBeam {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    color: Color,
}

impl SearchlightBeam {
    const fn new(x0: i32, y0: i32, x1: i32, y1: i32, color: Color) -> Self {
        Self {
            x0,
            y0,
            x1,
            y1,
            color,
        }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let steps = (self.y0 - self.y1).max(1);
        for s in 0..steps {
            let y = self.y0 - s;
            let x = self.x0 + ((self.x1 - self.x0) * s) / steps;
            let half_w = 1 + (s * 4) / steps;
            let intensity = 220u16.saturating_sub(((s * 120) / steps) as u16);
            canvas.rect(
                x - half_w,
                y,
                half_w * 2,
                1,
                scale_color(self.color, intensity),
            );
        }
    }
}

/// Distant Manhattan night helicopter cruising across the upper skyline with blinking strobes.
pub(super) struct DistantHelicopter {
    frame: u32,
}

impl DistantHelicopter {
    pub(super) const fn new(frame: u32) -> Self {
        Self { frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let hx = ((self.frame / 2) % 420) as i32 - 40;
        if !(0..VIRTUAL_WIDTH as i32).contains(&hx) {
            return;
        }
        let hy = 24 + (Wave16::STANDARD.at((self.frame / 8) as usize) / 3);
        let body = Color::rgb(0x28, 0x2C, 0x44);
        canvas.rect(hx, hy, 6, 2, body);
        canvas.rect(hx - 4, hy, 4, 1, body);
        // Spinning rotor pixels.
        let rotor_w = if (self.frame % 2) == 0 { 9 } else { 5 };
        canvas.rect(
            hx + 3 - rotor_w / 2,
            hy - 1,
            rotor_w,
            1,
            Color::rgb(0x6E, 0x76, 0x98),
        );
        // Blinking red/white aircraft strobe.
        if (self.frame / 6) % 2 == 0 {
            canvas.px(hx + 1, hy + 1, Color::rgb(0xFF, 0x32, 0x40));
            canvas.px(hx - 4, hy, Color::rgb(0xFF, 0xF4, 0xD8));
        }
    }
}
