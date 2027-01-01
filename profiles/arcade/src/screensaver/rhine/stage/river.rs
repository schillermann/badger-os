//! Rhine river water with dynamic day/night shimmer & party-boat reflections, plus the foreground
//! wooden Rhine pier (*Steg am Rhein*) with pilings, mooring bollards & ropes, lowering gangway,
//! vintage pier lanterns, blue-and-white pier sign, and a waving Badger mascot.

use badger_compositor::{Color, Framebuffer};

use super::super::super::canvas::{lerp_color, scale_color, PixelCanvas, Wave16, VIRTUAL_WIDTH};
use super::super::{PierGuest, PierGuestMode, RhineScene, GANGWAY_MAX_OPEN, SHIP_WIDTH};
use super::ship::{GUEST_OUTFITS, HAIR_COLORS};

/// Daytime Rhine water bands (`y = 92..152`, 6 bands of 10 px).
const DAY_WATER: [Color; 6] = [
    Color::rgb(0x2A, 0x6E, 0xA8),
    Color::rgb(0x24, 0x66, 0x9E),
    Color::rgb(0x20, 0x5E, 0x94),
    Color::rgb(0x1C, 0x56, 0x8A),
    Color::rgb(0x18, 0x4E, 0x80),
    Color::rgb(0x14, 0x46, 0x74),
];

/// Sunset/dawn twilight Rhine water bands.
const TWILIGHT_WATER: [Color; 6] = [
    Color::rgb(0x88, 0x4E, 0x64),
    Color::rgb(0x6E, 0x40, 0x5E),
    Color::rgb(0x56, 0x36, 0x58),
    Color::rgb(0x42, 0x2E, 0x50),
    Color::rgb(0x32, 0x26, 0x48),
    Color::rgb(0x26, 0x20, 0x40),
];

/// Nighttime Rhine water bands.
const NIGHT_WATER: [Color; 6] = [
    Color::rgb(0x12, 0x1C, 0x36),
    Color::rgb(0x0E, 0x18, 0x30),
    Color::rgb(0x0C, 0x14, 0x2A),
    Color::rgb(0x0A, 0x12, 0x24),
    Color::rgb(0x08, 0x0E, 0x1E),
    Color::rgb(0x06, 0x0C, 0x18),
];

/// Shimmering Rhine river water rendered behind the party ship and pier.
pub(super) struct RhineWater<'a> {
    scene: &'a RhineScene,
}

impl<'a> RhineWater<'a> {
    pub(super) const fn new(scene: &'a RhineScene) -> Self {
        Self { scene }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let night = self.scene.night_factor();
        let twilight = self.scene.twilight_factor();
        let w = VIRTUAL_WIDTH as i32;

        for i in 0..6 {
            let base = lerp_color(DAY_WATER[i], NIGHT_WATER[i], night);
            let col = lerp_color(base, TWILIGHT_WATER[i], twilight);
            canvas.rect(0, 92 + (i as i32) * 10, w, 10, col);
        }

        // Shimmering sun or moon reflection column across the Rhine.
        let reflect_x = 160 + Wave16::GENTLE.at((self.scene.frame / 16) as usize) * 8;
        let reflect_col = if night > 140 {
            Color::rgb(0xA4, 0xBE, 0xE6)
        } else if twilight > 60 {
            Color::rgb(0xFF, 0xB8, 0x62)
        } else {
            Color::rgb(0x98, 0xD4, 0xF8)
        };
        for row in 0..14i32 {
            let y = 94 + row * 4;
            let half_w = 14 - (row / 2).min(10);
            let sway =
                Wave16::STANDARD.at((self.scene.frame / 3) as usize + (row as usize) * 2) / 2;
            canvas.rect(reflect_x - half_w + sway, y, half_w * 2, 1, reflect_col);
        }

        // Gentle downstream river ripples drifting left-to-right.
        let glint = lerp_color(
            lerp_color(
                Color::rgb(0x6E, 0xB2, 0xDC),
                Color::rgb(0x2A, 0x3C, 0x62),
                night,
            ),
            Color::rgb(0xE8, 0x98, 0x6A),
            twilight,
        );
        for i in 0..12i32 {
            let rx = ((i * 31 + (self.scene.frame as i32)) % (w - 16)) + 6;
            let ry = 96 + (i % 5) * 9;
            canvas.rect(rx, ry, 8, 1, glint);
        }

        // Colorful reflections of the party boat's string lights & portholes on the dark water!
        if self.scene.is_ship_visible() && self.scene.lights_on() {
            let sx = self.scene.ship_x();
            let party_cols = [
                Color::rgb(0xFF, 0x52, 0x8A),
                Color::rgb(0xFF, 0xD4, 0x48),
                Color::rgb(0x40, 0xE8, 0xFF),
                Color::rgb(0x74, 0xFF, 0x6A),
            ];
            for idx in 0..8i32 {
                let lx = sx + 22 + idx * 18;
                let col = party_cols[((idx as usize) + (self.scene.frame as usize / 6)) % 4];
                let dim = scale_color(col, 150);
                let sway = Wave16::GENTLE.at((self.scene.frame / 2) as usize + idx as usize);
                canvas.rect(lx + sway, 134, 8, 2, dim);
                canvas.rect(lx - sway, 138, 6, 1, scale_color(col, 100));
            }
        }
    }
}

