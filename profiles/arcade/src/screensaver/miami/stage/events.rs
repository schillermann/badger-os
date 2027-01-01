//! Rotating coastal sky and ocean events along the Miami skyline and Atlantic bay:
//! banner seaplanes, V-formation birds, shooting stars, pier fireworks, leaping dolphin pods,
//! offshore speedboats, jet-skis, and sunset sailboats.

use badger_compositor::{Color, Framebuffer};

use super::super::super::canvas::{scale_color, PixelCanvas, Wave16};
use super::super::{OceanAction, SkyAction};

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

impl SkyAction {
    pub(super) fn draw<F: Framebuffer>(self, canvas: &mut PixelCanvas<'_, F>, frame: u32) {
        match self {
            Self::Calm(_) => {}
            Self::Seaplane {
                x,
                y,
                banner_variant,
            } => Seaplane::new(x, y, banner_variant, frame).draw(canvas),
            Self::BirdFlock { x, y, age } => BirdFlock::new(x, y, age).draw(canvas),
            Self::ShootingStar { x, y, age, max_age } => {
                ShootingStar::new(x, y, age, max_age).draw(canvas);
            }
            Self::PierFirework {
                cx,
                cy,
                age,
                max_age,
                palette,
            } => PierFirework::new(cx, cy, age, max_age, palette).draw(canvas),
        }
    }
}

/// Coastal propeller seaplane towing a fluttering `"MIAMI"` banner across the sunset sky.
struct Seaplane {
    x: i32,
    y: i32,
    banner_variant: u8,
    frame: u32,
}

impl Seaplane {
    const fn new(x: i32, y: i32, banner_variant: u8, frame: u32) -> Self {
        Self {
            x,
            y,
            banner_variant,
            frame,
        }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let x = self.x;
        let py = self.y + i32::from(((self.frame / 6) & 1) != 0);
        let body = Color::rgb(0xF8, 0xF4, 0xFA);
        let accent = Color::rgb(0xFF, 0x3E, 0x84);
        let cockpit = Color::rgb(0x46, 0xE8, 0xFF);

        canvas.rect(x + 2, py, 14, 3, body);
        canvas.rect(x + 4, py + 1, 10, 1, accent);
        canvas.rect(x + 5, py - 1, 4, 1, cockpit);
        canvas.rect(x + 6, py - 2, 7, 1, body);
        canvas.rect(x + 14, py - 3, 2, 3, accent);
        canvas.rect(x + 4, py + 4, 8, 1, Color::rgb(0xD8, 0xCE, 0xE4));
        canvas.px(x + 6, py + 3, Color::rgb(0x8E, 0x7A, 0x9E));
        canvas.px(x + 10, py + 3, Color::rgb(0x8E, 0x7A, 0x9E));

        let prop_h = if (self.frame & 1) == 0 { 5 } else { 3 };
        canvas.rect(
            x + 1,
            py + 1 - prop_h / 2,
            1,
            prop_h,
            Color::rgb(0xFF, 0xE8, 0xA8),
        );
        canvas.rect(x + 16, py + 1, 7, 1, Color::rgb(0xD0, 0xC4, 0xDC));

        let banner_x = x + 23;
        let (banner_bg, banner_ink) = if self.banner_variant == 0 {
            (Color::rgb(0xFF, 0xF6, 0xE6), Color::rgb(0xE8, 0x24, 0x72))
        } else {
            (Color::rgb(0x20, 0xE4, 0xD8), Color::rgb(0x24, 0x10, 0x3C))
        };

        for seg in 0..24i32 {
            let wy =
                py - 2 + (Wave16::STANDARD.at(((self.frame as i32 + seg / 3) & 15) as usize) / 3);
            let col = if seg == 0 || seg == 23 {
                accent
            } else {
                banner_bg
            };
            canvas.rect(banner_x + seg, wy, 1, 7, col);
        }

        // Crisp mini pixel lettering "MIAMI" on the fluttering banner.
        let text_y = py - 1 + (Wave16::STANDARD.at(((self.frame as i32 + 2) & 15) as usize) / 3);
        canvas.rect(banner_x + 2, text_y, 1, 5, banner_ink);
        canvas.px(banner_x + 3, text_y + 1, banner_ink);
        canvas.rect(banner_x + 4, text_y, 1, 5, banner_ink);
        canvas.rect(banner_x + 6, text_y, 1, 5, banner_ink);
        canvas.rect(banner_x + 8, text_y + 1, 1, 4, banner_ink);
        canvas.px(banner_x + 9, text_y, banner_ink);
        canvas.px(banner_x + 9, text_y + 2, banner_ink);
        canvas.rect(banner_x + 10, text_y + 1, 1, 4, banner_ink);
        canvas.rect(banner_x + 12, text_y, 1, 5, banner_ink);
        canvas.px(banner_x + 13, text_y + 1, banner_ink);
        canvas.rect(banner_x + 14, text_y, 1, 5, banner_ink);
        canvas.rect(banner_x + 16, text_y, 1, 5, banner_ink);
        canvas.rect(banner_x + 19, text_y + 1, 2, 2, accent);
    }
}

