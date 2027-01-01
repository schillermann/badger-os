//! Iconic Midtown & Downtown Manhattan skyline with Empire State Building, Chrysler Building,
//! illuminated skyscrapers, and traveling street-level emergency vehicle light reflections.

use badger_compositor::{Color, Framebuffer};

use super::super::super::canvas::{scale_color, PixelCanvas, VIRTUAL_WIDTH};
use super::super::audio::EmergencyVehicle;
use super::super::{EmergencyPass, SkyscraperGorilla};

/// Manhattan skyline skyscraper silhouette definition.
struct Skyscraper {
    x: i32,
    w: i32,
    top_y: i32,
    body_color: Color,
    window_color: Color,
    beacon: bool,
    spire_h: i32,
}

impl Skyscraper {
    const fn new(
        x: i32,
        w: i32,
        top_y: i32,
        body_color: Color,
        window_color: Color,
        beacon: bool,
        spire_h: i32,
    ) -> Self {
        Self {
            x,
            w,
            top_y,
            body_color,
            window_color,
            beacon,
            spire_h,
        }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, frame: u32, idx: usize) {
        let h = 104 - self.top_y;
        canvas.rect(self.x, self.top_y, self.w, h, self.body_color);
        canvas.rect(
            self.x,
            self.top_y,
            self.w,
            1,
            scale_color(self.body_color, 340),
        );
        if self.spire_h > 0 {
            let sx = self.x + self.w / 2;
            canvas.rect(
                sx,
                self.top_y - self.spire_h,
                1,
                self.spire_h,
                Color::rgb(0x4E, 0x54, 0x74),
            );
            if self.beacon && ((frame / 8 + idx as u32) % 3 == 0) {
                canvas.px(
                    sx,
                    self.top_y - self.spire_h - 1,
                    Color::rgb(0xFF, 0x2E, 0x38),
                );
            }
        }
        let mut wy = self.top_y + 4;
        while wy < 96 {
            let mut wx = self.x + 2;
            while wx < self.x + self.w - 2 {
                let hash = ((wx * 13 + wy * 7 + (idx as i32) * 19) as u32) % 11;
                if hash < 5 {
                    let twinkle = if (frame / 20 + hash) % 9 == 0 {
                        256
                    } else {
                        210
                    };
                    canvas.rect(wx, wy, 2, 2, scale_color(self.window_color, twinkle));
                }
                wx += 4;
            }
            wy += 4;
        }
    }
}

/// Flanking Midtown & Downtown Manhattan towers around the Empire State & Chrysler landmarks.
const MANHATTAN_TOWERS: [Skyscraper; 16] = [
    // Left skyline
    Skyscraper::new(
        0,
        18,
        46,
        Color::rgb(0x10, 0x13, 0x26),
        Color::rgb(0xFF, 0xD2, 0x74),
        false,
        0,
    ),
    Skyscraper::new(
        16,
        16,
        36,
        Color::rgb(0x14, 0x18, 0x2E),
        Color::rgb(0xFF, 0xE6, 0xA8),
        true,
        8,
    ),
    Skyscraper::new(
        30,
        20,
        52,
        Color::rgb(0x0E, 0x12, 0x24),
        Color::rgb(0x88, 0xD4, 0xFF),
        false,
        0,
    ),
    Skyscraper::new(
        48,
        16,
        42,
        Color::rgb(0x16, 0x1A, 0x32),
        Color::rgb(0xFF, 0xC8, 0x64),
        false,
        4,
    ),
    Skyscraper::new(
        62,
        22,
        56,
        Color::rgb(0x12, 0x16, 0x2A),
        Color::rgb(0xFF, 0xDC, 0x8C),
        false,
        0,
    ),
    Skyscraper::new(
        82,
        18,
        40,
        Color::rgb(0x18, 0x1C, 0x34),
        Color::rgb(0xFF, 0xE0, 0x9A),
        true,
        6,
    ),
    Skyscraper::new(
        98,
        16,
        54,
        Color::rgb(0x11, 0x15, 0x28),
        Color::rgb(0x9A, 0xDC, 0xFF),
        false,
        0,
    ),
    Skyscraper::new(
        112,
        22,
        46,
        Color::rgb(0x15, 0x19, 0x30),
        Color::rgb(0xFF, 0xCE, 0x70),
        false,
        0,
    ),
    // Right skyline
    Skyscraper::new(
        178,
        20,
        48,
        Color::rgb(0x14, 0x18, 0x2E),
        Color::rgb(0xFF, 0xD8, 0x80),
        false,
        0,
    ),
    Skyscraper::new(
        196,
        18,
        38,
        Color::rgb(0x18, 0x1C, 0x34),
        Color::rgb(0xFF, 0xE4, 0xA4),
        true,
        7,
    ),
    Skyscraper::new(
        212,
        14,
        58,
        Color::rgb(0x10, 0x14, 0x26),
        Color::rgb(0x88, 0xD0, 0xFF),
        false,
        0,
    ),
    Skyscraper::new(
        244,
        18,
        46,
        Color::rgb(0x15, 0x19, 0x30),
        Color::rgb(0xFF, 0xCC, 0x6E),
        false,
        0,
    ),
    Skyscraper::new(
        260,
        20,
        36,
        Color::rgb(0x12, 0x16, 0x2C),
        Color::rgb(0xFF, 0xE0, 0x9C),
        true,
        9,
    ),
    Skyscraper::new(
        278,
        16,
        52,
        Color::rgb(0x16, 0x1A, 0x32),
        Color::rgb(0x96, 0xDA, 0xFF),
        false,
        0,
    ),
    Skyscraper::new(
        292,
        16,
        42,
        Color::rgb(0x11, 0x15, 0x28),
        Color::rgb(0xFF, 0xD4, 0x78),
        false,
        5,
    ),
    Skyscraper::new(
        306,
        16,
        50,
        Color::rgb(0x14, 0x18, 0x2E),
        Color::rgb(0xFF, 0xC4, 0x62),
        false,
        0,
    ),
];

