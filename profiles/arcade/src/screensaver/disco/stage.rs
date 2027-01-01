//! Pure `#![no_std]`, zero-heap retro pixel-art stage for the Badger Arcade disco screensaver:
//! pure black night sky, twinkling stars, spinning mirror disco ball, colorful New Year's Eve
//! firework rockets exploding in the background, illuminated 70s/80s disco floor, and five
//! animated retro-look disco dancers.

use badger_compositor::{Color, Framebuffer};

use super::super::canvas::{scale_color, PixelCanvas, Starfield, FP_SHIFT, VIRTUAL_WIDTH};
use super::{AscendingRocket, BurstStyle, DiscoScene, Explosion, RocketPhase};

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

/// Immutable stage view composing the disco night sky, mirror ball, fireworks, floor, and dancers.
pub(super) struct DiscoStage<'a> {
    scene: &'a DiscoScene,
}

impl<'a> DiscoStage<'a> {
    pub(super) const fn new(scene: &'a DiscoScene) -> Self {
        Self { scene }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        canvas.clear_black();
        Starfield::new(
            &STARS,
            Color::rgb(0xC8, 0xD8, 0xF8),
            Color::rgb(0x64, 0x72, 0x90),
            Color::rgb(0x28, 0x30, 0x44),
        )
        .draw(canvas, self.scene.frame);
        MirrorBall::new(self.scene.frame).draw(canvas);
        for &phase in &self.scene.rockets {
            phase.draw(canvas);
        }
        DiscoFloor::new(self.scene.frame).draw(canvas);
        let beat = self.scene.frame / 6;
        for dancer in &DANCERS {
            dancer.draw(canvas, beat);
        }
    }
}

/// Spinning faceted ceiling mirror ball with rotating highlight glints.
struct MirrorBall {
    frame: u32,
}

impl MirrorBall {
    const fn new(frame: u32) -> Self {
        Self { frame }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let cx = 160i32;
        let cy = 14i32;
        let r = 6i32;
        let spin = (self.frame / 2) as i32;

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
        let (gx, gy) = glint_offsets[((self.frame / 3) % 4) as usize];
        canvas.px(cx + gx, cy + gy, Color::rgb(0xE8, 0xF4, 0xFF));
    }
}

/// Perspective neon-lit 70s/80s dance floor pulsing in sync with the disco beat.
struct DiscoFloor {
    frame: u32,
}

impl DiscoFloor {
    const fn new(frame: u32) -> Self {
        Self { frame }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let beat = (self.frame / 6) as usize;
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

impl RocketPhase {
    fn draw<F: Framebuffer>(self, canvas: &mut PixelCanvas<'_, F>) {
        match self {
            Self::Dormant(_) => {}
            Self::Ascending(rocket) => rocket.draw(canvas),
            Self::Exploding(explosion) => explosion.draw(canvas),
        }
    }
}

impl AscendingRocket {
    fn draw<F: Framebuffer>(self, canvas: &mut PixelCanvas<'_, F>) {
        const TRAIL_COLORS: [Color; 5] = [
            Color::rgb(0xFF, 0xF6, 0xB8),
            Color::rgb(0xFF, 0xCC, 0x38),
            Color::rgb(0xFF, 0x80, 0x20),
            Color::rgb(0xC8, 0x34, 0x12),
            Color::rgb(0x5E, 0x18, 0x0A),
        ];

        let (primary, _) = FIREWORK_PALETTES[(self.palette as usize) % FIREWORK_PALETTES.len()];
        for (step, &trail_color) in TRAIL_COLORS.iter().enumerate() {
            let k = (step as i32) + 1;
            let tx = (self.x_fp - self.vx_fp * k) >> FP_SHIFT;
            let ty = (self.y_fp - self.vy_fp * k) >> FP_SHIFT;
            canvas.px(tx, ty, trail_color);
        }

        let hx = self.x_fp >> FP_SHIFT;
        let hy = self.y_fp >> FP_SHIFT;
        canvas.rect(hx, hy + 1, 2, 2, primary);
        canvas.rect(hx, hy, 2, 1, Color::rgb(0xFF, 0xFF, 0xFF));
    }
}

impl Explosion {
    fn draw<F: Framebuffer>(self, canvas: &mut PixelCanvas<'_, F>) {
        let (primary, secondary) =
            FIREWORK_PALETTES[(self.palette as usize) % FIREWORK_PALETTES.len()];
        let age_i = i32::from(self.age);
        let max_i = i32::from(self.max_age.max(1));

        if self.age <= 2 {
            let flash_r = 3 - age_i;
            canvas.rect(
                self.cx - flash_r,
                self.cy - flash_r,
                flash_r * 2 + 1,
                flash_r * 2 + 1,
                Color::rgb(0xFF, 0xFF, 0xF0),
            );
        }

        let eased = (age_i * (2 * max_i - age_i)) / max_i;
        let outer_dist = (eased * i32::from(self.radius_scale)) / 180;
        let trail_dist = ((eased.saturating_sub(2)) * i32::from(self.radius_scale)) / 180;
        let gravity = (age_i * age_i) / 48;

        let fade_start = (max_i * 3) / 5;
        let brightness: u16 = if age_i <= fade_start {
            256
        } else {
            let rem = (max_i - age_i).max(0);
            let span = (max_i - fade_start).max(1);
            ((rem * 256) / span) as u16
        };
        let spark_size = if self.age < 10 { 2 } else { 1 };

        for (idx, &(dx, dy)) in RAY_DIRS_16.iter().enumerate() {
            if age_i > (max_i * 3) / 4 && ((self.age as usize + idx) % 3 == 0) {
                continue;
            }
            let base_color = match self.style {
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
            let head_color = if self.age <= 3 {
                Color::rgb(0xFF, 0xFF, 0xF0)
            } else {
                scale_color(base_color, brightness)
            };
            let tail_color = scale_color(base_color, brightness / 2);

            canvas.px(
                self.cx + (dx * trail_dist) / 256,
                self.cy + (dy * trail_dist) / 256 + gravity,
                tail_color,
            );
            canvas.rect(
                self.cx + (dx * outer_dist) / 256,
                self.cy + (dy * outer_dist) / 256 + gravity,
                spark_size,
                spark_size,
                head_color,
            );
        }

        if matches!(self.style, BurstStyle::DoubleRing | BurstStyle::Rainbow) && self.age >= 2 {
            let inner_dist = (outer_dist * 3) / 5;
            for (idx, &(dx, dy)) in RAY_DIRS_16.iter().enumerate().step_by(2) {
                let base_color = match self.style {
                    BurstStyle::Rainbow => FIREWORK_PALETTES[(idx + 3) % FIREWORK_PALETTES.len()].1,
                    _ => secondary,
                };
                canvas.px(
                    self.cx + (dx * inner_dist) / 256,
                    self.cy + (dy * inner_dist) / 256 + gravity,
                    scale_color(base_color, brightness),
                );
            }
        }
    }
}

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
