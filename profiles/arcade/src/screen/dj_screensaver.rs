//! Pure `#![no_std]`, zero-heap retro pixel-art renderer for the Badger Arcade Rooftop Festival
//! DJ Party screensaver: starry night skyline, overhead truss & sweeping lasers, giant backstage
//! LED spectrum visualizer, thumping speaker stacks, neon DJ booth with spinning turntables,
//! animated DJ with glowing headphones, and a lively dancing crowd waving glowsticks.

use badger_compositor::{Color, Framebuffer};

use crate::dj_screensaver::{DjPose, DjScene, StageEffect};
use crate::screensaver::{VIRTUAL_HEIGHT, VIRTUAL_WIDTH};

use super::screensaver::{scale_color, PixelCanvas};

/// 16-entry smooth integer wave (`-4..=4`) for laser sweeps, glowstick sway, and crowd bounce.
const WAVE_16: [i32; 16] = [0, 2, 3, 4, 4, 4, 3, 2, 0, -2, -3, -4, -4, -4, -3, -2];

/// Night rooftop festival sky gradient (`y = 0..88`, 8 px per band).
const NIGHT_SKY_BANDS: [Color; 11] = [
    Color::rgb(0x06, 0x05, 0x14), // Deep midnight
    Color::rgb(0x0A, 0x08, 0x1E), // Starry indigo
    Color::rgb(0x10, 0x0C, 0x2A), // Night navy
    Color::rgb(0x18, 0x10, 0x38), // Cyber twilight
    Color::rgb(0x22, 0x14, 0x46), // Club violet
    Color::rgb(0x2E, 0x18, 0x52), // Neon plum
    Color::rgb(0x3A, 0x1C, 0x5C), // Rooftop purple
    Color::rgb(0x46, 0x20, 0x64), // Distant haze
    Color::rgb(0x36, 0x1A, 0x52), // Lower skyline mist
    Color::rgb(0x24, 0x12, 0x3A), // City backdrop
    Color::rgb(0x16, 0x0C, 0x26), // Deck horizon
];

/// Five distinct club lighting themes matching the 5 rotating party songs.
#[derive(Clone, Copy)]
struct PartyTheme {
    primary: Color,
    secondary: Color,
    accent: Color,
    laser: Color,
}

impl PartyTheme {
    const fn new(primary: Color, secondary: Color, accent: Color, laser: Color) -> Self {
        Self {
            primary,
            secondary,
            accent,
            laser,
        }
    }
}

const PARTY_THEMES: [PartyTheme; 5] = [
    // 0. Eurodance Anthem: Electric Cyan & Hot Magenta
    PartyTheme::new(
        Color::rgb(0x00, 0xE8, 0xFF),
        Color::rgb(0xFF, 0x2A, 0xB8),
        Color::rgb(0xFF, 0xE0, 0x42),
        Color::rgb(0x38, 0xFF, 0xEE),
    ),
    // 1. Ibiza House Groove: Sunset Gold & Coral Pink
    PartyTheme::new(
        Color::rgb(0xFF, 0xB4, 0x24),
        Color::rgb(0xFF, 0x3E, 0x7A),
        Color::rgb(0x48, 0xE8, 0xFF),
        Color::rgb(0xFF, 0x86, 0x36),
    ),
    // 2. Electro Bounce: Acid Lime & Cyber Violet
    PartyTheme::new(
        Color::rgb(0x3E, 0xFF, 0x64),
        Color::rgb(0xB4, 0x38, 0xFF),
        Color::rgb(0xFF, 0xF0, 0x48),
        Color::rgb(0x78, 0xFF, 0x2E),
    ),
    // 3. Trance Laser Rave: Hyper Blue & Ice Cyan
    PartyTheme::new(
        Color::rgb(0x30, 0x88, 0xFF),
        Color::rgb(0x00, 0xF6, 0xD8),
        Color::rgb(0xFF, 0x52, 0xE8),
        Color::rgb(0x52, 0xD8, 0xFF),
    ),
    // 4. Funky Nu-Disco Party: Neon Coral & Retro Gold
    PartyTheme::new(
        Color::rgb(0xFF, 0x4E, 0x58),
        Color::rgb(0xFF, 0xD2, 0x2E),
        Color::rgb(0xC2, 0x48, 0xFF),
        Color::rgb(0xFF, 0x68, 0xB4),
    ),
];

