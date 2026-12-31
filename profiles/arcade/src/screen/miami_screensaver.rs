//! Pure `#![no_std]`, zero-heap retro pixel-art renderer for the Badger Arcade Miami Sunset
//! Convertible screensaver: vibrant Miami Vice sunset sky, striped outrun sun, scrolling Art Deco
//! skyline, shimmering Atlantic ocean, leaping dolphins, speedboats, banner seaplanes, swaying
//! palms, fast coastal highway, and a cherry-red convertible driven by a woman whose long hair
//! streams and ripples in the ocean breeze.

use badger_compositor::{Color, Framebuffer};

use crate::miami_screensaver::{MiamiScene, OceanAction, SkyAction};
use crate::screensaver::VIRTUAL_WIDTH;

use super::screensaver::{scale_color, PixelCanvas};

/// 16-entry smooth integer sine wave (`-4..=4`) for hair ripple, palm sway, and dolphin arcs.
const WAVE_16: [i32; 16] = [0, 2, 3, 4, 4, 4, 3, 2, 0, -2, -3, -4, -4, -4, -3, -2];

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

struct TwilightStar {
    x: i32,
    y: i32,
    phase: u32,
}

impl TwilightStar {
    const fn new(x: i32, y: i32, phase: u32) -> Self {
        Self { x, y, phase }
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

struct OceanBand {
    y: i32,
    height: i32,
    color: Color,
}

impl OceanBand {
    const fn new(y: i32, height: i32, color: Color) -> Self {
        Self { y, height, color }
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

struct BirdOffset {
    dx: i32,
    dy: i32,
    phase: u16,
}

impl BirdOffset {
    const fn new(dx: i32, dy: i32, phase: u16) -> Self {
        Self { dx, dy, phase }
    }
}

const BIRD_FLOCK_OFFSETS: [BirdOffset; 5] = [
    BirdOffset::new(0, 0, 0),
    BirdOffset::new(9, -5, 2),
    BirdOffset::new(11, 5, 4),
    BirdOffset::new(20, -9, 6),
    BirdOffset::new(22, 9, 1),
];

struct HairStrand {
    length: i32,
    y_off: i32,
    phase: i32,
    color: Color,
}

impl HairStrand {
    const fn new(length: i32, y_off: i32, phase: i32, color: Color) -> Self {
        Self {
            length,
            y_off,
            phase,
            color,
        }
    }
}

const HAIR_MID: Color = Color::rgb(0xB4, 0x5A, 0x28);
const HAIR_GOLD: Color = Color::rgb(0xF2, 0xA8, 0x48);

/// Five layered hair strands streaming behind the driver's head in the Miami sea breeze.
const HAIR_STRANDS: [HairStrand; 5] = [
    HairStrand::new(26, -2, 0, HAIR_GOLD),
    HairStrand::new(28, -1, 3, HAIR_MID),
    HairStrand::new(24, 0, 6, Color::rgb(0x74, 0x32, 0x1A)),
    HairStrand::new(21, 1, 9, HAIR_MID),
    HairStrand::new(17, 2, 12, HAIR_GOLD),
];

/// Pastel Miami pier firework palettes `(primary, secondary)`.
const PIER_FIREWORK_PALETTES: [(Color, Color); 4] = [
    (Color::rgb(0xFF, 0x64, 0xC8), Color::rgb(0xFF, 0xE2, 0x70)),
    (Color::rgb(0x40, 0xF4, 0xFF), Color::rgb(0xFF, 0x9C, 0xE8)),
    (Color::rgb(0xFF, 0xB8, 0x48), Color::rgb(0xFF, 0x5A, 0x78)),
    (Color::rgb(0x78, 0xFF, 0xB8), Color::rgb(0x6C, 0xD8, 0xFF)),
];

/// 12-ray burst directions scaled by 256 for distant sunset pier fireworks.
const PIER_RAYS: [(i32, i32); 12] = [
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

/// Cohesive pixel-art renderer for the `320 × 180` Miami Sunset Convertible scene.
pub(super) struct MiamiRenderer<'a, 'b, F: Framebuffer> {
    canvas: &'a mut PixelCanvas<'b, F>,
    frame: u32,
}

impl<'a, 'b, F: Framebuffer> MiamiRenderer<'a, 'b, F> {
    /// Code-free primary constructor binding the target pixel canvas and animation frame.
    pub(super) fn new(canvas: &'a mut PixelCanvas<'b, F>, frame: u32) -> Self {
        Self { canvas, frame }
    }

    /// Renders all Miami sunset layers back-to-front onto the bound canvas.
    pub(super) fn draw(mut self, scene: &MiamiScene) {
        self.canvas.clear_black();
        self.draw_sunset_sky();
        self.draw_sunset_sun();
        self.draw_sky_action(scene.sky_action());
        self.draw_miami_skyline();
        self.draw_atlantic_ocean();
        self.draw_ocean_action(scene.ocean_action());
        self.draw_beach_and_promenade();
        self.draw_coastal_road();
        self.draw_convertible_and_driver();
        self.draw_foreground_speed_posts();
    }

    fn draw_sunset_sky(&mut self) {
        for (idx, &color) in SKY_BANDS.iter().enumerate() {
            self.canvas
                .rect(0, (idx as i32) * 8, VIRTUAL_WIDTH as i32, 8, color);
        }

        for star in &TWILIGHT_STARS {
            let cycle = (self.frame / 5 + star.phase) % 16;
            let color = match cycle {
                0 => Color::rgb(0xFF, 0xF6, 0xDC),
                1 | 15 => Color::rgb(0xB8, 0x9C, 0xD8),
                _ => Color::rgb(0x5A, 0x38, 0x7A),
            };
            self.canvas.px(star.x, star.y, color);
        }
    }

    fn draw_sunset_sun(&mut self) {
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
            self.canvas
                .rect(cx - half_w, y, half_w * 2 + 1, 1, sun_color);
        }
    }

    fn draw_miami_skyline(&mut self) {
        let scroll = ((self.frame / 6) % VIRTUAL_WIDTH) as i32;
        let silhouette = Color::rgb(0x2B, 0x13, 0x42);
        let rim = Color::rgb(0x52, 0x20, 0x62);
        let win_gold = Color::rgb(0xFF, 0xD2, 0x68);
        let win_cyan = Color::rgb(0x5C, 0xF0, 0xFF);

        for b in &SKYLINE_BUILDINGS {
            let mut x = b.base_x - scroll;
            if x + b.width < 0 {
                x += VIRTUAL_WIDTH as i32;
            }
            let top_y = 88 - b.height;
            self.canvas.rect(x, top_y, b.width, b.height, silhouette);
            self.canvas.rect(x + b.width - 1, top_y, 1, b.height, rim);
            if b.has_spire {
                self.canvas
                    .rect(x + b.width / 2, top_y - 5, 1, 5, silhouette);
                if ((self.frame / 8) + (b.base_x as u32)) % 2 == 0 {
                    self.canvas
                        .px(x + b.width / 2, top_y - 6, Color::rgb(0xFF, 0x3C, 0x68));
                }
            }
            let mut wy = top_y + 3;
            while wy < 85 {
                let mut wx = x + 2;
                while wx + 1 < x + b.width - 1 {
                    if ((wx + wy + b.base_x) & 3) == 0 {
                        let c = if ((wx + wy) & 4) == 0 {
                            win_gold
                        } else {
                            win_cyan
                        };
                        self.canvas.px(wx, wy, c);
                    }
                    wx += 3;
                }
                wy += 4;
            }
        }
    }

    fn draw_sky_action(&mut self, action: SkyAction) {
        match action {
            SkyAction::Calm(_) => {}
            SkyAction::Seaplane {
                x,
                y,
                banner_variant,
            } => self.draw_seaplane(x, y, banner_variant),
            SkyAction::BirdFlock { x, y, age } => self.draw_bird_flock(x, y, age),
            SkyAction::ShootingStar { x, y, age, max_age } => {
                self.draw_shooting_star(x, y, age, max_age)
            }
            SkyAction::PierFirework {
                cx,
                cy,
                age,
                max_age,
                palette,
            } => self.draw_pier_firework(cx, cy, age, max_age, palette),
        }
    }

    fn draw_seaplane(&mut self, x: i32, y: i32, banner_variant: u8) {
        let py = y + i32::from(((self.frame / 6) & 1) != 0);
        let body = Color::rgb(0xF8, 0xF4, 0xFA);
        let accent = Color::rgb(0xFF, 0x3E, 0x84);
        let cockpit = Color::rgb(0x46, 0xE8, 0xFF);

        self.canvas.rect(x + 2, py, 14, 3, body);
        self.canvas.rect(x + 4, py + 1, 10, 1, accent);
        self.canvas.rect(x + 5, py - 1, 4, 1, cockpit);
        self.canvas.rect(x + 6, py - 2, 7, 1, body);
        self.canvas.rect(x + 14, py - 3, 2, 3, accent);
        self.canvas
            .rect(x + 4, py + 4, 8, 1, Color::rgb(0xD8, 0xCE, 0xE4));
        self.canvas.px(x + 6, py + 3, Color::rgb(0x8E, 0x7A, 0x9E));
        self.canvas.px(x + 10, py + 3, Color::rgb(0x8E, 0x7A, 0x9E));

        let prop_h = if (self.frame & 1) == 0 { 5 } else { 3 };
        self.canvas.rect(
            x + 1,
            py + 1 - prop_h / 2,
            1,
            prop_h,
            Color::rgb(0xFF, 0xE8, 0xA8),
        );
        self.canvas
            .rect(x + 16, py + 1, 7, 1, Color::rgb(0xD0, 0xC4, 0xDC));

        let banner_x = x + 23;
        let (banner_bg, banner_ink) = if banner_variant == 0 {
            (Color::rgb(0xFF, 0xF6, 0xE6), Color::rgb(0xE8, 0x24, 0x72))
        } else {
            (Color::rgb(0x20, 0xE4, 0xD8), Color::rgb(0x24, 0x10, 0x3C))
        };

        for seg in 0..24i32 {
            let wy = py - 2 + (WAVE_16[((self.frame as i32 + seg / 3) & 15) as usize] / 3);
            let col = if seg == 0 || seg == 23 {
                accent
            } else {
                banner_bg
            };
            self.canvas.rect(banner_x + seg, wy, 1, 7, col);
        }

        // Crisp mini pixel lettering "MIAMI" on the fluttering banner.
        let text_y = py - 1 + (WAVE_16[((self.frame as i32 + 2) & 15) as usize] / 3);
        self.canvas.rect(banner_x + 2, text_y, 1, 5, banner_ink);
        self.canvas.px(banner_x + 3, text_y + 1, banner_ink);
        self.canvas.rect(banner_x + 4, text_y, 1, 5, banner_ink);
        self.canvas.rect(banner_x + 6, text_y, 1, 5, banner_ink);
        self.canvas.rect(banner_x + 8, text_y + 1, 1, 4, banner_ink);
        self.canvas.px(banner_x + 9, text_y, banner_ink);
        self.canvas.px(banner_x + 9, text_y + 2, banner_ink);
        self.canvas
            .rect(banner_x + 10, text_y + 1, 1, 4, banner_ink);
        self.canvas.rect(banner_x + 12, text_y, 1, 5, banner_ink);
        self.canvas.px(banner_x + 13, text_y + 1, banner_ink);
        self.canvas.rect(banner_x + 14, text_y, 1, 5, banner_ink);
        self.canvas.rect(banner_x + 16, text_y, 1, 5, banner_ink);
        self.canvas.rect(banner_x + 19, text_y + 1, 2, 2, accent);
    }

    fn draw_bird_flock(&mut self, x: i32, y: i32, age: u16) {
        let bird_color = Color::rgb(0x28, 0x10, 0x38);
        let wing_highlight = Color::rgb(0xFF, 0xA8, 0x62);

        for bird in &BIRD_FLOCK_OFFSETS {
            let bx = x + bird.dx;
            let by = y + bird.dy;
            self.canvas.rect(bx, by, 2, 1, bird_color);
            match ((age / 3) + bird.phase) % 4 {
                0 => {
                    self.canvas.px(bx - 1, by - 1, bird_color);
                    self.canvas.px(bx - 2, by - 2, bird_color);
                    self.canvas.px(bx + 2, by - 1, bird_color);
                    self.canvas.px(bx + 3, by - 2, wing_highlight);
                }
                2 => {
                    self.canvas.px(bx - 1, by + 1, bird_color);
                    self.canvas.px(bx - 2, by + 2, bird_color);
                    self.canvas.px(bx + 2, by + 1, bird_color);
                    self.canvas.px(bx + 3, by + 2, bird_color);
                }
                _ => {
                    self.canvas.rect(bx - 2, by, 6, 1, bird_color);
                    self.canvas.px(bx + 1, by - 1, wing_highlight);
                }
            }
        }
    }

    fn draw_shooting_star(&mut self, x: i32, y: i32, age: u16, max_age: u16) {
        let rem = i32::from(max_age.saturating_sub(age));
        let brightness = ((rem * 256) / i32::from(max_age.max(1))).clamp(0, 256) as u16;
        let head = scale_color(Color::rgb(0xFF, 0xFF, 0xF0), brightness);
        let mid = scale_color(Color::rgb(0x88, 0xF2, 0xFF), brightness);
        let tail = scale_color(Color::rgb(0xFF, 0x90, 0xD4), brightness / 2);

        self.canvas.rect(x, y, 2, 2, head);
        for step in 1..=8i32 {
            let c = if step <= 3 { mid } else { tail };
            self.canvas.px(x + step * 3, y - (step * 5) / 4, c);
        }
    }

    fn draw_pier_firework(&mut self, cx: i32, cy: i32, age: u16, max_age: u16, palette: u8) {
        let (primary, secondary) =
            PIER_FIREWORK_PALETTES[(palette as usize) % PIER_FIREWORK_PALETTES.len()];
        let age_i = i32::from(age);
        let max_i = i32::from(max_age.max(1));
        let dist = (age_i * 18) / max_i;
        let gravity = (age_i * age_i) / 56;
        let brightness = (((max_i - age_i).max(0) * 256) / max_i) as u16;

        for (idx, &(dx, dy)) in PIER_RAYS.iter().enumerate() {
            let base = if idx % 2 == 0 { primary } else { secondary };
            self.canvas.px(
                cx + (dx * dist) / 256,
                cy + (dy * dist) / 256 + gravity,
                scale_color(base, brightness),
            );
        }
    }

    fn draw_atlantic_ocean(&mut self) {
        for band in &OCEAN_BANDS {
            self.canvas
                .rect(0, band.y, VIRTUAL_WIDTH as i32, band.height, band.color);
        }

        let sun_cx = 186i32;
        for row in 0..15i32 {
            let ripple = WAVE_16[((self.frame as i32 / 2 + row * 3) & 15) as usize];
            let half_w = (22 - row).max(4) + (ripple.abs() / 2);
            let color = if row < 5 {
                Color::rgb(0xFF, 0xD8, 0x68)
            } else if row < 10 {
                Color::rgb(0xFF, 0x92, 0x4C)
            } else {
                Color::rgb(0xF6, 0x64, 0x7A)
            };
            self.canvas
                .rect(sun_cx - half_w + ripple, 89 + row * 2, half_w * 2, 1, color);
        }

        let wave_scroll = (self.frame * 2) as i32;
        let wave_color = Color::rgb(0x6C, 0xD8, 0xE6);
        for idx in 0..10i32 {
            let wx = ((idx * 37 - wave_scroll).rem_euclid(VIRTUAL_WIDTH as i32)) - 6;
            self.canvas.rect(wx, 96 + (idx % 4) * 6, 10, 1, wave_color);
        }

        let foam_color = Color::rgb(0xE8, 0xF8, 0xFC);
        for seg in (0..VIRTUAL_WIDTH as i32).step_by(8) {
            let swell = WAVE_16[((self.frame as i32 / 3 + seg / 16) & 15) as usize] / 3;
            self.canvas.rect(seg, 120 + swell, 6, 1, foam_color);
        }
    }

    fn draw_ocean_action(&mut self, action: OceanAction) {
        match action {
            OceanAction::Calm(_) => {}
            OceanAction::DolphinPod { x, y, age, count } => self.draw_dolphin_pod(x, y, age, count),
            OceanAction::Speedboat { x, y, variant, .. } => self.draw_speedboat(x, y, variant),
            OceanAction::JetSki { x, y, age } => self.draw_jetski(x, y, age),
            OceanAction::Sailboat { x, y, variant } => self.draw_sailboat(x, y, variant),
        }
    }

    fn draw_dolphin_pod(&mut self, base_x: i32, water_y: i32, age: u16, count: u8) {
        let body_dark = Color::rgb(0x46, 0x6A, 0x8E);
        let body_light = Color::rgb(0xA4, 0xD2, 0xEC);
        let splash_white = Color::rgb(0xF0, 0xFA, 0xFF);

        for idx in 0..i32::from(count) {
            let local_age = i32::from(age) - idx * 7;
            if !(0..=26).contains(&local_age) {
                continue;
            }
            let arc = (local_age * (26 - local_age)) / 10;
            let dx = base_x + idx * 18 - local_age;
            let dy = water_y - arc;

            if local_age <= 4 || local_age >= 21 {
                self.canvas.rect(dx - 3, water_y - 1, 8, 2, splash_white);
                self.canvas.px(dx - 4, water_y - 3, splash_white);
                self.canvas.px(dx + 5, water_y - 3, splash_white);
                self.canvas.px(dx, water_y - 4, splash_white);
            }

            self.canvas.rect(dx - 3, dy, 6, 3, body_dark);
            self.canvas.rect(dx - 2, dy + 2, 4, 1, body_light);
            self.canvas.px(dx - 4, dy + 1, body_dark);
            self.canvas.px(dx, dy - 1, body_dark);
            self.canvas.px(dx + 3, dy + 1, body_dark);
            self.canvas.px(dx + 4, dy, body_dark);
            self.canvas.px(dx + 4, dy + 2, body_dark);
        }
    }

    fn draw_speedboat(&mut self, x: i32, y: i32, variant: u8) {
        let by = y - i32::from(((self.frame / 3) & 1) != 0);
        let stripe = match variant % 3 {
            0 => Color::rgb(0xFF, 0x2A, 0x86),
            1 => Color::rgb(0x00, 0xF0, 0xFF),
            _ => Color::rgb(0xFF, 0xB8, 0x22),
        };
        let hull = Color::rgb(0xFA, 0xFA, 0xFC);
        let foam = Color::rgb(0xE8, 0xFA, 0xFF);

        for step in 0..16i32 {
            let wx = x + 18 + step * 2;
            let spread = 1 + step / 5;
            self.canvas.px(wx, y + 2 - spread / 2, foam);
            self.canvas.px(wx, y + 2 + spread / 2, foam);
        }
        let spray_h = if (self.frame & 1) == 0 { 4 } else { 2 };
        self.canvas.rect(x + 17, by + 2 - spray_h, 2, spray_h, foam);

        self.canvas.rect(x + 2, by, 15, 3, hull);
        self.canvas.rect(x, by + 1, 2, 1, hull);
        self.canvas.rect(x + 3, by + 1, 13, 1, stripe);
        self.canvas
            .rect(x + 8, by - 1, 4, 1, Color::rgb(0x18, 0x22, 0x3A));
    }

    fn draw_jetski(&mut self, x: i32, y: i32, age: u16) {
        let phase = (age % 18) as i32;
        let hop = if phase < 6 {
            (phase * (6 - phase)) / 2
        } else {
            0
        };
        let jy = y - hop;
        let foam = Color::rgb(0xE8, 0xFA, 0xFF);

        self.canvas.rect(x + 8, y + 1, 9, 1, foam);
        if hop > 0 {
            self.canvas.px(x + 7, y - 1, foam);
            self.canvas.px(x + 9, y - 2, foam);
        }
        self.canvas.rect(x, jy, 8, 2, Color::rgb(0x28, 0xF0, 0xC8));
        self.canvas
            .rect(x + 2, jy - 1, 3, 1, Color::rgb(0xFF, 0x38, 0x90));
        self.canvas
            .rect(x + 4, jy - 4, 2, 3, Color::rgb(0x24, 0x18, 0x38));
        self.canvas
            .rect(x + 4, jy - 6, 2, 2, Color::rgb(0xF6, 0xC4, 0x98));
    }

    fn draw_sailboat(&mut self, x: i32, y: i32, variant: u8) {
        let sail = match variant % 3 {
            0 => Color::rgb(0xFF, 0xE8, 0xC4),
            1 => Color::rgb(0xFF, 0x8E, 0xB8),
            _ => Color::rgb(0x9C, 0xF4, 0xFF),
        };
        self.canvas.rect(x, y, 12, 2, Color::rgb(0xF2, 0xF4, 0xFA));
        self.canvas
            .rect(x + 2, y + 2, 8, 1, Color::rgb(0x70, 0xD2, 0xE4));
        self.canvas
            .rect(x + 6, y - 12, 1, 12, Color::rgb(0x46, 0x36, 0x58));
        for row in 0..10i32 {
            let w = (row / 2) + 1;
            self.canvas.rect(x + 7, y - 11 + row, w, 1, sail);
            let jib_w = (row / 3) + 1;
            self.canvas.rect(
                x + 6 - jib_w,
                y - 10 + row,
                jib_w,
                1,
                Color::rgb(0xFF, 0xF6, 0xEC),
            );
        }
    }

    fn draw_beach_and_promenade(&mut self) {
        self.canvas.rect(
            0,
            122,
            VIRTUAL_WIDTH as i32,
            5,
            Color::rgb(0xC8, 0x8C, 0x62),
        );
        self.canvas.rect(
            0,
            122,
            VIRTUAL_WIDTH as i32,
            1,
            Color::rgb(0xE0, 0xA8, 0x76),
        );
        self.canvas.rect(
            0,
            127,
            VIRTUAL_WIDTH as i32,
            4,
            Color::rgb(0xE8, 0x98, 0xB8),
        );
        self.canvas.rect(
            0,
            127,
            VIRTUAL_WIDTH as i32,
            1,
            Color::rgb(0xFF, 0xD4, 0xE4),
        );
        self.canvas.rect(
            0,
            130,
            VIRTUAL_WIDTH as i32,
            1,
            Color::rgb(0x4C, 0xE4, 0xE8),
        );

        let spacing = 74i32;
        let scroll = ((self.frame * 3) % (spacing as u32)) as i32;
        let mut px = (VIRTUAL_WIDTH as i32) + spacing - scroll;
        let mut idx = 0i32;
        while px > -36 {
            self.draw_palm_tree(px, 128, idx);
            self.draw_art_deco_lamp(px - spacing / 2, 127, idx);
            px -= spacing;
            idx += 1;
        }
    }

    fn draw_palm_tree(&mut self, base_x: i32, base_y: i32, variant: i32) {
        let trunk_dark = Color::rgb(0x36, 0x1A, 0x36);
        let trunk_lit = Color::rgb(0x64, 0x30, 0x48);
        let sway = WAVE_16[((self.frame as i32 / 4 + variant * 5) & 15) as usize] / 2;

        let mut top_x = base_x;
        let top_y = base_y - 34;
        for step in 0..34i32 {
            let curve = (step * step) / 140 + (sway * step) / 34;
            let tx = base_x - curve;
            let ty = base_y - step;
            let width = if step < 10 { 3 } else { 2 };
            self.canvas.rect(tx, ty, width, 1, trunk_dark);
            if (step & 3) == 0 {
                self.canvas.px(tx + width - 1, ty, trunk_lit);
            }
            top_x = tx;
        }

        const FROND_DIRS: [(i32, i32); 6] =
            [(-13, -3), (-11, 4), (-6, -8), (7, -8), (13, -3), (12, 5)];
        for &(dx, dy) in &FROND_DIRS {
            let fdx = dx + sway / 2;
            for s in 1..=6i32 {
                let c = if s <= 2 {
                    Color::rgb(0x16, 0x38, 0x34)
                } else if s <= 4 {
                    Color::rgb(0x20, 0x5A, 0x48)
                } else {
                    Color::rgb(0x46, 0x8E, 0x5C)
                };
                self.canvas.rect(
                    top_x + (fdx * s) / 6,
                    top_y + (dy * s) / 6 + (s * s) / 9,
                    2,
                    2,
                    c,
                );
            }
        }
        self.canvas
            .rect(top_x - 1, top_y + 1, 2, 2, Color::rgb(0x5A, 0x2C, 0x1E));
    }

    fn draw_art_deco_lamp(&mut self, x: i32, base_y: i32, variant: i32) {
        self.canvas
            .rect(x, base_y - 16, 1, 16, Color::rgb(0x42, 0x32, 0x58));
        let glow = if (variant & 1) == 0 {
            Color::rgb(0xFF, 0xA8, 0xE2)
        } else {
            Color::rgb(0x74, 0xF8, 0xFF)
        };
        self.canvas.rect(x - 1, base_y - 19, 3, 3, glow);
        self.canvas.px(x, base_y - 18, Color::rgb(0xFF, 0xFF, 0xF4));
    }

    fn draw_coastal_road(&mut self) {
        self.canvas.rect(
            0,
            131,
            VIRTUAL_WIDTH as i32,
            4,
            Color::rgb(0x36, 0x26, 0x44),
        );
        self.canvas.rect(
            0,
            135,
            VIRTUAL_WIDTH as i32,
            18,
            Color::rgb(0x28, 0x1E, 0x36),
        );
        self.canvas.rect(
            0,
            153,
            VIRTUAL_WIDTH as i32,
            27,
            Color::rgb(0x1E, 0x16, 0x2A),
        );
        self.canvas.rect(
            0,
            133,
            VIRTUAL_WIDTH as i32,
            1,
            Color::rgb(0xC8, 0x9C, 0xB8),
        );
        self.canvas.rect(
            0,
            170,
            VIRTUAL_WIDTH as i32,
            1,
            Color::rgb(0x7E, 0x5C, 0x86),
        );

        self.draw_headlight_beam();

        let dash_period = 28i32;
        let dash_offset = ((self.frame * 6) % (dash_period as u32)) as i32;
        let mut lx = -dash_offset;
        while lx < VIRTUAL_WIDTH as i32 {
            self.canvas
                .rect(lx, 151, 14, 2, Color::rgb(0xFA, 0xC8, 0x46));
            lx += dash_period;
        }
    }

    fn draw_headlight_beam(&mut self) {
        let bounce = if ((self.frame / 4) % 4) == 1 { -1 } else { 0 };
        let origin_x = 180i32;
        let lens_glow = Color::rgb(0xC8, 0xBE, 0x90);
        let inner_beam = Color::rgb(0x88, 0x80, 0x70);
        let mid_beam = Color::rgb(0x5E, 0x56, 0x5C);
        let outer_beam = Color::rgb(0x46, 0x3E, 0x50);

        for dx in 0..64i32 {
            let x = origin_x + dx;
            let top_y = 148 + bounce - dx / 24;
            let bot_y = 150 + bounce + (dx * 13) / 64;
            let margin = (bot_y - top_y) / 4;
            let core_top = top_y + margin;
            let core_bot = bot_y - margin;

            for y in top_y..=bot_y {
                let on_edge = y == top_y || y == bot_y;
                if dx >= 12 && on_edge && ((x + y) & 1) != 0 {
                    continue;
                }
                let in_core = y >= core_top && y <= core_bot;
                let color = if dx < 6 {
                    if in_core {
                        lens_glow
                    } else {
                        inner_beam
                    }
                } else if dx < 24 {
                    if in_core {
                        inner_beam
                    } else {
                        mid_beam
                    }
                } else if dx < 44 {
                    if in_core {
                        mid_beam
                    } else if ((x + y) & 1) == 0 {
                        outer_beam
                    } else {
                        continue;
                    }
                } else if (in_core && ((x + y) & 1) == 0) || (!in_core && ((x + y) & 3) == 0) {
                    outer_beam
                } else {
                    continue;
                };
                self.canvas.px(x, y, color);
            }
        }
    }

    fn draw_convertible_and_driver(&mut self) {
        let bounce = if ((self.frame / 4) % 4) == 1 { -1 } else { 0 };
        let car_x = 92i32;
        let car_y = 144 + bounce;

        self.canvas
            .rect(car_x + 4, 162, 84, 4, Color::rgb(0x10, 0x0A, 0x1A));

        let driver_x = car_x + 38;
        let driver_y = car_y - 9;
        self.draw_wind_blown_hair(driver_x, driver_y);

        // Headrest, turquoise summer top, arm on steering wheel, and fluttering silk scarf.
        self.canvas.rect(
            driver_x - 5,
            driver_y + 2,
            4,
            7,
            Color::rgb(0xC8, 0x8E, 0x5C),
        );
        let skin = Color::rgb(0xF6, 0xBE, 0x94);
        self.canvas.rect(
            driver_x - 1,
            driver_y + 5,
            6,
            5,
            Color::rgb(0x22, 0xE2, 0xD8),
        );
        self.canvas.rect(driver_x + 4, driver_y + 6, 6, 2, skin);
        self.canvas.rect(
            driver_x + 10,
            driver_y + 4,
            2,
            5,
            Color::rgb(0x20, 0x18, 0x26),
        );

        let scarf_wave = WAVE_16[((self.frame as i32 * 2) & 15) as usize] / 3;
        let scarf_color = Color::rgb(0xFF, 0xD6, 0x58);
        self.canvas
            .rect(driver_x - 3, driver_y + 5, 4, 2, scarf_color);
        self.canvas
            .rect(driver_x - 8, driver_y + 5 + scarf_wave, 5, 1, scarf_color);
        self.canvas.rect(
            driver_x - 12,
            driver_y + 6 - scarf_wave,
            4,
            1,
            Color::rgb(0xFF, 0x98, 0x62),
        );

        // Driver head, aviator sunglasses with sunset reflection, and hair crown.
        self.canvas.rect(driver_x, driver_y - 1, 5, 6, skin);
        self.canvas.px(driver_x + 5, driver_y + 1, skin);
        self.canvas.rect(
            driver_x + 2,
            driver_y + 1,
            4,
            2,
            Color::rgb(0x14, 0x10, 0x20),
        );
        self.canvas
            .px(driver_x + 4, driver_y + 1, Color::rgb(0xFF, 0xB8, 0x68));
        self.canvas.rect(
            driver_x - 1,
            driver_y - 2,
            6,
            2,
            Color::rgb(0xA6, 0x52, 0x24),
        );
        self.canvas
            .rect(driver_x, driver_y - 2, 4, 1, Color::rgb(0xE8, 0x98, 0x42));

        // Cherry-red 80s convertible body, windshield, chrome trim, and lamps.
        let body_main = Color::rgb(0xE8, 0x24, 0x48);
        let body_bright = Color::rgb(0xFF, 0x58, 0x68);
        let body_dark = Color::rgb(0x98, 0x12, 0x30);
        let chrome = Color::rgb(0xEA, 0xF0, 0xFA);

        self.canvas
            .rect(car_x + 26, car_y, 26, 3, Color::rgb(0xD8, 0xA6, 0x74));
        for step in 0..8i32 {
            let wx = car_x + 52 + step;
            let wy = car_y - 7 + step;
            self.canvas.rect(wx, wy, 2, 1, chrome);
            self.canvas.px(wx + 2, wy, Color::rgb(0x88, 0xE8, 0xFF));
        }

        self.canvas.rect(car_x + 2, car_y + 2, 84, 10, body_main);
        self.canvas.rect(car_x + 4, car_y + 1, 24, 2, body_main);
        self.canvas.rect(car_x + 54, car_y + 1, 28, 2, body_main);
        self.canvas.rect(car_x + 82, car_y + 3, 6, 8, body_main);
        self.canvas.rect(car_x + 86, car_y + 5, 3, 6, body_dark);
        self.canvas.rect(car_x + 4, car_y + 2, 78, 1, body_bright);
        self.canvas.rect(car_x + 6, car_y + 7, 74, 1, chrome);
        self.canvas.rect(car_x + 4, car_y + 11, 80, 2, body_dark);
        self.canvas.rect(car_x + 32, car_y + 3, 1, 8, body_dark);
        self.canvas.rect(car_x + 51, car_y + 3, 1, 8, body_dark);
        self.canvas.rect(car_x + 54, car_y - 1, 4, 2, body_bright);
        self.canvas.rect(car_x + 1, car_y, 5, 1, body_bright);
        self.canvas
            .rect(car_x + 1, car_y + 3, 3, 3, Color::rgb(0xFF, 0x20, 0x38));
        self.canvas
            .px(car_x, car_y + 4, Color::rgb(0xFF, 0x7A, 0x82));
        self.canvas
            .rect(car_x + 85, car_y + 4, 3, 3, Color::rgb(0xFF, 0xFA, 0xD2));
        self.canvas.rect(car_x, car_y + 9, 4, 2, chrome);
        self.canvas.rect(car_x + 85, car_y + 9, 4, 2, chrome);

        self.draw_wheel(car_x + 19, car_y + 13);
        self.draw_wheel(car_x + 69, car_y + 13);
    }

    fn draw_wind_blown_hair(&mut self, head_x: i32, head_y: i32) {
        for strand in &HAIR_STRANDS {
            for seg in 1..=strand.length {
                let wave_idx = ((self.frame as i32 * 2 + seg + strand.phase) & 15) as usize;
                let amp = (WAVE_16[wave_idx] * seg) / 24;
                let lift = if seg < 10 { -1 } else { 0 };
                let hx = head_x - seg;
                let hy = head_y + strand.y_off + lift + amp;
                let color = if seg > strand.length - 5 {
                    HAIR_GOLD
                } else {
                    strand.color
                };
                self.canvas.px(hx, hy, color);
                if seg < 14 {
                    self.canvas.px(hx, hy + 1, HAIR_MID);
                }
            }
        }
    }

    fn draw_wheel(&mut self, cx: i32, cy: i32) {
        let tire = Color::rgb(0x14, 0x12, 0x1C);
        let rim = Color::rgb(0xD8, 0xE2, 0xF0);
        let spoke = Color::rgb(0x74, 0x82, 0x9C);

        self.canvas
            .rect(cx - 6, cy - 5, 13, 6, Color::rgb(0x18, 0x0C, 0x1E));
        for dy in -5..=5i32 {
            for dx in -5..=5i32 {
                let dist2 = dx * dx + dy * dy;
                if dist2 <= 26 {
                    let c = if dist2 <= 9 { rim } else { tire };
                    self.canvas.px(cx + dx, cy + dy, c);
                }
            }
        }
        if (self.frame & 1) == 0 {
            self.canvas.rect(cx - 2, cy, 5, 1, spoke);
            self.canvas.rect(cx, cy - 2, 1, 5, spoke);
        } else {
            self.canvas.px(cx - 2, cy - 2, spoke);
            self.canvas.px(cx - 1, cy - 1, spoke);
            self.canvas.px(cx + 1, cy + 1, spoke);
            self.canvas.px(cx + 2, cy + 2, spoke);
            self.canvas.px(cx - 2, cy + 2, spoke);
            self.canvas.px(cx - 1, cy + 1, spoke);
            self.canvas.px(cx + 1, cy - 1, spoke);
            self.canvas.px(cx + 2, cy - 2, spoke);
        }
        self.canvas.px(cx, cy, Color::rgb(0xFF, 0xFF, 0xFF));
    }

    fn draw_foreground_speed_posts(&mut self) {
        let period = 64i32;
        let offset = ((self.frame * 10) % (period as u32)) as i32;
        let mut fx = (VIRTUAL_WIDTH as i32) + period - offset;
        while fx > -12 {
            self.canvas
                .rect(fx, 173, 4, 7, Color::rgb(0x12, 0x0A, 0x1E));
            self.canvas
                .rect(fx + 1, 174, 2, 2, Color::rgb(0xFF, 0x58, 0x86));
            fx -= period;
        }
    }
}
