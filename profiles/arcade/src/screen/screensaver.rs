//! Pure `#![no_std]`, zero-heap retro pixel-art renderer for the Badger Arcade idle screensaver:
//! pure black night sky, twinkling stars, spinning mirror disco ball, colorful New Year's Eve
//! firework rockets exploding in the background, illuminated 70s/80s disco floor, and five
//! animated retro-look disco dancers.

use badger_compositor::{Color, Drawable, Framebuffer, Rect};

use crate::screensaver::{
    ActiveScreensaverScene, ArcadeScreensaver, AscendingRocket, BurstStyle, DiscoScene, Explosion,
    RocketPhase, FP_SHIFT, VIRTUAL_HEIGHT, VIRTUAL_WIDTH,
};

use super::circus_screensaver::CircusRenderer;
use super::dj_screensaver::DjRenderer;
use super::kirmes_screensaver::KirmesRenderer;
use super::miami_screensaver::MiamiRenderer;
use super::midnight_screensaver::MidnightRenderer;
use super::palette::BG_BLACK;
use super::tokyo_screensaver::TokyoRenderer;
use super::ukulele_screensaver::UkuleleRenderer;

/// Precomputed 16-ray unit circle directions scaled by 256 (`(cos θ * 256, sin θ * 256)`).
const RAY_DIRS_16: [(i32, i32); 16] = [
    (256, 0),
    (237, 98),
    (181, 181),
    (98, 237),
    (0, 256),
    (-98, 237),
    (-181, 181),
    (-237, 98),
    (-256, 0),
    (-237, -98),
    (-181, -181),
    (-98, -237),
    (0, -256),
    (98, -237),
    (181, -181),
    (237, -98),
];

/// Eight vibrant festive firework color palettes `(primary, secondary)`.
const FIREWORK_PALETTES: [(Color, Color); 8] = [
    (Color::rgb(0xFF, 0x2E, 0x55), Color::rgb(0xFF, 0xD7, 0x00)), // Ruby Red & Gold
    (Color::rgb(0x00, 0xF5, 0xFF), Color::rgb(0x4D, 0x9E, 0xFF)), // Electric Cyan & Sky Blue
    (Color::rgb(0xFF, 0x33, 0xCC), Color::rgb(0xFF, 0x9E, 0xEC)), // Neon Magenta & Hot Pink
    (Color::rgb(0x2E, 0xFF, 0x7B), Color::rgb(0xC8, 0xFF, 0x3B)), // Emerald & Neon Lime
    (Color::rgb(0xFF, 0xD4, 0x26), Color::rgb(0xFF, 0x6E, 0x1A)), // Golden Sunburst & Orange
    (Color::rgb(0xB8, 0x4D, 0xFF), Color::rgb(0xFF, 0x80, 0xF5)), // Electric Violet & Lavender
    (Color::rgb(0xFF, 0x5C, 0x58), Color::rgb(0x00, 0xE8, 0xC6)), // Sunset Coral & Turquoise
    (Color::rgb(0xF0, 0xFA, 0xFF), Color::rgb(0x66, 0xD9, 0xFF)), // Silver Starlight & Ice Blue
];

/// Subtle twinkling starfield coordinates `(x, y, phase)` in the upper night sky.
const STARS: [(i32, i32, u32); 18] = [
    (18, 14, 0),
    (46, 28, 3),
    (74, 12, 7),
    (102, 34, 11),
    (128, 18, 5),
    (192, 16, 9),
    (224, 30, 2),
    (256, 12, 13),
    (286, 24, 6),
    (304, 42, 15),
    (32, 58, 8),
    (88, 66, 4),
    (138, 50, 12),
    (182, 54, 1),
    (238, 62, 10),
    (276, 52, 14),
    (60, 84, 7),
    (264, 82, 3),
];

