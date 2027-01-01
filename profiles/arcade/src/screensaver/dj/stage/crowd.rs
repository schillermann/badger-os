//! Rooftop club dancefloor, foreground stage effects (sweeping lasers, CO2 cryo jets,
//! fluttering confetti bursts), and the bouncing party crowd waving neon glowsticks.

use badger_compositor::{Color, Framebuffer};

use super::super::super::canvas::{
    scale_color, PixelCanvas, Wave16, VIRTUAL_HEIGHT, VIRTUAL_WIDTH,
};
use super::super::StageEffect;
use super::PartyTheme;

/// Confetti colors fluttering over the rooftop dancefloor.
const CONFETTI_COLORS: [Color; 6] = [
    Color::rgb(0xFF, 0x38, 0x98),
    Color::rgb(0x00, 0xF0, 0xFF),
    Color::rgb(0xFF, 0xDC, 0x34),
    Color::rgb(0x44, 0xFF, 0x78),
    Color::rgb(0xC0, 0x58, 0xFF),
    Color::rgb(0xFF, 0x78, 0x32),
];

/// Foreground dancing party crowd member definition.
struct CrowdMember {
    x: i32,
    height: i32,
    phase: u32,
    shirt: Color,
    hair: Color,
    glowstick: Option<Color>,
}

impl CrowdMember {
    const fn new(
        x: i32,
        height: i32,
        phase: u32,
        shirt: Color,
        hair: Color,
        glowstick: Option<Color>,
    ) -> Self {
        Self {
            x,
            height,
            phase,
            shirt,
            hair,
            glowstick,
        }
    }

    fn draw<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        frame: u32,
        beat: u32,
        rim: Color,
        shoulder_rim: Color,
    ) {
        let bounce = if (beat + self.phase) % 2 == 0 {
            -3i32
        } else {
            0i32
        };
        let base_y = VIRTUAL_HEIGHT as i32;
        let head_y = base_y - self.height - 8 + bounce;
        let body_y = head_y + 9;
        let sway = Wave16::STANDARD.at((frame as usize) / 2 + self.phase as usize) / 2;

        // Left & right raised arms.
        let left_hand_x = self.x - 10 + sway;
        let right_hand_x = self.x + 8 + sway;
        let arm_y = head_y - 7;
        canvas.rect(self.x - 10, arm_y + 4, 3, 14, self.shirt);
        canvas.rect(self.x + 7, arm_y + 4, 3, 14, self.shirt);

        // Glowing neon glowstick waved in the air!
        if let Some(stick_col) = self.glowstick {
            let gx = if self.phase % 2 == 0 {
                left_hand_x
            } else {
                right_hand_x
            };
            canvas.rect(gx - 1, arm_y - 3, 4, 8, scale_color(stick_col, 95));
            canvas.rect(gx, arm_y - 2, 2, 6, stick_col);
            canvas.px(gx, arm_y - 2, Color::rgb(0xFF, 0xFF, 0xFF));
        }

        // Head & hair with neon stage rim-light.
        canvas.rect(self.x - 5, head_y, 10, 9, self.hair);
        canvas.rect(self.x - 4, head_y, 8, 1, rim);

        // Torso / shoulders.
        canvas.rect(self.x - 9, body_y, 18, base_y - body_y, self.shirt);
        canvas.rect(self.x - 8, body_y, 16, 1, shoulder_rim);
    }
}

