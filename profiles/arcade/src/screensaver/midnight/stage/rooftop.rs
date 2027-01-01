//! 3D perspective Manhattan penthouse rooftop terrace: Art-Deco marble floor, stone balustrades
//! and globe lamps, catenary string lights, champagne bar, live jazz corner, and cocktail tables.

use badger_compositor::{Color, Framebuffer};

use super::super::super::canvas::{scale_color, PixelCanvas, Wave16};
use super::DepthLayer;

/// 3D perspective floor horizontal row boundaries (`y = 104..=180`), foreshortened toward back.
const FLOOR_ROW_Y: [i32; 10] = [104, 108, 113, 119, 126, 134, 143, 154, 166, 180];

/// 3D perspective Art-Deco marble rooftop terrace floor.
pub(super) struct RooftopFloor;

impl RooftopFloor {
    /// Computes the left and right 3D perspective edges of the skyscraper roof at `y` (`104..=180`).
    #[inline]
    const fn edges(y: i32) -> (i32, i32) {
        let dy = y - 104;
        let left = 46 - (dy * 70) / 76;
        let right = 274 + (dy * 70) / 76;
        (left, right)
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let tile_dark = Color::rgb(0x13, 0x15, 0x24);
        let tile_light = Color::rgb(0x1E, 0x22, 0x38);
        let gold_grout = Color::rgb(0x52, 0x44, 0x30);
        let cols = 12i32;

        for row in 0..(FLOOR_ROW_Y.len() - 1) {
            let y0 = FLOOR_ROW_Y[row];
            let y1 = FLOOR_ROW_Y[row + 1];
            for y in y0..y1 {
                let (lx, rx) = Self::edges(y);
                let span = (rx - lx).max(1);
                let is_row_seam = y == y0;

                for col in 0..cols {
                    let x0 = lx + (col * span) / cols;
                    let x1 = lx + ((col + 1) * span) / cols;
                    let w = (x1 - x0).max(1);
                    let base = if (row as i32 + col) % 2 == 0 {
                        tile_dark
                    } else {
                        tile_light
                    };
                    // Subtle warm golden glow near the back railing lamps and foreground center.
                    let color = if is_row_seam {
                        gold_grout
                    } else if row <= 1 {
                        scale_color(base, 290)
                    } else {
                        base
                    };
                    canvas.rect(x0, y, w, 1, color);
                    // Crisp Art-Deco gold perspective line separating columns.
                    canvas.px(x0, y, gold_grout);
                }
            }
        }
    }
}

/// Art-Deco stone parapet balustrade, angled 3D side rails, and glowing terrace globe lamps.
pub(super) struct RooftopParapet;

impl RooftopParapet {
    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let stone_top = Color::rgb(0x6E, 0x72, 0x8A);
        let stone_face = Color::rgb(0x36, 0x3A, 0x52);
        let stone_shadow = Color::rgb(0x1E, 0x20, 0x32);
        let gold_trim = Color::rgb(0xE0, 0xB6, 0x52);

        // Back Art-Deco parapet balustrade (y = 96..104, x = 44..276).
        canvas.rect(44, 96, 232, 2, stone_top);
        canvas.rect(44, 98, 232, 1, gold_trim);
        canvas.rect(44, 102, 232, 2, stone_face);
        // Balusters with subtle openings showing the glowing NYC canyon behind.
        let mut bx = 48;
        while bx < 272 {
            canvas.rect(bx, 99, 3, 3, stone_face);
            canvas.px(bx + 3, 99, stone_shadow);
            bx += 7;
        }

        // 3D angled side parapets descending toward the left and right foreground edges.
        for y in 98..146 {
            let (lx, rx) = RooftopFloor::edges(y + 6);
            // Left angled stone wall & gold rail.
            canvas.rect(lx - 8, y, 8, 2, stone_face);
            canvas.rect(lx - 8, y - 2, 8, 2, stone_top);
            canvas.px(lx - 1, y - 1, gold_trim);
            // Right angled stone wall & gold rail.
            canvas.rect(rx, y, 8, 2, stone_face);
            canvas.rect(rx, y - 2, 8, 2, stone_top);
            canvas.px(rx, y - 1, gold_trim);
        }