/// Foreground wooden Rhine pier (*Steg am Rhein*) drawn in front of the river & ship waterline.
pub(super) struct RhinePier<'a> {
    scene: &'a RhineScene,
}

impl<'a> RhinePier<'a> {
    pub(super) const fn new(scene: &'a RhineScene) -> Self {
        Self { scene }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let night = self.scene.night_factor();
        let twilight = self.scene.twilight_factor();
        let w = VIRTUAL_WIDTH as i32;

        // Wooden pier pilings standing in the Rhine (`y = 138..154`).
        let piling_col = lerp_color(
            lerp_color(
                Color::rgb(0x52, 0x36, 0x22),
                Color::rgb(0x1E, 0x16, 0x18),
                night,
            ),
            Color::rgb(0x44, 0x2A, 0x24),
            twilight,
        );
        let foam = lerp_color(
            Color::rgb(0xD8, 0xEE, 0xF8),
            Color::rgb(0x4A, 0x62, 0x84),
            night,
        );
        for px in [18, 66, 114, 162, 210, 258, 302] {
            canvas.rect(px, 138, 7, 14, piling_col);
            let ripple =
                Wave16::GENTLE.at((self.scene.frame / 4) as usize + (px as usize / 16)) / 2;
            canvas.rect(px - 2 + ripple, 143, 11, 1, foam);
        }

        // Main wooden pier deck (`y = 144..180`).
        let deck_base = lerp_color(
            lerp_color(
                Color::rgb(0x8A, 0x5E, 0x3B),
                Color::rgb(0x32, 0x24, 0x22),
                night,
            ),
            Color::rgb(0x74, 0x48, 0x34),
            twilight,
        );
        let deck_hi = lerp_color(
            lerp_color(
                Color::rgb(0xA4, 0x74, 0x4C),
                Color::rgb(0x42, 0x30, 0x2C),
                night,
            ),
            Color::rgb(0x8E, 0x5A, 0x3E),
            twilight,
        );
        let plank_seam = scale_color(deck_base, 170);

        canvas.rect(0, 144, w, 3, deck_hi);
        canvas.rect(0, 147, w, 33, deck_base);

        // Horizontal plank grooves and vertical plank joints.
        for row in 0..5 {
            let py = 152 + row * 6;
            canvas.rect(0, py, w, 1, plank_seam);
            let offset = (row % 2) * 18;
            for x in (offset..w).step_by(36) {
                canvas.rect(x, py - 5, 1, 5, plank_seam);
            }
        }

        // Warm golden light pools on the pier planks when pier lanterns are lit at dusk/night.
        if self.scene.lights_on() {
            let glow = Color::rgb(0x7E, 0x5A, 0x2E);
            let glow_inner = Color::rgb(0xA8, 0x7E, 0x3E);
            for lx in [24, 296] {
                canvas.rect(lx - 22, 148, 44, 24, glow);
                canvas.rect(lx - 12, 152, 24, 14, glow_inner);
            }
        }

        // Mooring bollards (Poller) at x = 88 and x = 228.
        let bollard = lerp_color(
            Color::rgb(0x44, 0x4A, 0x54),
            Color::rgb(0x22, 0x28, 0x34),
            night,
        );
        let bollard_hi = lerp_color(
            Color::rgb(0x72, 0x7A, 0x86),
            Color::rgb(0x3A, 0x42, 0x52),
            night,
        );
        for bx in [88, 228] {
            canvas.rect(bx - 3, 142, 7, 5, bollard);
            canvas.rect(bx - 4, 140, 9, 2, bollard_hi);
        }

        // Taut mooring ropes tied from ship bow/stern to the bollards when docked!
        if self.scene.is_ship_docked() {
            let rope = lerp_color(
                Color::rgb(0xD8, 0xC2, 0x8E),
                Color::rgb(0x8A, 0x7A, 0x5C),
                night,
            );
            for step in 0..10 {
                canvas.px(88 + step, 141 - step, rope);
                canvas.px(228 - step, 141 - step, rope);
            }
        }

        // Wooden gangway (Landungsbrücke) lowering from the party boat onto the pier!
        let gw = i32::from(self.scene.gangway_open());
        if gw > 0 {
            let gx = 148;
            let len = (gw * 18) / i32::from(GANGWAY_MAX_OPEN);
            let gw_wood = lerp_color(
                Color::rgb(0xB8, 0x88, 0x54),
                Color::rgb(0x5E, 0x46, 0x34),
                night,
            );
            let gw_rail = lerp_color(
                Color::rgb(0xE8, 0xEE, 0xF4),
                Color::rgb(0x8A, 0x98, 0xAE),
                night,
            );
            canvas.rect(gx, 130, 22, len, gw_wood);
            canvas.rect(gx, 128, 2, len + 2, gw_rail);
            canvas.rect(gx + 20, 128, 2, len + 2, gw_rail);
            for slat in (2..len).step_by(3) {
                canvas.rect(gx + 2, 130 + slat, 18, 1, plank_seam);
            }
        }

        // Classic blue-and-white German Rhine pier sign ("RHEIN") on the left edge (`x = 58`).
        self.draw_pier_sign(canvas, 56, 134, night);

        // Vintage wrought-iron pier lanterns at left (`x = 24`) and right (`x = 296`).
        self.draw_pier_lantern(canvas, 24, night);
        self.draw_pier_lantern(canvas, 296, night);

        // Cheerful Badger mascot waving on the pier (`x = 42, y = 160`)!
        self.draw_pier_badger(canvas, 42, 160, night);

        // Waiting & celebrating-while-boarding partygoers on the pier and gangway!
        self.draw_pier_guests(canvas, night);

        // Subtle pier foreground railing posts along the bottom edge.
        let rail_col = lerp_color(
            Color::rgb(0x5E, 0x40, 0x2A),
            Color::rgb(0x20, 0x18, 0x1A),
            night,
        );
        canvas.rect(0, 174, w, 2, rail_col);
        for x in (10..w).step_by(30) {
            canvas.rect(x, 170, 3, 10, rail_col);
        }

        // Suppress unused import warning when SHIP_WIDTH is used for alignment reference.
        let _ = SHIP_WIDTH;
    }

