//! Big-city night sky, crescent moon, distant aircraft, flanking metropolitan skyscrapers with
//! neon billboards and twinkling windows, and illuminated night boulevard with passing taxis/cars.

use badger_compositor::{Color, Framebuffer};

use super::super::super::canvas::{
    scale_color, PixelCanvas, SkyBands, Starfield, Wave16, VIRTUAL_WIDTH,
};
use super::super::StreetCar;

/// Deep metropolitan night sky gradient (`y = 0..160`, 10 bands of 16 px).
const CITY_SKY_BANDS: [Color; 10] = [
    Color::rgb(0x04, 0x06, 0x14), // Zenith obsidian midnight
    Color::rgb(0x07, 0x0A, 0x1E), // Deep night blue
    Color::rgb(0x0B, 0x0F, 0x2A), // High-altitude navy
    Color::rgb(0x10, 0x15, 0x36), // Upper metropolis indigo
    Color::rgb(0x16, 0x1B, 0x42), // Midnight skyline blue
    Color::rgb(0x1E, 0x21, 0x4B), // City mist violet
    Color::rgb(0x28, 0x25, 0x52), // Neon dusk haze
    Color::rgb(0x34, 0x2A, 0x54), // Distant city light pollution
    Color::rgb(0x42, 0x30, 0x4E), // Warm boulevard aura
    Color::rgb(0x36, 0x26, 0x3E), // Street-canyon twilight
];

/// Twinkling night sky stars `(x, y, phase)` placed cleanly around the central high-rise.
const STARS: [(i32, i32, u32); 20] = [
    (10, 8, 0),
    (28, 18, 4),
    (46, 7, 9),
    (66, 22, 2),
    (84, 6, 11),
    (108, 11, 5),
    (138, 5, 13),
    (176, 9, 3),
    (206, 6, 8),
    (234, 12, 15),
    (256, 7, 6),
    (276, 16, 1),
    (298, 9, 10),
    (312, 24, 12),
    (18, 34, 14),
    (56, 38, 7),
    (250, 32, 3),
    (288, 38, 9),
    (306, 44, 5),
    (38, 28, 11),
];

/// Starry metropolitan sky backdrop with crescent moon and distant cruising night aircraft.
pub(super) struct CitySky {
    frame: u32,
}