        // Back terrace Art-Deco stone pillars + warm glowing globe lamps.
        for &px in &[44, 118, 202, 276] {
            TerracePillar::new(px, 94, DepthLayer::Midground).draw(canvas);
        }
        // Foreground 3D side pillars (larger scale for depth).
        TerracePillar::new(14, 122, DepthLayer::Foreground).draw(canvas);
        TerracePillar::new(306, 122, DepthLayer::Foreground).draw(canvas);
    }
}

/// Art-Deco rooftop stone pillar topped with a warm glowing brass globe lantern.
struct TerracePillar {
    cx: i32,
    top_y: i32,
    layer: DepthLayer,
}

impl TerracePillar {
    const fn new(cx: i32, top_y: i32, layer: DepthLayer) -> Self {
        Self { cx, top_y, layer }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let cx = self.cx;
        let top_y = self.top_y;
        let stone = Color::rgb(0x4A, 0x4E, 0x68);
        let cap = Color::rgb(0x84, 0x8A, 0xA4);
        let brass = Color::rgb(0xE8, 0xBC, 0x56);
        let halo = Color::rgb(0x64, 0x4C, 0x26);
        let globe = Color::rgb(0xFF, 0xEE, 0xB8);
        let core = Color::rgb(0xFF, 0xFC, 0xEE);

        match self.layer {
            DepthLayer::Foreground => {
                canvas.rect(cx - 5, top_y, 10, 18, stone);
                canvas.rect(cx - 6, top_y, 12, 2, cap);
                canvas.rect(cx - 4, top_y + 2, 8, 1, brass);
                // Warm Art-Deco globe lantern.
                canvas.rect(cx - 5, top_y - 9, 10, 8, halo);
                canvas.rect(cx - 3, top_y - 8, 6, 6, globe);
                canvas.rect(cx - 2, top_y - 7, 4, 4, core);
                canvas.rect(cx - 2, top_y - 2, 4, 2, brass);
            }
            DepthLayer::Midground => {
                canvas.rect(cx - 3, top_y, 6, 11, stone);
                canvas.rect(cx - 4, top_y, 8, 1, cap);
                canvas.rect(cx - 3, top_y + 1, 6, 1, brass);
                canvas.rect(cx - 3, top_y - 6, 6, 5, halo);
                canvas.rect(cx - 2, top_y - 5, 4, 4, globe);
                canvas.rect(cx - 1, top_y - 4, 2, 2, core);
                canvas.rect(cx - 1, top_y - 1, 2, 1, brass);
            }
        }
    }
}

/// Catenary fairy-light strands draped across the back terrace pillars.
pub(super) struct StringLights {
    frame: u32,
}