const FRONT_CROWD: [CrowdMember; 11] = [
    CrowdMember::new(
        18,
        24,
        0,
        Color::rgb(0x28, 0x1A, 0x44),
        Color::rgb(0x18, 0x10, 0x24),
        Some(Color::rgb(0x00, 0xF0, 0xFF)),
    ),
    CrowdMember::new(
        46,
        26,
        3,
        Color::rgb(0x36, 0x18, 0x4C),
        Color::rgb(0x3E, 0x24, 0x18),
        None,
    ),
    CrowdMember::new(
        74,
        25,
        1,
        Color::rgb(0x1E, 0x26, 0x4A),
        Color::rgb(0x24, 0x14, 0x30),
        Some(Color::rgb(0xFF, 0x3A, 0xC8)),
    ),
    CrowdMember::new(
        104,
        23,
        5,
        Color::rgb(0x30, 0x1A, 0x3C),
        Color::rgb(0x4E, 0x32, 0x20),
        Some(Color::rgb(0x42, 0xFF, 0x76)),
    ),
    CrowdMember::new(
        132,
        24,
        2,
        Color::rgb(0x22, 0x18, 0x42),
        Color::rgb(0x1A, 0x12, 0x28),
        None,
    ),
    CrowdMember::new(
        160,
        22,
        6,
        Color::rgb(0x38, 0x1A, 0x48),
        Color::rgb(0x3A, 0x20, 0x16),
        Some(Color::rgb(0xFF, 0xDE, 0x38)),
    ),
    CrowdMember::new(
        188,
        24,
        4,
        Color::rgb(0x20, 0x22, 0x4A),
        Color::rgb(0x16, 0x10, 0x24),
        None,
    ),
    CrowdMember::new(
        216,
        25,
        1,
        Color::rgb(0x34, 0x16, 0x46),
        Color::rgb(0x4C, 0x2E, 0x1C),
        Some(Color::rgb(0x00, 0xF0, 0xFF)),
    ),
    CrowdMember::new(
        246,
        23,
        7,
        Color::rgb(0x24, 0x1C, 0x44),
        Color::rgb(0x22, 0x14, 0x2E),
        Some(Color::rgb(0xFF, 0x3A, 0xC8)),
    ),
    CrowdMember::new(
        274,
        26,
        3,
        Color::rgb(0x2E, 0x18, 0x48),
        Color::rgb(0x38, 0x22, 0x18),
        None,
    ),
    CrowdMember::new(
        302,
        24,
        5,
        Color::rgb(0x1E, 0x24, 0x48),
        Color::rgb(0x18, 0x10, 0x24),
        Some(Color::rgb(0x42, 0xFF, 0x76)),
    ),
];

/// Dark rooftop club floor with alternating beat-reactive stage light washes.
pub(super) struct Dancefloor {
    frame: u32,
    theme: PartyTheme,
}

impl Dancefloor {
    pub(super) const fn new(frame: u32, theme: PartyTheme) -> Self {
        Self { frame, theme }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        canvas.rect(
            0,
            130,
            VIRTUAL_WIDTH as i32,
            (VIRTUAL_HEIGHT as i32) - 130,
            Color::rgb(0x0B, 0x09, 0x16),
        );
        let wash_a = scale_color(self.theme.primary, 42);
        let wash_b = scale_color(self.theme.secondary, 36);
        let swap = (self.frame / 6) % 2 == 0;
        canvas.rect(20, 132, 130, 12, if swap { wash_a } else { wash_b });
        canvas.rect(170, 132, 130, 12, if swap { wash_b } else { wash_a });
    }
}

/// Sweeping multi-beam festival lasers fanning down from the overhead stage truss emitters.
struct LaserBeams {
    age: u16,
    pattern: u8,
    theme: PartyTheme,
}

impl LaserBeams {
    const fn new(age: u16, pattern: u8, theme: PartyTheme) -> Self {
        Self {
            age,
            pattern,
            theme,
        }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let wave = Wave16::STANDARD.at((self.age as usize) / 2);
        let origins = [88i32, 160i32, 232i32];

        for (idx, &ox) in origins.iter().enumerate() {
            let color = match (idx + usize::from(self.pattern)) % 3 {
                0 => self.theme.laser,
                1 => self.theme.secondary,
                _ => self.theme.accent,
            };
            let core = Color::rgb(0xFF, 0xFF, 0xFF);
            let dir = match idx {
                0 => -26 + wave * 8,
                1 => wave * 12,
                _ => 26 + wave * 8,
            };

            // Draw two crisp fanning laser rays from each overhead truss emitter.
            for &fan in &[-18i32, 18i32] {
                let target_dx = dir + fan;
                for step in 0..108i32 {
                    let x = ox + (target_dx * step) / 80;
                    let y = 20 + step;
                    if step % 2 == 0 {
                        canvas.px(x, y, if step < 18 { core } else { color });
                    } else {
                        canvas.px(x, y, scale_color(color, 170));
                    }
                }
            }
        }
    }
}

/// Twin white/cyan CO2 cryo smoke jets blasting upward on both sides of the DJ booth.
struct CryoJets {
    frame: u32,
    age: u16,
    max_age: u16,
}