/// V-formation flock of coastal birds flapping past the sunset sun.
struct BirdFlock {
    x: i32,
    y: i32,
    age: u16,
}

impl BirdFlock {
    const fn new(x: i32, y: i32, age: u16) -> Self {
        Self { x, y, age }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let bird_color = Color::rgb(0x28, 0x10, 0x38);
        let wing_highlight = Color::rgb(0xFF, 0xA8, 0x62);

        for bird in &BIRD_FLOCK_OFFSETS {
            let bx = self.x + bird.dx;
            let by = self.y + bird.dy;
            canvas.rect(bx, by, 2, 1, bird_color);
            match ((self.age / 3) + bird.phase) % 4 {
                0 => {
                    canvas.px(bx - 1, by - 1, bird_color);
                    canvas.px(bx - 2, by - 2, bird_color);
                    canvas.px(bx + 2, by - 1, bird_color);
                    canvas.px(bx + 3, by - 2, wing_highlight);
                }
                2 => {
                    canvas.px(bx - 1, by + 1, bird_color);
                    canvas.px(bx - 2, by + 2, bird_color);
                    canvas.px(bx + 2, by + 1, bird_color);
                    canvas.px(bx + 3, by + 2, bird_color);
                }
                _ => {
                    canvas.rect(bx - 2, by, 6, 1, bird_color);
                    canvas.px(bx + 1, by - 1, wing_highlight);
                }
            }
        }
    }
}

/// Bright twilight shooting star streaking diagonally across the upper sky.
struct ShootingStar {
    x: i32,
    y: i32,
    age: u16,
    max_age: u16,
}

impl ShootingStar {
    const fn new(x: i32, y: i32, age: u16, max_age: u16) -> Self {
        Self { x, y, age, max_age }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let rem = i32::from(self.max_age.saturating_sub(self.age));
        let brightness = ((rem * 256) / i32::from(self.max_age.max(1))).clamp(0, 256) as u16;
        let head = scale_color(Color::rgb(0xFF, 0xFF, 0xF0), brightness);
        let mid = scale_color(Color::rgb(0x88, 0xF2, 0xFF), brightness);
        let tail = scale_color(Color::rgb(0xFF, 0x90, 0xD4), brightness / 2);

        canvas.rect(self.x, self.y, 2, 2, head);
        for step in 1..=8i32 {
            let c = if step <= 3 { mid } else { tail };
            canvas.px(self.x + step * 3, self.y - (step * 5) / 4, c);
        }
    }
}

/// Distant pastel beachfront sunset firework blooming over the Miami skyline.
struct PierFirework {
    cx: i32,
    cy: i32,
    age: u16,
    max_age: u16,
    palette: u8,
}