    fn draw_pier_sign<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        x: i32,
        y: i32,
        night: u16,
    ) {
        let post = lerp_color(
            Color::rgb(0x5A, 0x62, 0x6E),
            Color::rgb(0x26, 0x2C, 0x3A),
            night,
        );
        let board = lerp_color(
            Color::rgb(0x1E, 0x52, 0x9C),
            Color::rgb(0x14, 0x2E, 0x5E),
            night,
        );
        let trim = lerp_color(
            Color::rgb(0xF0, 0xF4, 0xFA),
            Color::rgb(0x9A, 0xA8, 0xC0),
            night,
        );
        canvas.rect(x + 8, y + 8, 2, 14, post);
        canvas.rect(x, y, 18, 9, trim);
        canvas.rect(x + 1, y + 1, 16, 7, board);
        // Tiny pixel lettering bars ("RHEIN" emblem) + anchor dot
        canvas.rect(x + 3, y + 3, 2, 3, trim);
        canvas.rect(x + 6, y + 3, 2, 3, trim);
        canvas.rect(x + 9, y + 3, 2, 3, trim);
        canvas.rect(x + 12, y + 3, 3, 1, trim);
        canvas.rect(x + 12, y + 5, 3, 1, trim);
    }

    fn draw_pier_lantern<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        x: i32,
        night: u16,
    ) {
        let iron = lerp_color(
            Color::rgb(0x2E, 0x34, 0x3E),
            Color::rgb(0x14, 0x18, 0x22),
            night,
        );
        // Post rising from pier deck `y = 160` up to lantern head `y = 116`.
        canvas.rect(x - 1, 122, 3, 38, iron);
        canvas.rect(x - 3, 158, 7, 3, iron);
        // Lantern cap & base
        canvas.rect(x - 4, 114, 9, 2, iron);
        canvas.rect(x - 2, 112, 5, 2, iron);
        canvas.rect(x - 3, 122, 7, 2, iron);

        if self.scene.lights_on() {
            let flicker = if (self.scene.frame / 5) % 4 == 0 {
                Color::rgb(0xFF, 0xEE, 0x9C)
            } else {
                Color::rgb(0xFF, 0xD8, 0x6E)
            };
            // Warm glowing halo around the glass lantern!
            canvas.rect(x - 7, 113, 15, 11, Color::rgb(0x6C, 0x4E, 0x28));
            canvas.rect(x - 5, 115, 11, 8, Color::rgb(0xB4, 0x82, 0x38));
            canvas.rect(x - 3, 116, 7, 6, flicker);
            canvas.rect(x - 1, 117, 3, 4, Color::rgb(0xFF, 0xFA, 0xDC));
        } else {
            canvas.rect(x - 3, 116, 7, 6, Color::rgb(0xC6, 0xDC, 0xEC));
            canvas.rect(x - 1, 117, 3, 4, Color::rgb(0xE8, 0xF4, 0xFC));
        }
    }

    fn draw_pier_badger<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        x: i32,
        feet_y: i32,
        night: u16,
    ) {
        let excited = self.scene.is_ship_visible();
        let bounce = if excited {
            (Wave16::STANDARD.at((self.scene.frame / 2) as usize) / 3).min(0)
        } else {
            0
        };
        let fy = feet_y + bounce;

        let fur_dark = lerp_color(
            Color::rgb(0x28, 0x2C, 0x34),
            Color::rgb(0x16, 0x1A, 0x24),
            night,
        );
        let fur_light = lerp_color(
            Color::rgb(0xE8, 0xEA, 0xF0),
            Color::rgb(0xA4, 0xAE, 0xC2),
            night,
        );
        let jacket = lerp_color(
            Color::rgb(0xD8, 0x38, 0x48),
            Color::rgb(0x98, 0x28, 0x3C),
            night,
        );
        let cap = lerp_color(
            Color::rgb(0x1E, 0x4C, 0x8E),
            Color::rgb(0x18, 0x34, 0x66),
            night,
        );

        // Feet & legs
        canvas.rect(x - 3, fy - 3, 2, 3, fur_dark);
        canvas.rect(x + 1, fy - 3, 2, 3, fur_dark);
        // Body (festive red captain/sailor vest)
        canvas.rect(x - 4, fy - 9, 8, 6, jacket);
        canvas.rect(x - 1, fy - 9, 2, 6, fur_light);
        // Waving arm when the party boat is on the Rhine!
        let wave_up = excited && ((self.scene.frame / 3) & 1) == 0;
        if wave_up {
            canvas.rect(x + 4, fy - 12, 2, 5, fur_dark);
        } else {
            canvas.rect(x + 4, fy - 8, 2, 4, fur_dark);
        }
        canvas.rect(x - 6, fy - 8, 2, 4, fur_dark);
        // Iconic black-and-white striped Badger head
        canvas.rect(x - 4, fy - 15, 8, 6, fur_light);
        canvas.rect(x - 3, fy - 15, 2, 5, fur_dark);
        canvas.rect(x + 1, fy - 15, 2, 5, fur_dark);
        // Cute sailor cap
        canvas.rect(x - 4, fy - 17, 8, 2, cap);
        canvas.rect(x - 2, fy - 18, 4, 1, fur_light);
    }

    fn draw_pier_guests<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, night: u16) {
        for &guest in self.scene.pier_guests() {
            if guest.is_visible_on_pier() {
                self.draw_single_pier_guest(canvas, guest, night);
            }
        }
    }

    fn draw_single_pier_guest<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        guest: PierGuest,
        night: u16,
    ) {
        let x = guest.x();
        let phase = ((self.scene.frame / 2) as usize).wrapping_add(guest.dance_phase() as usize);
        let celebrating = matches!(guest.mode(), PierGuestMode::Boarding { .. });
        let excited_waiting =
            matches!(guest.mode(), PierGuestMode::WaitingOnPier) && self.scene.is_ship_visible();
        let walking = matches!(
            guest.mode(),
            PierGuestMode::WalkingToPier | PierGuestMode::Boarding { .. }
        );

        let bounce = if celebrating {
            if (phase & 3) == 0 {
                -2
            } else if (phase & 1) == 0 {
                -1
            } else {
                0
            }
        } else if excited_waiting && (phase & 3) == 0 {
            -1
        } else {
            0
        };
        let fy = guest.y() + bounce;

        let (shirt_day, pants_day) =
            GUEST_OUTFITS[guest.palette_idx() as usize % GUEST_OUTFITS.len()];
        let shirt = lerp_color(shirt_day, scale_color(shirt_day, 200), night);
        let pants = lerp_color(pants_day, scale_color(pants_day, 155), night);
        let skin = lerp_color(
            Color::rgb(0xF2, 0xC2, 0x9C),
            Color::rgb(0xC2, 0x94, 0x76),
            night,
        );
        let hair = HAIR_COLORS[guest.hair_style() as usize % HAIR_COLORS.len()];

        // Ground shadow on wooden planks / gangway
        canvas.rect(x - 3, guest.y() - 1, 7, 1, Color::rgb(0x1E, 0x16, 0x14));

        // Animated legs (walking stride or standing ready)
        let stride = if walking && (phase & 2) == 0 { 1 } else { 0 };
        canvas.rect(x - 2, fy - 4, 2, 4 - stride, pants);
        canvas.rect(x + 1, fy - 4 + stride, 2, 4 - stride, pants);

        // Torso
        canvas.rect(x - 2, fy - 9, 5, 5, shirt);

        // Arms: celebrating wildly while boarding, waving excitedly as the ship arrives, or relaxed!
        if celebrating {
            let arms_mode = (phase / 2) & 3;
            match arms_mode {
                0 => {
                    canvas.rect(x - 4, fy - 14, 2, 5, skin);
                    canvas.rect(x + 3, fy - 14, 2, 5, skin);
                }
                1 => {
                    canvas.rect(x - 4, fy - 13, 2, 4, skin);
                    canvas.rect(x + 3, fy - 10, 2, 4, skin);
                }
                2 => {
                    canvas.rect(x - 4, fy - 10, 2, 4, skin);
                    canvas.rect(x + 3, fy - 13, 2, 4, skin);
                }
                _ => {
                    canvas.rect(x - 5, fy - 11, 3, 2, skin);
                    canvas.rect(x + 3, fy - 11, 3, 2, skin);
                }
            }
        } else if excited_waiting {
            let wave_up = (phase & 2) == 0;
            canvas.rect(x - 4, fy - 8, 2, 4, skin);
            canvas.rect(x + 3, if wave_up { fy - 13 } else { fy - 9 }, 2, 4, skin);
        } else {
            canvas.rect(x - 4, fy - 8 + stride, 2, 4, skin);
            canvas.rect(x + 3, fy - 8 + (1 - stride), 2, 4, skin);
        }

        // Head & hair
        canvas.rect(x - 2, fy - 13, 5, 4, skin);
        canvas.rect(x - 2, fy - 14, 5, 2, hair);
    }
}