impl CitySky {
    pub(super) const fn new(frame: u32) -> Self {
        Self { frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        SkyBands::new(0, 16, &CITY_SKY_BANDS).draw(canvas);
        Starfield::new(
            &STARS,
            Color::rgb(0xFF, 0xFA, 0xE6),
            Color::rgb(0x9E, 0xAE, 0xDC),
            Color::rgb(0x46, 0x52, 0x7A),
        )
        .draw(canvas, self.frame);

        // Glowing warm crescent moon on the upper-left sky (`x = 42, y = 18`).
        let mx = 42;
        let my = 18;
        canvas.rect(mx - 6, my - 5, 13, 11, Color::rgb(0x18, 0x1E, 0x3C));
        canvas.rect(mx - 4, my - 4, 9, 9, Color::rgb(0xFA, 0xEE, 0xC2));
        canvas.rect(mx - 3, my - 5, 7, 1, Color::rgb(0xFA, 0xEE, 0xC2));
        canvas.rect(mx - 3, my + 5, 7, 1, Color::rgb(0xFA, 0xEE, 0xC2));
        canvas.rect(mx - 5, my - 3, 1, 7, Color::rgb(0xFA, 0xEE, 0xC2));
        canvas.rect(mx + 5, my - 3, 1, 7, Color::rgb(0xFA, 0xEE, 0xC2));
        // Crescent shadow matching upper sky band.
        canvas.rect(mx - 1, my - 4, 6, 7, CITY_SKY_BANDS[1]);
        canvas.rect(mx + 1, my - 5, 4, 2, CITY_SKY_BANDS[1]);

        // Distant night airliner gliding slowly across the upper sky with blinking wingtip strobes.
        let px = (VIRTUAL_WIDTH as i32) + 28 - ((self.frame / 2) % 390) as i32;
        if (-6..(VIRTUAL_WIDTH as i32) + 4).contains(&px) {
            let py = 12 + (Wave16::GENTLE.at((self.frame / 10) as usize) / 3);
            canvas.rect(px, py, 6, 1, Color::rgb(0x52, 0x5C, 0x80));
            canvas.px(px + 5, py - 1, Color::rgb(0x52, 0x5C, 0x80));
            if (self.frame / 6) % 2 == 0 {
                canvas.px(px, py, Color::rgb(0xFF, 0x36, 0x48));
                canvas.px(px + 3, py + 1, Color::rgb(0x88, 0xF0, 0xFF));
            }
        }
    }
}

/// Surrounding metropolitan skyscraper silhouette definition.
struct NeighborTower {
    x: i32,
    w: i32,
    top_y: i32,
    body: Color,
    window: Color,
    spire_h: i32,
    neon: Option<Color>,
}

impl NeighborTower {
    const fn new(
        x: i32,
        w: i32,
        top_y: i32,
        body: Color,
        window: Color,
        spire_h: i32,
        neon: Option<Color>,
    ) -> Self {
        Self {
            x,
            w,
            top_y,
            body,
            window,
            spire_h,
            neon,
        }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, frame: u32, idx: usize) {
        let bottom_y = 164;
        let h = bottom_y - self.top_y;
        canvas.rect(self.x, self.top_y, self.w, h, self.body);
        canvas.rect(self.x, self.top_y, self.w, 1, scale_color(self.body, 320));
        canvas.rect(self.x, self.top_y, 1, h, scale_color(self.body, 290));

        if self.spire_h > 0 {
            let sx = self.x + self.w / 2;
            canvas.rect(
                sx,
                self.top_y - self.spire_h,
                1,
                self.spire_h,
                Color::rgb(0x52, 0x5A, 0x7E),
            );
            if ((frame / 8 + idx as u32) % 3) == 0 {
                canvas.px(
                    sx,
                    self.top_y - self.spire_h - 1,
                    Color::rgb(0xFF, 0x2C, 0x3E),
                );
            }
        }

        if let Some(neon) = self.neon {
            let pulse = if ((frame / 10 + idx as u32) % 5) == 0 {
                256
            } else {
                215
            };
            let sign_w = (self.w - 6).max(6);
            let sign_x = self.x + (self.w - sign_w) / 2;
            let sign_y = self.top_y + 4;
            canvas.rect(
                sign_x - 1,
                sign_y - 1,
                sign_w + 2,
                5,
                Color::rgb(0x0E, 0x10, 0x1E),
            );
            canvas.rect(sign_x, sign_y, sign_w, 3, scale_color(neon, pulse));
            canvas.rect(
                sign_x + 1,
                sign_y + 1,
                (sign_w - 2).max(2),
                1,
                Color::rgb(0xFF, 0xF8, 0xFC),
            );
        }

        let start_y = if self.neon.is_some() {
            self.top_y + 12
        } else {
            self.top_y + 5
        };
        let mut wy = start_y;
        while wy < 156 {
            let mut wx = self.x + 3;
            while wx < self.x + self.w - 3 {
                let hash = ((wx * 13 + wy * 7 + (idx as i32) * 23) as u32) % 11;
                if hash < 5 {
                    let twinkle = if ((frame / 24 + hash) % 9) == 0 {
                        256
                    } else {
                        195
                    };
                    canvas.rect(wx, wy, 2, 3, scale_color(self.window, twinkle));
                }
                wx += 5;
            }
            wy += 6;
        }
    }
}

/// Distant background skyscraper silhouettes framing the left and right edges.
const FAR_TOWERS: [NeighborTower; 6] = [
    NeighborTower::new(
        0,
        24,
        44,
        Color::rgb(0x0E, 0x12, 0x26),
        Color::rgb(0x88, 0xC4, 0xEE),
        10,
        None,
    ),
    NeighborTower::new(
        28,
        28,
        36,
        Color::rgb(0x11, 0x15, 0x2C),
        Color::rgb(0xFF, 0xD4, 0x7A),
        8,
        None,
    ),
    NeighborTower::new(
        56,
        26,
        50,
        Color::rgb(0x0F, 0x14, 0x2A),
        Color::rgb(0x98, 0xD4, 0xFF),
        0,
        None,
    ),
    NeighborTower::new(
        238,
        26,
        46,
        Color::rgb(0x10, 0x15, 0x2B),
        Color::rgb(0xFF, 0xD8, 0x84),
        9,
        None,
    ),
    NeighborTower::new(
        262,
        28,
        34,
        Color::rgb(0x12, 0x16, 0x2E),
        Color::rgb(0x8E, 0xD2, 0xFF),
        12,
        None,
    ),
    NeighborTower::new(
        292,
        28,
        48,
        Color::rgb(0x0E, 0x12, 0x26),
        Color::rgb(0xFF, 0xCC, 0x72),
        0,
        None,
    ),
];

/// Closer mid-ground big-city buildings flanking the centerpiece high-rise tower.
const MID_TOWERS: [NeighborTower; 6] = [
    NeighborTower::new(
        0,
        22,
        74,
        Color::rgb(0x18, 0x1C, 0x34),
        Color::rgb(0xFF, 0xD2, 0x78),
        0,
        Some(Color::rgb(0xFF, 0x38, 0x9C)),
    ),
    NeighborTower::new(
        20,
        28,
        62,
        Color::rgb(0x1D, 0x21, 0x3B),
        Color::rgb(0xFF, 0xE2, 0x9A),
        6,
        None,
    ),
    NeighborTower::new(
        46,
        30,
        82,
        Color::rgb(0x16, 0x1B, 0x32),
        Color::rgb(0x88, 0xDE, 0xFF),
        0,
        Some(Color::rgb(0x28, 0xE4, 0xFF)),
    ),
    NeighborTower::new(
        244,
        30,
        78,
        Color::rgb(0x18, 0x1C, 0x35),
        Color::rgb(0xFF, 0xDA, 0x86),
        0,
        Some(Color::rgb(0xFF, 0x9C, 0x2C)),
    ),
    NeighborTower::new(
        272,
        26,
        58,
        Color::rgb(0x1D, 0x22, 0x3C),
        Color::rgb(0x96, 0xE0, 0xFF),
        7,
        None,
    ),
    NeighborTower::new(
        296,
        24,
        72,
        Color::rgb(0x16, 0x1B, 0x32),
        Color::rgb(0xFF, 0xCA, 0x6A),
        0,
        Some(Color::rgb(0xB8, 0x4C, 0xFF)),
    ),
];

/// Layered big-city metropolitan skyline flanking the central high-rise tower.
pub(super) struct CitySkyline {
    frame: u32,
}

impl CitySkyline {
    pub(super) const fn new(frame: u32) -> Self {
        Self { frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        for (idx, tower) in FAR_TOWERS.iter().enumerate() {
            tower.draw(canvas, self.frame, idx);
        }
        // Subtle atmospheric city haze separating distant and mid-ground towers.
        canvas.rect(
            0,
            146,
            VIRTUAL_WIDTH as i32,
            18,
            Color::rgb(0x24, 0x1F, 0x36),
        );
        for (idx, tower) in MID_TOWERS.iter().enumerate() {
            tower.draw(canvas, self.frame, idx + 8);
        }
    }
}

/// Big-city night boulevard below the high-rise with streetlamps, dashed lanes, and passing cars.
pub(super) struct CityStreet<'a> {
    cars: &'a [StreetCar],
}

impl<'a> CityStreet<'a> {
    pub(super) const fn new(cars: &'a [StreetCar]) -> Self {
        Self { cars }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let w = VIRTUAL_WIDTH as i32;

        // Sidewalk & curb (`y = 162..167`).
        canvas.rect(0, 162, w, 4, Color::rgb(0x3E, 0x40, 0x52));
        canvas.rect(0, 166, w, 1, Color::rgb(0x5A, 0x5E, 0x72));

        // Asphalt avenue (`y = 167..180`).
        canvas.rect(0, 167, w, 13, Color::rgb(0x16, 0x18, 0x22));

        // Dashed center lane divider (`y = 173`).
        let mut lx = 6;
        while lx < w {
            canvas.rect(lx, 173, 10, 1, Color::rgb(0x6E, 0x6A, 0x56));
            lx += 20;
        }

        // Warm big-city streetlamps along the sidewalk.
        for &lamp_x in &[26i32, 72, 248, 294] {
            canvas.rect(lamp_x, 151, 1, 13, Color::rgb(0x4C, 0x52, 0x68));
            canvas.rect(lamp_x - 2, 150, 5, 2, Color::rgb(0xFF, 0xE6, 0x9C));
            // Warm glow halo & sidewalk reflection pool.
            canvas.rect(lamp_x - 4, 152, 9, 2, Color::rgb(0x4A, 0x3D, 0x34));
            canvas.rect(lamp_x - 6, 163, 13, 2, Color::rgb(0x58, 0x50, 0x48));
        }

        // Passing city cars & yellow cabs gliding along both lanes.
        for &car in self.cars {
            draw_car(canvas, car);
        }
    }
}

fn draw_car<F: Framebuffer>(canvas: &mut PixelCanvas<'_, F>, car: StreetCar) {
    let x = car.x();
    let y = if car.lane() == 0 { 168 } else { 174 };
    let body = match car.color_idx() {
        0 => Color::rgb(0xF6, 0xC6, 0x24), // Classic yellow city taxi
        1 => Color::rgb(0xD8, 0x34, 0x4A), // Ruby city coupe
        2 => Color::rgb(0x38, 0x96, 0xDC), // Midnight blue sedan
        _ => Color::rgb(0xE0, 0xE4, 0xEE), // Silver hatchback
    };
    let cabin = scale_color(body, 195);
    let wheel = Color::rgb(0x0B, 0x0C, 0x12);

    // Lower body, cabin roof, windows, and wheels.
    canvas.rect(x, y + 1, 12, 3, body);
    canvas.rect(x + 2, y - 1, 7, 2, cabin);
    canvas.rect(x + 3, y, 5, 1, Color::rgb(0x8E, 0xD4, 0xF8));
    canvas.rect(x + 2, y + 4, 2, 1, wheel);
    canvas.rect(x + 8, y + 4, 2, 1, wheel);

    // Yellow taxi roof beacon.
    if car.color_idx() == 0 {
        canvas.rect(x + 5, y - 2, 2, 1, Color::rgb(0xFF, 0xF4, 0xB8));
    }

    // Glowing headlight cone & red taillights based on travel direction.
    if car.going_right() {
        canvas.rect(x + 12, y + 2, 7, 2, Color::rgb(0x52, 0x4E, 0x36));
        canvas.px(x + 12, y + 2, Color::rgb(0xFF, 0xFA, 0xC4));
        canvas.px(x - 1, y + 2, Color::rgb(0xFF, 0x28, 0x38));
    } else {
        canvas.rect(x - 7, y + 2, 7, 2, Color::rgb(0x52, 0x4E, 0x36));
        canvas.px(x - 1, y + 2, Color::rgb(0xFF, 0xFA, 0xC4));
        canvas.px(x + 12, y + 2, Color::rgb(0xFF, 0x28, 0x38));
    }
}
