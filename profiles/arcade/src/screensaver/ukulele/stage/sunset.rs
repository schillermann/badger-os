//! Tropical golden-hour sunset sky, Hawaiian rainbow arc, setting sun, drifting clouds,
//! distant volcano island silhouette, and gliding seabirds.

use badger_compositor::{Color, Framebuffer};

use super::super::super::canvas::{scale_color, PixelCanvas, Wave16, VIRTUAL_WIDTH};
use super::super::IslandEvent;

/// Warm Hawaiian golden-hour sunset sky gradient (`y = 0..92`, ~8 px per band).
const TROPICAL_SKY: [Color; 12] = [
    Color::rgb(0x18, 0x16, 0x42), // Upper dusk indigo
    Color::rgb(0x28, 0x1E, 0x56), // Twilight plum
    Color::rgb(0x42, 0x26, 0x66), // Soft island violet
    Color::rgb(0x64, 0x30, 0x6C), // Orchid dusk
    Color::rgb(0x8C, 0x3C, 0x68), // Hibiscus rose
    Color::rgb(0xB8, 0x4C, 0x5C), // Sunset coral
    Color::rgb(0xDC, 0x64, 0x4C), // Papaya orange
    Color::rgb(0xF2, 0x82, 0x42), // Mango glow
    Color::rgb(0xFA, 0xA2, 0x46), // Golden hour tangerine
    Color::rgb(0xFF, 0xBE, 0x54), // Warm honey gold
    Color::rgb(0xFF, 0xD6, 0x6E), // Sunlit horizon amber
    Color::rgb(0xFF, 0xE6, 0x94), // Bright golden horizon rim
];

/// Pastel Hawaiian rainbow colors (outer to inner arc).
const RAINBOW_COLORS: [Color; 5] = [
    Color::rgb(0xFF, 0x6E, 0x76), // Hibiscus pink-red
    Color::rgb(0xFF, 0xBE, 0x58), // Mango gold
    Color::rgb(0x96, 0xE8, 0x7A), // Palm lime
    Color::rgb(0x64, 0xD8, 0xF8), // Lagoon cyan
    Color::rgb(0xB4, 0x8A, 0xF8), // Orchid lavender
];

/// Golden tropical sunset backdrop composing sky gradient, rainbow, sun, clouds, volcano, and birds.
pub(super) struct TropicalSunset {
    frame: u32,
    event: IslandEvent,
}

impl TropicalSunset {
    pub(super) const fn new(frame: u32, event: IslandEvent) -> Self {
        Self { frame, event }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        SunsetSky.draw(canvas);
        RainbowArc::new(self.event).draw(canvas);
        SettingSun::new(self.frame).draw(canvas);
        SunsetClouds::new(self.frame).draw(canvas);
        VolcanoIsland.draw(canvas);
        TropicalBirds::new(self.frame, self.event).draw(canvas);
    }
}

/// Twelve-band golden-hour sky gradient spanning `y = 0..92`.
struct SunsetSky;

impl SunsetSky {
    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let w = VIRTUAL_WIDTH as i32;
        for (i, &color) in TROPICAL_SKY.iter().enumerate() {
            let y = (i as i32) * 8;
            let h = if i == TROPICAL_SKY.len() - 1 { 4 } else { 8 };
            canvas.rect(0, y, w, h, color);
        }
    }
}

/// Translucent dithered Hawaiian rainbow arching across the sunset sky.
struct RainbowArc {
    event: IslandEvent,
}

impl RainbowArc {
    const fn new(event: IslandEvent) -> Self {
        Self { event }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        // Gentle Hawaiian rainbow arching across the sky; shimmers brighter during RainbowShimmer.
        let shimmer_boost: u16 = match self.event {
            IslandEvent::RainbowShimmer { age, max_age } => {
                let half = max_age / 2;
                let dist = age.abs_diff(half);
                let fade = half.saturating_sub(dist);
                155 + ((fade * 95) / half.max(1))
            }
            _ => 115,
        };

        let cx = 148i32;
        let cy = 114i32;
        let inner_r = 76i32;
        let outer_r = 91i32;

        // Sample every 2 virtual pixels horizontally for a soft, translucent retro dithered arc.
        let mut y = 16i32;
        while y < 90 {
            let dy = y - cy;
            let dy2 = dy * dy;
            let mut x = 36i32;
            while x < 260 {
                if ((x + y) & 1) == 0 {
                    let dx = x - cx;
                    let d2 = dx * dx + dy2;
                    if d2 >= inner_r * inner_r && d2 <= outer_r * outer_r {
                        // Approximate band index from squared distance without floating point.
                        let span = outer_r * outer_r - inner_r * inner_r;
                        let pos = outer_r * outer_r - d2;
                        let band = ((pos * (RAINBOW_COLORS.len() as i32)) / span.max(1))
                            .clamp(0, (RAINBOW_COLORS.len() - 1) as i32)
                            as usize;
                        let col = scale_color(RAINBOW_COLORS[band], shimmer_boost);
                        canvas.px(x, y, col);
                    }
                }
                x += 1;
            }
            y += 1;
        }

        if let IslandEvent::RainbowShimmer { age, .. } = self.event {
            // Subtle twinkling rainbow sparkles along the crest of the arc.
            let sparkles = [(104, 34), (132, 26), (160, 25), (188, 32), (212, 46)];
            for (idx, &(sx, sy)) in sparkles.iter().enumerate() {
                if ((age as usize / 4 + idx) % 3) == 0 {
                    canvas.px(sx, sy, Color::rgb(0xFF, 0xFC, 0xDC));
                }
            }
        }
    }
}

