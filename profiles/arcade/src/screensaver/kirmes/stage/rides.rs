//! Illuminated fairground skyline rides and Volksfest sparkler bursts for the Kirmes stage:
//! background rollercoaster ridge, 12-ray sparkler fountain, rotating Ferris wheel (*Riesenrad*),
//! striped dome carousel (*Karussell*) with bobbing horses, and freefall thrill tower.

use badger_compositor::{Color, Framebuffer};

use crate::screensaver::canvas::{scale_color, PixelCanvas, VIRTUAL_WIDTH};

use super::super::KirmesEvent;
use super::{Circle64, BULB_PALETTE, GONDOLA_COLORS};

/// Precomputed 12-ray unit circle directions for Volksfest sparkler bursts.
const SPARK_DIRS_12: [(i32, i32); 12] = [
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

/// Background sinusoidal rollercoaster ridge (*Achterbahn*) with chasing bulbs and passing train.
pub(super) struct RollercoasterRidge {
    frame: u32,
    active_event: Option<KirmesEvent>,
}

impl RollercoasterRidge {
    pub(super) const fn new(frame: u32, active_event: Option<KirmesEvent>) -> Self {
        Self {
            frame,
            active_event,
        }
    }

    /// Background rollercoaster track height `y` for a given `x` (`0..320`).
    #[inline]
    fn track_y(x: i32) -> i32 {
        let idx = ((x.clamp(0, 320) * 64) / 140) as usize;
        92 + (Circle64::sin(idx) * 14) / 256
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let track_steel = Color::rgb(0x36, 0x3C, 0x62);
        let pillar_color = Color::rgb(0x26, 0x2A, 0x4A);

        // Support pillars every 16 px.
        let mut px = 8;
        while px < VIRTUAL_WIDTH as i32 {
            let ty = Self::track_y(px);
            canvas.rect(px, ty, 2, 122 - ty, pillar_color);
            px += 16;
        }

        // Sinusoidal rollercoaster rail + chasing neon track bulbs.
        let mut x = 0;
        while x < VIRTUAL_WIDTH as i32 {
            let ty = Self::track_y(x);
            canvas.rect(x, ty, 2, 2, track_steel);
            if (x % 8) == 0 {
                let bulb_idx = ((x as u32 / 8) + self.frame / 4) as usize % BULB_PALETTE.len();
                canvas.px(x, ty - 1, scale_color(BULB_PALETTE[bulb_idx], 190));
            }
            x += 2;
        }

        // Illuminated 4-car rollercoaster train when active!
        if let Some(KirmesEvent::RollercoasterPass {
            x: head_x,
            from_left,
        }) = self.active_event
        {
            let dir = if from_left { -1 } else { 1 };
            for car in 0..4 {
                let cx = head_x + dir * car * 9;
                if cx < -10 || cx > VIRTUAL_WIDTH as i32 + 10 {
                    continue;
                }
                let cy = Self::track_y(cx) - 4;
                let car_color = GONDOLA_COLORS[(car as usize) % GONDOLA_COLORS.len()];
                canvas.rect(cx - 3, cy, 7, 4, car_color);
                canvas.rect(cx - 2, cy - 1, 5, 1, Color::rgb(0xFF, 0xF0, 0xB8));
                // Glowing headlight on the lead car.
                if car == 0 {
                    let hl_x = if from_left { cx + 4 } else { cx - 5 };
                    canvas.rect(hl_x, cy + 1, 2, 2, Color::rgb(0xFF, 0xFA, 0xC4));
                }
            }
        }
    }
}

/// Celebratory 12-ray Volksfest sparkler & firework fountain bursting in the night sky.
pub(super) struct SparklerBurst {
    cx: i32,
    cy: i32,
    age: u16,
    palette: u8,
}

impl SparklerBurst {
    pub(super) const fn new(cx: i32, cy: i32, age: u16, palette: u8) -> Self {
        Self {
            cx,
            cy,
            age,
            palette,
        }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let primary = BULB_PALETTE[(self.palette as usize) % BULB_PALETTE.len()];
        let secondary = BULB_PALETTE[((self.palette as usize) + 1) % BULB_PALETTE.len()];
        let age_i = i32::from(self.age);
        let dist = (age_i * (80 - age_i)) / 42;
        let gravity = (age_i * age_i) / 48;
        let brightness: u16 = if self.age < 22 {
            256
        } else {
            ((40u16.saturating_sub(self.age)) * 256) / 18
        };

        if self.age <= 3 {
            let r = 3 - age_i;
            canvas.rect(
                self.cx - r,
                self.cy - r,
                r * 2 + 1,
                r * 2 + 1,
                Color::rgb(0xFF, 0xFF, 0xE8),
            );
        }

        for (idx, &(dx, dy)) in SPARK_DIRS_12.iter().enumerate() {
            let base = if idx % 2 == 0 { primary } else { secondary };
            let sx = self.cx + (dx * dist) / 256;
            let sy = self.cy + (dy * dist) / 256 + gravity;
            let tx = self.cx + (dx * (dist - 3).max(0)) / 256;
            let ty = self.cy + (dy * (dist - 3).max(0)) / 256 + gravity;
            canvas.px(tx, ty, scale_color(base, brightness / 2));
            canvas.rect(
                sx,
                sy,
                if self.age < 14 { 2 } else { 1 },
                if self.age < 14 { 2 } else { 1 },
                scale_color(base, brightness),
            );
        }
    }
}

/// Giant rotating illuminated Ferris wheel (*Riesenrad*) with 12 upright glowing gondolas.
pub(super) struct FerrisWheel {
    frame: u32,
}

impl FerrisWheel {
    pub(super) const fn new(frame: u32) -> Self {
        Self { frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let cx = 82;
        let cy = 68;
        let radius = 42;
        let inner_r = 25;
        let angle_base = ((self.frame / 2) as usize) & 63;

        // Steel A-frame support legs down to the fairground base (`y = 118`).
        let leg_color = Color::rgb(0x3A, 0x42, 0x62);
        let leg_hi = Color::rgb(0x5C, 0x66, 0x8A);
        for dy in 0..52 {
            let spread = 4 + (dy * 24) / 52;
            canvas.rect(cx - spread, cy + dy, 3, 1, leg_color);
            canvas.rect(cx + spread - 2, cy + dy, 3, 1, leg_color);
            if dy % 2 == 0 {
                canvas.px(cx - spread + 1, cy + dy, leg_hi);
                canvas.px(cx + spread - 1, cy + dy, leg_hi);
            }
        }
        // Horizontal boarding platform bar.
        canvas.rect(cx - 32, 115, 64, 4, Color::rgb(0x48, 0x4E, 0x72));

        // 12 rotating spokes + illuminated inner/outer rings.
        let spoke_color = Color::rgb(0x70, 0x7E, 0xA8);
        for spoke in 0..12 {
            let a = (angle_base + (spoke * 64) / 12) & 63;
            let dx = Circle64::cos(a);
            let dy = Circle64::sin(a);
            // Draw dotted/solid spoke line from hub to rim.
            for r in (4..=radius).step_by(2) {
                let x = cx + (dx * r) / 256;
                let y = cy + (dy * r) / 256;
                let col = if r == inner_r || r == radius - 2 {
                    BULB_PALETTE[(spoke + (self.frame as usize / 6)) % BULB_PALETTE.len()]
                } else {
                    spoke_color
                };
                canvas.px(x, y, col);
            }
        }

        // Chasing neon rim ring (32 points around circumference).
        for step in 0..32 {
            let a = (angle_base + step * 2) & 63;
            let rx = cx + (Circle64::cos(a) * radius) / 256;
            let ry = cy + (Circle64::sin(a) * radius) / 256;
            let ix = cx + (Circle64::cos(a) * inner_r) / 256;
            let iy = cy + (Circle64::sin(a) * inner_r) / 256;
            let rim_col = if ((step + (self.frame as usize / 3)) % 2) == 0 {
                Color::rgb(0xFF, 0xE2, 0x6A)
            } else {
                BULB_PALETTE[(step + (self.frame as usize / 5)) % BULB_PALETTE.len()]
            };
            canvas.rect(rx, ry, 2, 2, rim_col);
            canvas.px(
                ix,
                iy,
                scale_color(
                    BULB_PALETTE[(step + 2 + (self.frame as usize / 4)) % BULB_PALETTE.len()],
                    210,
                ),
            );
        }

        // 12 upright hanging passenger gondolas!
        for spoke in 0..12 {
            let a = (angle_base + (spoke * 64) / 12) & 63;
            let gx = cx + (Circle64::cos(a) * radius) / 256;
            let gy = cy + (Circle64::sin(a) * radius) / 256;
            let shell = GONDOLA_COLORS[spoke % GONDOLA_COLORS.len()];
            // Hanger pin
            canvas.px(gx, gy + 1, Color::rgb(0xD8, 0xDE, 0xEC));
            // Cabin roof & body (always hangs upright!)
            canvas.rect(gx - 3, gy + 2, 7, 2, shell);
            canvas.rect(gx - 2, gy + 4, 5, 2, Color::rgb(0xFF, 0xF2, 0xA8)); // Warm lit window
            canvas.rect(gx - 3, gy + 6, 7, 2, shell);
        }

        // Glowing golden hub star at the Ferris wheel center.
        let hub_pulse = if (self.frame / 6) % 2 == 0 {
            Color::rgb(0xFF, 0xF4, 0x9E)
        } else {
            Color::rgb(0xFF, 0xB8, 0x30)
        };
        canvas.rect(cx - 4, cy - 4, 9, 9, Color::rgb(0xD6, 0x32, 0x5E));
        canvas.rect(cx - 3, cy - 3, 7, 7, hub_pulse);
        canvas.rect(cx - 1, cy - 1, 3, 3, Color::rgb(0xFF, 0xFF, 0xFF));
    }
}

/// Classic red-and-cream striped carousel (*Karussell*) with 4 bobbing painted horses.
pub(super) struct Carousel {
    frame: u32,
}

impl Carousel {
    pub(super) const fn new(frame: u32) -> Self {
        Self { frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let left = 186;
        let width = 70;
        let center_x = left + width / 2;
        let base_y = 122;

        // Back wall warm golden glow inside the carousel stage.
        canvas.rect(left + 6, 98, width - 12, 22, Color::rgb(0x4A, 0x26, 0x3A));
        // Center mirror column.
        canvas.rect(center_x - 5, 96, 10, 24, Color::rgb(0xE8, 0xA8, 0x32));
        canvas.rect(center_x - 3, 96, 6, 24, Color::rgb(0xFF, 0xDC, 0x72));

        // 4 animated painted carousel horses gliding across & bobbing on brass poles!
        let horse_colors = [
            Color::rgb(0xFF, 0xF6, 0xE8),
            Color::rgb(0xF5, 0x8A, 0xB8),
            Color::rgb(0x64, 0xDC, 0xFF),
            Color::rgb(0xFF, 0xD2, 0x5A),
        ];
        for (h, &horse_color) in horse_colors.iter().enumerate() {
            let phase = ((self.frame as usize) * 2 + h * 16) & 63;
            let offset_x = (Circle64::cos(phase) * 25) / 256;
            let hx = center_x + offset_x;
            let bob = (Circle64::sin((phase * 2) & 63) * 3) / 256;
            let hy = 109 + bob;

            // Brass pole from canopy to platform.
            canvas.rect(hx, 96, 1, 24, Color::rgb(0xF5, 0xCA, 0x4C));

            // Painted horse silhouette (only brightly lit when on the front half).
            let on_front = Circle64::sin(phase) >= -40;
            let col = if on_front {
                horse_color
            } else {
                scale_color(horse_color, 130)
            };
            canvas.rect(hx - 4, hy, 8, 4, col); // Body
            canvas.rect(hx + 2, hy - 3, 3, 4, col); // Neck/head
            canvas.rect(hx - 2, hy + 1, 4, 2, Color::rgb(0xD8, 0x2A, 0x4C)); // Saddle
            canvas.px(hx - 3, hy + 4, col); // Back leg
            canvas.px(hx + 2, hy + 4, col); // Front leg
        }

        // Striped conical dome canopy (`y = 76..94`).
        let red = Color::rgb(0xE8, 0x2A, 0x4A);
        let cream = Color::rgb(0xFF, 0xF2, 0xD8);
        for row in 0..18 {
            let half_w = 4 + (row * (width / 2 - 2)) / 17;
            let y = 76 + row;
            for x in (center_x - half_w)..(center_x + half_w) {
                let stripe = ((x - center_x + half_w) / 6) % 2;
                canvas.px(x, y, if stripe == 0 { red } else { cream });
            }
        }
        // Golden pinnacle finial & tiny waving pennant at the top.
        canvas.rect(center_x - 1, 70, 2, 6, Color::rgb(0xFF, 0xD4, 0x38));
        let flag_wave = if (self.frame / 6) % 2 == 0 { 0 } else { 1 };
        canvas.rect(
            center_x + 1,
            70 + flag_wave,
            5,
            2,
            Color::rgb(0xFF, 0x3B, 0x62),
        );

        // Illuminated frieze marquee with chasing bulbs (`y = 93..98`).
        canvas.rect(left + 1, 93, width - 2, 5, Color::rgb(0x32, 0x1A, 0x44));
        for bx in (left + 3..left + width - 3).step_by(5) {
            let lit = (((bx as u32) / 5 + self.frame / 3) % 2) == 0;
            canvas.rect(
                bx,
                94,
                2,
                2,
                if lit {
                    Color::rgb(0xFF, 0xEA, 0x64)
                } else {
                    Color::rgb(0xFF, 0x52, 0x8A)
                },
            );
        }

        // Raised circular base platform.
        canvas.rect(
            left + 2,
            base_y - 2,
            width - 4,
            4,
            Color::rgb(0xC8, 0x2C, 0x4C),
        );
        canvas.rect(
            left + 4,
            base_y - 1,
            width - 8,
            2,
            Color::rgb(0xFF, 0xD4, 0x58),
        );
    }
}

/// Vertical steel lattice freefall thrill tower with chasing light ladder and rising/dropping ring.
pub(super) struct FreefallTower {
    frame: u32,
    height_offset: i32,
}

impl FreefallTower {
    pub(super) const fn new(frame: u32, height_offset: i32) -> Self {
        Self {
            frame,
            height_offset,
        }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let tx = 290;
        let top_y = 24;
        let base_y = 122;

        // Vertical steel lattice mast.
        canvas.rect(
            tx - 4,
            top_y,
            9,
            base_y - top_y,
            Color::rgb(0x2A, 0x30, 0x4E),
        );
        canvas.rect(
            tx - 2,
            top_y,
            5,
            base_y - top_y,
            Color::rgb(0x18, 0x1C, 0x34),
        );

        // Chasing vertical neon light ladder along the tower!
        for y in (top_y + 4..base_y - 4).step_by(5) {
            let idx = ((y as u32 / 5) + self.frame / 2) as usize % BULB_PALETTE.len();
            let col = BULB_PALETTE[idx];
            canvas.px(tx - 3, y, col);
            canvas.px(tx + 3, y, col);
        }

        // Glowing neon crown at tower top.
        let crown_col = if (self.frame / 4) % 2 == 0 {
            Color::rgb(0x28, 0xF0, 0xFF)
        } else {
            Color::rgb(0xFF, 0xD8, 0x38)
        };
        canvas.rect(tx - 6, top_y - 3, 13, 4, Color::rgb(0xE8, 0x2E, 0x62));
        canvas.rect(tx - 4, top_y - 5, 9, 3, crown_col);
        canvas.rect(tx - 1, top_y - 8, 3, 3, Color::rgb(0xFF, 0xFF, 0xFF));

        // Rising/dropping illuminated passenger ring carriage!
        let car_y = (base_y - 10) - self.height_offset;
        let at_summit = self.height_offset >= 72;
        let ring_col = if at_summit && (self.frame / 2) % 2 == 0 {
            Color::rgb(0xFF, 0x3B, 0x4E)
        } else {
            Color::rgb(0xFF, 0xE0, 0x4A)
        };
        canvas.rect(tx - 9, car_y, 19, 5, Color::rgb(0xE8, 0x38, 0x5A));
        canvas.rect(tx - 8, car_y + 1, 17, 2, ring_col);
        // Tiny silhouettes of thrilled riders.
        for rx in [tx - 6, tx - 2, tx + 2, tx + 6] {
            canvas.rect(rx, car_y - 2, 2, 2, Color::rgb(0x16, 0x16, 0x24));
        }
    }
}
