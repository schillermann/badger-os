//! Ocean Drive beachfront promenade (swaying palms, Art Deco neon lamps), fast coastal highway
//! with headlight beam and scrolling dashes, cherry-red 80s convertible with wind-blown hair,
//! and foreground roadside speed posts.

use badger_compositor::{Color, Framebuffer};

use super::super::super::canvas::{PixelCanvas, Wave16, VIRTUAL_WIDTH};

const HAIR_MID: Color = Color::rgb(0xB4, 0x5A, 0x28);
const HAIR_GOLD: Color = Color::rgb(0xF2, 0xA8, 0x48);

/// Single layered strand of wind-blown hair streaming behind the driver's head.
struct HairStrand {
    length: i32,
    y_off: i32,
    phase: i32,
    color: Color,
}

impl HairStrand {
    const fn new(length: i32, y_off: i32, phase: i32, color: Color) -> Self {
        Self {
            length,
            y_off,
            phase,
            color,
        }
    }

    fn draw<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        frame: u32,
        head_x: i32,
        head_y: i32,
    ) {
        for seg in 1..=self.length {
            let wave_idx = ((frame as i32 * 2 + seg + self.phase) & 15) as usize;
            let amp = (Wave16::STANDARD.at(wave_idx) * seg) / 24;
            let lift = if seg < 10 { -1 } else { 0 };
            let hx = head_x - seg;
            let hy = head_y + self.y_off + lift + amp;
            let color = if seg > self.length - 5 {
                HAIR_GOLD
            } else {
                self.color
            };
            canvas.px(hx, hy, color);
            if seg < 14 {
                canvas.px(hx, hy + 1, HAIR_MID);
            }
        }
    }
}

/// Five layered hair strands streaming behind the driver's head in the Miami sea breeze.
const HAIR_STRANDS: [HairStrand; 5] = [
    HairStrand::new(26, -2, 0, HAIR_GOLD),
    HairStrand::new(28, -1, 3, HAIR_MID),
    HairStrand::new(24, 0, 6, Color::rgb(0x74, 0x32, 0x1A)),
    HairStrand::new(21, 1, 9, HAIR_MID),
    HairStrand::new(17, 2, 12, HAIR_GOLD),
];

/// Swaying coastal palm tree lining the Miami Ocean Drive promenade.
struct PalmTree {
    base_x: i32,
    base_y: i32,
    variant: i32,
    frame: u32,
}

impl PalmTree {
    const fn new(base_x: i32, base_y: i32, variant: i32, frame: u32) -> Self {
        Self {
            base_x,
            base_y,
            variant,
            frame,
        }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let trunk_dark = Color::rgb(0x36, 0x1A, 0x36);
        let trunk_lit = Color::rgb(0x64, 0x30, 0x48);
        let sway =
            Wave16::STANDARD.at(((self.frame as i32 / 4 + self.variant * 5) & 15) as usize) / 2;

        let mut top_x = self.base_x;
        let top_y = self.base_y - 34;
        for step in 0..34i32 {
            let curve = (step * step) / 140 + (sway * step) / 34;
            let tx = self.base_x - curve;
            let ty = self.base_y - step;
            let width = if step < 10 { 3 } else { 2 };
            canvas.rect(tx, ty, width, 1, trunk_dark);
            if (step & 3) == 0 {
                canvas.px(tx + width - 1, ty, trunk_lit);
            }
            top_x = tx;
        }

        const FROND_DIRS: [(i32, i32); 6] =
            [(-13, -3), (-11, 4), (-6, -8), (7, -8), (13, -3), (12, 5)];
        for &(dx, dy) in &FROND_DIRS {
            let fdx = dx + sway / 2;
            for s in 1..=6i32 {
                let c = if s <= 2 {
                    Color::rgb(0x16, 0x38, 0x34)
                } else if s <= 4 {
                    Color::rgb(0x20, 0x5A, 0x48)
                } else {
                    Color::rgb(0x46, 0x8E, 0x5C)
                };
                canvas.rect(
                    top_x + (fdx * s) / 6,
                    top_y + (dy * s) / 6 + (s * s) / 9,
                    2,
                    2,
                    c,
                );
            }
        }
        canvas.rect(top_x - 1, top_y + 1, 2, 2, Color::rgb(0x5A, 0x2C, 0x1E));
    }
}

/// Pastel pink/cyan Art Deco boardwalk streetlamp along Ocean Drive.
struct ArtDecoLamp {
    x: i32,
    base_y: i32,
    variant: i32,
}