/// Twinkling night sky star coordinates `(x, y, phase)`.
const NIGHT_STARS: [(i32, i32, u32); 16] = [
    (12, 8, 0),
    (28, 22, 4),
    (66, 18, 8),
    (96, 6, 2),
    (132, 14, 11),
    (184, 6, 7),
    (216, 16, 13),
    (250, 8, 5),
    (278, 18, 9),
    (298, 10, 1),
    (310, 26, 6),
    (18, 38, 12),
    (288, 36, 3),
    (306, 44, 14),
    (8, 26, 10),
    (274, 28, 15),
];

/// Distant rooftop skyline towers flanking the open-air festival stage.
struct Tower {
    x: i32,
    w: i32,
    h: i32,
    beacon: bool,
    window_color: Color,
}

impl Tower {
    const fn new(x: i32, w: i32, h: i32, beacon: bool, window_color: Color) -> Self {
        Self {
            x,
            w,
            h,
            beacon,
            window_color,
        }
    }
}

const SKYLINE_TOWERS: [Tower; 10] = [
    Tower::new(2, 14, 34, false, Color::rgb(0xFF, 0xCC, 0x66)),
    Tower::new(18, 12, 46, true, Color::rgb(0x48, 0xD8, 0xFF)),
    Tower::new(32, 16, 28, false, Color::rgb(0xFF, 0x66, 0xB8)),
    Tower::new(48, 10, 38, false, Color::rgb(0xFF, 0xDD, 0x78)),
    Tower::new(258, 12, 36, false, Color::rgb(0x52, 0xE0, 0xFF)),
    Tower::new(272, 14, 48, true, Color::rgb(0xFF, 0x6E, 0xC4)),
    Tower::new(288, 12, 30, false, Color::rgb(0xFF, 0xCC, 0x66)),
    Tower::new(302, 16, 42, true, Color::rgb(0x64, 0xF0, 0xC8)),
    Tower::new(62, 12, 24, false, Color::rgb(0xB8, 0x68, 0xFF)),
    Tower::new(244, 12, 26, false, Color::rgb(0xFF, 0xA8, 0x48)),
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

/// Confetti colors fluttering over the rooftop dancefloor.
const CONFETTI_COLORS: [Color; 6] = [
    Color::rgb(0xFF, 0x38, 0x98),
    Color::rgb(0x00, 0xF0, 0xFF),
    Color::rgb(0xFF, 0xDC, 0x34),
    Color::rgb(0x44, 0xFF, 0x78),
    Color::rgb(0xC0, 0x58, 0xFF),
    Color::rgb(0xFF, 0x78, 0x32),
];

/// Stateless per-frame pixel-art renderer for [`DjScene`].
pub(super) struct DjRenderer<'a, 'fb, F: Framebuffer> {
    canvas: &'a mut PixelCanvas<'fb, F>,
    frame: u32,
    theme: PartyTheme,
}

impl<'a, 'fb, F: Framebuffer> DjRenderer<'a, 'fb, F> {
    pub(super) fn new(canvas: &'a mut PixelCanvas<'fb, F>, scene: &DjScene) -> Self {
        let theme = PARTY_THEMES[scene.track_index() % PARTY_THEMES.len()];
        Self {
            canvas,
            frame: scene.frame(),
            theme,
        }
    }

    pub(super) fn draw(&mut self, scene: &DjScene) {
        self.draw_night_sky();
        self.draw_moon_and_stars();
        if let StageEffect::SpotlightSweep { age, color_idx, .. } = scene.stage_effect() {
            self.draw_sky_searchlights(age, color_idx);
        }
        self.draw_city_skyline();
        self.draw_stage_truss();
        self.draw_led_visualizer_wall(scene.track_index());
        self.draw_speaker_stacks();
        self.draw_dj(scene.dj_pose());
        self.draw_dj_booth();
        self.draw_dancefloor();
        self.draw_stage_effect_foreground(scene.stage_effect());
        self.draw_crowd();
    }

    fn draw_night_sky(&mut self) {
        for (idx, &color) in NIGHT_SKY_BANDS.iter().enumerate() {
            self.canvas
                .rect(0, (idx as i32) * 8, VIRTUAL_WIDTH as i32, 8, color);
        }
        // Subtle horizon neon wash tinted by the active party song theme.
        let horizon_glow = scale_color(self.theme.secondary, 52);
        self.canvas
            .rect(0, 86, VIRTUAL_WIDTH as i32, 10, horizon_glow);
    }

    fn draw_moon_and_stars(&mut self) {
        // Twinkling stars.
        for &(x, y, phase) in &NIGHT_STARS {
            let cycle = (self.frame / 4 + phase) % 16;
            let color = match cycle {
                0 => Color::rgb(0xFF, 0xFF, 0xFF),
                1 | 15 => Color::rgb(0x98, 0xA8, 0xD8),
                _ => Color::rgb(0x48, 0x52, 0x7A),
            };
            self.canvas.px(x, y, color);
        }

        // Crisp glowing crescent moon in the upper-left rooftop sky.
        let mx = 36i32;
        let my = 16i32;
        for dy in -5..=5 {
            for dx in -5..=5 {
                if dx * dx + dy * dy <= 25 {
                    let cut_dx = dx - 2;
                    let cut_dy = dy + 1;
                    if cut_dx * cut_dx + cut_dy * cut_dy > 16 {
                        self.canvas
                            .px(mx + dx, my + dy, Color::rgb(0xFF, 0xF2, 0xC4));
                    }
                }
            }
        }
    }

    fn draw_sky_searchlights(&mut self, age: u16, color_idx: u8) {
        let sweep = WAVE_16[((age as usize) / 2) % WAVE_16.len()];
        let beam_color = scale_color(
            PARTY_THEMES[(color_idx as usize) % PARTY_THEMES.len()].primary,
            78,
        );
        // Two sweeping rooftop festival searchlights rising into the night sky.
        for step in 0..76i32 {
            let y = 84 - step;
            let spread = 1 + step / 14;
            let lx = 26 + (step * (4 + sweep)) / 18;
            let rx = 294 - (step * (4 - sweep)) / 18;
            self.canvas.rect(lx - spread / 2, y, spread, 1, beam_color);
            self.canvas.rect(rx - spread / 2, y, spread, 1, beam_color);
        }
    }

    fn draw_city_skyline(&mut self) {
        let silhouette = Color::rgb(0x10, 0x0C, 0x22);
        let roof_rim = scale_color(self.theme.primary, 96);
        let base_y = 96i32;

        for tower in &SKYLINE_TOWERS {
            let top_y = base_y - tower.h;
            self.canvas
                .rect(tower.x, top_y, tower.w, tower.h, silhouette);
            self.canvas.rect(tower.x, top_y, tower.w, 1, roof_rim);

            // Lit skyscraper windows.
            let mut wy = top_y + 4;
            while wy < base_y - 4 {
                let mut wx = tower.x + 2;
                while wx < tower.x + tower.w - 2 {
                    let hash = ((wx * 13 + wy * 7) as u32) % 5;
                    if hash != 0 {
                        let win_col = if hash == 1 {
                            scale_color(tower.window_color, 150)
                        } else {
                            scale_color(tower.window_color, 210)
                        };
                        self.canvas.rect(wx, wy, 2, 2, win_col);
                    }
                    wx += 4;
                }
                wy += 5;
            }

            // Blinking red rooftop aviation beacon.
            if tower.beacon {
                let cx = tower.x + tower.w / 2;
                self.canvas.rect(cx, top_y - 5, 1, 5, silhouette);
                let blink = ((self.frame / 8) + (tower.x as u32)) % 2 == 0;
                let beacon_col = if blink {
                    Color::rgb(0xFF, 0x28, 0x38)
                } else {
                    Color::rgb(0x66, 0x10, 0x18)
                };
                self.canvas.px(cx, top_y - 6, beacon_col);
            }
        }

        // Open-air rooftop club parapet railing with neon strip.
        self.canvas
            .rect(0, 94, VIRTUAL_WIDTH as i32, 6, Color::rgb(0x16, 0x12, 0x28));
        self.canvas.rect(
            0,
            95,
            VIRTUAL_WIDTH as i32,
            1,
            scale_color(self.theme.primary, 130),
        );
    }

    fn draw_stage_truss(&mut self) {
        let steel = Color::rgb(0x34, 0x3A, 0x4E);
        let steel_hi = Color::rgb(0x5A, 0x64, 0x82);

        // Left & right vertical festival truss columns.
        for &tx in &[50i32, 263i32] {
            self.canvas.rect(tx, 8, 2, 114, steel);
            self.canvas.rect(tx + 5, 8, 2, 114, steel);
            let mut y = 12i32;
            while y < 118 {
                self.canvas.rect(tx + 2, y, 3, 1, steel_hi);
                self.canvas.px(tx + 2 + ((y / 4) % 3), y + 2, steel_hi);
                y += 6;
            }
        }

        // Overhead truss bridge.
        self.canvas.rect(50, 8, 220, 2, steel_hi);
        self.canvas.rect(50, 14, 220, 2, steel);
        let mut x = 56i32;
        while x < 264 {
            self.canvas.rect(x, 10, 1, 4, steel);
            self.canvas.px(x + 3, 11, steel_hi);
            self.canvas.px(x + 4, 12, steel_hi);
            x += 8;
        }

        // Six hanging LED Par Can spotlights pulsing on the beat.
        let beat = self.frame / 4;
        let par_positions = [76, 110, 144, 176, 210, 244];
        for (idx, &px) in par_positions.iter().enumerate() {
            let active = (beat + idx as u32) % 2 == 0;
            let base_col = match idx % 3 {
                0 => self.theme.primary,
                1 => self.theme.secondary,
                _ => self.theme.accent,
            };
            let glow = if active {
                base_col
            } else {
                scale_color(base_col, 90)
            };
            self.canvas
                .rect(px - 3, 16, 7, 3, Color::rgb(0x22, 0x24, 0x30));
            self.canvas.rect(px - 2, 19, 5, 2, glow);
            if active {
                // Short soft light cone under active par can.
                let cone = scale_color(base_col, 64);
                self.canvas.rect(px - 3, 21, 7, 2, cone);
                self.canvas
                    .rect(px - 4, 23, 9, 1, scale_color(base_col, 38));
            }
        }
    }

    fn draw_led_visualizer_wall(&mut self, track_index: usize) {
        let wall_x = 80i32;
        let wall_y = 26i32;
        let wall_w = 160i32;
        let wall_h = 62i32;

        // Bezel & dark LED panel background.
        self.canvas.rect(
            wall_x - 2,
            wall_y - 2,
            wall_w + 4,
            wall_h + 4,
            Color::rgb(0x1E, 0x20, 0x32),
        );
        self.canvas
            .rect(wall_x, wall_y, wall_w, wall_h, Color::rgb(0x0A, 0x08, 0x16));
        // Neon top & bottom trim.
        self.canvas
            .rect(wall_x - 2, wall_y - 2, wall_w + 4, 1, self.theme.primary);
        self.canvas.rect(
            wall_x - 2,
            wall_y + wall_h + 1,
            wall_w + 4,
            1,
            self.theme.secondary,
        );

        // Pulsing club diamond / wave motif in the upper center of the LED wall.
        let pulse = ((self.frame / 3) % 4) as i32;
        let cx = wall_x + wall_w / 2;
        let cy = wall_y + 16;
        let radius = 6 + pulse * 2;
        let ring_col = scale_color(self.theme.accent, 140);
        for d in -radius..=radius {
            let span = radius - d.abs();
            self.canvas.px(cx - span, cy + d, ring_col);
            self.canvas.px(cx + span, cy + d, ring_col);
        }

        // 16 animated stereo-symmetric spectrum analyzer EQ bars.
        let beat_kick = if self.frame % 6 < 2 { 8 } else { 0 };
        let bar_count = 16i32;
        let bar_pitch = 9i32;
        let start_x = wall_x + 9;
        let bottom_y = wall_y + wall_h - 4;

        for idx in 0..bar_count {
            let dist_from_center = (idx * 2 - (bar_count - 1)).abs();
            let wave_idx =
                ((self.frame as usize) / 2 + (idx as usize) * 3 + track_index * 5) % WAVE_16.len();
            let wave_val = (WAVE_16[wave_idx] + 4) * 3; // 0..24
            let bass_boost = if dist_from_center >= 10 {
                beat_kick
            } else {
                beat_kick / 2
            };
            let height = (10 + wave_val + bass_boost).clamp(6, 46);
            let bx = start_x + idx * bar_pitch;

            // Segmented LED bar (3 px tall blocks with 1 px gap).
            let mut seg = 0i32;
            while seg < height {
                let sy = bottom_y - seg - 3;
                let color = if seg + 4 >= height {
                    Color::rgb(0xFF, 0xFF, 0xFA) // Bright white peak cap
                } else if seg > 28 {
                    self.theme.accent
                } else if seg > 14 {
                    self.theme.secondary
                } else {
                    self.theme.primary
                };
                self.canvas.rect(bx, sy, 6, 3, color);
                seg += 4;
            }
        }
    }

    fn draw_speaker_stacks(&mut self) {
        let thump = if self.frame % 6 < 2 { 1i32 } else { 0 };
        let cab_dark = Color::rgb(0x16, 0x18, 0x24);
        let cab_mid = Color::rgb(0x28, 0x2C, 0x3E);
        let cone_col = Color::rgb(0x3E, 0x44, 0x5A);
        let dustcap = scale_color(self.theme.primary, 190);

        for &sx in &[58i32, 236i32] {
            // Main speaker stack cabinet (`26 x 44`).
            self.canvas.rect(sx, 80, 26, 44, cab_dark);
            self.canvas.rect(sx + 1, 81, 24, 42, cab_mid);
            self.canvas.rect(sx + 2, 82, 22, 40, cab_dark);
            // Neon vertical accent strip on inner edge.
            let trim_x = if sx < 160 { sx + 24 } else { sx + 1 };
            self.canvas.rect(trim_x, 82, 1, 40, self.theme.secondary);

            // Upper & lower thumping subwoofer cones.
            for &cy in &[92i32, 111i32] {
                let cx = sx + 13;
                let r = 6 + thump;
                for dy in -r..=r {
                    for dx in -r..=r {
                        let d2 = dx * dx + dy * dy;
                        if d2 <= r * r {
                            let col = if d2 <= 4 {
                                dustcap
                            } else if d2 >= (r - 1) * (r - 1) {
                                Color::rgb(0x10, 0x12, 0x1C)
                            } else {
                                cone_col
                            };
                            self.canvas.px(cx + dx, cy + dy, col);
                        }
                    }
                }
            }
        }
    }

    fn draw_dj(&mut self, pose: DjPose) {
        let cx = 160i32;
        let beat_bob = if (self.frame / 3) % 2 == 0 { 0i32 } else { 1 };
        let head_y = 72 + beat_bob;
        let torso_y = head_y + 11;

        let skin = Color::rgb(0xE8, 0xB4, 0x8E);
        let jacket = Color::rgb(0x1A, 0x18, 0x2E);
        let shirt = Color::rgb(0x2E, 0x2A, 0x48);
        let neon_trim = self.theme.primary;
        let headphone_glow = self.theme.secondary;

        // Torso & stylish neon-trimmed DJ jacket.
        self.canvas.rect(cx - 10, torso_y, 20, 16, jacket);
        self.canvas.rect(cx - 4, torso_y, 8, 16, shirt);
        // Neon lapels.
        self.canvas.rect(cx - 5, torso_y, 1, 14, neon_trim);
        self.canvas.rect(cx + 4, torso_y, 1, 14, neon_trim);
        // Shoulders.
        self.canvas.rect(cx - 12, torso_y + 1, 24, 5, jacket);

        // Neck & head.
        self.canvas.rect(cx - 2, torso_y - 2, 4, 3, skin);
        self.canvas.rect(cx - 5, head_y, 10, 9, skin);
        // Cool spiky/styled hair.
        self.canvas
            .rect(cx - 6, head_y - 2, 12, 3, Color::rgb(0x1E, 0x16, 0x2C));
        self.canvas
            .rect(cx - 4, head_y - 4, 8, 2, Color::rgb(0x2A, 0x20, 0x3C));

        // Glowing neon visor sunglasses.
        self.canvas
            .rect(cx - 5, head_y + 3, 10, 2, Color::rgb(0x0E, 0x0C, 0x18));
        self.canvas.rect(cx - 4, head_y + 3, 3, 2, neon_trim);
        self.canvas.rect(cx + 1, head_y + 3, 3, 2, neon_trim);

        // Over-ear glowing DJ headphones (arc + ear cups).
        self.canvas.rect(cx - 6, head_y - 3, 12, 1, headphone_glow);
        self.canvas.rect(cx - 7, head_y - 2, 1, 4, headphone_glow);
        self.canvas.rect(cx + 6, head_y - 2, 1, 4, headphone_glow);
        self.canvas.rect(cx - 8, head_y + 1, 3, 5, headphone_glow);
        self.canvas.rect(cx + 5, head_y + 1, 3, 5, headphone_glow);
        self.canvas
            .rect(cx - 7, head_y + 2, 1, 3, Color::rgb(0xFF, 0xFF, 0xFF));
        self.canvas
            .rect(cx + 6, head_y + 2, 1, 3, Color::rgb(0xFF, 0xFF, 0xFF));

        // Dynamic DJ arms based on performance pose.
        match pose {
            DjPose::Mixing => {
                // Both hands down on mixer & decks.
                self.canvas.rect(cx - 15, torso_y + 4, 4, 10, jacket);
                self.canvas.rect(cx + 11, torso_y + 4, 4, 10, jacket);
                self.canvas.rect(cx - 16, torso_y + 13, 4, 3, skin);
                self.canvas.rect(cx + 12, torso_y + 13, 4, 3, skin);
            }
            DjPose::ScratchLeft => {
                // Left hand scratching left turntable; right arm raised hyping the crowd!
                let scratch_dx = if self.frame % 4 < 2 { -2 } else { 1 };
                self.canvas
                    .rect(cx - 18 + scratch_dx, torso_y + 6, 7, 4, jacket);
                self.canvas
                    .rect(cx - 21 + scratch_dx, torso_y + 10, 4, 4, skin);
                // Right arm up!
                self.canvas.rect(cx + 12, torso_y - 8, 4, 12, jacket);
                self.canvas.rect(cx + 12, torso_y - 11, 4, 3, skin);
            }
            DjPose::ScratchRight => {
                // Left hand holding headphone cup; right hand scratching right turntable!
                let scratch_dx = if self.frame % 4 < 2 { 2 } else { -1 };
                self.canvas.rect(cx - 14, torso_y - 2, 4, 7, jacket);
                self.canvas.rect(cx - 11, torso_y - 5, 3, 4, skin);
                self.canvas
                    .rect(cx + 11 + scratch_dx, torso_y + 6, 7, 4, jacket);
                self.canvas
                    .rect(cx + 17 + scratch_dx, torso_y + 10, 4, 4, skin);
            }
            DjPose::HandsUp => {
                // Both arms raised high in a festival V-shape!
                let pump = if (self.frame / 2) % 2 == 0 { 0i32 } else { -2 };
                self.canvas
                    .rect(cx - 16, torso_y - 10 + pump, 4, 14, jacket);
                self.canvas.rect(cx - 17, torso_y - 13 + pump, 4, 3, skin);
                self.canvas
                    .rect(cx + 12, torso_y - 10 + pump, 4, 14, jacket);
                self.canvas.rect(cx + 13, torso_y - 13 + pump, 4, 3, skin);
            }
        }
    }

    fn draw_dj_booth(&mut self) {
        let bx = 108i32;
        let by = 98i32;
        let bw = 104i32;
        let bh = 30i32;

        // Elevated stage platform under the DJ booth.
        self.canvas
            .rect(92, 124, 136, 8, Color::rgb(0x18, 0x16, 0x28));
        self.canvas.rect(92, 124, 136, 1, self.theme.primary);

        // Turntable deck top surface (`y = 97..102`).
        self.canvas
            .rect(bx - 2, by - 1, bw + 4, 5, Color::rgb(0x28, 0x2C, 0x40));

        // Left & right spinning vinyl turntables / CDJ jog wheels.
        let spin_phase = (self.frame % 8) as i32;
        for &tx in &[118i32, 180i32] {
            self.canvas
                .rect(tx, by - 3, 22, 4, Color::rgb(0x12, 0x14, 0x1E));
            self.canvas.rect(tx + 2, by - 4, 18, 2, self.theme.primary);
            // Spinning platter marker dot.
            let dot_x = tx + 3 + (spin_phase * 2);
            self.canvas
                .rect(dot_x, by - 4, 2, 1, Color::rgb(0xFF, 0xFF, 0xFF));
        }

        // Center DJ mixer with animated dual VU meters.
        self.canvas
            .rect(146, by - 3, 28, 4, Color::rgb(0x16, 0x18, 0x24));
        let vu_len = 3 + ((self.frame * 3) % 7) as i32;
        for i in 0..vu_len {
            let vu_col = if i >= 7 {
                Color::rgb(0xFF, 0x30, 0x40)
            } else if i >= 5 {
                Color::rgb(0xFF, 0xD8, 0x28)
            } else {
                Color::rgb(0x38, 0xFF, 0x76)
            };
            self.canvas.px(150 + i, by - 2, vu_col);
            self.canvas.px(169 - i, by - 2, vu_col);
        }

        // Main neon DJ booth front facade.
        self.canvas
            .rect(bx, by + 4, bw, bh - 4, Color::rgb(0x10, 0x0E, 0x20));
        // Outer neon border.
        self.canvas.rect(bx, by + 4, bw, 2, self.theme.primary);
        self.canvas
            .rect(bx, by + bh - 2, bw, 2, self.theme.secondary);
        self.canvas.rect(bx, by + 4, 2, bh - 4, self.theme.primary);
        self.canvas
            .rect(bx + bw - 2, by + 4, 2, bh - 4, self.theme.primary);

        // Animated scrolling neon beat chevrons on left & right of the booth facade.
        let scroll = ((self.frame / 2) % 6) as i32;
        for side in 0..2 {
            let start_x = if side == 0 { bx + 6 } else { bx + 72 };
            for i in 0..4 {
                let cx = start_x + ((i * 6 + scroll) % 24);
                let col = if (i + (self.frame as i32 / 4)) % 2 == 0 {
                    self.theme.secondary
                } else {
                    self.theme.accent
                };
                self.canvas.rect(cx, by + 10, 3, 12, scale_color(col, 180));
            }
        }

        // Crisp glowing pixel-art "DJ" emblem in the center of the booth!
        let logo_col = if self.frame % 8 < 4 {
            Color::rgb(0xFF, 0xFF, 0xFF)
        } else {
            self.theme.accent
        };
        // Letter 'D' (`x = 151..158, y = 109..121`)
        self.canvas.rect(151, 109, 2, 12, logo_col);
        self.canvas.rect(153, 109, 4, 2, logo_col);
        self.canvas.rect(153, 119, 4, 2, logo_col);
        self.canvas.rect(157, 111, 2, 8, logo_col);
        // Letter 'J' (`x = 162..169, y = 109..121`)
        self.canvas.rect(162, 109, 7, 2, logo_col);
        self.canvas.rect(166, 111, 2, 8, logo_col);
        self.canvas.rect(162, 119, 5, 2, logo_col);
        self.canvas.rect(161, 116, 2, 3, logo_col);
    }

    fn draw_dancefloor(&mut self) {
        // Dark rooftop club floor with beat-reactive stage light reflection.
        self.canvas.rect(
            0,
            130,
            VIRTUAL_WIDTH as i32,
            (VIRTUAL_HEIGHT as i32) - 130,
            Color::rgb(0x0B, 0x09, 0x16),
        );
        let wash_a = scale_color(self.theme.primary, 42);
        let wash_b = scale_color(self.theme.secondary, 36);
        let swap = (self.frame / 6) % 2 == 0;
        self.canvas
            .rect(20, 132, 130, 12, if swap { wash_a } else { wash_b });
        self.canvas
            .rect(170, 132, 130, 12, if swap { wash_b } else { wash_a });
    }

    fn draw_stage_effect_foreground(&mut self, effect: StageEffect) {
        match effect {
            StageEffect::LaserShow { age, pattern, .. } => {
                self.draw_laser_beams(age, pattern);
            }
            StageEffect::CryoJets { age, max_age } => {
                self.draw_cryo_jets(age, max_age);
            }
            StageEffect::ConfettiBurst { age, seed, .. } => {
                self.draw_confetti(age, seed);
            }
            StageEffect::SpotlightSweep { .. } => {
                // Subtle rhythmic truss laser accents during sky spotlight sweep.
                self.draw_laser_beams((self.frame & 0xFF) as u16, 2);
            }
        }
    }

    fn draw_laser_beams(&mut self, age: u16, pattern: u8) {
        let wave = WAVE_16[((age as usize) / 2) % WAVE_16.len()];
        let origins = [88i32, 160i32, 232i32];

        for (idx, &ox) in origins.iter().enumerate() {
            let color = match (idx + usize::from(pattern)) % 3 {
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
                        self.canvas.px(x, y, if step < 18 { core } else { color });
                    } else {
                        self.canvas.px(x, y, scale_color(color, 170));
                    }
                }
            }
        }
    }

    fn draw_cryo_jets(&mut self, age: u16, max_age: u16) {
        let grow = (i32::from(age) * 5).min(54);
        let fade = if age + 8 >= max_age {
            (i32::from(max_age - age) * 32).min(255) as u16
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
                let jitter = WAVE_16[((self.frame as usize) + (step as usize)) % WAVE_16.len()] / 2;
                let x = nx + (drift_dir * step) / 4 + jitter - width / 2;
                self.canvas.rect(x, y, width, 2, cyan_mist);
                if width > 3 {
                    self.canvas.rect(x + 1, y, width - 2, 1, white_mist);
                }
            }
        }
    }

    fn draw_confetti(&mut self, age: u16, seed: u32) {
        for idx in 0..28u32 {
            let h = seed
                .wrapping_mul(1_664_525)
                .wrapping_add(idx.wrapping_mul(1_013_904_223));
            let start_x = 24 + ((h >> 8) % 272) as i32;
            let fall_speed = 1 + ((h >> 16) % 2) as i32;
            let sway_phase = ((age as usize) + (idx as usize) * 3) % WAVE_16.len();
            let x = start_x + WAVE_16[sway_phase] * 2;
            let y = 18 + ((i32::from(age) * fall_speed + ((h >> 20) % 40) as i32) % 146);
            let color = CONFETTI_COLORS[(idx as usize) % CONFETTI_COLORS.len()];
            let w = if (age + idx as u16) % 2 == 0 { 2 } else { 1 };
            self.canvas.rect(x, y, w, 2, color);
        }
    }

    fn draw_crowd(&mut self) {
        let beat = self.frame / 3;
        let rim = scale_color(self.theme.primary, 135);

        // Mid-row crowd silhouettes bouncing enthusiastically right in front of the stage.
        let mid_col = Color::rgb(0x14, 0x10, 0x24);
        for idx in 0..13i32 {
            let cx = 16 + idx * 24;
            let bounce = if (beat + idx as u32) % 2 == 0 { -2 } else { 0 };
            let head_y = 136 + bounce;
            // Raised silhouette hands.
            if (beat + idx as u32) % 3 != 0 {
                self.canvas.rect(cx - 7, head_y - 5, 2, 9, mid_col);
                self.canvas.rect(cx + 5, head_y - 4, 2, 8, mid_col);
            }
            // Head & shoulders.
            self.canvas.rect(cx - 3, head_y, 6, 6, mid_col);
            self.canvas.rect(cx - 3, head_y, 6, 1, rim);
            self.canvas.rect(cx - 6, head_y + 6, 12, 16, mid_col);
        }

        // Foreground party crowd with rim-lit heads, bouncing bodies, waving arms, and glowsticks.
        for member in &FRONT_CROWD {
            let bounce = if (beat + member.phase) % 2 == 0 {
                -3i32
            } else {
                0i32
            };
            let base_y = VIRTUAL_HEIGHT as i32;
            let head_y = base_y - member.height - 8 + bounce;
            let body_y = head_y + 9;
            let sway =
                WAVE_16[((self.frame as usize) / 2 + member.phase as usize) % WAVE_16.len()] / 2;

            // Left & right raised arms.
            let left_hand_x = member.x - 10 + sway;
            let right_hand_x = member.x + 8 + sway;
            let arm_y = head_y - 7;
            self.canvas
                .rect(member.x - 10, arm_y + 4, 3, 14, member.shirt);
            self.canvas
                .rect(member.x + 7, arm_y + 4, 3, 14, member.shirt);

            // Glowing neon glowstick waved in the air!
            if let Some(stick_col) = member.glowstick {
                let gx = if member.phase % 2 == 0 {
                    left_hand_x
                } else {
                    right_hand_x
                };
                self.canvas
                    .rect(gx - 1, arm_y - 3, 4, 8, scale_color(stick_col, 95));
                self.canvas.rect(gx, arm_y - 2, 2, 6, stick_col);
                self.canvas.px(gx, arm_y - 2, Color::rgb(0xFF, 0xFF, 0xFF));
            }

            // Head & hair with neon stage rim-light.
            self.canvas.rect(member.x - 5, head_y, 10, 9, member.hair);
            self.canvas.rect(member.x - 4, head_y, 8, 1, rim);

            // Torso / shoulders.
            self.canvas
                .rect(member.x - 9, body_y, 18, base_y - body_y, member.shirt);
            self.canvas.rect(
                member.x - 8,
                body_y,
                16,
                1,
                scale_color(self.theme.secondary, 110),
            );
        }
    }
}