/// Disco floor tile neon colors cycled on the beat.
const FLOOR_COLORS: [Color; 6] = [
    Color::rgb(0xD6, 0x24, 0x9F), // Disco Magenta
    Color::rgb(0x18, 0xB8, 0xE8), // Electric Cyan
    Color::rgb(0xE8, 0xB4, 0x18), // Retro Gold
    Color::rgb(0x88, 0x36, 0xE8), // Neon Violet
    Color::rgb(0x28, 0xD4, 0x6C), // Acid Lime
    Color::rgb(0xF0, 0x48, 0x56), // Hot Coral
];

#[derive(Clone, Copy)]
enum HairStyle {
    Afro,
    Spiky80s,
    DiscoBob,
    Pompadour,
    TwinPuffs,
}

#[derive(Clone, Copy)]
struct Dancer {
    center_x: i32,
    phase_offset: u32,
    hair_style: HairStyle,
    hair_color: Color,
    skin_color: Color,
    outfit_primary: Color,
    outfit_accent: Color,
    pants_color: Color,
    shoes_color: Color,
    has_sunglasses: bool,
}

impl Dancer {
    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, beat: u32) {
        let pose = (beat + self.phase_offset) % 4;
        let bounce_y: i32 = match pose {
            1 => 1,
            3 => -1,
            _ => 0,
        };
        let sway_x: i32 = match pose {
            0 => 1,
            2 => -1,
            _ => 0,
        };

        let cx = self.center_x + sway_x;
        let feet_y = 152i32;
        let hip_y = feet_y - 9 + bounce_y;
        let torso_top = hip_y - 8;
        let head_top = torso_top - 6;

        // Legs, retro bell-bottom flares & platform disco shoes.
        let (left_foot_x, right_foot_x) = match pose {
            0 => (cx - 4, cx + 3),
            2 => (cx - 5, cx + 2),
            3 => (cx - 5, cx + 3),
            _ => (cx - 3, cx + 1),
        };
        canvas.rect(cx - 3, hip_y, 2, 4, self.pants_color);
        canvas.rect(cx + 1, hip_y, 2, 4, self.pants_color);
        canvas.rect(
            left_foot_x,
            hip_y + 4,
            3,
            4 - bounce_y.max(0),
            self.pants_color,
        );
        canvas.rect(
            right_foot_x,
            hip_y + 4,
            3,
            4 - bounce_y.max(0),
            self.pants_color,
        );
        canvas.rect(left_foot_x, feet_y - 1, 3, 2, self.shoes_color);
        canvas.rect(right_foot_x, feet_y - 1, 3, 2, self.shoes_color);

        // Disco torso / jacket, open V-collar & belt.
        canvas.rect(cx - 3, torso_top, 6, 8, self.outfit_primary);
        canvas.rect(cx - 1, torso_top, 2, 4, self.outfit_accent);
        canvas.rect(cx - 3, hip_y - 1, 6, 1, self.outfit_accent);

        self.draw_arms(canvas, cx, torso_top, pose);

        // Head, face & sunglasses.
        canvas.rect(cx - 2, head_top, 4, 5, self.skin_color);
        if self.has_sunglasses {
            canvas.rect(cx - 2, head_top + 1, 4, 2, Color::rgb(0x10, 0x14, 0x20));
            canvas.px(cx - 1, head_top + 1, Color::rgb(0x88, 0xE8, 0xFF));
            canvas.px(cx + 1, head_top + 1, Color::rgb(0x88, 0xE8, 0xFF));
        } else {
            canvas.px(cx - 1, head_top + 2, Color::rgb(0x16, 0x16, 0x20));
            canvas.px(cx + 1, head_top + 2, Color::rgb(0x16, 0x16, 0x20));
        }

        self.draw_hair(canvas, cx, head_top);
    }

    fn draw_arms<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        cx: i32,
        torso_top: i32,
        pose: u32,
    ) {
        match pose {
            0 => {
                // Classic Saturday Night Fever: right arm pointing diagonally up-right.
                canvas.rect(cx + 3, torso_top, 2, 2, self.outfit_primary);
                canvas.rect(cx + 5, torso_top - 2, 2, 2, self.outfit_primary);
                canvas.rect(cx + 7, torso_top - 4, 2, 2, self.skin_color);
                canvas.rect(cx - 5, torso_top + 2, 2, 2, self.outfit_primary);
                canvas.rect(cx - 4, torso_top + 4, 2, 2, self.skin_color);
            }
            1 => {
                // Groovy bounce: both arms pumping up at shoulder level.
                canvas.rect(cx - 5, torso_top + 1, 2, 3, self.outfit_primary);
                canvas.rect(cx - 6, torso_top - 1, 2, 2, self.skin_color);
                canvas.rect(cx + 3, torso_top + 1, 2, 3, self.outfit_primary);
                canvas.rect(cx + 4, torso_top - 1, 2, 2, self.skin_color);
            }
            2 => {
                // Classic Saturday Night Fever: left arm pointing diagonally up-left.
                canvas.rect(cx - 5, torso_top, 2, 2, self.outfit_primary);
                canvas.rect(cx - 7, torso_top - 2, 2, 2, self.outfit_primary);
                canvas.rect(cx - 9, torso_top - 4, 2, 2, self.skin_color);
                canvas.rect(cx + 3, torso_top + 2, 2, 2, self.outfit_primary);
                canvas.rect(cx + 2, torso_top + 4, 2, 2, self.skin_color);
            }
            _ => {
                // Hands-up disco fever celebration.
                canvas.rect(cx - 5, torso_top - 1, 2, 3, self.outfit_primary);
                canvas.rect(cx - 6, torso_top - 4, 2, 3, self.skin_color);
                canvas.rect(cx + 3, torso_top - 1, 2, 3, self.outfit_primary);
                canvas.rect(cx + 4, torso_top - 4, 2, 3, self.skin_color);
            }
        }
    }

    fn draw_hair<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, cx: i32, head_top: i32) {
        match self.hair_style {
            HairStyle::Afro => {
                canvas.rect(cx - 4, head_top - 3, 8, 4, self.hair_color);
                canvas.rect(cx - 3, head_top - 4, 6, 1, self.hair_color);
                canvas.rect(cx - 4, head_top + 1, 2, 2, self.hair_color);
                canvas.rect(cx + 2, head_top + 1, 2, 2, self.hair_color);
            }
            HairStyle::Spiky80s => {
                canvas.rect(cx - 3, head_top - 1, 6, 2, self.hair_color);
                canvas.px(cx - 3, head_top - 2, self.hair_color);
                canvas.px(cx - 1, head_top - 3, self.hair_color);
                canvas.px(cx + 1, head_top - 3, self.hair_color);
                canvas.px(cx + 3, head_top - 2, self.hair_color);
            }
            HairStyle::DiscoBob => {
                canvas.rect(cx - 3, head_top - 2, 6, 2, self.hair_color);
                canvas.rect(cx - 3, head_top, 1, 5, self.hair_color);
                canvas.rect(cx + 2, head_top, 1, 5, self.hair_color);
                canvas.rect(cx - 2, head_top, 4, 1, self.outfit_accent);
            }
            HairStyle::Pompadour => {
                canvas.rect(cx - 3, head_top - 2, 6, 2, self.hair_color);
                canvas.rect(cx - 2, head_top - 3, 5, 1, self.hair_color);
                canvas.px(cx + 2, head_top - 1, self.hair_color);
            }
            HairStyle::TwinPuffs => {
                canvas.rect(cx - 2, head_top - 1, 4, 2, self.hair_color);
                canvas.rect(cx - 5, head_top - 3, 3, 3, self.hair_color);
                canvas.rect(cx + 2, head_top - 3, 3, 3, self.hair_color);
            }
        }
    }
}