impl CryoJets {
    const fn new(frame: u32, age: u16, max_age: u16) -> Self {
        Self {
            frame,
            age,
            max_age,
        }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let grow = (i32::from(self.age) * 5).min(54);
        let fade = if self.age + 8 >= self.max_age {
            (i32::from(self.max_age - self.age) * 32).min(255) as u16
        } else {
            255u16
        };
        let white_mist = scale_color(Color::rgb(0xF0, 0xFC, 0xFF), fade);
        let cyan_mist = scale_color(Color::rgb(0x70, 0xE8, 0xFF), (fade * 3) / 4);

        for &nx in &[102i32, 218i32] {
            let drift_dir = if nx < 160 { -1 } else { 1 };
            for step in 0..grow {
                let y = 122 - step;
                let width = 3 + step / 5;
                let jitter = Wave16::STANDARD.at((self.frame as usize) + (step as usize)) / 2;
                let x = nx + (drift_dir * step) / 4 + jitter - width / 2;
                canvas.rect(x, y, width, 2, cyan_mist);
                if width > 3 {
                    canvas.rect(x + 1, y, width - 2, 1, white_mist);
                }
            }
        }
    }
}

/// Colorful festival confetti burst fluttering down over the dancing crowd.
struct Confetti {
    age: u16,
    seed: u32,
}

impl Confetti {
    const fn new(age: u16, seed: u32) -> Self {
        Self { age, seed }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        for idx in 0..28u32 {
            let h = self
                .seed
                .wrapping_mul(1_664_525)
                .wrapping_add(idx.wrapping_mul(1_013_904_223));
            let start_x = 24 + ((h >> 8) % 272) as i32;
            let fall_speed = 1 + ((h >> 16) % 2) as i32;
            let sway_phase = (self.age as usize) + (idx as usize) * 3;
            let x = start_x + Wave16::STANDARD.at(sway_phase) * 2;
            let y = 18 + ((i32::from(self.age) * fall_speed + ((h >> 20) % 40) as i32) % 146);
            let color = CONFETTI_COLORS[(idx as usize) % CONFETTI_COLORS.len()];
            let w = if (self.age + idx as u16) % 2 == 0 {
                2
            } else {
                1
            };
            canvas.rect(x, y, w, 2, color);
        }
    }
}

impl StageEffect {
    pub(super) fn draw_foreground<F: Framebuffer>(
        self,
        canvas: &mut PixelCanvas<'_, F>,
        frame: u32,
        theme: PartyTheme,
    ) {
        match self {
            Self::LaserShow { age, pattern, .. } => {
                LaserBeams::new(age, pattern, theme).draw(canvas);
            }
            Self::CryoJets { age, max_age } => {
                CryoJets::new(frame, age, max_age).draw(canvas);
            }
            Self::ConfettiBurst { age, seed, .. } => {
                Confetti::new(age, seed).draw(canvas);
            }
            Self::SpotlightSweep { .. } => {
                // Subtle rhythmic truss laser accents during sky spotlight sweep.
                LaserBeams::new((frame & 0xFF) as u16, 2, theme).draw(canvas);
            }
        }
    }
}

/// Two-tier dancing rooftop festival crowd (mid-row silhouettes and foreground glowstick wavers).
pub(super) struct PartyCrowd {
    frame: u32,
    theme: PartyTheme,
}

impl PartyCrowd {
    pub(super) const fn new(frame: u32, theme: PartyTheme) -> Self {
        Self { frame, theme }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let beat = self.frame / 3;
        let rim = scale_color(self.theme.primary, 135);
        let shoulder_rim = scale_color(self.theme.secondary, 110);

        // Mid-row crowd silhouettes bouncing enthusiastically right in front of the stage.
        let mid_col = Color::rgb(0x14, 0x10, 0x24);
        for idx in 0..13i32 {
            let cx = 16 + idx * 24;
            let bounce = if (beat + idx as u32) % 2 == 0 { -2 } else { 0 };
            let head_y = 136 + bounce;
            // Raised silhouette hands.
            if (beat + idx as u32) % 3 != 0 {
                canvas.rect(cx - 7, head_y - 5, 2, 9, mid_col);
                canvas.rect(cx + 5, head_y - 4, 2, 8, mid_col);
            }
            // Head & shoulders.
            canvas.rect(cx - 3, head_y, 6, 6, mid_col);
            canvas.rect(cx - 3, head_y, 6, 1, rim);
            canvas.rect(cx - 6, head_y + 6, 12, 16, mid_col);
        }

        // Foreground party crowd with rim-lit heads, bouncing bodies, waving arms, and glowsticks.
        for member in &FRONT_CROWD {
            member.draw(canvas, self.frame, beat, rim, shoulder_rim);
        }
    }
}
