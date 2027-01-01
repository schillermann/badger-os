//! Street-level and foreground layers of the Tokyo Rain & Neon Ramen Stand stage:
//! wet neon-reflective asphalt with expanding puddle ripples, stray alley cat & Badger mascot
//! cameos sniffing the counter, passing umbrella pedestrians, and slanted two-layer rain streaks.

use badger_compositor::{Color, Framebuffer};

use crate::screensaver::canvas::{scale_color, PixelCanvas, Wave16, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};

use super::super::PuddleRipple;

/// Colorful umbrella canopies for passing late-night pedestrians.
const UMBRELLA_COLORS: [(Color, Color); 4] = [
    (Color::rgb(0xF0, 0x34, 0x58), Color::rgb(0xFF, 0x8A, 0xA0)), // Crimson red
    (Color::rgb(0xF6, 0xC6, 0x2E), Color::rgb(0xFF, 0xEC, 0x8C)), // Warm taxi yellow
    (Color::rgb(0x24, 0xD8, 0xD2), Color::rgb(0x96, 0xFA, 0xF6)), // Electric teal
    (Color::rgb(0xE8, 0x58, 0xD8), Color::rgb(0xFF, 0xAE, 0xF6)), // Shibuya pink
];

/// Dark wet asphalt alley pavement with shimmering neon reflections and raindrop ripples.
pub(super) struct WetStreet<'a> {
    frame: u32,
    ripples: &'a [PuddleRipple],
}

impl<'a> WetStreet<'a> {
    pub(super) const fn new(frame: u32, ripples: &'a [PuddleRipple]) -> Self {
        Self { frame, ripples }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let w = VIRTUAL_WIDTH as i32;
        // Dark wet asphalt base (`y = 144..180`).
        canvas.rect(
            0,
            144,
            w,
            (VIRTUAL_HEIGHT as i32) - 144,
            Color::rgb(0x0D, 0x10, 0x1E),
        );
        canvas.rect(0, 144, w, 2, Color::rgb(0x1C, 0x22, 0x36));

        // Vertical shimmering neon & warm lantern reflections across the wet pavement.
        let shimmer = Wave16::GENTLE.at((self.frame / 3) as usize);
        let reflections: [(i32, i32, Color); 7] = [
            (12, 16, Color::rgb(0x9C, 0x20, 0x62)),  // Left magenta neon
            (34, 16, Color::rgb(0x12, 0x86, 0xA8)),  // Left cyan neon
            (88, 12, Color::rgb(0xB8, 0x30, 0x26)),  // Left red lantern
            (116, 88, Color::rgb(0x9E, 0x66, 0x24)), // Warm golden ramen stall glow
            (220, 12, Color::rgb(0xB8, 0x30, 0x26)), // Right red lantern
            (256, 16, Color::rgb(0xA4, 0x28, 0x4C)), // Right rose neon
            (276, 18, Color::rgb(0x1A, 0x9A, 0x78)), // Right emerald neon
        ];

        for (i, &(rx, rw, col)) in reflections.iter().enumerate() {
            let mut ry = 148;
            let mut band = 0i32;
            while ry < VIRTUAL_HEIGHT as i32 - 2 {
                let jitter = ((shimmer + band + i as i32) % 3) - 1;
                let fade = 190u16.saturating_sub(((ry - 148) as u16) * 4);
                canvas.rect(rx + jitter, ry, rw, 2, scale_color(col, fade));
                ry += 4;
                band += 1;
            }
        }

        // Expanding concentric raindrop puddle ripples.
        for ripple in self.ripples {
            let r = ripple.radius();
            let col = scale_color(Color::rgb(0x9E, 0xD4, 0xF8), ripple.alpha());
            let cx = ripple.x();
            let cy = ripple.y();
            canvas.rect(cx - r, cy, r * 2, 1, col);
            if r >= 2 {
                canvas.rect(cx - r + 1, cy - 1, (r - 1) * 2, 1, col);
                canvas.rect(cx - r + 1, cy + 1, (r - 1) * 2, 1, col);
            }
        }
    }
}

/// Cute Badger mascot or stray ginger alley cat trotting up to sniff the warm ramen stall.
pub(super) struct AlleyCameo {
    age: u16,
    max_age: u16,
    is_badger: bool,
    frame: u32,
}