/// Five distinct 70s/80s retro disco dancers grooving across the dance floor.
const DANCERS: [Dancer; 5] = [
    Dancer {
        center_x: 56,
        phase_offset: 0,
        hair_style: HairStyle::Afro,
        hair_color: Color::rgb(0x2C, 0x1A, 0x12),
        skin_color: Color::rgb(0xC6, 0x86, 0x56),
        outfit_primary: Color::rgb(0xFF, 0x2A, 0xA8),
        outfit_accent: Color::rgb(0xFF, 0xD7, 0x00),
        pants_color: Color::rgb(0xD4, 0x1C, 0x8C),
        shoes_color: Color::rgb(0xF4, 0xF7, 0xFC),
        has_sunglasses: true,
    },
    Dancer {
        center_x: 108,
        phase_offset: 1,
        hair_style: HairStyle::Spiky80s,
        hair_color: Color::rgb(0xF5, 0xD0, 0x38),
        skin_color: Color::rgb(0xF2, 0xBE, 0x98),
        outfit_primary: Color::rgb(0x00, 0xD8, 0xFF),
        outfit_accent: Color::rgb(0xF4, 0xF7, 0xFC),
        pants_color: Color::rgb(0x6E, 0x2E, 0xD8),
        shoes_color: Color::rgb(0xFF, 0xD4, 0x26),
        has_sunglasses: false,
    },
    Dancer {
        center_x: 160,
        phase_offset: 2,
        hair_style: HairStyle::DiscoBob,
        hair_color: Color::rgb(0xD8, 0x42, 0x28),
        skin_color: Color::rgb(0xF6, 0xC6, 0xA2),
        outfit_primary: Color::rgb(0xFF, 0xCC, 0x18),
        outfit_accent: Color::rgb(0xFF, 0x3B, 0x6B),
        pants_color: Color::rgb(0xE8, 0x9A, 0x10),
        shoes_color: Color::rgb(0xFF, 0x3B, 0x6B),
        has_sunglasses: true,
    },
    Dancer {
        center_x: 212,
        phase_offset: 3,
        hair_style: HairStyle::TwinPuffs,
        hair_color: Color::rgb(0x22, 0x18, 0x2A),
        skin_color: Color::rgb(0x8D, 0x55, 0x34),
        outfit_primary: Color::rgb(0x32, 0xE8, 0x75),
        outfit_accent: Color::rgb(0xFF, 0x44, 0xCC),
        pants_color: Color::rgb(0x1E, 0x78, 0xFF),
        shoes_color: Color::rgb(0xF4, 0xF7, 0xFC),
        has_sunglasses: false,
    },
    Dancer {
        center_x: 264,
        phase_offset: 1,
        hair_style: HairStyle::Pompadour,
        hair_color: Color::rgb(0x3A, 0x24, 0x18),
        skin_color: Color::rgb(0xE8, 0xAD, 0x82),
        outfit_primary: Color::rgb(0xFF, 0x68, 0x22),
        outfit_accent: Color::rgb(0x00, 0xE5, 0xC8),
        pants_color: Color::rgb(0x26, 0xB8, 0xB8),
        shoes_color: Color::rgb(0xFF, 0xD4, 0x26),
        has_sunglasses: true,
    },
];