impl PierFirework {
    const fn new(cx: i32, cy: i32, age: u16, max_age: u16, palette: u8) -> Self {
        Self {
            cx,
            cy,
            age,
            max_age,
            palette,
        }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let (primary, secondary) =
            PIER_FIREWORK_PALETTES[(self.palette as usize) % PIER_FIREWORK_PALETTES.len()];
        let age_i = i32::from(self.age);
        let max_i = i32::from(self.max_age.max(1));
        let dist = (age_i * 18) / max_i;
        let gravity = (age_i * age_i) / 56;
        let brightness = (((max_i - age_i).max(0) * 256) / max_i) as u16;

        for (idx, &(dx, dy)) in PIER_RAYS.iter().enumerate() {
            let base = if idx % 2 == 0 { primary } else { secondary };
            canvas.px(
                self.cx + (dx * dist) / 256,
                self.cy + (dy * dist) / 256 + gravity,
                scale_color(base, brightness),
            );
        }
    }
}

impl OceanAction {
    pub(super) fn draw<F: Framebuffer>(self, canvas: &mut PixelCanvas<'_, F>, frame: u32) {
        match self {
            Self::Calm(_) => {}
            Self::DolphinPod { x, y, age, count } => DolphinPod::new(x, y, age, count).draw(canvas),
            Self::Speedboat { x, y, variant, .. } => {
                Speedboat::new(x, y, variant, frame).draw(canvas);
            }
            Self::JetSki { x, y, age } => JetSki::new(x, y, age).draw(canvas),
            Self::Sailboat { x, y, variant } => Sailboat::new(x, y, variant).draw(canvas),
        }
    }
}

/// Pod of dolphins leaping in staggered parabolic arcs with white ocean splashes.
struct DolphinPod {
    base_x: i32,
    water_y: i32,
    age: u16,
    count: u8,
}

impl DolphinPod {
    const fn new(base_x: i32, water_y: i32, age: u16, count: u8) -> Self {
        Self {
            base_x,
            water_y,
            age,
            count,
        }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let body_dark = Color::rgb(0x46, 0x6A, 0x8E);
        let body_light = Color::rgb(0xA4, 0xD2, 0xEC);
        let splash_white = Color::rgb(0xF0, 0xFA, 0xFF);

        for idx in 0..i32::from(self.count) {
            let local_age = i32::from(self.age) - idx * 7;
            if !(0..=26).contains(&local_age) {
                continue;
            }
            let arc = (local_age * (26 - local_age)) / 10;
            let dx = self.base_x + idx * 18 - local_age;
            let dy = self.water_y - arc;

            if local_age <= 4 || local_age >= 21 {
                canvas.rect(dx - 3, self.water_y - 1, 8, 2, splash_white);
                canvas.px(dx - 4, self.water_y - 3, splash_white);
                canvas.px(dx + 5, self.water_y - 3, splash_white);
                canvas.px(dx, self.water_y - 4, splash_white);
            }

            canvas.rect(dx - 3, dy, 6, 3, body_dark);
            canvas.rect(dx - 2, dy + 2, 4, 1, body_light);
            canvas.px(dx - 4, dy + 1, body_dark);
            canvas.px(dx, dy - 1, body_dark);
            canvas.px(dx + 3, dy + 1, body_dark);
            canvas.px(dx + 4, dy, body_dark);
            canvas.px(dx + 4, dy + 2, body_dark);
        }
    }
}

/// Sleek Miami offshore racing speedboat skimming left with white V-wake and rooster-tail spray.
struct Speedboat {
    x: i32,
    y: i32,
    variant: u8,
    frame: u32,
}

