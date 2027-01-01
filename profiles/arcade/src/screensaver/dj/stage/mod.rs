//! Pure `#![no_std]`, zero-heap retro pixel-art stage for the Badger Arcade Rooftop Festival
//! DJ Party screensaver: starry night skyline, overhead truss & sweeping lasers, giant backstage
//! LED spectrum visualizer, thumping speaker stacks, neon DJ booth with spinning turntables,
//! animated DJ with glowing headphones, and a lively dancing crowd waving glowsticks.

mod booth;
mod crowd;

use badger_compositor::{Color, Framebuffer};

use booth::{DjBooth, DjPerformer, LedVisualizerWall, SpeakerStacks};
use crowd::{Dancefloor, PartyCrowd};

use super::super::canvas::{scale_color, PixelCanvas, SkyBands, Starfield, Wave16, VIRTUAL_WIDTH};
use super::{DjScene, StageEffect};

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

    const fn by_index(index: usize) -> Self {
        PARTY_THEMES[index % PARTY_THEMES.len()]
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

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, frame: u32, roof_rim: Color) {
        let silhouette = Color::rgb(0x10, 0x0C, 0x22);
        let base_y = 96i32;
        let top_y = base_y - self.h;

        canvas.rect(self.x, top_y, self.w, self.h, silhouette);
        canvas.rect(self.x, top_y, self.w, 1, roof_rim);

        // Lit skyscraper windows.
        let mut wy = top_y + 4;
        while wy < base_y - 4 {
            let mut wx = self.x + 2;
            while wx < self.x + self.w - 2 {
                let hash = ((wx * 13 + wy * 7) as u32) % 5;
                if hash != 0 {
                    let win_col = if hash == 1 {
                        scale_color(self.window_color, 150)
                    } else {
                        scale_color(self.window_color, 210)
                    };
                    canvas.rect(wx, wy, 2, 2, win_col);
                }
                wx += 4;
            }
            wy += 5;
        }

        // Blinking red rooftop aviation beacon.
        if self.beacon {
            let cx = self.x + self.w / 2;
            canvas.rect(cx, top_y - 5, 1, 5, silhouette);
            let blink = ((frame / 8) + (self.x as u32)) % 2 == 0;
            let beacon_col = if blink {
                Color::rgb(0xFF, 0x28, 0x38)
            } else {
                Color::rgb(0x66, 0x10, 0x18)
            };
            canvas.px(cx, top_y - 6, beacon_col);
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

/// Immutable stage view composing the rooftop night sky, skyline, truss, booth, effects, and crowd.
pub(super) struct DjStage<'a> {
    scene: &'a DjScene,
}

impl<'a> DjStage<'a> {
    pub(super) const fn new(scene: &'a DjScene) -> Self {
        Self { scene }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let frame = self.scene.frame;
        let track_index = self.scene.audio.track_index();
        let theme = PartyTheme::by_index(track_index);

        NightSky::new(frame, theme).draw(canvas);
        if let StageEffect::SpotlightSweep { age, color_idx, .. } = self.scene.stage_effect {
            SkySearchlights::new(age, color_idx).draw(canvas);
        }
        CitySkyline::new(frame, theme).draw(canvas);
        LaserTruss::new(frame, theme).draw(canvas);
        LedVisualizerWall::new(frame, track_index, theme).draw(canvas);
        SpeakerStacks::new(frame, theme).draw(canvas);
        DjPerformer::new(frame, self.scene.dj_pose(), theme).draw(canvas);
        DjBooth::new(frame, theme).draw(canvas);
        Dancefloor::new(frame, theme).draw(canvas);
        self.scene
            .stage_effect
            .draw_foreground(canvas, frame, theme);
        PartyCrowd::new(frame, theme).draw(canvas);
    }
}

/// Rooftop festival night sky with horizon neon wash, twinkling starfield, and crescent moon.
struct NightSky {
    frame: u32,
    theme: PartyTheme,
}

impl NightSky {
    const fn new(frame: u32, theme: PartyTheme) -> Self {
        Self { frame, theme }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        SkyBands::new(0, 8, &NIGHT_SKY_BANDS).draw(canvas);
        // Subtle horizon neon wash tinted by the active party song theme.
        let horizon_glow = scale_color(self.theme.secondary, 52);
        canvas.rect(0, 86, VIRTUAL_WIDTH as i32, 10, horizon_glow);

        Starfield::new(
            &NIGHT_STARS,
            Color::rgb(0xFF, 0xFF, 0xFF),
            Color::rgb(0x98, 0xA8, 0xD8),
            Color::rgb(0x48, 0x52, 0x7A),
        )
        .draw(canvas, self.frame);

        // Crisp glowing crescent moon in the upper-left rooftop sky.
        let mx = 36i32;
        let my = 16i32;
        for dy in -5..=5 {
            for dx in -5..=5 {
                if dx * dx + dy * dy <= 25 {
                    let cut_dx = dx - 2;
                    let cut_dy = dy + 1;
                    if cut_dx * cut_dx + cut_dy * cut_dy > 16 {
                        canvas.px(mx + dx, my + dy, Color::rgb(0xFF, 0xF2, 0xC4));
                    }
                }
            }
        }
    }
}

/// Twin sweeping rooftop festival searchlights rising into the night sky.
struct SkySearchlights {
    age: u16,
    color_idx: u8,
}

impl SkySearchlights {
    const fn new(age: u16, color_idx: u8) -> Self {
        Self { age, color_idx }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let sweep = Wave16::STANDARD.at((self.age as usize) / 2);
        let beam_color = scale_color(PartyTheme::by_index(self.color_idx as usize).primary, 78);
        for step in 0..76i32 {
            let y = 84 - step;
            let spread = 1 + step / 14;
            let lx = 26 + (step * (4 + sweep)) / 18;
            let rx = 294 - (step * (4 - sweep)) / 18;
            canvas.rect(lx - spread / 2, y, spread, 1, beam_color);
            canvas.rect(rx - spread / 2, y, spread, 1, beam_color);
        }
    }
}

/// Distant city skyline towers and the open-air rooftop club parapet railing.
struct CitySkyline {
    frame: u32,
    theme: PartyTheme,
}

impl CitySkyline {
    const fn new(frame: u32, theme: PartyTheme) -> Self {
        Self { frame, theme }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let roof_rim = scale_color(self.theme.primary, 96);
        for tower in &SKYLINE_TOWERS {
            tower.draw(canvas, self.frame, roof_rim);
        }

        // Open-air rooftop club parapet railing with neon strip.
        canvas.rect(0, 94, VIRTUAL_WIDTH as i32, 6, Color::rgb(0x16, 0x12, 0x28));
        canvas.rect(
            0,
            95,
            VIRTUAL_WIDTH as i32,
            1,
            scale_color(self.theme.primary, 130),
        );
    }
}

/// Overhead steel festival stage truss with six beat-pulsing LED Par Can spotlights.
struct LaserTruss {
    frame: u32,
    theme: PartyTheme,
}

impl LaserTruss {
    const fn new(frame: u32, theme: PartyTheme) -> Self {
        Self { frame, theme }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let steel = Color::rgb(0x34, 0x3A, 0x4E);
        let steel_hi = Color::rgb(0x5A, 0x64, 0x82);

        // Left & right vertical festival truss columns.
        for &tx in &[50i32, 263i32] {
            canvas.rect(tx, 8, 2, 114, steel);
            canvas.rect(tx + 5, 8, 2, 114, steel);
            let mut y = 12i32;
            while y < 118 {
                canvas.rect(tx + 2, y, 3, 1, steel_hi);
                canvas.px(tx + 2 + ((y / 4) % 3), y + 2, steel_hi);
                y += 6;
            }
        }

        // Overhead truss bridge.
        canvas.rect(50, 8, 220, 2, steel_hi);
        canvas.rect(50, 14, 220, 2, steel);
        let mut x = 56i32;
        while x < 264 {
            canvas.rect(x, 10, 1, 4, steel);
            canvas.px(x + 3, 11, steel_hi);
            canvas.px(x + 4, 12, steel_hi);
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
            canvas.rect(px - 3, 16, 7, 3, Color::rgb(0x22, 0x24, 0x30));
            canvas.rect(px - 2, 19, 5, 2, glow);
            if active {
                // Short soft light cone under active par can.
                let cone = scale_color(base_col, 64);
                canvas.rect(px - 3, 21, 7, 2, cone);
                canvas.rect(px - 4, 23, 9, 1, scale_color(base_col, 38));
            }
        }
    }
}