/// Scales RGB channels by `num / 256` without floating point.
#[inline]
pub(super) const fn scale_color(c: Color, num: u16) -> Color {
    Color::rgb(
        ((c.red() as u16 * num) >> 8) as u8,
        ((c.green() as u16 * num) >> 8) as u8,
        ((c.blue() as u16 * num) >> 8) as u8,
    )
}

/// Crisp integer-scaled `320 × 180` retro pixel canvas centered on any framebuffer.
pub(super) struct PixelCanvas<'a, F: Framebuffer> {
    fb: &'a mut F,
    ox: u32,
    oy: u32,
    scale: u32,
}

impl<'a, F: Framebuffer> PixelCanvas<'a, F> {
    pub(super) fn new(fb: &'a mut F) -> Self {
        let w = fb.width();
        let h = fb.height();
        let scale = (w / VIRTUAL_WIDTH).min(h / VIRTUAL_HEIGHT).max(1);
        let used_w = VIRTUAL_WIDTH.saturating_mul(scale);
        let used_h = VIRTUAL_HEIGHT.saturating_mul(scale);
        let ox = w.saturating_sub(used_w) / 2;
        let oy = h.saturating_sub(used_h) / 2;
        Self { fb, ox, oy, scale }
    }

    pub(super) fn clear_black(&mut self) {
        let rect = Rect::new(0, 0, self.fb.width(), self.fb.height());
        self.fb.fill_rect(rect, BG_BLACK);
    }

