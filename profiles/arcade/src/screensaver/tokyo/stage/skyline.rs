//! Upper and background layers of the Tokyo Rain & Neon Ramen Stand stage:
//! rainy midnight indigo sky, silhouetted Shinjuku towers, elevated Shinkansen viaduct,
//! narrow flanking neon alley facades with vertical katakana/kanji signs, and overhead power lines.

use badger_compositor::{Color, Framebuffer};

use crate::screensaver::canvas::{scale_color, PixelCanvas, SkyBands, Wave16, VIRTUAL_WIDTH};

use super::super::AlleyEvent;

/// Deep rainy midnight Tokyo sky gradient (`y = 0..72`, 8 bands of 9 px).
const NIGHT_SKY: [Color; 8] = [
    Color::rgb(0x07, 0x09, 0x16), // Upper midnight indigo
    Color::rgb(0x0A, 0x0E, 0x20), // Deep rain cloud navy
    Color::rgb(0x0E, 0x14, 0x2B), // Wet night slate
    Color::rgb(0x13, 0x1A, 0x36), // City mist blue
    Color::rgb(0x19, 0x20, 0x42), // Shinjuku haze indigo
    Color::rgb(0x21, 0x24, 0x4C), // Distant neon violet haze
    Color::rgb(0x28, 0x26, 0x52), // Horizon magenta-indigo mist
    Color::rgb(0x2E, 0x28, 0x56), // Low alley glow
];

/// Silhouetted Shinjuku tower specifications behind the elevated viaduct (`x = 68..252`).
const SHINJUKU_TOWERS: [SkyscraperTower; 9] = [
    SkyscraperTower::new(70, 22, 18, Color::rgb(0x14, 0x18, 0x30)),
    SkyscraperTower::new(86, 14, 22, Color::rgb(0x18, 0x1C, 0x38)),
    SkyscraperTower::new(106, 26, 16, Color::rgb(0x12, 0x16, 0x2C)),
    SkyscraperTower::new(122, 18, 24, Color::rgb(0x1A, 0x1E, 0x3C)),
    SkyscraperTower::new(148, 12, 20, Color::rgb(0x16, 0x1A, 0x34)),
    SkyscraperTower::new(170, 20, 26, Color::rgb(0x1C, 0x20, 0x40)),
    SkyscraperTower::new(198, 15, 22, Color::rgb(0x15, 0x19, 0x32)),
    SkyscraperTower::new(220, 24, 18, Color::rgb(0x19, 0x1D, 0x3A)),
    SkyscraperTower::new(236, 18, 18, Color::rgb(0x14, 0x18, 0x30)),
];

/// Rainy midnight Tokyo sky gradient and dark alley backdrop down to street level.
pub(super) struct NightSky;

impl NightSky {
    pub(super) const fn new() -> Self {
        Self
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        SkyBands::new(0, 9, &NIGHT_SKY).draw(canvas);
        // Dark rainy backdrop behind the alleyway down to street level.
        canvas.rect(
            0,
            72,
            VIRTUAL_WIDTH as i32,
            74,
            Color::rgb(0x12, 0x15, 0x28),
        );
    }
}

/// One distant silhouetted Shinjuku skyscraper with lit windows and optional aviation beacon.
#[derive(Clone, Copy)]
struct SkyscraperTower {
    x: i32,
    top_y: i32,
    width: i32,
    color: Color,
}

impl SkyscraperTower {
    const fn new(x: i32, top_y: i32, width: i32, color: Color) -> Self {
        Self {
            x,
            top_y,
            width,
            color,
        }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, idx: usize, frame: u32) {
        let tx = self.x;
        let ty = self.top_y;
        let tw = self.width;
        canvas.rect(tx, ty, tw, 56 - ty, self.color);

        // Blinking red aviation warning light on taller rooftops.
        if idx % 2 == 1 {
            let blink = ((frame / 12) + idx as u32) % 3 == 0;
            let beacon = if blink {
                Color::rgb(0xFF, 0x32, 0x48)
            } else {
                Color::rgb(0x64, 0x18, 0x24)
            };
            canvas.px(tx + tw / 2, ty - 2, Color::rgb(0x28, 0x30, 0x4A));
            canvas.px(tx + tw / 2, ty - 1, Color::rgb(0x28, 0x30, 0x4A));
            canvas.px(tx + tw / 2, ty - 3, beacon);
        }

        // Lit distant skyscraper windows (warm amber + cool cyan).
        let mut wy = ty + 4;
        let mut row = 0usize;
        while wy < 48 {
            let mut wx = tx + 3;
            let mut col_i = 0usize;
            while wx < tx + tw - 3 {
                let hash = (idx * 17 + row * 11 + col_i * 7) % 9;
                if hash < 3 {
                    let win_col = if hash == 0 {
                        Color::rgb(0xE8, 0xBA, 0x62)
                    } else if hash == 1 {
                        Color::rgb(0x4E, 0xC8, 0xE8)
                    } else {
                        Color::rgb(0xD8, 0x64, 0xB8)
                    };
                    canvas.rect(wx, wy, 2, 2, win_col);
                }
                wx += 4;
                col_i += 1;
            }
            wy += 5;
            row += 1;
        }
    }
}