/// Midtown & Downtown Manhattan skyline silhouette with landmarks, gorilla cameo, and avenue glow.
pub(super) struct ManhattanSkyline {
    frame: u32,
    gorilla: Option<SkyscraperGorilla>,
    emergency: Option<EmergencyPass>,
}

impl ManhattanSkyline {
    pub(super) const fn new(
        frame: u32,
        gorilla: Option<SkyscraperGorilla>,
        emergency: Option<EmergencyPass>,
    ) -> Self {
        Self {
            frame,
            gorilla,
            emergency,
        }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        for (idx, tower) in MANHATTAN_TOWERS.iter().enumerate() {
            // Draw peeking gorilla head BEHIND Tower 8 (x=178..198, top_y=48) so the
            // skyscraper cleanly occludes everything below its nose.
            if idx == 8 {
                if let Some(climb) = self.gorilla {
                    climb.draw_behind(canvas, self.frame);
                }
            }
            tower.draw(canvas, self.frame, idx);
            // Draw climbing silhouette on Tower 8's outer wall or knuckles gripping its roof ledge.
            if idx == 8 {
                if let Some(climb) = self.gorilla {
                    climb.draw_front(canvas, self.frame);
                }
            }
        }

        // Iconic Empire State Building (center-left focal landmark).
        EmpireStateBuilding::new(146, self.frame).draw(canvas);

        // Iconic Chrysler Building (right Art-Deco crown landmark).
        ChryslerBuilding::new(226).draw(canvas);

        // Warm golden city canyon glow rising from Manhattan streets far below.
        canvas.rect(0, 92, VIRTUAL_WIDTH as i32, 6, Color::rgb(0x46, 0x30, 0x2C));
        canvas.rect(0, 96, VIRTUAL_WIDTH as i32, 8, Color::rgb(0x28, 0x1E, 0x2A));

        // Street-level emergency vehicle light reflections pulsing far down on the avenue!
        if let Some(pass) = self.emergency {
            pass.draw_street_glow(canvas, self.frame);
        }
    }
}

/// Iconic Empire State Building silhouette with illuminated setbacks, mast, and aviation beacon.
struct EmpireStateBuilding {
    cx: i32,
    frame: u32,
}

