//! Architectural background, ceiling, tiled U-Bahn station wall, digital LED departure board,
//! recessed track bed, trackside signal, tunnel portals, and foreground platform deck.

use badger_compositor::{Color, Framebuffer};

use crate::screensaver::canvas::{scale_color, PixelCanvas, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};

use super::super::{StationPhase, BOOMBOX_X, BOOMBOX_Y};

/// Neon party wash & boombox LED accent colors cycled across commuter waves.
pub(super) const PARTY_ACCENTS: [Color; 4] = [
    Color::rgb(0xFF, 0x38, 0x9C), // Neon Magenta
    Color::rgb(0x00, 0xE8, 0xFF), // Electric Cyan
    Color::rgb(0x46, 0xFF, 0x7E), // Acid Emerald
    Color::rgb(0xFF, 0xB8, 0x24), // Warm Disco Gold
];

/// Vaulted underground ceiling, fluorescent light strips, tiled U-Bahn back wall, backlit
/// posters, LED arrival display, recessed rails, and trackside departure signal.
pub(super) struct StationBackdrop {
    frame: u32,
    phase: StationPhase,
    next_minutes: u8,
    signal_go: bool,
    party_live: bool,
    accent: Color,
}

impl StationBackdrop {
    pub(super) const fn new(
        frame: u32,
        phase: StationPhase,
        next_minutes: u8,
        signal_go: bool,
        party_live: bool,
        accent: Color,
    ) -> Self {
        Self {
            frame,
            phase,
            next_minutes,
            signal_go,
            party_live,
            accent,
        }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let w = VIRTUAL_WIDTH as i32;

        // 1. Vaulted dark concrete underground ceiling (`y = 0..20`).
        canvas.rect(0, 0, w, 20, Color::rgb(0x16, 0x1A, 0x26));
        canvas.rect(0, 14, w, 6, Color::rgb(0x1E, 0x24, 0x34));
        canvas.rect(0, 19, w, 1, Color::rgb(0x2E, 0x36, 0x4C));

        // Overhead structural steel ceiling ribs.
        for rx in [14, 102, 196, 294] {
            canvas.rect(rx, 0, 10, 20, Color::rgb(0x24, 0x2B, 0x3E));
            canvas.rect(rx + 1, 0, 1, 20, Color::rgb(0x36, 0x40, 0x5A));
        }

        // Four glowing fluorescent ceiling light housings.
        let subtle_flicker = (self.frame % 113) == 0;
        for (idx, lx) in [32, 118, 212, 266].into_iter().enumerate() {
            let lw = if idx == 3 { 24 } else { 42 };
            let tube = if idx == 2 && subtle_flicker {
                Color::rgb(0xA4, 0xBC, 0xD2)
            } else {
                Color::rgb(0xEA, 0xF6, 0xFF)
            };
            canvas.rect(lx - 1, 8, lw + 2, 4, Color::rgb(0x2A, 0x32, 0x46));
            canvas.rect(lx, 10, lw, 2, tube);
            canvas.rect(lx + 2, 12, lw - 4, 2, Color::rgb(0x42, 0x52, 0x6C));
        }

        // 2. Classic retro tiled U-Bahn station back wall (`y = 20..88`).
        canvas.rect(14, 20, w - 28, 68, Color::rgb(0x28, 0x3E, 0x4E));
        // Subtle ceramic subway tile mortar grid (`8 × 5` tiles).
        let mortar = Color::rgb(0x1E, 0x30, 0x3E);
        let tile_hi = Color::rgb(0x32, 0x4C, 0x5E);
        for ty in (20..88).step_by(5) {
            canvas.rect(14, ty, w - 28, 1, mortar);
        }
        for tx in (16..304).step_by(8) {
            canvas.rect(tx, 20, 1, 68, mortar);
            canvas.px(tx + 2, 22, tile_hi);
            canvas.px(tx + 2, 52, tile_hi);
        }

        // Iconic horizontal German U-Bahn cobalt-blue station stripe (`y = 32..44`).
        canvas.rect(14, 31, w - 28, 1, Color::rgb(0xE8, 0xF0, 0xF8));
        canvas.rect(14, 32, w - 28, 11, Color::rgb(0x1A, 0x58, 0xB8));
        canvas.rect(14, 43, w - 28, 1, Color::rgb(0xE8, 0xF0, 0xF8));

        // Station name plaques along the blue stripe ("U1 BADGER-PLATZ" stylized pixel bars).
        for px in [56, 152, 238] {
            self.draw_station_plaque(canvas, px, 34);
        }

        // Backlit underground advertising posters on the tiled wall.
        self.draw_poster_arcade(canvas, 48, 50);
        self.draw_poster_metro_map(canvas, 134, 50);
        self.draw_poster_concert(canvas, 220, 50);

        // Tiled architectural support pillars along the back wall.
        for px in [14, 102, 196, 294] {
            canvas.rect(px, 20, 10, 70, Color::rgb(0x2A, 0x34, 0x48));
            canvas.rect(px + 1, 20, 2, 70, Color::rgb(0x40, 0x4E, 0x68));
            canvas.rect(px + 8, 20, 2, 70, Color::rgb(0x1A, 0x22, 0x30));
            // Classic blue-and-white "U" emblem mounted on the middle pillars.
            if px == 102 || px == 196 {
                self.draw_u_badge(canvas, px + 1, 28);
            }
        }

        // 3. Recessed track pit & steel rails (`y = 88..118`).
        canvas.rect(0, 88, w, 30, Color::rgb(0x10, 0x13, 0x1C));
        canvas.rect(0, 88, w, 2, Color::rgb(0x1C, 0x22, 0x30));
        // Gravel ballast bed & wooden/concrete track sleepers.
        canvas.rect(0, 102, w, 16, Color::rgb(0x18, 0x1A, 0x22));
        for sx in (6..w).step_by(10) {
            canvas.rect(sx, 104, 4, 10, Color::rgb(0x2A, 0x26, 0x2C));
        }
        // Iconic yellow insulated third rail (Stromschiene) along the rear side of the track.
        canvas.rect(0, 98, w, 2, Color::rgb(0xC8, 0x9C, 0x1E));
        canvas.rect(0, 100, w, 1, Color::rgb(0x6E, 0x52, 0x14));
        // Twin gleaming steel running rails.
        canvas.rect(0, 105, w, 2, Color::rgb(0x6C, 0x7A, 0x90));
        canvas.rect(0, 105, w, 1, Color::rgb(0xA6, 0xB8, 0xD0));
        canvas.rect(0, 112, w, 2, Color::rgb(0x64, 0x72, 0x88));
        canvas.rect(0, 112, w, 1, Color::rgb(0x98, 0xAA, 0xC4));

        // 4. Trackside departure signal (Zp 9 / Halt-Abfahrt mast at `x = 286, y = 46..88`).
        self.draw_track_signal(canvas, 285, 46);

        // 5. Overhead hanging digital LED train departure board (`x = 126..194, y = 4..19`).
        self.draw_led_board(canvas, 126, 4);
    }

