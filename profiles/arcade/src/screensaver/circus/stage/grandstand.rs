//! Curved 3-tier amphitheater grandstands and 36 enthusiastic cheering spectators
//! (`begeisterte Zuschauer`) clapping, jumping, waving props, and performing a La-Ola wave.

use badger_compositor::{Color, Framebuffer};

use super::super::super::canvas::{scale_color, PixelCanvas, Wave16};
use super::{FESTIVE_COLORS, SKIN_TONES, TENT_CREAM, TENT_CREAM_SHADE, TENT_GOLD, TENT_RED};

// Amphitheater Timber & Brass Palette
const STAND_WOOD_DARK: Color = Color::rgb(0x4E, 0x24, 0x18);
const STAND_WOOD_MID: Color = Color::rgb(0x6E, 0x36, 0x22);
const STAND_RAIL_GOLD: Color = Color::rgb(0xC8, 0x92, 0x36);

/// Diverse spectator outfit colors across the 3-tier amphitheater grandstands.
const CROWD_OUTFITS: [Color; 8] = [
    Color::rgb(0xE0, 0x3A, 0x4E), // Ruby jacket
    Color::rgb(0x2C, 0x84, 0xDC), // Cobalt sweater
    Color::rgb(0x34, 0xB8, 0x68), // Emerald hoodie
    Color::rgb(0xEC, 0xA8, 0x24), // Mustard cardigan
    Color::rgb(0x9C, 0x4E, 0xDC), // Plum coat
    Color::rgb(0x24, 0xAE, 0xBA), // Teal shirt
    Color::rgb(0xE8, 0x6E, 0x32), // Tangerine vest
    Color::rgb(0xE4, 0x5C, 0xA4), // Rose blouse
];

/// Diverse spectator hair / hat colors.
const HAIR_COLORS: [Color; 6] = [
    Color::rgb(0x26, 0x1A, 0x14), // Espresso
    Color::rgb(0x6E, 0x3E, 0x20), // Chestnut
    Color::rgb(0xE8, 0xBC, 0x44), // Blonde
    Color::rgb(0xC4, 0x48, 0x26), // Auburn
    Color::rgb(0x22, 0x24, 0x34), // Midnight black
    Color::rgb(0xD8, 0xD4, 0xCC), // Silver
];

/// Tiered amphitheater grandstands & 36 enthusiastic spectators (`begeisterte Zuschauer`).
pub(super) struct Grandstand {
    frame: u32,
    wave_active: bool,
    excited: bool,
}

