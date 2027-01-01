//! Warm sandy beach foreground, scuttling coral beach crab, flickering beachside tiki torch,
//! swaying coconut palm grove, and woven Hawaiian beach mat.

use badger_compositor::{Color, Framebuffer};

use super::super::super::canvas::{PixelCanvas, Wave16, VIRTUAL_WIDTH};
use super::super::IslandEvent;

/// Golden sunset sandy beach with wet surf line, sand speckles, and seashells.
pub(super) struct SandyBeach;

impl SandyBeach {
    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let w = VIRTUAL_WIDTH as i32;
        // Wet darker sand near the surf line, warming into golden sunset sand in foreground.
        canvas.rect(0, 130, w, 6, Color::rgb(0xB8, 0x8E, 0x5A));
        canvas.rect(0, 136, w, 12, Color::rgb(0xD8, 0xAA, 0x6A));
        canvas.rect(0, 148, w, 16, Color::rgb(0xE6, 0xB8, 0x74));
        canvas.rect(0, 164, w, 16, Color::rgb(0xD4, 0xA2, 0x60));

        // Subtle warm sand grain speckles and seashells.
        let speckle = Color::rgb(0xC6, 0x92, 0x52);
        let shell = Color::rgb(0xFF, 0xEC, 0xDC);
        let speckles = [
            (22, 146),
            (48, 162),
            (84, 152),
            (102, 170),
            (222, 156),
            (248, 168),
            (278, 148),
            (304, 164),
        ];
        for &(sx, sy) in &speckles {
            canvas.rect(sx, sy, 2, 1, speckle);
        }
        canvas.rect(92, 144, 3, 2, shell);
        canvas.rect(236, 152, 3, 2, shell);
        canvas.px(237, 151, Color::rgb(0xFF, 0x9C, 0xA8));
    }
}

/// Cheerful coral beach crab scuttling back and forth on the right side of the sand.
pub(super) struct BeachCrab {
    frame: u32,
}