impl Speedboat {
    const fn new(x: i32, y: i32, variant: u8, frame: u32) -> Self {
        Self {
            x,
            y,
            variant,
            frame,
        }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let x = self.x;
        let y = self.y;
        let by = y - i32::from(((self.frame / 3) & 1) != 0);
        let stripe = match self.variant % 3 {
            0 => Color::rgb(0xFF, 0x2A, 0x86),
            1 => Color::rgb(0x00, 0xF0, 0xFF),
            _ => Color::rgb(0xFF, 0xB8, 0x22),
        };
        let hull = Color::rgb(0xFA, 0xFA, 0xFC);
        let foam = Color::rgb(0xE8, 0xFA, 0xFF);

        for step in 0..16i32 {
            let wx = x + 18 + step * 2;
            let spread = 1 + step / 5;
            canvas.px(wx, y + 2 - spread / 2, foam);
            canvas.px(wx, y + 2 + spread / 2, foam);
        }
        let spray_h = if (self.frame & 1) == 0 { 4 } else { 2 };
        canvas.rect(x + 17, by + 2 - spray_h, 2, spray_h, foam);

        canvas.rect(x + 2, by, 15, 3, hull);
        canvas.rect(x, by + 1, 2, 1, hull);
        canvas.rect(x + 3, by + 1, 13, 1, stripe);
        canvas.rect(x + 8, by - 1, 4, 1, Color::rgb(0x18, 0x22, 0x3A));
    }
}

/// Agile neon jet-ski hopping over wave crests across the Atlantic bay.
struct JetSki {
    x: i32,
    y: i32,
    age: u16,
}

impl JetSki {
    const fn new(x: i32, y: i32, age: u16) -> Self {
        Self { x, y, age }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let x = self.x;
        let y = self.y;
        let phase = (self.age % 18) as i32;
        let hop = if phase < 6 {
            (phase * (6 - phase)) / 2
        } else {
            0
        };
        let jy = y - hop;
        let foam = Color::rgb(0xE8, 0xFA, 0xFF);

        canvas.rect(x + 8, y + 1, 9, 1, foam);
        if hop > 0 {
            canvas.px(x + 7, y - 1, foam);
            canvas.px(x + 9, y - 2, foam);
        }
        canvas.rect(x, jy, 8, 2, Color::rgb(0x28, 0xF0, 0xC8));
        canvas.rect(x + 2, jy - 1, 3, 1, Color::rgb(0xFF, 0x38, 0x90));
        canvas.rect(x + 4, jy - 4, 2, 3, Color::rgb(0x24, 0x18, 0x38));
        canvas.rect(x + 4, jy - 6, 2, 2, Color::rgb(0xF6, 0xC4, 0x98));
    }
}

/// Sunset sailboat gliding peacefully along the distant Atlantic water.
struct Sailboat {
    x: i32,
    y: i32,
    variant: u8,
}

impl Sailboat {
    const fn new(x: i32, y: i32, variant: u8) -> Self {
        Self { x, y, variant }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let x = self.x;
        let y = self.y;
        let sail = match self.variant % 3 {
            0 => Color::rgb(0xFF, 0xE8, 0xC4),
            1 => Color::rgb(0xFF, 0x8E, 0xB8),
            _ => Color::rgb(0x9C, 0xF4, 0xFF),
        };
        canvas.rect(x, y, 12, 2, Color::rgb(0xF2, 0xF4, 0xFA));
        canvas.rect(x + 2, y + 2, 8, 1, Color::rgb(0x70, 0xD2, 0xE4));
        canvas.rect(x + 6, y - 12, 1, 12, Color::rgb(0x46, 0x36, 0x58));
        for row in 0..10i32 {
            let w = (row / 2) + 1;
            canvas.rect(x + 7, y - 11 + row, w, 1, sail);
            let jib_w = (row / 3) + 1;
            canvas.rect(
                x + 6 - jib_w,
                y - 10 + row,
                jib_w,
                1,
                Color::rgb(0xFF, 0xF6, 0xEC),
            );
        }
    }
}
