//! Miami sunset backdrop domain objects: twilight sky bands & twinkling stars, striped outrun sun,
//! scrolling Art Deco skyline buildings, and shimmering Atlantic ocean bands.

use badger_compositor::{Color, Framebuffer};

use super::super::super::canvas::{PixelCanvas, SkyBands, Wave16, VIRTUAL_WIDTH};

/// Miami sunset sky horizontal color bands (`y = 0..88`, 8 px per band).
const SKY_BANDS: [Color; 11] = [
    Color::rgb(0x16, 0x0A, 0x2A), // Deep twilight indigo
    Color::rgb(0x26, 0x0F, 0x42), // Midnight violet
    Color::rgb(0x42, 0x16, 0x58), // Dusk plum
    Color::rgb(0x68, 0x1E, 0x64), // Royal magenta
    Color::rgb(0x94, 0x28, 0x66), // Sunset rose
    Color::rgb(0xC2, 0x3A, 0x62), // Miami pink-coral
    Color::rgb(0xE4, 0x54, 0x52), // Warm coral-red
    Color::rgb(0xF4, 0x76, 0x42), // Tangerine
    Color::rgb(0xFA, 0x9C, 0x38), // Sunset amber
    Color::rgb(0xFC, 0xC2, 0x44), // Golden horizon
    Color::rgb(0xFF, 0xDF, 0x72), // Horizon glow
];

/// Subtle twinkling star in the upper violet Miami twilight sky.
struct TwilightStar {
    x: i32,
    y: i32,
    phase: u32,
}

impl TwilightStar {
    const fn new(x: i32, y: i32, phase: u32) -> Self {
        Self { x, y, phase }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, frame: u32) {
        let cycle = (frame / 5 + self.phase) % 16;
        let color = match cycle {
            0 => Color::rgb(0xFF, 0xF6, 0xDC),
            1 | 15 => Color::rgb(0xB8, 0x9C, 0xD8),
            _ => Color::rgb(0x5A, 0x38, 0x7A),
        };
        canvas.px(self.x, self.y, color);
    }
}

/// Subtle twilight stars twinkling in the top violet sky band.
const TWILIGHT_STARS: [TwilightStar; 12] = [
    TwilightStar::new(18, 6, 0),
    TwilightStar::new(52, 12, 4),
    TwilightStar::new(84, 5, 9),
    TwilightStar::new(118, 15, 2),
    TwilightStar::new(150, 8, 11),
    TwilightStar::new(198, 7, 6),
    TwilightStar::new(232, 13, 14),
    TwilightStar::new(264, 6, 3),
    TwilightStar::new(296, 11, 8),
    TwilightStar::new(36, 20, 12),
    TwilightStar::new(248, 22, 5),
    TwilightStar::new(308, 19, 1),
];

/// Miami Vice sunset sky gradient with twinkling upper-twilight stars.
pub(super) struct SunsetSky {
    frame: u32,
}