impl BeachCrab {
    pub(super) const fn new(frame: u32) -> Self {
        Self { frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let cycle = (self.frame / 4) % 80;
        let offset = if cycle < 40 {
            cycle as i32
        } else {
            (80 - cycle) as i32
        };
        let cx = 242 + offset / 2;
        let cy = 144;
        let crab = Color::rgb(0xE8, 0x42, 0x34);
        let claw = Color::rgb(0xFF, 0x68, 0x48);
        let leg_step = ((self.frame / 3) & 1) as i32;

        canvas.rect(cx - 2, cy, 5, 3, crab);
        canvas.px(cx - 3, cy - 1, claw);
        canvas.px(cx + 3, cy - 1, claw);
        canvas.px(cx - 1, cy - 1, Color::rgb(0x18, 0x14, 0x18));
        canvas.px(cx + 1, cy - 1, Color::rgb(0x18, 0x14, 0x18));
        canvas.px(cx - 3, cy + 2 + leg_step, crab);
        canvas.px(cx + 3, cy + 3 - leg_step, crab);
    }
}

/// Bamboo beachside tiki torch with flickering flame, sand glow, and swirling embers.
pub(super) struct TikiTorch {
    frame: u32,
    event: IslandEvent,
}

impl TikiTorch {
    pub(super) const fn new(frame: u32, event: IslandEvent) -> Self {
        Self { frame, event }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let tx = 66i32;
        let base_y = 154i32;

        // Soft warm firelight glow cast onto the sand below.
        let glow_r = 12 + (((self.frame / 4) & 1) as i32);
        canvas.rect(
            tx - glow_r,
            base_y - 1,
            glow_r * 2 + 2,
            4,
            Color::rgb(0xE8, 0xA8, 0x52),
        );

        // Bamboo pole & woven tiki basket cup.
        canvas.rect(tx, 108, 3, base_y - 108, Color::rgb(0x6C, 0x42, 0x22));
        canvas.rect(tx + 1, 108, 1, base_y - 108, Color::rgb(0x94, 0x60, 0x34));
        canvas.rect(tx - 2, 102, 7, 7, Color::rgb(0x7A, 0x4A, 0x24));
        canvas.rect(tx - 1, 103, 5, 5, Color::rgb(0xA4, 0x6C, 0x38));
        canvas.rect(tx - 2, 104, 7, 1, Color::rgb(0x4E, 0x2C, 0x14));

        // Animated flickering flame.
        let flick = Wave16::STANDARD.at((self.frame / 2) as usize) / 2;
        let tall = 6 + (((self.frame / 3) % 3) as i32);
        canvas.rect(tx - 1, 102 - tall, 5, tall, Color::rgb(0xFF, 0x5E, 0x1E));
        canvas.rect(
            tx + (flick / 2),
            102 - tall - 2,
            3,
            tall,
            Color::rgb(0xFF, 0xB8, 0x2E),
        );
        canvas.rect(tx + 1, 99, 2, 3, Color::rgb(0xFF, 0xFA, 0xC8));

        // Swirling glowing embers during TikiSparks event.
        if let IslandEvent::TikiSparks { age, seed, .. } = self.event {
            for i in 0..6u32 {
                let life = (u32::from(age) + i * 9) % 36;
                let sx =
                    tx + 1 + (((seed.wrapping_add(i * 19) % 15) as i32) - 7) + (life as i32) / 5;
                let sy = 96 - (life as i32);
                let col = if life < 14 {
                    Color::rgb(0xFF, 0xF2, 0x9C)
                } else {
                    Color::rgb(0xFF, 0x86, 0x28)
                };
                canvas.px(sx, sy, col);
            }
        }
    }
}

/// Pair of curving coconut palm trees framing the sunset beach and swaying with the breeze.
pub(super) struct PalmGrove {
    frame: u32,
    event: IslandEvent,
}

impl PalmGrove {
    pub(super) const fn new(frame: u32, event: IslandEvent) -> Self {
        Self { frame, event }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let sway_mult = if matches!(self.event, IslandEvent::OceanBreeze { .. }) {
            2
        } else {
            1
        };
        let sway = (Wave16::STANDARD.at((self.frame / 5) as usize) * sway_mult) / 2;

        // Left curving palm tree framing the beach.
        PalmTree::new(18, 166, 1).draw(canvas, sway);
        // Right curving palm tree framing the sunset.
        PalmTree::new(302, 168, -1).draw(canvas, sway);
    }
}

/// Single curving segmented coconut palm tree with crown coconuts and drooping fronds.
struct PalmTree {
    base_x: i32,
    base_y: i32,
    lean_dir: i32,
}

impl PalmTree {
    const fn new(base_x: i32, base_y: i32, lean_dir: i32) -> Self {
        Self {
            base_x,
            base_y,
            lean_dir,
        }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, sway: i32) {
        let trunk_dark = Color::rgb(0x4E, 0x2E, 0x1A);
        let trunk_light = Color::rgb(0x78, 0x4A, 0x2A);

        // Curving segmented trunk rising 108 px.
        let mut top_x = self.base_x;
        let top_y = self.base_y - 108;
        for step in 0..27i32 {
            let y = self.base_y - step * 4;
            let curve = (step * step * self.lean_dir) / 28 + (sway * step) / 36;
            let x = self.base_x + curve;
            let w = if step < 8 {
                7
            } else if step < 18 {
                6
            } else {
                5
            };
            canvas.rect(x - w / 2, y - 4, w, 4, trunk_dark);
            canvas.rect(x - w / 2 + 1, y - 3, (w - 2).max(1), 2, trunk_light);
            top_x = x;
        }

        // Cluster of coconuts tucked beneath the palm crown.
        let coco = Color::rgb(0x5C, 0x36, 0x1A);
        let coco_hi = Color::rgb(0x8A, 0x56, 0x2C);
        canvas.rect(top_x - 4, top_y + 2, 4, 4, coco);
        canvas.rect(top_x + 1, top_y + 3, 4, 4, coco);
        canvas.px(top_x - 3, top_y + 3, coco_hi);
        canvas.px(top_x + 2, top_y + 4, coco_hi);

        // 5 graceful drooping tropical palm fronds.
        let frond_dark = Color::rgb(0x14, 0x52, 0x28);
        let frond_mid = Color::rgb(0x22, 0x7A, 0x36);
        let frond_sun = Color::rgb(0x56, 0xA8, 0x42);

        let fronds: [(i32, i32, i32); 5] = [
            (-36, -6, 16),
            (-28, -20, 10),
            (0, -24, 8),
            (28, -18, 12),
            (38, -4, 18),
        ];

        for &(dx_end, dy_arch, droop) in &fronds {
            let steps = 14i32;
            for s in 0..=steps {
                let fx = top_x + ((dx_end + sway) * s) / steps;
                let fy = top_y + (dy_arch * s) / steps + (droop * s * s) / (steps * steps);
                let thickness = if s < 5 {
                    4
                } else if s < 10 {
                    3
                } else {
                    2
                };
                canvas.rect(fx - 1, fy, 3, thickness, frond_dark);
                canvas.rect(fx, fy, 2, (thickness - 1).max(1), frond_mid);
                if s < 11 {
                    canvas.px(fx, fy, frond_sun);
                }
            }
        }
    }
}

/// Colorful striped Hawaiian woven beach mat beneath the seated ukulele player.
pub(super) struct BeachMat;

impl BeachMat {
    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let mx = 112i32;
        let my = 152i32;
        let mw = 96i32;
        let mh = 20i32;

        // Soft shadow on the sand.
        canvas.rect(mx + 2, my + 2, mw, mh, Color::rgb(0x9E, 0x72, 0x40));
        // Main woven mat base.
        canvas.rect(mx, my, mw, mh, Color::rgb(0xF6, 0xE6, 0xC4));
        // Tropical turquoise & coral woven stripes.
        canvas.rect(mx, my + 3, mw, 3, Color::rgb(0x1E, 0xA8, 0xB4));
        canvas.rect(mx, my + 8, mw, 2, Color::rgb(0xF2, 0x5A, 0x52));
        canvas.rect(mx, my + 12, mw, 3, Color::rgb(0x1E, 0xA8, 0xB4));
        canvas.rect(mx, my + 17, mw, 2, Color::rgb(0xF2, 0xB8, 0x38));

        // Little woven side fringes.
        for fy in (my + 1..my + mh).step_by(3) {
            canvas.rect(mx - 3, fy, 3, 1, Color::rgb(0xFA, 0xEE, 0xD2));
            canvas.rect(mx + mw, fy, 3, 1, Color::rgb(0xFA, 0xEE, 0xD2));
        }
    }
}