    fn draw_u_badge<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, x: i32, y: i32) {
        canvas.rect(x, y, 8, 8, Color::rgb(0x14, 0x50, 0xB8));
        canvas.rect(x + 1, y + 1, 1, 5, Color::rgb(0xF4, 0xF8, 0xFF));
        canvas.rect(x + 6, y + 1, 1, 5, Color::rgb(0xF4, 0xF8, 0xFF));
        canvas.rect(x + 2, y + 6, 4, 1, Color::rgb(0xF4, 0xF8, 0xFF));
    }

    fn draw_station_plaque<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, x: i32, y: i32) {
        canvas.rect(x, y, 32, 7, Color::rgb(0x10, 0x3A, 0x84));
        canvas.rect(x, y, 32, 1, Color::rgb(0xEA, 0xF2, 0xFC));
        canvas.rect(x, y + 6, 32, 1, Color::rgb(0xEA, 0xF2, 0xFC));
        // Stylized "U1" + station name pixel lettering.
        canvas.rect(x + 3, y + 2, 1, 3, Color::rgb(0xFF, 0xE0, 0x48));
        canvas.rect(x + 5, y + 2, 1, 3, Color::rgb(0xFF, 0xE0, 0x48));
        canvas.px(x + 4, y + 4, Color::rgb(0xFF, 0xE0, 0x48));
        for gx in [9, 13, 17, 21, 25] {
            canvas.rect(x + gx, y + 2, 3, 3, Color::rgb(0xE8, 0xF2, 0xFF));
            canvas.px(x + gx + 1, y + 3, Color::rgb(0x10, 0x3A, 0x84));
        }
    }

    fn draw_poster_arcade<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, x: i32, y: i32) {
        canvas.rect(x, y, 34, 24, Color::rgb(0x20, 0x26, 0x38));
        canvas.rect(x + 2, y + 2, 30, 20, Color::rgb(0x1A, 0x16, 0x36));
        // Tiny glowing Badger Arcade cabinet poster!
        let glow = if self.party_live && ((self.frame / 6) & 1) == 0 {
            self.accent
        } else {
            Color::rgb(0x38, 0xD8, 0xFF)
        };
        canvas.rect(x + 4, y + 4, 26, 3, glow);
        // Cute mini Badger face emblem on the poster.
        canvas.rect(x + 13, y + 9, 8, 7, Color::rgb(0xF4, 0xF6, 0xFC));
        canvas.rect(x + 14, y + 9, 2, 6, Color::rgb(0x1E, 0x22, 0x30));
        canvas.rect(x + 18, y + 9, 2, 6, Color::rgb(0x1E, 0x22, 0x30));
        canvas.rect(x + 16, y + 13, 2, 2, Color::rgb(0x1E, 0x22, 0x30));
        canvas.rect(x + 6, y + 18, 22, 2, Color::rgb(0xFF, 0xD4, 0x38));
    }

    fn draw_poster_metro_map<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        x: i32,
        y: i32,
    ) {
        // Illuminated U-Bahn network schematic map!
        canvas.rect(x, y, 42, 24, Color::rgb(0x20, 0x26, 0x38));
        canvas.rect(x + 2, y + 2, 38, 20, Color::rgb(0xE8, 0xEE, 0xF6));
        // Colorful intersecting subway lines (U1 green, U2 red, U3 yellow, U4 blue).
        canvas.rect(x + 5, y + 7, 32, 2, Color::rgb(0x22, 0xA8, 0x58));
        canvas.rect(x + 7, y + 15, 28, 2, Color::rgb(0xE4, 0x36, 0x44));
        canvas.rect(x + 14, y + 4, 2, 16, Color::rgb(0x1E, 0x64, 0xD8));
        canvas.rect(x + 26, y + 5, 2, 14, Color::rgb(0xEE, 0xB4, 0x18));
        // Interchange station dots.
        for (dx, dy) in [(14, 7), (26, 7), (14, 15), (26, 15)] {
            canvas.rect(x + dx, y + dy, 2, 2, Color::rgb(0x18, 0x1E, 0x2C));
        }
    }

    fn draw_poster_concert<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, x: i32, y: i32) {
        canvas.rect(x, y, 34, 24, Color::rgb(0x20, 0x26, 0x38));
        canvas.rect(x + 2, y + 2, 30, 20, Color::rgb(0x3C, 0x18, 0x48));
        canvas.rect(x + 4, y + 4, 26, 5, Color::rgb(0xFF, 0x58, 0x9C));
        canvas.rect(x + 6, y + 11, 10, 8, Color::rgb(0xFF, 0xD6, 0x34));
        canvas.rect(x + 18, y + 11, 10, 8, Color::rgb(0x28, 0xEC, 0xFF));
        canvas.rect(x + 8, y + 13, 6, 4, Color::rgb(0x3C, 0x18, 0x48));
    }

    fn draw_track_signal<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, x: i32, y: i32) {
        // Steel post down to track bed.
        canvas.rect(x + 3, y + 18, 2, 26, Color::rgb(0x46, 0x52, 0x68));
        // Signal hood box.
        canvas.rect(x, y, 8, 20, Color::rgb(0x14, 0x18, 0x22));
        canvas.rect(x + 1, y + 1, 6, 18, Color::rgb(0x20, 0x26, 0x34));

        // Red "Halt" lamp (top) vs Green "Abfahrt / Zp 9" lamp (bottom).
        let red = if self.signal_go {
            Color::rgb(0x44, 0x16, 0x1C)
        } else {
            Color::rgb(0xFF, 0x2E, 0x3E)
        };
        let green = if self.signal_go {
            Color::rgb(0x2A, 0xFF, 0x76)
        } else {
            Color::rgb(0x14, 0x36, 0x22)
        };
        canvas.rect(x + 2, y + 3, 4, 4, red);
        canvas.rect(x + 2, y + 10, 4, 4, green);

        // Bright green glow halo when departure is cleared!
        if self.signal_go {
            canvas.px(x + 3, y + 11, Color::rgb(0xE8, 0xFF, 0xF0));
            canvas.rect(x + 1, y + 15, 6, 2, Color::rgb(0xE8, 0xFC, 0xEE));
        }
    }

    fn draw_led_board<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, x: i32, y: i32) {
        // Suspension rods from ceiling.
        canvas.rect(x + 8, 0, 2, y, Color::rgb(0x36, 0x40, 0x56));
        canvas.rect(x + 58, 0, 2, y, Color::rgb(0x36, 0x40, 0x56));

        // Dark metal sign casing (`68 × 14`).
        canvas.rect(x, y, 68, 14, Color::rgb(0x12, 0x16, 0x22));
        canvas.rect(x + 1, y + 1, 66, 12, Color::rgb(0x0B, 0x10, 0x1A));
        canvas.rect(x, y, 68, 1, Color::rgb(0x3C, 0x48, 0x62));

        // Left "U1" green line badge on the departure board.
        canvas.rect(x + 3, y + 3, 12, 8, Color::rgb(0x24, 0xA8, 0x54));
        canvas.rect(x + 5, y + 4, 1, 5, Color::rgb(0xFF, 0xFF, 0xFF));
        canvas.rect(x + 8, y + 4, 1, 5, Color::rgb(0xFF, 0xFF, 0xFF));
        canvas.rect(x + 5, y + 9, 4, 1, Color::rgb(0xFF, 0xFF, 0xFF));
        canvas.rect(x + 11, y + 4, 2, 6, Color::rgb(0xFF, 0xFF, 0xFF));

        // Amber dot-matrix LED status bars & live arrival indicator.
        let amber = Color::rgb(0xFF, 0xAE, 0x24);
        let amber_dim = Color::rgb(0x52, 0x36, 0x12);
        let blink_on = ((self.frame / 5) & 1) == 0;

        match self.phase {
            StationPhase::TrainArriving { .. }
            | StationPhase::Boarding { .. }
            | StationPhase::Dispatching { .. } => {
                // Blinking amber arrival bars ("EINFAHRT / EINSTEIGEN").
                let col = if blink_on { amber } else { amber_dim };
                for bx in (x + 18..x + 54).step_by(5) {
                    canvas.rect(bx, y + 4, 3, 2, col);
                    canvas.rect(bx, y + 8, 3, 2, amber);
                }
                // Green "GO" dot on the right when dispatched, blinking amber otherwise.
                let status_col = if self.signal_go {
                    Color::rgb(0x2E, 0xFF, 0x7A)
                } else {
                    col
                };
                canvas.rect(x + 58, y + 4, 6, 6, status_col);
            }
            _ => {
                // Destination dot-matrix text + countdown dots (`1..=3 min`).
                for bx in (x + 18..x + 48).step_by(4) {
                    canvas.rect(bx, y + 4, 2, 2, amber);
                    canvas.rect(bx + 1, y + 8, 2, 2, scale_color(amber, 180));
                }
                let mins = i32::from(self.next_minutes);
                for m in 0..3 {
                    let dot_col = if m < mins { amber } else { amber_dim };
                    canvas.rect(x + 53 + m * 4, y + 5, 3, 4, dot_col);
                }
            }
        }
    }
}