impl ArtDecoLamp {
    const fn new(x: i32, base_y: i32, variant: i32) -> Self {
        Self { x, base_y, variant }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        canvas.rect(
            self.x,
            self.base_y - 16,
            1,
            16,
            Color::rgb(0x42, 0x32, 0x58),
        );
        let glow = if (self.variant & 1) == 0 {
            Color::rgb(0xFF, 0xA8, 0xE2)
        } else {
            Color::rgb(0x74, 0xF8, 0xFF)
        };
        canvas.rect(self.x - 1, self.base_y - 19, 3, 3, glow);
        canvas.px(self.x, self.base_y - 18, Color::rgb(0xFF, 0xFF, 0xF4));
    }
}

/// Warm dithered headlight cone projected ahead of the convertible onto the asphalt.
struct HeadlightBeam {
    frame: u32,
}

impl HeadlightBeam {
    const fn new(frame: u32) -> Self {
        Self { frame }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let bounce = if ((self.frame / 4) % 4) == 1 { -1 } else { 0 };
        let origin_x = 180i32;
        let lens_glow = Color::rgb(0xC8, 0xBE, 0x90);
        let inner_beam = Color::rgb(0x88, 0x80, 0x70);
        let mid_beam = Color::rgb(0x5E, 0x56, 0x5C);
        let outer_beam = Color::rgb(0x46, 0x3E, 0x50);

        for dx in 0..64i32 {
            let x = origin_x + dx;
            let top_y = 148 + bounce - dx / 24;
            let bot_y = 150 + bounce + (dx * 13) / 64;
            let margin = (bot_y - top_y) / 4;
            let core_top = top_y + margin;
            let core_bot = bot_y - margin;

            for y in top_y..=bot_y {
                let on_edge = y == top_y || y == bot_y;
                if dx >= 12 && on_edge && ((x + y) & 1) != 0 {
                    continue;
                }
                let in_core = y >= core_top && y <= core_bot;
                let color = if dx < 6 {
                    if in_core {
                        lens_glow
                    } else {
                        inner_beam
                    }
                } else if dx < 24 {
                    if in_core {
                        inner_beam
                    } else {
                        mid_beam
                    }
                } else if dx < 44 {
                    if in_core {
                        mid_beam
                    } else if ((x + y) & 1) == 0 {
                        outer_beam
                    } else {
                        continue;
                    }
                } else if (in_core && ((x + y) & 1) == 0) || (!in_core && ((x + y) & 3) == 0) {
                    outer_beam
                } else {
                    continue;
                };
                canvas.px(x, y, color);
            }
        }
    }
}

/// Ocean Drive beachfront sand strip, pastel promenade with scrolling palms/lamps, and highway.
pub(super) struct OceanDrive {
    frame: u32,
}