impl EmpireStateBuilding {
    const fn new(cx: i32, frame: u32) -> Self {
        Self { cx, frame }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let cx = self.cx;
        let stone = Color::rgb(0x1C, 0x20, 0x38);
        let lit_edge = Color::rgb(0x30, 0x36, 0x54);
        let gold_crown = Color::rgb(0xFF, 0xC8, 0x58);

        // Lower broad base.
        canvas.rect(cx - 14, 58, 28, 46, stone);
        // Mid Art-Deco setback.
        canvas.rect(cx - 10, 40, 20, 18, stone);
        canvas.rect(cx - 10, 40, 1, 18, lit_edge);
        // Upper tower & glowing observation deck.
        canvas.rect(cx - 6, 28, 12, 12, stone);
        canvas.rect(cx - 5, 30, 10, 2, gold_crown);
        // Crown & Art-Deco mast.
        canvas.rect(cx - 3, 23, 6, 5, lit_edge);
        canvas.rect(cx - 1, 18, 2, 5, gold_crown);
        canvas.rect(cx, 11, 1, 8, Color::rgb(0xD8, 0xE2, 0xF8));
        // Blinking red aviation warning beacon at the very tip.
        if (self.frame / 7) % 2 == 0 {
            canvas.rect(cx - 1, 10, 3, 2, Color::rgb(0xFF, 0x24, 0x32));
            canvas.px(cx, 10, Color::rgb(0xFF, 0xD8, 0xD8));
        }

        // Illuminated vertical Art-Deco window strips.
        let mut wy = 44;
        while wy < 94 {
            for dx in [-8i32, -4, 0, 4, 8] {
                if wy < 58 && dx.abs() > 4 {
                    continue;
                }
                if ((wy + dx) % 3) != 0 {
                    canvas.rect(cx + dx, wy, 2, 2, Color::rgb(0xFF, 0xDC, 0x86));
                }
            }
            wy += 4;
        }
    }
}

/// Iconic Chrysler Building silhouette with terraced Art-Deco sunburst crown arches.
struct ChryslerBuilding {
    cx: i32,
}

impl ChryslerBuilding {
    const fn new(cx: i32) -> Self {
        Self { cx }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let cx = self.cx;
        let steel = Color::rgb(0x1E, 0x24, 0x3E);
        let silver = Color::rgb(0xC8, 0xD4, 0xEC);
        let warm_arch = Color::rgb(0xFF, 0xE2, 0x9C);

        // Main shaft.
        canvas.rect(cx - 8, 46, 16, 58, steel);
        // Iconic terraced Art-Deco sunburst crown arches.
        canvas.rect(cx - 7, 42, 14, 4, steel);
        canvas.rect(cx - 6, 43, 12, 1, warm_arch);
        canvas.rect(cx - 5, 38, 10, 4, steel);
        canvas.rect(cx - 4, 39, 8, 1, silver);
        canvas.rect(cx - 3, 34, 6, 4, steel);
        canvas.rect(cx - 2, 35, 4, 1, warm_arch);
        canvas.rect(cx - 1, 29, 2, 5, silver);
        canvas.rect(cx, 22, 1, 7, silver);

        // Crisp Chrysler windows.
        let mut wy = 50;
        while wy < 94 {
            canvas.rect(cx - 5, wy, 2, 2, warm_arch);
            canvas.rect(cx - 1, wy, 2, 2, silver);
            canvas.rect(cx + 3, wy, 2, 2, warm_arch);
            wy += 5;
        }
    }
}

impl EmergencyPass {
    fn draw_street_glow<F: Framebuffer>(self, canvas: &mut PixelCanvas<'_, F>, frame: u32) {
        let sx = self.street_x();
        let flash_a = (frame / 3) % 2 == 0;
        let (primary, secondary) = match self.kind() {
            EmergencyVehicle::FireTruck => (
                Color::rgb(0xFF, 0x26, 0x30), // FDNY crimson
                Color::rgb(0xFF, 0xF0, 0xD2), // White strobe
            ),
            EmergencyVehicle::Ambulance => (
                Color::rgb(0xFF, 0x2E, 0x48), // EMS red
                Color::rgb(0xFF, 0xCE, 0x62), // Amber-white flash
            ),
            EmergencyVehicle::Police => (
                Color::rgb(0xFF, 0x20, 0x38), // NYPD red
                Color::rgb(0x20, 0x82, 0xFF), // NYPD electric blue
            ),
        };
        let active = if flash_a { primary } else { secondary };
        let soft = scale_color(active, 110);

        // Soft pulsing reflection rising from the Manhattan avenue canyon onto lower facades.
        canvas.rect(sx - 26, 86, 52, 10, soft);
        canvas.rect(sx - 14, 90, 28, 6, scale_color(active, 185));
        canvas.rect(sx - 5, 93, 10, 3, active);
    }
}