impl AlleyCameo {
    pub(super) const fn new(age: u16, max_age: u16, is_badger: bool, frame: u32) -> Self {
        Self {
            age,
            max_age,
            is_badger,
            frame,
        }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        // Trot in from right alley (`x = 250 -> 212`), sit & sniff by the ramen stall, then trot away.
        let vx = if self.age < 25 {
            250 - ((self.age as i32) * 38) / 25
        } else if self.age > self.max_age - 25 {
            let out = (self.age - (self.max_age - 25)) as i32;
            212 + (out * 38) / 25
        } else {
            212
        };
        let vy = 136;
        let sniff_bob =
            if self.age >= 25 && self.age <= self.max_age - 25 && (self.frame / 6) % 2 == 0 {
                -1
            } else {
                0
            };

        if self.is_badger {
            // Cute little Badger OS mascot badger with iconic black-and-white facial stripes!
            canvas.rect(vx, vy + 3, 14, 8, Color::rgb(0x52, 0x56, 0x62));
            canvas.rect(vx + 2, vy + 2, 10, 2, Color::rgb(0x7E, 0x84, 0x92));
            // Head facing left toward the warm ramen stall.
            canvas.rect(
                vx - 5,
                vy + 1 + sniff_bob,
                8,
                6,
                Color::rgb(0xF2, 0xF4, 0xF8),
            );
            // Iconic black badger eye stripes.
            canvas.rect(
                vx - 4,
                vy + 2 + sniff_bob,
                6,
                2,
                Color::rgb(0x14, 0x16, 0x1E),
            );
            canvas.px(vx - 3, vy + 3 + sniff_bob, Color::rgb(0xFF, 0xE6, 0x84));
            // Little dark nose & stubby paws.
            canvas.px(vx - 6, vy + 4 + sniff_bob, Color::rgb(0x12, 0x12, 0x18));
            canvas.rect(vx + 1, vy + 10, 3, 2, Color::rgb(0x18, 0x1A, 0x22));
            canvas.rect(vx + 9, vy + 10, 3, 2, Color::rgb(0x18, 0x1A, 0x22));
        } else {
            // Cute ginger & cream Tokyo alley cat sitting & sniffing the ramen steam.
            canvas.rect(vx + 2, vy + 2, 10, 9, Color::rgb(0xE8, 0x8E, 0x3C));
            canvas.rect(vx + 3, vy + 6, 5, 5, Color::rgb(0xF8, 0xEC, 0xD8));
            // Cat head & pointy ears.
            canvas.rect(
                vx - 2,
                vy - 2 + sniff_bob,
                7,
                6,
                Color::rgb(0xE8, 0x8E, 0x3C),
            );
            canvas.px(vx - 2, vy - 3 + sniff_bob, Color::rgb(0xE8, 0x8E, 0x3C));
            canvas.px(vx + 3, vy - 3 + sniff_bob, Color::rgb(0xE8, 0x8E, 0x3C));
            canvas.px(vx - 1, vy + sniff_bob, Color::rgb(0x1A, 0x18, 0x18));
            // Gently curling tail.
            let tail_sway = if (self.frame / 8) % 2 == 0 { 0 } else { 1 };
            canvas.rect(
                vx + 12,
                vy + 4 + tail_sway,
                3,
                2,
                Color::rgb(0xE8, 0x8E, 0x3C),
            );
            canvas.rect(
                vx + 14,
                vy + 1 + tail_sway,
                2,
                4,
                Color::rgb(0xF8, 0xEC, 0xD8),
            );
        }
    }
}

/// Late-night pedestrian walking across the rainy foreground under a colorful glowing umbrella.
pub(super) struct UmbrellaPedestrian {
    x: i32,
    color_idx: u8,
    frame: u32,
}

impl UmbrellaPedestrian {
    pub(super) const fn new(x: i32, color_idx: u8, frame: u32) -> Self {
        Self {
            x,
            color_idx,
            frame,
        }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let (canopy, highlight) =
            UMBRELLA_COLORS[(self.color_idx as usize) % UMBRELLA_COLORS.len()];
        let step_bob = if (self.frame / 5) % 2 == 0 { 0 } else { 1 };
        let py = 122 + step_bob;
        let x = self.x;

        // Pedestrian silhouette walking past in the rainy foreground alley.
        canvas.rect(x - 4, py + 12, 8, 16, Color::rgb(0x1C, 0x22, 0x34));
        let stride = if (self.frame / 5) % 2 == 0 { 2 } else { -2 };
        canvas.rect(x - 3 + stride, py + 28, 3, 10, Color::rgb(0x12, 0x16, 0x24));
        canvas.rect(x + 1 - stride, py + 28, 3, 10, Color::rgb(0x12, 0x16, 0x24));

        // Umbrella shaft.
        canvas.rect(x, py + 2, 1, 14, Color::rgb(0x88, 0x92, 0xA8));

        // Colorful glowing dome umbrella canopy.
        canvas.rect(x - 8, py + 2, 17, 3, canopy);
        canvas.rect(x - 11, py + 5, 23, 4, canopy);
        canvas.rect(x - 5, py, 11, 2, highlight);
        canvas.rect(x - 9, py + 5, 6, 1, highlight);
    }
}

/// Two deterministic depth layers of slanted Tokyo night rain streaks.
pub(super) struct RainStreaks {
    frame: u32,
}

impl RainStreaks {
    pub(super) const fn new(frame: u32) -> Self {
        Self { frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let back_col = Color::rgb(0x46, 0x62, 0x8C);
        let front_col = Color::rgb(0x86, 0xB8, 0xE2);

        for i in 0..42i32 {
            let rx = ((i * 29 + (self.frame as i32) * 3) % (VIRTUAL_WIDTH as i32 + 16)) - 8;
            let ry = ((i * 47 + (self.frame as i32) * 9) % (VIRTUAL_HEIGHT as i32 + 12)) - 6;
            canvas.px(rx, ry, back_col);
            canvas.px(rx - 1, ry + 2, back_col);
            canvas.px(rx - 1, ry + 4, back_col);
        }

        for i in 0..24i32 {
            let rx = ((i * 43 + (self.frame as i32) * 5) % (VIRTUAL_WIDTH as i32 + 20)) - 10;
            let ry = ((i * 61 + (self.frame as i32) * 14) % (VIRTUAL_HEIGHT as i32 + 16)) - 8;
            canvas.px(rx, ry, front_col);
            canvas.px(rx - 1, ry + 2, front_col);
            canvas.px(rx - 2, ry + 5, front_col);
        }
    }
}