    pub(super) fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: Color) {
        if w <= 0 || h <= 0 {
            return;
        }
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(VIRTUAL_WIDTH as i32);
        let y1 = (y + h).min(VIRTUAL_HEIGHT as i32);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let rx = self.ox + (x0 as u32) * self.scale;
        let ry = self.oy + (y0 as u32) * self.scale;
        let rw = ((x1 - x0) as u32) * self.scale;
        let rh = ((y1 - y0) as u32) * self.scale;
        self.fb.fill_rect(Rect::new(rx, ry, rw, rh), color);
    }

    #[inline]
    pub(super) fn px(&mut self, x: i32, y: i32, color: Color) {
        self.rect(x, y, 1, 1, color);
    }
}

/// Fullscreen Badger Arcade screensaver view dispatching to the active theme
/// (`Disco`, `Miami`, `Dj`, or `Midnight`).
pub(crate) struct ScreensaverScreen<'a> {
    state: &'a ArcadeScreensaver,
}

impl<'a> ScreensaverScreen<'a> {
    /// Code-free primary constructor.
    pub(crate) const fn new(state: &'a ArcadeScreensaver) -> Self {
        Self { state }
    }

    fn draw_disco<F: Framebuffer>(canvas: &mut PixelCanvas<'_, F>, disco: &DiscoScene) {
        canvas.clear_black();
        Self::draw_stars(canvas, disco.frame());
        Self::draw_disco_ball(canvas, disco.frame());
        Self::draw_fireworks(canvas, disco);
        Self::draw_disco_floor(canvas, disco.frame());
        let beat = disco.frame() / 6;
        for dancer in &DANCERS {
            dancer.draw(canvas, beat);
        }
    }

    fn draw_stars<F: Framebuffer>(canvas: &mut PixelCanvas<'_, F>, frame: u32) {
        for &(x, y, phase) in &STARS {
            let cycle = (frame / 4 + phase) % 16;
            let color = match cycle {
                0 => Color::rgb(0xC8, 0xD8, 0xF8),
                1 | 15 => Color::rgb(0x64, 0x72, 0x90),
                _ => Color::rgb(0x28, 0x30, 0x44),
            };
            canvas.px(x, y, color);
        }
    }

    fn draw_disco_ball<F: Framebuffer>(canvas: &mut PixelCanvas<'_, F>, frame: u32) {
        let cx = 160i32;
        let cy = 14i32;
        let r = 6i32;
        let spin = (frame / 2) as i32;

        canvas.rect(cx, 0, 1, cy - r, Color::rgb(0x52, 0x5E, 0x74));

        for dy in -r..=r {
            for dx in -r..=r {
                if dx * dx + dy * dy <= r * r + 1 {
                    let facet_x = (dx + r + spin) & 3;
                    let facet_y = (dy + r) & 1;
                    let color = match (facet_x, facet_y) {
                        (0, 0) => Color::rgb(0xFF, 0xFF, 0xFF),
                        (1, 0) => Color::rgb(0xB8, 0xD4, 0xF4),
                        (2, 1) => Color::rgb(0xFF, 0xC8, 0xF0),
                        (3, 1) => Color::rgb(0x9C, 0xF0, 0xFF),
                        _ => Color::rgb(0x58, 0x66, 0x82),
                    };
                    canvas.px(cx + dx, cy + dy, color);
                }
            }
        }

        let glint_offsets = [(-10, -2), (10, 2), (-8, 6), (9, -4)];
        let (gx, gy) = glint_offsets[((frame / 3) % 4) as usize];
        canvas.px(cx + gx, cy + gy, Color::rgb(0xE8, 0xF4, 0xFF));
    }