/// Dark arched underground tunnel portals on both ends of the station so the U-Bahn train
/// realistically enters from the left tunnel and disappears cleanly into the right tunnel.
pub(super) struct TunnelPortals;

impl TunnelPortals {
    pub(super) const fn new() -> Self {
        Self
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let w = VIRTUAL_WIDTH as i32;
        let dark = Color::rgb(0x08, 0x0A, 0x10);
        let rim = Color::rgb(0x26, 0x2E, 0x42);

        // Left tunnel portal mask (`x = 0..14, y = 20..118`).
        canvas.rect(0, 20, 14, 98, dark);
        canvas.rect(13, 20, 2, 98, rim);
        // Right tunnel portal mask (`x = 306..320, y = 20..118`).
        canvas.rect(w - 14, 20, 14, 98, dark);
        canvas.rect(w - 15, 20, 2, 98, rim);
    }
}

/// Foreground U-Bahn concrete platform (`Bahnsteig`), iconic yellow safety edge, station benches,
/// subtle beat-reactive party floor glow, and the portable party boombox with floating notes.
pub(super) struct StationPlatform {
    frame: u32,
    party_live: bool,
    boombox_on_floor: bool,
    accent: Color,
}

impl StationPlatform {
    pub(super) const fn new(
        frame: u32,
        party_live: bool,
        boombox_on_floor: bool,
        accent: Color,
    ) -> Self {
        Self {
            frame,
            party_live,
            boombox_on_floor,
            accent,
        }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let w = VIRTUAL_WIDTH as i32;
        let h = VIRTUAL_HEIGHT as i32;

        // Platform concrete edge overhang & under-ledge shadow (`y = 115..120`).
        canvas.rect(0, 115, w, 3, Color::rgb(0x14, 0x18, 0x22));
        canvas.rect(0, 118, w, 2, Color::rgb(0x52, 0x5A, 0x6C));

        // Concrete platform floor (`y = 120..180`).
        canvas.rect(0, 120, w, h - 120, Color::rgb(0x2E, 0x33, 0x42));
        canvas.rect(0, 146, w, h - 146, Color::rgb(0x28, 0x2D, 0x3C));

        // Subtle concrete expansion joint seams.
        let seam = Color::rgb(0x22, 0x26, 0x34);
        canvas.rect(0, 136, w, 1, seam);
        canvas.rect(0, 156, w, 1, seam);
        for sx in (24..w).step_by(36) {
            canvas.rect(sx, 124, 1, h - 124, seam);
        }

        // Iconic yellow tactile safety warning line along the platform edge (`y = 120..123`).
        canvas.rect(0, 120, w, 3, Color::rgb(0xE8, 0xBC, 0x22));
        for bx in (4..w).step_by(6) {
            canvas.px(bx, 121, Color::rgb(0xFF, 0xE6, 0x74));
        }

        // Subtle beat-reactive neon party wash on the concrete platform while dancing!
        if self.party_live {
            let beat_bright = if ((self.frame / 5) & 1) == 0 { 52 } else { 32 };
            let wash = scale_color(self.accent, beat_bright);
            canvas.rect(52, 142, 206, 26, wash);
            canvas.rect(86, 148, 138, 16, scale_color(self.accent, beat_bright + 20));
        }

        // Left platform entrance staircase railing (`x = 0..24, y = 128..146`).
        self.draw_stairs_railing(canvas, 2, 128);

        // Classic blue-and-wood U-Bahn platform waiting bench on the left side (`x = 24..54`).
        self.draw_bench(canvas, 26, 134);

        // Dispatch safety box painted on the platform floor under the railway attendant (`x = 286..308`).
        canvas.rect(284, 146, 24, 6, Color::rgb(0x3A, 0x42, 0x56));
        canvas.rect(284, 146, 24, 1, Color::rgb(0xE8, 0xBC, 0x22));

        // Pulsing portable retro boombox on the platform while the party is live!
        if self.boombox_on_floor {
            self.draw_boombox(canvas, BOOMBOX_X, BOOMBOX_Y);
        }
    }