impl OceanDrive {
    pub(super) const fn new(frame: u32) -> Self {
        Self { frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        // Beach & pastel Art Deco promenade.
        canvas.rect(
            0,
            122,
            VIRTUAL_WIDTH as i32,
            5,
            Color::rgb(0xC8, 0x8C, 0x62),
        );
        canvas.rect(
            0,
            122,
            VIRTUAL_WIDTH as i32,
            1,
            Color::rgb(0xE0, 0xA8, 0x76),
        );
        canvas.rect(
            0,
            127,
            VIRTUAL_WIDTH as i32,
            4,
            Color::rgb(0xE8, 0x98, 0xB8),
        );
        canvas.rect(
            0,
            127,
            VIRTUAL_WIDTH as i32,
            1,
            Color::rgb(0xFF, 0xD4, 0xE4),
        );
        canvas.rect(
            0,
            130,
            VIRTUAL_WIDTH as i32,
            1,
            Color::rgb(0x4C, 0xE4, 0xE8),
        );

        let spacing = 74i32;
        let scroll = ((self.frame * 3) % (spacing as u32)) as i32;
        let mut px = (VIRTUAL_WIDTH as i32) + spacing - scroll;
        let mut idx = 0i32;
        while px > -36 {
            PalmTree::new(px, 128, idx, self.frame).draw(canvas);
            ArtDecoLamp::new(px - spacing / 2, 127, idx).draw(canvas);
            px -= spacing;
            idx += 1;
        }

        // Coastal highway asphalt, lane borders, headlight cone, and rushing center dashes.
        canvas.rect(
            0,
            131,
            VIRTUAL_WIDTH as i32,
            4,
            Color::rgb(0x36, 0x26, 0x44),
        );
        canvas.rect(
            0,
            135,
            VIRTUAL_WIDTH as i32,
            18,
            Color::rgb(0x28, 0x1E, 0x36),
        );
        canvas.rect(
            0,
            153,
            VIRTUAL_WIDTH as i32,
            27,
            Color::rgb(0x1E, 0x16, 0x2A),
        );
        canvas.rect(
            0,
            133,
            VIRTUAL_WIDTH as i32,
            1,
            Color::rgb(0xC8, 0x9C, 0xB8),
        );
        canvas.rect(
            0,
            170,
            VIRTUAL_WIDTH as i32,
            1,
            Color::rgb(0x7E, 0x5C, 0x86),
        );

        HeadlightBeam::new(self.frame).draw(canvas);

        let dash_period = 28i32;
        let dash_offset = ((self.frame * 6) % (dash_period as u32)) as i32;
        let mut lx = -dash_offset;
        while lx < VIRTUAL_WIDTH as i32 {
            canvas.rect(lx, 151, 14, 2, Color::rgb(0xFA, 0xC8, 0x46));
            lx += dash_period;
        }
    }
}

/// Spinning convertible wheel with alternating alloy spoke orientation.
struct Wheel {
    cx: i32,
    cy: i32,
    frame: u32,
}

impl Wheel {
    const fn new(cx: i32, cy: i32, frame: u32) -> Self {
        Self { cx, cy, frame }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let cx = self.cx;
        let cy = self.cy;
        let tire = Color::rgb(0x14, 0x12, 0x1C);
        let rim = Color::rgb(0xD8, 0xE2, 0xF0);
        let spoke = Color::rgb(0x74, 0x82, 0x9C);

        canvas.rect(cx - 6, cy - 5, 13, 6, Color::rgb(0x18, 0x0C, 0x1E));
        for dy in -5..=5i32 {
            for dx in -5..=5i32 {
                let dist2 = dx * dx + dy * dy;
                if dist2 <= 26 {
                    let c = if dist2 <= 9 { rim } else { tire };
                    canvas.px(cx + dx, cy + dy, c);
                }
            }
        }
        if (self.frame & 1) == 0 {
            canvas.rect(cx - 2, cy, 5, 1, spoke);
            canvas.rect(cx, cy - 2, 1, 5, spoke);
        } else {
            canvas.px(cx - 2, cy - 2, spoke);
            canvas.px(cx - 1, cy - 1, spoke);
            canvas.px(cx + 1, cy + 1, spoke);
            canvas.px(cx + 2, cy + 2, spoke);
            canvas.px(cx - 2, cy + 2, spoke);
            canvas.px(cx - 1, cy + 1, spoke);
            canvas.px(cx + 1, cy - 1, spoke);
            canvas.px(cx + 2, cy - 2, spoke);
        }
        canvas.px(cx, cy, Color::rgb(0xFF, 0xFF, 0xFF));
    }
}

/// Cherry-red 80s Miami convertible with driver, aviator shades, fluttering scarf, and wind-blown hair.
pub(super) struct Convertible {
    frame: u32,
}

impl Convertible {
    pub(super) const fn new(frame: u32) -> Self {
        Self { frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let bounce = if ((self.frame / 4) % 4) == 1 { -1 } else { 0 };
        let car_x = 92i32;
        let car_y = 144 + bounce;

        canvas.rect(car_x + 4, 162, 84, 4, Color::rgb(0x10, 0x0A, 0x1A));

        let driver_x = car_x + 38;
        let driver_y = car_y - 9;
        for strand in &HAIR_STRANDS {
            strand.draw(canvas, self.frame, driver_x, driver_y);
        }

        // Headrest, turquoise summer top, arm on steering wheel, and fluttering silk scarf.
        canvas.rect(
            driver_x - 5,
            driver_y + 2,
            4,
            7,
            Color::rgb(0xC8, 0x8E, 0x5C),
        );
        let skin = Color::rgb(0xF6, 0xBE, 0x94);
        canvas.rect(
            driver_x - 1,
            driver_y + 5,
            6,
            5,
            Color::rgb(0x22, 0xE2, 0xD8),
        );
        canvas.rect(driver_x + 4, driver_y + 6, 6, 2, skin);
        canvas.rect(
            driver_x + 10,
            driver_y + 4,
            2,
            5,
            Color::rgb(0x20, 0x18, 0x26),
        );

        let scarf_wave = Wave16::STANDARD.at(((self.frame as i32 * 2) & 15) as usize) / 3;
        let scarf_color = Color::rgb(0xFF, 0xD6, 0x58);
        canvas.rect(driver_x - 3, driver_y + 5, 4, 2, scarf_color);
        canvas.rect(driver_x - 8, driver_y + 5 + scarf_wave, 5, 1, scarf_color);
        canvas.rect(
            driver_x - 12,
            driver_y + 6 - scarf_wave,
            4,
            1,
            Color::rgb(0xFF, 0x98, 0x62),
        );

        // Driver head, aviator sunglasses with sunset reflection, and hair crown.
        canvas.rect(driver_x, driver_y - 1, 5, 6, skin);
        canvas.px(driver_x + 5, driver_y + 1, skin);
        canvas.rect(
            driver_x + 2,
            driver_y + 1,
            4,
            2,
            Color::rgb(0x14, 0x10, 0x20),
        );
        canvas.px(driver_x + 4, driver_y + 1, Color::rgb(0xFF, 0xB8, 0x68));
        canvas.rect(
            driver_x - 1,
            driver_y - 2,
            6,
            2,
            Color::rgb(0xA6, 0x52, 0x24),
        );
        canvas.rect(driver_x, driver_y - 2, 4, 1, Color::rgb(0xE8, 0x98, 0x42));

        // Cherry-red 80s convertible body, windshield, chrome trim, and lamps.
        let body_main = Color::rgb(0xE8, 0x24, 0x48);
        let body_bright = Color::rgb(0xFF, 0x58, 0x68);
        let body_dark = Color::rgb(0x98, 0x12, 0x30);
        let chrome = Color::rgb(0xEA, 0xF0, 0xFA);

        canvas.rect(car_x + 26, car_y, 26, 3, Color::rgb(0xD8, 0xA6, 0x74));
        for step in 0..8i32 {
            let wx = car_x + 52 + step;
            let wy = car_y - 7 + step;
            canvas.rect(wx, wy, 2, 1, chrome);
            canvas.px(wx + 2, wy, Color::rgb(0x88, 0xE8, 0xFF));
        }

        canvas.rect(car_x + 2, car_y + 2, 84, 10, body_main);
        canvas.rect(car_x + 4, car_y + 1, 24, 2, body_main);
        canvas.rect(car_x + 54, car_y + 1, 28, 2, body_main);
        canvas.rect(car_x + 82, car_y + 3, 6, 8, body_main);
        canvas.rect(car_x + 86, car_y + 5, 3, 6, body_dark);
        canvas.rect(car_x + 4, car_y + 2, 78, 1, body_bright);
        canvas.rect(car_x + 6, car_y + 7, 74, 1, chrome);
        canvas.rect(car_x + 4, car_y + 11, 80, 2, body_dark);
        canvas.rect(car_x + 32, car_y + 3, 1, 8, body_dark);
        canvas.rect(car_x + 51, car_y + 3, 1, 8, body_dark);
        canvas.rect(car_x + 54, car_y - 1, 4, 2, body_bright);
        canvas.rect(car_x + 1, car_y, 5, 1, body_bright);
        canvas.rect(car_x + 1, car_y + 3, 3, 3, Color::rgb(0xFF, 0x20, 0x38));
        canvas.px(car_x, car_y + 4, Color::rgb(0xFF, 0x7A, 0x82));
        canvas.rect(car_x + 85, car_y + 4, 3, 3, Color::rgb(0xFF, 0xFA, 0xD2));
        canvas.rect(car_x, car_y + 9, 4, 2, chrome);
        canvas.rect(car_x + 85, car_y + 9, 4, 2, chrome);

        Wheel::new(car_x + 19, car_y + 13, self.frame).draw(canvas);
        Wheel::new(car_x + 69, car_y + 13, self.frame).draw(canvas);
    }
}

/// Fast foreground parallax roadside reflector posts whipping past the bottom edge.
pub(super) struct SpeedPosts {
    frame: u32,
}

impl SpeedPosts {
    pub(super) const fn new(frame: u32) -> Self {
        Self { frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let period = 64i32;
        let offset = ((self.frame * 10) % (period as u32)) as i32;
        let mut fx = (VIRTUAL_WIDTH as i32) + period - offset;
        while fx > -12 {
            canvas.rect(fx, 173, 4, 7, Color::rgb(0x12, 0x0A, 0x1E));
            canvas.rect(fx + 1, 174, 2, 2, Color::rgb(0xFF, 0x58, 0x86));
            fx -= period;
        }
    }
}