/// Distant Shinjuku high-rise skyline behind the elevated rail viaduct.
pub(super) struct ShinjukuSkyline {
    frame: u32,
}

impl ShinjukuSkyline {
    pub(super) const fn new(frame: u32) -> Self {
        Self { frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        for (idx, tower) in SHINJUKU_TOWERS.iter().enumerate() {
            tower.draw(canvas, idx, self.frame);
        }
    }
}

/// Concrete elevated rail viaduct and passing illuminated Shinkansen / Tokyo monorail.
pub(super) struct ShinkansenViaduct {
    event: AlleyEvent,
}

impl ShinkansenViaduct {
    pub(super) const fn new(event: AlleyEvent) -> Self {
        Self { event }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let w = VIRTUAL_WIDTH as i32;
        // Concrete rail deck & guardrail across the mid-background (`y = 50..62`).
        canvas.rect(0, 58, w, 5, Color::rgb(0x22, 0x26, 0x3A));
        canvas.rect(0, 57, w, 1, Color::rgb(0x36, 0x3E, 0x58));
        canvas.rect(0, 63, w, 2, Color::rgb(0x14, 0x18, 0x28));

        // Viaduct support pillars.
        let mut px = 78;
        while px < 248 {
            canvas.rect(px, 64, 6, 16, Color::rgb(0x1A, 0x1E, 0x30));
            px += 42;
        }

        // Passing illuminated Shinkansen / Tokyo monorail when active!
        if let AlleyEvent::ElevatedTrain { x, from_left } = self.event {
            ShinkansenTrain::new(x, from_left).draw(canvas);
        }
    }
}

/// Four-car illuminated Shinkansen gliding across the elevated concrete viaduct.
struct ShinkansenTrain {
    x: i32,
    from_left: bool,
}

impl ShinkansenTrain {
    const fn new(x: i32, from_left: bool) -> Self {
        Self { x, from_left }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let train_y = 48;
        let car_count = 4;
        let car_w = 28;
        let gap = 2;
        let total_w = car_count * (car_w + gap);

        // Soft headlight beam cone ahead of the train.
        if self.from_left {
            let nose_x = self.x + total_w;
            canvas.rect(nose_x, train_y + 3, 14, 4, Color::rgb(0x64, 0x7A, 0x8A));
            canvas.rect(nose_x, train_y + 4, 24, 2, Color::rgb(0x46, 0x5A, 0x6E));
        } else {
            canvas.rect(
                self.x - 14,
                train_y + 3,
                14,
                4,
                Color::rgb(0x64, 0x7A, 0x8A),
            );
            canvas.rect(
                self.x - 24,
                train_y + 4,
                24,
                2,
                Color::rgb(0x46, 0x5A, 0x6E),
            );
        }

        for c in 0..car_count {
            let cx = self.x + c * (car_w + gap);
            // Sleek silver-white Shinkansen body with iconic electric blue stripe.
            canvas.rect(cx, train_y, car_w, 9, Color::rgb(0xA8, 0xB8, 0xCC));
            canvas.rect(cx, train_y, car_w, 1, Color::rgb(0xD6, 0xE2, 0xF0));
            canvas.rect(cx, train_y + 7, car_w, 2, Color::rgb(0x1E, 0x7A, 0xD8));

            // Warm glowing passenger windows.
            let mut wx = cx + 3;
            while wx < cx + car_w - 4 {
                canvas.rect(wx, train_y + 2, 4, 4, Color::rgb(0xFF, 0xDF, 0x84));
                wx += 6;
            }

            // Bright nose headlamp / red tail lamp.
            if (self.from_left && c == car_count - 1) || (!self.from_left && c == 0) {
                let head_x = if self.from_left { cx + car_w - 2 } else { cx };
                canvas.rect(head_x, train_y + 4, 2, 2, Color::rgb(0xFF, 0xFA, 0xD4));
            }
            if (self.from_left && c == 0) || (!self.from_left && c == car_count - 1) {
                let tail_x = if self.from_left { cx } else { cx + car_w - 2 };
                canvas.rect(tail_x, train_y + 5, 2, 2, Color::rgb(0xFF, 0x2E, 0x48));
            }
        }
    }
}

/// Narrow Tokyo alleyway facades with vertical neon signage, warm izakaya window, and vending machine.
pub(super) struct NeonAlley {
    frame: u32,
}

impl NeonAlley {
    pub(super) const fn new(frame: u32) -> Self {
        Self { frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        // Left alley building facade (`x = 0..74`, `y = 0..146`).
        canvas.rect(0, 0, 74, 146, Color::rgb(0x13, 0x16, 0x26));
        canvas.rect(68, 0, 6, 146, Color::rgb(0x1D, 0x22, 0x38));
        // Right alley building facade (`x = 246..320`, `y = 0..146`).
        canvas.rect(246, 0, 74, 146, Color::rgb(0x13, 0x16, 0x26));
        canvas.rect(246, 0, 6, 146, Color::rgb(0x1D, 0x22, 0x38));

        // Subtle AC units & pipes on alley walls.
        canvas.rect(52, 86, 14, 10, Color::rgb(0x28, 0x2E, 0x44));
        canvas.rect(54, 88, 6, 6, Color::rgb(0x16, 0x1A, 0x2A));
        canvas.rect(254, 92, 14, 10, Color::rgb(0x28, 0x2E, 0x44));
        canvas.rect(256, 94, 6, 6, Color::rgb(0x16, 0x1A, 0x2A));

        // Subtle occasional neon tube flicker on one sign.
        let flicker_dim = (self.frame % 97) == 0 || (self.frame % 97) == 2;

        // Left vertical neon signs: Hot Magenta, Electric Cyan, Warm Amber.
        VerticalNeonSign::new(
            10,
            14,
            16,
            52,
            Color::rgb(0xFF, 0x2E, 0x9C),
            Color::rgb(0xFF, 0xB8, 0xE6),
        )
        .draw(canvas, false);
        VerticalNeonSign::new(
            32,
            26,
            18,
            56,
            Color::rgb(0x14, 0xE4, 0xFF),
            Color::rgb(0xB8, 0xFA, 0xFF),
        )
        .draw(canvas, flicker_dim);
        VerticalNeonSign::new(
            54,
            18,
            13,
            40,
            Color::rgb(0xFF, 0xA8, 0x24),
            Color::rgb(0xFF, 0xEA, 0xA8),
        )
        .draw(canvas, false);

        IzakayaWindow::new().draw(canvas);

        // Right vertical neon signs: Electric Cyan, Neon Rose, Acid Emerald.
        VerticalNeonSign::new(
            254,
            12,
            14,
            44,
            Color::rgb(0xFF, 0x3C, 0x6E),
            Color::rgb(0xFF, 0xB8, 0xCC),
        )
        .draw(canvas, false);
        VerticalNeonSign::new(
            274,
            22,
            18,
            58,
            Color::rgb(0x28, 0xF0, 0xB4),
            Color::rgb(0xB8, 0xFF, 0xEA),
        )
        .draw(canvas, false);
        VerticalNeonSign::new(
            296,
            14,
            16,
            50,
            Color::rgb(0x9E, 0x54, 0xFF),
            Color::rgb(0xE0, 0xC4, 0xFF),
        )
        .draw(canvas, false);

        VendingMachine::new().draw(canvas);
    }
}

/// Glowing vertical Japanese neon sign with outer halo, border, and stylized stacked glyphs.
struct VerticalNeonSign {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    border_col: Color,
    glyph_col: Color,
}

impl VerticalNeonSign {
    const fn new(x: i32, y: i32, w: i32, h: i32, border_col: Color, glyph_col: Color) -> Self {
        Self {
            x,
            y,
            w,
            h,
            border_col,
            glyph_col,
        }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, dimmed: bool) {
        let scale = if dimmed { 110 } else { 255 };
        let glow = scale_color(self.border_col, scale / 3);
        let border = scale_color(self.border_col, scale);
        let glyph = scale_color(self.glyph_col, scale);

        // Soft outer neon halo.
        canvas.rect(self.x - 1, self.y - 1, self.w + 2, self.h + 2, glow);
        // Sign housing & neon border.
        canvas.rect(self.x, self.y, self.w, self.h, Color::rgb(0x10, 0x12, 0x22));
        canvas.rect(self.x, self.y, self.w, 1, border);
        canvas.rect(self.x, self.y + self.h - 1, self.w, 1, border);
        canvas.rect(self.x, self.y, 1, self.h, border);
        canvas.rect(self.x + self.w - 1, self.y, 1, self.h, border);

        // Stylized Japanese katakana/kanji-inspired pixel glyphs stacked vertically.
        let mut gy = self.y + 4;
        let mut idx = 0i32;
        while gy + 7 < self.y + self.h - 2 {
            let gx = self.x + 3;
            let gw = (self.w - 6).max(4);
            match idx % 4 {
                0 => {
                    // Horizontal top + vertical stem + bottom bar (like ラ / 〒).
                    canvas.rect(gx, gy, gw, 1, glyph);
                    canvas.rect(gx + gw / 2, gy, 2, 6, glyph);
                    canvas.rect(gx + 1, gy + 3, gw - 2, 1, glyph);
                }
                1 => {
                    // Boxy kanji frame (like 口 / 日).
                    canvas.rect(gx + 1, gy, gw - 2, 1, glyph);
                    canvas.rect(gx + 1, gy + 5, gw - 2, 1, glyph);
                    canvas.rect(gx + 1, gy, 1, 6, glyph);
                    canvas.rect(gx + gw - 2, gy, 1, 6, glyph);
                    canvas.rect(gx + 2, gy + 3, gw - 4, 1, glyph);
                }
                2 => {
                    // Katakana-like diagonal sweep (like メ / ノ).
                    canvas.rect(gx + 1, gy + 1, gw - 2, 1, glyph);
                    canvas.rect(gx + gw - 3, gy, 2, 4, glyph);
                    canvas.rect(gx + 2, gy + 4, gw - 4, 2, glyph);
                }
                _ => {
                    // Stacked bars (like 三 / ニ).
                    canvas.rect(gx + 1, gy, gw - 2, 1, glyph);
                    canvas.rect(gx, gy + 3, gw, 1, glyph);
                    canvas.rect(gx + 1, gy + 5, gw - 2, 1, glyph);
                }
            }
            gy += 10;
            idx += 1;
        }
    }
}

/// Glowing warm izakaya window with wooden shoji lattice bars on the lower left alley wall.
struct IzakayaWindow;

impl IzakayaWindow {
    const fn new() -> Self {
        Self
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        canvas.rect(12, 98, 32, 26, Color::rgb(0x36, 0x20, 0x16));
        canvas.rect(14, 100, 28, 22, Color::rgb(0xD8, 0x7A, 0x28));
        // Wooden shoji lattice bars.
        canvas.rect(22, 100, 2, 22, Color::rgb(0x36, 0x20, 0x16));
        canvas.rect(32, 100, 2, 22, Color::rgb(0x36, 0x20, 0x16));
        canvas.rect(14, 110, 28, 2, Color::rgb(0x36, 0x20, 0x16));
    }
}

/// Glowing blue-white Tokyo drink vending machine on the lower right alley wall.
struct VendingMachine;

impl VendingMachine {
    const fn new() -> Self {
        Self
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        // Glowing blue-white Tokyo vending machine on lower right alley (`x = 266..302`, `y = 104..144`).
        canvas.rect(268, 106, 32, 38, Color::rgb(0x22, 0x34, 0x52));
        canvas.rect(270, 108, 28, 18, Color::rgb(0x88, 0xE6, 0xFF));
        // Tiny colorful drink cans inside vending display.
        let can_colors = [
            Color::rgb(0xFF, 0x3E, 0x50),
            Color::rgb(0x36, 0xC8, 0x64),
            Color::rgb(0xFF, 0xC4, 0x28),
            Color::rgb(0x28, 0x90, 0xFF),
        ];
        for row in 0..2 {
            for col in 0..4 {
                let cx = 272 + col * 6;
                let cy = 111 + row * 7;
                canvas.rect(cx, cy, 4, 5, can_colors[(row * 2 + col) as usize % 4]);
            }
        }
        // Pickup slot at bottom of vending machine.
        canvas.rect(272, 132, 24, 8, Color::rgb(0x0E, 0x14, 0x22));
    }
}

/// Gently swaying overhead Tokyo alley power lines spanning between the facades.
pub(super) struct PowerLines {
    frame: u32,
}

impl PowerLines {
    pub(super) const fn new(frame: u32) -> Self {
        Self { frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let sway = Wave16::GENTLE.at((self.frame / 8) as usize) / 2;
        let wire_col = Color::rgb(0x0B, 0x0E, 0x1A);
        for x in 72..248 {
            let dx = x - 160;
            let sag = 10 - (dx * dx) / 850;
            canvas.px(x, 12 + sag + sway, wire_col);
            canvas.px(x, 22 + sag, wire_col);
        }
    }
}