/// Glowing golden-hour sun disc with dithered outer halo and retro horizon scanlines.
struct SettingSun {
    frame: u32,
}

impl SettingSun {
    const fn new(frame: u32) -> Self {
        Self { frame }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let cx = 232i32;
        let cy = 80i32;
        let r = 18i32;

        // Soft outer golden halo ring (dithered).
        for dy in -(r + 5)..=(r + 5) {
            let py = cy + dy;
            if py >= 92 {
                continue;
            }
            for dx in -(r + 5)..=(r + 5) {
                let d2 = dx * dx + dy * dy;
                if d2 > r * r
                    && d2 <= (r + 5) * (r + 5)
                    && ((dx + dy + (self.frame as i32 / 8)) & 1) == 0
                {
                    canvas.px(cx + dx, py, Color::rgb(0xFF, 0xCC, 0x62));
                }
            }
        }

        // Main sun disc with warm top-to-bottom sunset gradient and subtle retro horizon scanlines.
        for dy in -r..=r {
            let py = cy + dy;
            if py >= 92 {
                continue;
            }
            // Classic retro sunset horizontal cut lines near the bottom of the sun.
            if (dy == 6 || dy == 9) && ((self.frame / 16) % 2 == 0 || dy == 9) {
                continue;
            }
            let row_color = if dy < -6 {
                Color::rgb(0xFF, 0xFA, 0xB8)
            } else if dy < 2 {
                Color::rgb(0xFF, 0xDC, 0x64)
            } else if dy < 8 {
                Color::rgb(0xFF, 0xA8, 0x3E)
            } else {
                Color::rgb(0xF8, 0x6E, 0x36)
            };
            for dx in -r..=r {
                if dx * dx + dy * dy <= r * r {
                    canvas.px(cx + dx, py, row_color);
                }
            }
        }
    }
}

/// Slowly drifting sunset-lit tropical clouds across the upper sky.
struct SunsetClouds {
    frame: u32,
}

impl SunsetClouds {
    const fn new(frame: u32) -> Self {
        Self { frame }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let drift = (self.frame / 6) as i32;
        let clouds = [(44, 26, 26), (168, 20, 32), (264, 34, 24)];
        for &(base_x, y, width) in &clouds {
            let cx = ((base_x + drift) % (VIRTUAL_WIDTH as i32 + 64)) - 32;
            let top_col = Color::rgb(0xFF, 0xB8, 0x86);
            let body_col = Color::rgb(0xD8, 0x6E, 0x74);
            let under_col = Color::rgb(0x8A, 0x3E, 0x64);
            canvas.rect(cx + 4, y - 3, width - 8, 3, top_col);
            canvas.rect(cx, y, width, 4, body_col);
            canvas.rect(cx + 2, y + 4, width - 4, 2, under_col);
        }
    }
}

/// Distant Maui / Diamond Head volcanic ridge silhouette on the left horizon.
struct VolcanoIsland;

impl VolcanoIsland {
    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let dark = Color::rgb(0x36, 0x1E, 0x46);
        let mid = Color::rgb(0x4C, 0x2A, 0x56);
        let sunlit_rim = Color::rgb(0xA6, 0x4E, 0x5C);

        for x in 0..138i32 {
            // Two gentle volcanic peaks sloping down to the lagoon.
            let h = if x < 42 {
                12 + (x * 16) / 42
            } else if x < 64 {
                28 - ((x - 42) * 8) / 22
            } else if x < 88 {
                20 + ((x - 64) * 5) / 24
            } else {
                25 - ((x - 88) * 25) / 50
            };
            if h > 0 {
                let top_y = 92 - h;
                canvas.rect(x, top_y, 1, h, dark);
                if h > 5 {
                    canvas.rect(x, top_y + 1, 1, 2, mid);
                }
                // Warm golden sunset rim highlight on right-facing slopes.
                if (42..64).contains(&x) || x >= 88 {
                    canvas.px(x, top_y, sunlit_rim);
                }
            }
        }
    }
}

/// Small V-flock of tropical seabirds gliding across the sunset sky during `TropicalBirds`.
struct TropicalBirds {
    frame: u32,
    event: IslandEvent,
}

impl TropicalBirds {
    const fn new(frame: u32, event: IslandEvent) -> Self {
        Self { frame, event }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let IslandEvent::TropicalBirds {
            age,
            max_age,
            from_left,
        } = self.event
        else {
            return;
        };

        let progress = (i32::from(age) * (VIRTUAL_WIDTH as i32 + 56)) / i32::from(max_age.max(1));
        let lead_x = if from_left {
            progress - 28
        } else {
            (VIRTUAL_WIDTH as i32 + 28) - progress
        };
        let wing_up = ((self.frame / 4) % 2) == 0;
        let bird_col = Color::rgb(0x28, 0x16, 0x34);

        let offsets = [(0, 0), (-10, 4), (-19, -3), (-28, 6)];
        let dir = if from_left { 1 } else { -1 };
        for (idx, &(ox, oy)) in offsets.iter().enumerate() {
            let bx = lead_x + ox * dir;
            let by = 36 + oy + Wave16::STANDARD.at((self.frame / 5) as usize + idx * 3) / 2;
            let flap = if (idx % 2 == 0) == wing_up { -1 } else { 1 };
            canvas.px(bx, by, bird_col);
            canvas.px(bx - 1, by + flap, bird_col);
            canvas.px(bx + 1, by + flap, bird_col);
            canvas.px(bx - 2, by + flap * 2, bird_col);
            canvas.px(bx + 2, by + flap * 2, bird_col);
        }
    }
}