impl StringLights {
    pub(super) const fn new(frame: u32) -> Self {
        Self { frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let spans = [(44, 118), (118, 202), (202, 276)];
        for (span_idx, &(x0, x1)) in spans.iter().enumerate() {
            let width = x1 - x0;
            let bulbs = 7;
            for i in 1..bulbs {
                let bx = x0 + (width * i) / bulbs;
                let norm = i - bulbs / 2;
                let sag = 7 - (norm * norm) / 2;
                let by = 82 + sag;
                let wire = Color::rgb(0x38, 0x36, 0x48);
                canvas.rect(bx - 3, by - 1, 6, 1, wire);
                let twinkle = ((self.frame / 6 + (span_idx as u32) * 3 + i as u32) % 6) == 0;
                let color = if twinkle {
                    Color::rgb(0xFF, 0xFA, 0xE6)
                } else {
                    Color::rgb(0xFF, 0xCE, 0x6C)
                };
                canvas.rect(bx, by, 2, 2, color);
            }
        }
    }
}

/// Art-Deco mahogany & marble champagne bar with animated bartender and champagne flute pyramid.
pub(super) struct ChampagneBar {
    frame: u32,
}

impl ChampagneBar {
    pub(super) const fn new(frame: u32) -> Self {
        Self { frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let bx = 56;
        let by = 104;
        let mahogany = Color::rgb(0x3A, 0x1E, 0x1C);
        let marble_top = Color::rgb(0xE8, 0xE2, 0xD4);
        let gold = Color::rgb(0xE8, 0xBC, 0x52);

        // Bartender in crisp white tuxedo jacket behind the bar shaking a silver cocktail shaker.
        let shake = if (self.frame / 3) % 2 == 0 { -1 } else { 1 };
        let tx = bx + 20;
        let ty = by - 9;
        canvas.rect(tx - 2, ty, 5, 4, Color::rgb(0xF0, 0xBE, 0x98)); // Head
        canvas.rect(tx - 2, ty - 1, 5, 2, Color::rgb(0x22, 0x18, 0x18)); // Slicked hair
        canvas.rect(tx - 3, ty + 4, 7, 6, Color::rgb(0xF2, 0xF0, 0xEA)); // White tux jacket
        canvas.px(tx, ty + 5, Color::rgb(0x16, 0x18, 0x24)); // Bow tie
                                                             // Cocktail shaker glinting in hand.
        canvas.rect(tx + 4, ty + 2 + shake, 2, 4, Color::rgb(0xD6, 0xE2, 0xF4));

        // Backlit bottle display & Art-Deco champagne bar counter.
        canvas.rect(bx, by, 44, 12, mahogany);
        canvas.rect(bx - 1, by, 46, 2, marble_top);
        canvas.rect(bx, by + 2, 44, 1, gold);
        // Art-Deco gold chevron trim on front of bar.
        for dx in (4..40).step_by(8) {
            canvas.rect(bx + dx, by + 5, 4, 1, gold);
            canvas.rect(bx + dx + 1, by + 7, 2, 2, gold);
        }

        // Golden champagne pyramid & bottles on the marble bar top.
        canvas.rect(bx + 5, by - 4, 2, 4, Color::rgb(0x2C, 0xA8, 0x62)); // Emerald champagne bottle
        canvas.rect(bx + 8, by - 3, 2, 3, Color::rgb(0xE8, 0xA4, 0x38)); // Amber cognac bottle
        canvas.rect(bx + 32, by - 2, 6, 2, Color::rgb(0xFF, 0xE8, 0x98)); // Champagne flutes base
        canvas.rect(bx + 33, by - 4, 4, 2, Color::rgb(0xFF, 0xF2, 0xB8));
        canvas.rect(bx + 34, by - 6, 2, 2, Color::rgb(0xFF, 0xFA, 0xDC));
    }
}

/// Velvet-draped mini jazz riser with upright bass and swaying tuxedo saxophonist.
pub(super) struct JazzCorner {
    frame: u32,
}

impl JazzCorner {
    pub(super) const fn new(frame: u32) -> Self {
        Self { frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let jx = 238;
        let jy = 104;
        // Velvet-draped mini stage riser on back-right rooftop corner.
        canvas.rect(jx - 14, jy + 8, 34, 6, Color::rgb(0x4E, 0x16, 0x26));
        canvas.rect(jx - 14, jy + 8, 34, 1, Color::rgb(0xE6, 0xBC, 0x54));

        // Upright double bass leaning on the right side of the jazz riser.
        let ux = jx + 12;
        let uy = jy - 4;
        canvas.rect(ux, uy, 1, 13, Color::rgb(0x8A, 0x4C, 0x26)); // Neck
        canvas.rect(ux - 2, uy + 5, 5, 7, Color::rgb(0x74, 0x38, 0x1C)); // Body
        canvas.rect(ux, uy + 5, 1, 7, Color::rgb(0xE8, 0xD2, 0x9C)); // Strings

        // Swaying jazz saxophonist in black tuxedo & fedora.
        let sway = Wave16::STANDARD.at((self.frame / 5) as usize) / 2;
        let sx = jx - 2 + sway;
        let sy = jy - 8;
        canvas.rect(sx - 3, sy - 2, 7, 1, Color::rgb(0x14, 0x16, 0x22)); // Fedora brim
        canvas.rect(sx - 2, sy - 4, 5, 2, Color::rgb(0x1C, 0x1E, 0x2E)); // Fedora crown
        canvas.rect(sx - 2, sy - 1, 4, 4, Color::rgb(0x9E, 0x64, 0x40)); // Face
        canvas.rect(sx - 3, sy + 3, 6, 8, Color::rgb(0x14, 0x16, 0x24)); // Tuxedo torso
        canvas.rect(sx - 1, sy + 3, 2, 3, Color::rgb(0xF2, 0xF0, 0xE8)); // White shirt
        canvas.rect(sx - 2, sy + 11, 2, 5, Color::rgb(0x10, 0x12, 0x1C)); // Left leg
        canvas.rect(sx + 1, sy + 11, 2, 5, Color::rgb(0x10, 0x12, 0x1C)); // Right leg
                                                                          // Gleaming golden brass saxophone.
        canvas.rect(sx + 2, sy + 2, 2, 5, Color::rgb(0xF4, 0xC6, 0x46));
        canvas.rect(sx + 3, sy + 6, 3, 2, Color::rgb(0xFF, 0xE4, 0x82));
        // Floating golden musical sparkle drifting upward on the beat.
        let note_y = sy - 6 - ((self.frame / 4) % 8) as i32;
        canvas.px(sx + 6, note_y, Color::rgb(0xFF, 0xE2, 0x84));
        canvas.px(sx + 7, note_y - 1, Color::rgb(0xFF, 0xF6, 0xCC));
    }
}

/// Depth-scaled ivory-draped cocktail table with flickering candle and champagne flutes.
pub(super) struct CocktailTable {
    cx: i32,
    feet_y: i32,
    layer: DepthLayer,
    frame: u32,
}

impl CocktailTable {
    pub(super) const fn new(cx: i32, feet_y: i32, layer: DepthLayer, frame: u32) -> Self {
        Self {
            cx,
            feet_y,
            layer,
            frame,
        }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let cx = self.cx;
        let feet_y = self.feet_y;
        let gold = Color::rgb(0xE2, 0xB8, 0x52);
        let cloth = Color::rgb(0xF2, 0xEC, 0xE0);
        let shadow = Color::rgb(0xC6, 0xBC, 0xAE);
        let flame = if (self.frame / 3) % 2 == 0 {
            Color::rgb(0xFF, 0xF0, 0x9C)
        } else {
            Color::rgb(0xFF, 0xB8, 0x44)
        };

        match self.layer {
            DepthLayer::Foreground => {
                // Pedestal & base.
                canvas.rect(cx - 5, feet_y - 2, 10, 2, gold);
                canvas.rect(cx - 1, feet_y - 15, 2, 13, gold);
                // Round ivory-cloth & gold-rimmed cocktail tabletop.
                canvas.rect(cx - 12, feet_y - 19, 24, 4, cloth);
                canvas.rect(cx - 10, feet_y - 15, 20, 2, shadow);
                canvas.rect(cx - 12, feet_y - 16, 24, 1, gold);
                // Glowing table candle & two champagne flutes.
                canvas.rect(cx - 1, feet_y - 22, 2, 3, Color::rgb(0xFF, 0xF8, 0xE8));
                canvas.rect(cx - 1, feet_y - 24, 2, 2, flame);
                canvas.rect(cx - 7, feet_y - 23, 2, 4, Color::rgb(0xFF, 0xE8, 0x9C));
                canvas.rect(cx + 6, feet_y - 23, 2, 4, Color::rgb(0xFF, 0xE8, 0x9C));
            }
            DepthLayer::Midground => {
                canvas.rect(cx - 3, feet_y - 1, 6, 1, gold);
                canvas.rect(cx, feet_y - 10, 1, 9, gold);
                canvas.rect(cx - 7, feet_y - 13, 14, 3, cloth);
                canvas.rect(cx - 7, feet_y - 11, 14, 1, gold);
                canvas.px(cx, feet_y - 15, flame);
            }
        }
    }
}