impl Grandstand {
    pub(super) const fn new(frame: u32, wave_active: bool, excited: bool) -> Self {
        Self {
            frame,
            wave_active,
            excited,
        }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        // Wave crest sweeps left-to-right across the entire 320 px arena when active.
        let wave_x = if self.wave_active {
            ((self.frame * 9) % 360) as i32 - 20
        } else {
            -1000
        };

        // 3 stacked amphitheater rows (0 = top/back, 1 = mid, 2 = front ring-side).
        let row_configs: [(i32, i32); 3] = [(72, 0), (87, 1), (103, 2)];

        for &(base_y, row_idx) in &row_configs {
            // Left and right wooden bench tiers & risers.
            canvas.rect(11, base_y - 3, 123, 11, STAND_WOOD_DARK);
            canvas.rect(186, base_y - 3, 123, 11, STAND_WOOD_DARK);
            canvas.rect(11, base_y + 4, 123, 3, STAND_WOOD_MID);
            canvas.rect(186, base_y + 4, 123, 3, STAND_WOOD_MID);

            // 6 spectators on the left wing + 6 spectators on the right wing = 12 per row (36 total).
            for slot in 0..12i32 {
                let (sx, wing_curve) = if slot < 6 {
                    let x = 22 + slot * 20 + (row_idx % 2) * 3;
                    // Gentle amphitheater curve dipping slightly toward the outer edges.
                    let curve = (5 - slot) / 2;
                    (x, curve)
                } else {
                    let r = slot - 6;
                    let x = 196 + r * 20 - (row_idx % 2) * 3;
                    let curve = r / 2;
                    (x, curve)
                };

                let person_id = (row_idx * 13 + slot * 7) as usize;
                let dist_to_wave = (sx - wave_x).abs();
                let in_wave = dist_to_wave < 28;
                let wave_lift = if in_wave { 4 - (dist_to_wave / 8) } else { 0 };

                let beat_phase = (self.frame / 3 + (person_id as u32)) % 4;
                let bounce = if in_wave {
                    wave_lift
                } else if self.excited {
                    match beat_phase {
                        0 | 2 => 2,
                        1 => 1,
                        _ => 0,
                    }
                } else if beat_phase == 0 {
                    1
                } else {
                    0
                };

                let arms_up = in_wave || (self.excited && beat_phase != 3) || beat_phase == 0;
                let clapping = !in_wave && (beat_phase == 1 || beat_phase == 2);

                Spectator::new(
                    sx,
                    base_y + wing_curve - bounce,
                    person_id,
                    arms_up,
                    clapping,
                    self.frame,
                )
                .draw(canvas);
            }

            // Wooden safety rail with brass highlights in front of each row.
            canvas.rect(11, base_y + 5, 123, 2, STAND_WOOD_MID);
            canvas.rect(186, base_y + 5, 123, 2, STAND_WOOD_MID);
            canvas.rect(11, base_y + 5, 123, 1, STAND_RAIL_GOLD);
            canvas.rect(186, base_y + 5, 123, 1, STAND_RAIL_GOLD);
        }
    }
}

/// One enthusiastic cheering spectator with optional balloon, mini-flag, or popcorn bucket.
struct Spectator {
    cx: i32,
    seat_y: i32,
    id: usize,
    arms_up: bool,
    clapping: bool,
    frame: u32,
}

impl Spectator {
    const fn new(
        cx: i32,
        seat_y: i32,
        id: usize,
        arms_up: bool,
        clapping: bool,
        frame: u32,
    ) -> Self {
        Self {
            cx,
            seat_y,
            id,
            arms_up,
            clapping,
            frame,
        }
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let outfit = CROWD_OUTFITS[self.id % CROWD_OUTFITS.len()];
        let outfit_shade = scale_color(outfit, 190);
        let skin = SKIN_TONES[(self.id * 3) % SKIN_TONES.len()];
        let hair = HAIR_COLORS[(self.id * 5) % HAIR_COLORS.len()];

        // Torso & collar.
        canvas.rect(self.cx - 4, self.seat_y - 2, 8, 7, outfit);
        canvas.rect(self.cx - 4, self.seat_y + 3, 8, 2, outfit_shade);
        canvas.rect(self.cx - 1, self.seat_y - 2, 2, 2, TENT_CREAM);

        // Head, happy eyes & open cheering smile.
        canvas.rect(self.cx - 3, self.seat_y - 7, 6, 5, skin);
        canvas.px(self.cx - 2, self.seat_y - 5, Color::rgb(0x18, 0x14, 0x1E));
        canvas.px(self.cx + 1, self.seat_y - 5, Color::rgb(0x18, 0x14, 0x1E));
        if self.arms_up {
            // Open joyful cheering mouth!
            canvas.rect(
                self.cx - 1,
                self.seat_y - 3,
                2,
                1,
                Color::rgb(0x88, 0x18, 0x24),
            );
        }

        self.draw_headgear(canvas, hair);
        self.draw_arms(canvas, outfit, skin);
        self.draw_prop(canvas);
    }