    fn draw_fireworks<F: Framebuffer>(canvas: &mut PixelCanvas<'_, F>, disco: &DiscoScene) {
        for &phase in disco.rockets() {
            match phase {
                RocketPhase::Dormant(_) => {}
                RocketPhase::Ascending(rocket) => draw_ascending_rocket(canvas, rocket),
                RocketPhase::Exploding(explosion) => draw_explosion(canvas, explosion),
            }
        }
    }

    fn draw_disco_floor<F: Framebuffer>(canvas: &mut PixelCanvas<'_, F>, frame: u32) {
        let beat = (frame / 6) as usize;
        let cols = 12i32;

        for row in 0..3i32 {
            let row_y = 149 + row * 8;
            let row_h = 6 + row;
            let margin = 28 - row * 7;
            let tile_w = ((VIRTUAL_WIDTH as i32) - margin * 2) / cols;

            for col in 0..cols {
                let x = margin + col * tile_w + 1;
                let w = (tile_w - 2).max(2);
                let color_idx = ((col as usize) + (row as usize) * 2 + beat) % FLOOR_COLORS.len();
                let lit = ((col + row + (beat as i32)) & 1) == 0;
                let intensity = if lit { 185 } else { 80 };
                canvas.rect(
                    x,
                    row_y,
                    w,
                    row_h,
                    scale_color(FLOOR_COLORS[color_idx], intensity),
                );
            }
        }
    }
}

fn draw_ascending_rocket<F: Framebuffer>(canvas: &mut PixelCanvas<'_, F>, rocket: AscendingRocket) {
    const TRAIL_COLORS: [Color; 5] = [
        Color::rgb(0xFF, 0xF6, 0xB8),
        Color::rgb(0xFF, 0xCC, 0x38),
        Color::rgb(0xFF, 0x80, 0x20),
        Color::rgb(0xC8, 0x34, 0x12),
        Color::rgb(0x5E, 0x18, 0x0A),
    ];

    let (primary, _) = FIREWORK_PALETTES[(rocket.palette as usize) % FIREWORK_PALETTES.len()];
    for (step, &trail_color) in TRAIL_COLORS.iter().enumerate() {
        let k = (step as i32) + 1;
        let tx = (rocket.x_fp - rocket.vx_fp * k) >> FP_SHIFT;
        let ty = (rocket.y_fp - rocket.vy_fp * k) >> FP_SHIFT;
        canvas.px(tx, ty, trail_color);
    }

    let hx = rocket.x_fp >> FP_SHIFT;
    let hy = rocket.y_fp >> FP_SHIFT;
    canvas.rect(hx, hy + 1, 2, 2, primary);
    canvas.rect(hx, hy, 2, 1, Color::rgb(0xFF, 0xFF, 0xFF));
}