    fn draw_stairs_railing<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, x: i32, y: i32) {
        let steel = Color::rgb(0x78, 0x86, 0xA0);
        let dark = Color::rgb(0x1C, 0x22, 0x30);
        // Step shadow recessed at left edge.
        canvas.rect(x, y + 8, 18, 12, dark);
        for step in 0..4 {
            canvas.rect(
                x + step * 3,
                y + 10 + step * 2,
                14 - step * 3,
                1,
                Color::rgb(0x3C, 0x44, 0x58),
            );
        }
        // Chrome handrail.
        canvas.rect(x, y + 4, 20, 2, steel);
        canvas.rect(x + 2, y + 6, 2, 10, steel);
        canvas.rect(x + 17, y + 6, 2, 10, steel);
    }

    fn draw_bench<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, x: i32, y: i32) {
        let frame = Color::rgb(0x1A, 0x4C, 0x9C);
        let slat = Color::rgb(0xD8, 0x9C, 0x4A);
        let slat_hi = Color::rgb(0xF0, 0xB8, 0x62);
        // Backrest & seat slats.
        canvas.rect(x, y, 28, 4, slat);
        canvas.rect(x, y, 28, 1, slat_hi);
        canvas.rect(x, y + 5, 28, 3, slat);
        // Blue metal legs.
        canvas.rect(x + 3, y + 8, 2, 4, frame);
        canvas.rect(x + 23, y + 8, 2, 4, frame);
    }

    fn draw_boombox<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, cx: i32, y: i32) {
        let bounce = if self.party_live && ((self.frame / 4) & 1) == 0 {
            -1
        } else {
            0
        };
        let bx = cx - 9;
        let by = y - 8 + bounce;

        // Ground shadow.
        canvas.rect(bx + 1, y, 16, 2, Color::rgb(0x18, 0x1C, 0x26));
        // Carry handle.
        canvas.rect(bx + 4, by - 2, 10, 1, Color::rgb(0xB8, 0xC6, 0xDC));
        canvas.px(bx + 4, by - 1, Color::rgb(0xB8, 0xC6, 0xDC));
        canvas.px(bx + 13, by - 1, Color::rgb(0xB8, 0xC6, 0xDC));
        // Retro silver-charcoal boombox chassis (`18 × 8`).
        canvas.rect(bx, by, 18, 8, Color::rgb(0x28, 0x30, 0x42));
        canvas.rect(bx + 1, by + 1, 16, 6, Color::rgb(0x42, 0x4E, 0x66));

        // Twin pulsing woofer cones!
        let cone_col = if self.party_live && ((self.frame / 3) & 1) == 0 {
            self.accent
        } else {
            Color::rgb(0x18, 0x1E, 0x2C)
        };
        canvas.rect(bx + 2, by + 2, 4, 4, Color::rgb(0x16, 0x1A, 0x26));
        canvas.rect(bx + 3, by + 3, 2, 2, cone_col);
        canvas.rect(bx + 12, by + 2, 4, 4, Color::rgb(0x16, 0x1A, 0x26));
        canvas.rect(bx + 13, by + 3, 2, 2, cone_col);

        // Center neon EQ bars.
        canvas.rect(bx + 7, by + 2, 4, 4, Color::rgb(0x10, 0x14, 0x20));
        if self.party_live {
            let eq_h = 1 + ((self.frame / 2) % 3) as i32;
            canvas.rect(bx + 7, by + 6 - eq_h, 1, eq_h, Color::rgb(0x38, 0xFF, 0x86));
            canvas.rect(bx + 9, by + 5 - (eq_h % 3), 1, (eq_h % 3) + 1, self.accent);
        }
    }
}