    fn draw_headgear<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, hair: Color) {
        match self.id % 4 {
            0 => {
                // Classic curly hair.
                canvas.rect(self.cx - 3, self.seat_y - 8, 6, 2, hair);
                canvas.px(self.cx - 4, self.seat_y - 7, hair);
                canvas.px(self.cx + 3, self.seat_y - 7, hair);
            }
            1 => {
                // Festive party cap!
                let cap = FESTIVE_COLORS[self.id % FESTIVE_COLORS.len()];
                canvas.rect(self.cx - 3, self.seat_y - 9, 6, 2, cap);
                canvas.rect(self.cx - 2, self.seat_y - 10, 4, 1, TENT_GOLD);
            }
            2 => {
                // Neat bob hair.
                canvas.rect(self.cx - 3, self.seat_y - 8, 6, 2, hair);
                canvas.rect(self.cx - 4, self.seat_y - 6, 1, 3, hair);
                canvas.rect(self.cx + 3, self.seat_y - 6, 1, 3, hair);
            }
            _ => {
                // Short spiky hair.
                canvas.rect(self.cx - 3, self.seat_y - 8, 6, 2, hair);
                canvas.px(self.cx - 2, self.seat_y - 9, hair);
                canvas.px(self.cx + 1, self.seat_y - 9, hair);
            }
        }
    }

    fn draw_arms<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        outfit: Color,
        skin: Color,
    ) {
        // Animated cheering arms (raised high in joy, or clapping in front!).
        if self.arms_up {
            canvas.rect(self.cx - 6, self.seat_y - 7, 2, 6, outfit);
            canvas.rect(self.cx + 4, self.seat_y - 7, 2, 6, outfit);
            canvas.rect(self.cx - 6, self.seat_y - 9, 2, 2, skin);
            canvas.rect(self.cx + 4, self.seat_y - 9, 2, 2, skin);
        } else if self.clapping {
            canvas.rect(self.cx - 5, self.seat_y - 2, 2, 4, outfit);
            canvas.rect(self.cx + 3, self.seat_y - 2, 2, 4, outfit);
            canvas.rect(self.cx - 2, self.seat_y - 1, 4, 2, skin);
        } else {
            canvas.rect(self.cx - 5, self.seat_y - 1, 1, 5, outfit);
            canvas.rect(self.cx + 4, self.seat_y - 1, 1, 5, outfit);
        }
    }

    fn draw_prop<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        // Occasional charming circus spectator props: bobbing balloon, mini flag, or popcorn!
        if self.id % 7 == 1 {
            // Floating circus balloon bobbing gently above the right hand.
            let sway = Wave16::STANDARD.at((self.frame / 3 + self.id as u32) as usize) / 2;
            let bx = self.cx + 6 + sway;
            let by = self.seat_y - 17;
            let balloon = FESTIVE_COLORS[(self.id + 2) % FESTIVE_COLORS.len()];
            canvas.rect(self.cx + 5, self.seat_y - 11, 1, 5, TENT_CREAM_SHADE);
            canvas.rect(bx - 2, by - 2, 5, 5, balloon);
            canvas.rect(bx - 1, by - 3, 3, 7, balloon);
            canvas.px(bx - 1, by - 1, TENT_CREAM); // Gloss highlight
        } else if self.id % 7 == 4 {
            // Waving miniature circus pennant flag!
            let wave = if (self.frame / 3 + self.id as u32) % 2 == 0 {
                0
            } else {
                1
            };
            canvas.rect(self.cx - 7, self.seat_y - 14, 1, 8, TENT_CREAM);
            canvas.rect(self.cx - 6, self.seat_y - 14 + wave, 5, 3, TENT_GOLD);
            canvas.rect(self.cx - 4, self.seat_y - 13 + wave, 3, 1, TENT_RED);
        } else if self.id % 9 == 2 && !self.arms_up {
            // Striped popcorn bucket!
            canvas.rect(self.cx + 3, self.seat_y + 1, 4, 4, TENT_CREAM);
            canvas.rect(self.cx + 4, self.seat_y + 1, 1, 4, TENT_RED);
            canvas.rect(self.cx + 3, self.seat_y, 4, 1, TENT_GOLD);
        }
    }
}