impl SunsetSky {
    pub(super) const fn new(frame: u32) -> Self {
        Self { frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        SkyBands::new(0, 8, &SKY_BANDS).draw(canvas);
        for star in &TWILIGHT_STARS {
            star.draw(canvas, self.frame);
        }
    }
}

/// Classic 80s striped outrun sun setting over the Miami Atlantic horizon.
pub(super) struct OutrunSun;

impl OutrunSun {
    pub(super) const fn new() -> Self {
        Self
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let cx = 186i32;
        let cy = 72i32;
        let r = 24i32;

        for dy in -r..=r {
            let y = cy + dy;
            if !(0..88).contains(&y) {
                continue;
            }
            if matches!(dy, 6 | 10 | 14 | 15 | 18 | 19 | 22) {
                continue;
            }

            let t = ((dy + r) * 255) / (r * 2);
            let green = (0xF2 - (t * 0xA8) / 255).clamp(0x36, 0xF2) as u8;
            let blue = (0x78 - (t * 0x26) / 255).clamp(0x3E, 0x78) as u8;
            let sun_color = Color::rgb(0xFF, green, blue);

            let mut half_w = 0i32;
            while (half_w + 1) * (half_w + 1) + dy * dy <= r * r {
                half_w += 1;
            }
            canvas.rect(cx - half_w, y, half_w * 2 + 1, 1, sun_color);
        }
    }
}

/// Distant Art Deco skyscraper silhouette with optional blinking rooftop spire and lit windows.
struct SkylineBuilding {
    base_x: i32,
    width: i32,
    height: i32,
    has_spire: bool,
}

impl SkylineBuilding {
    const fn new(base_x: i32, width: i32, height: i32, has_spire: bool) -> Self {
        Self {
            base_x,
            width,
            height,
            has_spire,
        }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, frame: u32, scroll: i32) {
        let silhouette = Color::rgb(0x2B, 0x13, 0x42);
        let rim = Color::rgb(0x52, 0x20, 0x62);
        let win_gold = Color::rgb(0xFF, 0xD2, 0x68);
        let win_cyan = Color::rgb(0x5C, 0xF0, 0xFF);

        let mut x = self.base_x - scroll;
        if x + self.width < 0 {
            x += VIRTUAL_WIDTH as i32;
        }
        let top_y = 88 - self.height;
        canvas.rect(x, top_y, self.width, self.height, silhouette);
        canvas.rect(x + self.width - 1, top_y, 1, self.height, rim);
        if self.has_spire {
            canvas.rect(x + self.width / 2, top_y - 5, 1, 5, silhouette);
            if ((frame / 8) + (self.base_x as u32)) % 2 == 0 {
                canvas.px(x + self.width / 2, top_y - 6, Color::rgb(0xFF, 0x3C, 0x68));
            }
        }
        let mut wy = top_y + 3;
        while wy < 85 {
            let mut wx = x + 2;
            while wx + 1 < x + self.width - 1 {
                if ((wx + wy + self.base_x) & 3) == 0 {
                    let c = if ((wx + wy) & 4) == 0 {
                        win_gold
                    } else {
                        win_cyan
                    };
                    canvas.px(wx, wy, c);
                }
                wx += 3;
            }
            wy += 4;
        }
    }
}

/// Distant Miami Art Deco skyline silhouette definitions along the sunset horizon.
const SKYLINE_BUILDINGS: [SkylineBuilding; 14] = [
    SkylineBuilding::new(8, 12, 16, false),
    SkylineBuilding::new(22, 10, 22, true),
    SkylineBuilding::new(34, 14, 14, false),
    SkylineBuilding::new(50, 12, 26, false),
    SkylineBuilding::new(64, 16, 19, true),
    SkylineBuilding::new(84, 11, 15, false),
    SkylineBuilding::new(98, 14, 24, false),
    SkylineBuilding::new(116, 10, 18, true),
    SkylineBuilding::new(130, 15, 13, false),
    SkylineBuilding::new(156, 12, 17, false),
    SkylineBuilding::new(232, 13, 20, false),
    SkylineBuilding::new(248, 15, 25, true),
    SkylineBuilding::new(266, 12, 16, false),
    SkylineBuilding::new(284, 18, 21, false),
];

/// Slowly scrolling Miami Art Deco horizon skyline.
pub(super) struct MiamiSkyline {
    frame: u32,
}

impl MiamiSkyline {
    pub(super) const fn new(frame: u32) -> Self {
        Self { frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let scroll = ((self.frame / 6) % VIRTUAL_WIDTH) as i32;
        for building in &SKYLINE_BUILDINGS {
            building.draw(canvas, self.frame, scroll);
        }
    }
}

/// Horizontal depth color band of the Atlantic ocean.
struct OceanBand {
    y: i32,
    height: i32,
    color: Color,
}

impl OceanBand {
    const fn new(y: i32, height: i32, color: Color) -> Self {
        Self { y, height, color }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        canvas.rect(0, self.y, VIRTUAL_WIDTH as i32, self.height, self.color);
    }
}

const OCEAN_BANDS: [OceanBand; 6] = [
    OceanBand::new(88, 5, Color::rgb(0x28, 0x1E, 0x56)),
    OceanBand::new(93, 6, Color::rgb(0x1E, 0x32, 0x6E)),
    OceanBand::new(99, 6, Color::rgb(0x14, 0x4C, 0x82)),
    OceanBand::new(105, 6, Color::rgb(0x0E, 0x68, 0x94)),
    OceanBand::new(111, 6, Color::rgb(0x14, 0x84, 0xA4)),
    OceanBand::new(117, 5, Color::rgb(0x24, 0xA0, 0xB6)),
];

/// Shimmering Atlantic ocean with sunset reflection path, rolling crests, and shoreline surf foam.
pub(super) struct AtlanticOcean {
    frame: u32,
}

impl AtlanticOcean {
    pub(super) const fn new(frame: u32) -> Self {
        Self { frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        for band in &OCEAN_BANDS {
            band.draw(canvas);
        }

        let sun_cx = 186i32;
        for row in 0..15i32 {
            let ripple = Wave16::STANDARD.at(((self.frame as i32 / 2 + row * 3) & 15) as usize);
            let half_w = (22 - row).max(4) + (ripple.abs() / 2);
            let color = if row < 5 {
                Color::rgb(0xFF, 0xD8, 0x68)
            } else if row < 10 {
                Color::rgb(0xFF, 0x92, 0x4C)
            } else {
                Color::rgb(0xF6, 0x64, 0x7A)
            };
            canvas.rect(sun_cx - half_w + ripple, 89 + row * 2, half_w * 2, 1, color);
        }

        let wave_scroll = (self.frame * 2) as i32;
        let wave_color = Color::rgb(0x6C, 0xD8, 0xE6);
        for idx in 0..10i32 {
            let wx = ((idx * 37 - wave_scroll).rem_euclid(VIRTUAL_WIDTH as i32)) - 6;
            canvas.rect(wx, 96 + (idx % 4) * 6, 10, 1, wave_color);
        }

        let foam_color = Color::rgb(0xE8, 0xF8, 0xFC);
        for seg in (0..VIRTUAL_WIDTH as i32).step_by(8) {
            let swell = Wave16::STANDARD.at(((self.frame as i32 / 3 + seg / 16) & 15) as usize) / 3;
            canvas.rect(seg, 120 + swell, 6, 1, foam_color);
        }
    }
}