fn draw_explosion<F: Framebuffer>(canvas: &mut PixelCanvas<'_, F>, exp: Explosion) {
    let (primary, secondary) = FIREWORK_PALETTES[(exp.palette as usize) % FIREWORK_PALETTES.len()];
    let age_i = i32::from(exp.age);
    let max_i = i32::from(exp.max_age.max(1));

    if exp.age <= 2 {
        let flash_r = 3 - age_i;
        canvas.rect(
            exp.cx - flash_r,
            exp.cy - flash_r,
            flash_r * 2 + 1,
            flash_r * 2 + 1,
            Color::rgb(0xFF, 0xFF, 0xF0),
        );
    }

    let eased = (age_i * (2 * max_i - age_i)) / max_i;
    let outer_dist = (eased * i32::from(exp.radius_scale)) / 180;
    let trail_dist = ((eased.saturating_sub(2)) * i32::from(exp.radius_scale)) / 180;
    let gravity = (age_i * age_i) / 48;

    let fade_start = (max_i * 3) / 5;
    let brightness: u16 = if age_i <= fade_start {
        256
    } else {
        let rem = (max_i - age_i).max(0);
        let span = (max_i - fade_start).max(1);
        ((rem * 256) / span) as u16
    };
    let spark_size = if exp.age < 10 { 2 } else { 1 };

    for (idx, &(dx, dy)) in RAY_DIRS_16.iter().enumerate() {
        if age_i > (max_i * 3) / 4 && ((exp.age as usize + idx) % 3 == 0) {
            continue;
        }
        let base_color = match exp.style {
            BurstStyle::Rainbow => FIREWORK_PALETTES[idx % FIREWORK_PALETTES.len()].0,
            BurstStyle::DoubleRing => primary,
            BurstStyle::Chrysanthemum => {
                if idx % 2 == 0 {
                    primary
                } else {
                    secondary
                }
            }
        };
        let head_color = if exp.age <= 3 {
            Color::rgb(0xFF, 0xFF, 0xF0)
        } else {
            scale_color(base_color, brightness)
        };
        let tail_color = scale_color(base_color, brightness / 2);

        canvas.px(
            exp.cx + (dx * trail_dist) / 256,
            exp.cy + (dy * trail_dist) / 256 + gravity,
            tail_color,
        );
        canvas.rect(
            exp.cx + (dx * outer_dist) / 256,
            exp.cy + (dy * outer_dist) / 256 + gravity,
            spark_size,
            spark_size,
            head_color,
        );
    }

    if matches!(exp.style, BurstStyle::DoubleRing | BurstStyle::Rainbow) && exp.age >= 2 {
        let inner_dist = (outer_dist * 3) / 5;
        for (idx, &(dx, dy)) in RAY_DIRS_16.iter().enumerate().step_by(2) {
            let base_color = match exp.style {
                BurstStyle::Rainbow => FIREWORK_PALETTES[(idx + 3) % FIREWORK_PALETTES.len()].1,
                _ => secondary,
            };
            canvas.px(
                exp.cx + (dx * inner_dist) / 256,
                exp.cy + (dy * inner_dist) / 256 + gravity,
                scale_color(base_color, brightness),
            );
        }
    }
}

impl Drawable for ScreensaverScreen<'_> {
    fn draw<F: Framebuffer>(&self, fb: &mut F) {
        let mut canvas = PixelCanvas::new(fb);
        match self.state.scene() {
            ActiveScreensaverScene::Disco(disco) => Self::draw_disco(&mut canvas, disco),
            ActiveScreensaverScene::Miami(miami) => {
                MiamiRenderer::new(&mut canvas, miami.frame()).draw(miami);
            }
            ActiveScreensaverScene::Dj(dj) => {
                DjRenderer::new(&mut canvas, dj).draw(dj);
            }
            ActiveScreensaverScene::Midnight(midnight) => {
                MidnightRenderer::new(&mut canvas, midnight).draw();
            }
            ActiveScreensaverScene::Ukulele(ukulele) => {
                UkuleleRenderer::new(&mut canvas, ukulele).draw(ukulele);
            }
            ActiveScreensaverScene::Circus(circus) => {
                CircusRenderer::new(&mut canvas, circus).draw(circus);
            }
            ActiveScreensaverScene::Tokyo(tokyo) => {
                TokyoRenderer::new(&mut canvas, tokyo).draw(tokyo);
            }
            ActiveScreensaverScene::Kirmes(kirmes) => {
                KirmesRenderer::new(&mut canvas, kirmes).draw(kirmes);
            }
        }
    }
}
