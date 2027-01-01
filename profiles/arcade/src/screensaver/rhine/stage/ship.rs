//! Festive Rhine party boat (*Rhein-Partyschiff*) with gently bobbing multi-deck hull, glowing
//! cabin portholes, glass wheelhouse, smoking funnel ([`RisingPuff`]), overhead colorful string
//! lights (*Lichterkette*), night party spotlights, dancing deck guests, DJ booth, and confetti.

use badger_compositor::{Color, Framebuffer};

use super::super::super::canvas::{lerp_color, scale_color, PixelCanvas, Wave16};
use super::super::{DeckGuest, RhineScene, ShipPhase, SHIP_WIDTH};

/// Rotating hull accent stripe colors so each visiting party ship feels fresh.
const HULL_ACCENTS: [Color; 4] = [
    Color::rgb(0x1E, 0x66, 0xC8), // Royal Rhine Blue
    Color::rgb(0xD8, 0x36, 0x52), // Carnival Crimson
    Color::rgb(0x18, 0x9C, 0x84), // River Emerald
    Color::rgb(0xE8, 0x8E, 0x24), // Sunset Gold
];

/// Colorful summer/party outfits `(shirt, pants)` shared between pier and deck dancers.
pub(super) const GUEST_OUTFITS: [(Color, Color); 8] = [
    (Color::rgb(0xFF, 0x4A, 0x7A), Color::rgb(0x2A, 0x3A, 0x66)),
    (Color::rgb(0x36, 0xD2, 0xF0), Color::rgb(0x32, 0x38, 0x4E)),
    (Color::rgb(0xFF, 0xCA, 0x3A), Color::rgb(0x46, 0x32, 0x60)),
    (Color::rgb(0x52, 0xE0, 0x76), Color::rgb(0x26, 0x42, 0x52)),
    (Color::rgb(0xFF, 0x7E, 0x36), Color::rgb(0x2E, 0x34, 0x48)),
    (Color::rgb(0xB8, 0x66, 0xFF), Color::rgb(0x2C, 0x2E, 0x46)),
    (Color::rgb(0xF6, 0x5A, 0xA8), Color::rgb(0x3A, 0x44, 0x5E)),
    (Color::rgb(0x4A, 0x9C, 0xFF), Color::rgb(0x36, 0x30, 0x44)),
];

/// Hair & hat accent colors shared between pier and deck dancers.
pub(super) const HAIR_COLORS: [Color; 5] = [
    Color::rgb(0x38, 0x24, 0x18),
    Color::rgb(0xE6, 0xB8, 0x4A),
    Color::rgb(0x7A, 0x38, 0x24),
    Color::rgb(0x1E, 0x20, 0x2A),
    Color::rgb(0xC8, 0x66, 0x36),
];

/// Neon party string-light & confetti colors.
const PARTY_LIGHTS: [Color; 6] = [
    Color::rgb(0xFF, 0x42, 0x86),
    Color::rgb(0xFF, 0xD6, 0x40),
    Color::rgb(0x38, 0xEC, 0xFF),
    Color::rgb(0x6C, 0xFF, 0x68),
    Color::rgb(0xFF, 0x88, 0x38),
    Color::rgb(0xC8, 0x68, 0xFF),
];

/// Rhine party boat rendered on the river behind the foreground wooden pier.
pub(super) struct PartyShip<'a> {
    scene: &'a RhineScene,
}

impl<'a> PartyShip<'a> {
    pub(super) const fn new(scene: &'a RhineScene) -> Self {
        Self { scene }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        if !self.scene.is_ship_visible() {
            return;
        }

        let night = self.scene.night_factor();
        let sx = self.scene.ship_x();
        let bob = Wave16::GENTLE.at((self.scene.frame / 5) as usize) / 3;

        // Sweeping night-time party beams rising into the sky behind the deck!
        if self.scene.lights_on() {
            self.draw_party_spotlights(canvas, sx, bob);
        }

        // Rising funnel smoke puffs (shared `RisingPuff` building block).
        let smoke_base = lerp_color(
            Color::rgb(0xE6, 0xEC, 0xF4),
            Color::rgb(0x72, 0x80, 0xA2),
            night,
        );
        for puff in self.scene.funnel_puffs() {
            puff.draw(canvas, smoke_base, 24);
        }

        self.draw_hull_and_bridge(canvas, sx, bob, night);
        self.draw_deck_dj_booth(canvas, sx, bob, night);
        self.draw_deck_guests(canvas, sx, bob, night);
        self.draw_string_lights_and_railing(canvas, sx, bob, night);
        self.draw_wake_foam(canvas, sx, bob, night);
        self.draw_confetti(canvas);
    }

    fn draw_party_spotlights<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        sx: i32,
        bob: i32,
    ) {
        let sway_l = Wave16::STANDARD.at((self.scene.frame / 3) as usize) * 4;
        let sway_r = Wave16::STANDARD.at((self.scene.frame / 3) as usize + 8) * 4;
        let col_l = scale_color(Color::rgb(0xFF, 0x4E, 0xA8), 92);
        let col_r = scale_color(Color::rgb(0x40, 0xE6, 0xFF), 92);

        for step in 0..16i32 {
            let y = 92 + bob - step * 3;
            let w = 4 + step / 2;
            let xl = sx + 56 + (sway_l * step) / 14;
            let xr = sx + 106 + (sway_r * step) / 14;
            canvas.rect(xl - w / 2, y, w, 3, col_l);
            canvas.rect(xr - w / 2, y, w, 3, col_r);
        }
    }

    fn draw_hull_and_bridge<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        sx: i32,
        bob: i32,
        night: u16,
    ) {
        let hull_white = lerp_color(
            Color::rgb(0xF4, 0xF6, 0xFA),
            Color::rgb(0x7C, 0x8C, 0xAE),
            night,
        );
        let hull_shade = lerp_color(
            Color::rgb(0xCC, 0xD4, 0xE2),
            Color::rgb(0x4E, 0x5A, 0x76),
            night,
        );
        let accent_day = HULL_ACCENTS[self.scene.hull_accent_idx() as usize % HULL_ACCENTS.len()];
        let accent = lerp_color(accent_day, scale_color(accent_day, 175), night);
        let waterline = lerp_color(
            Color::rgb(0xC2, 0x2A, 0x36),
            Color::rgb(0x5E, 0x1A, 0x26),
            night,
        );

        // Funnel at stern (`sx + 36, y = 84..102`).
        canvas.rect(sx + 36, 86 + bob, 11, 14, hull_white);
        canvas.rect(sx + 36, 84 + bob, 11, 4, waterline);
        canvas.rect(sx + 36, 91 + bob, 11, 2, accent);

        // Lower cabin superstructure (`y = 110..126`).
        canvas.rect(sx + 10, 110 + bob, SHIP_WIDTH - 24, 16, hull_white);
        // Sleek angled riverboat bow on the right.
        canvas.rect(sx + SHIP_WIDTH - 14, 114 + bob, 8, 12, hull_white);
        canvas.rect(sx + SHIP_WIDTH - 6, 118 + bob, 6, 8, hull_white);
        // Rounded stern curve on the left.
        canvas.rect(sx + 4, 114 + bob, 6, 12, hull_shade);

        // Main hull accent stripe & waterline (`y = 124..133`).
        canvas.rect(sx + 6, 124 + bob, SHIP_WIDTH - 10, 3, accent);
        canvas.rect(sx + 8, 127 + bob, SHIP_WIDTH - 14, 3, hull_shade);
        canvas.rect(sx + 10, 130 + bob, SHIP_WIDTH - 18, 3, waterline);

        // Cabin windows / portholes along the main deck (`y = 114..120`).
        let win_day = Color::rgb(0x42, 0x7A, 0xA8);
        let win_night = Color::rgb(0xFF, 0xDC, 0x76);
        let win_col = if self.scene.lights_on() {
            win_night
        } else {
            win_day
        };
        let win_frame = lerp_color(
            Color::rgb(0x6E, 0x7C, 0x90),
            Color::rgb(0x36, 0x40, 0x56),
            night,
        );
        for idx in 0..9i32 {
            let wx = sx + 18 + idx * 14;
            canvas.rect(wx - 1, 113 + bob, 9, 7, win_frame);
            canvas.rect(wx, 114 + bob, 7, 5, win_col);
            // Party glow inside cabin windows at night
            if self.scene.lights_on() && ((idx as u32 + self.scene.frame / 6) % 3 == 0) {
                canvas.rect(wx + 1, 115 + bob, 3, 3, Color::rgb(0xFF, 0x78, 0xB8));
            }
        }

        // Glass wheelhouse / captain's bridge at the bow (`sx + 132..158`, `y = 95..110`).
        canvas.rect(sx + 132, 95 + bob, 24, 15, hull_white);
        canvas.rect(sx + 130, 93 + bob, 28, 3, accent);
        let glass = if self.scene.lights_on() {
            Color::rgb(0x6C, 0xB4, 0xD8)
        } else {
            Color::rgb(0x52, 0x98, 0xCC)
        };
        canvas.rect(sx + 135, 98 + bob, 19, 7, glass);
        // Captain silhouette at the wheel!
        canvas.rect(sx + 144, 100 + bob, 4, 5, Color::rgb(0x1E, 0x28, 0x3C));
        canvas.rect(sx + 143, 98 + bob, 6, 2, hull_white);

        // Bow mast & green starboard / red port navigation lights.
        canvas.rect(sx + 158, 92 + bob, 2, 22, hull_shade);
        canvas.rect(sx + 157, 92 + bob, 4, 2, Color::rgb(0x46, 0xFF, 0x78));
        canvas.rect(sx + 14, 94 + bob, 2, 18, hull_shade);
        canvas.rect(sx + 13, 94 + bob, 4, 2, Color::rgb(0xFF, 0x48, 0x52));
    }

    fn draw_deck_dj_booth<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        sx: i32,
        bob: i32,
        night: u16,
    ) {
        let bx = sx + 74;
        let by = 102 + bob;
        let booth_col = lerp_color(
            Color::rgb(0x28, 0x2E, 0x42),
            Color::rgb(0x16, 0x1A, 0x2A),
            night,
        );
        canvas.rect(bx, by, 14, 8, booth_col);
        // Pulsing neon equalizer bars on the front of the deck DJ console!
        for bar in 0..4i32 {
            let phase = ((self.scene.frame / 2) as usize + bar as usize * 3) & 15;
            let h = 2 + (Wave16::STANDARD.at(phase).abs() / 2);
            let col = PARTY_LIGHTS
                [((bar as usize) + (self.scene.frame as usize / 8)) % PARTY_LIGHTS.len()];
            canvas.rect(bx + 2 + bar * 3, by + 7 - h, 2, h, col);
        }
    }

    fn draw_deck_guests<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        sx: i32,
        bob: i32,
        night: u16,
    ) {
        let deck_y = 110 + bob;
        for &guest in self.scene.guests() {
            self.draw_single_guest(canvas, sx + guest.rel_x(), deck_y, guest, night);
        }
        for &guest in self.scene.boarded_deck_guests() {
            self.draw_single_guest(canvas, sx + guest.rel_x(), deck_y, guest, night);
        }
    }

    fn draw_single_guest<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        x: i32,
        feet_y: i32,
        guest: DeckGuest,
        night: u16,
    ) {
        let phase = ((self.scene.frame / 2) as usize).wrapping_add(guest.dance_phase() as usize);
        let bounce = if (phase & 3) == 0 {
            -2
        } else if (phase & 1) == 0 {
            -1
        } else {
            0
        };
        let fy = feet_y + bounce;

        if guest.is_badger() {
            // Party Badger dancing on the upper deck with raised paws!
            let fur_dark = Color::rgb(0x26, 0x2A, 0x34);
            let fur_light = Color::rgb(0xEC, 0xEE, 0xF4);
            let shirt = Color::rgb(0xFF, 0x52, 0x86);
            canvas.rect(x - 2, fy - 3, 2, 3, fur_dark);
            canvas.rect(x + 1, fy - 3, 2, 3, fur_dark);
            canvas.rect(x - 3, fy - 8, 7, 5, shirt);
            canvas.rect(x - 3, fy - 13, 7, 5, fur_light);
            canvas.rect(x - 2, fy - 13, 2, 4, fur_dark);
            canvas.rect(x + 1, fy - 13, 2, 4, fur_dark);
            // Raised dancing arms!
            let left_up = (phase & 2) == 0;
            canvas.rect(
                x - 5,
                if left_up { fy - 12 } else { fy - 8 },
                2,
                4,
                fur_dark,
            );
            canvas.rect(
                x + 4,
                if !left_up { fy - 12 } else { fy - 8 },
                2,
                4,
                fur_dark,
            );
            return;
        }

        let (shirt_day, pants_day) =
            GUEST_OUTFITS[guest.palette_idx() as usize % GUEST_OUTFITS.len()];
        let shirt = lerp_color(shirt_day, scale_color(shirt_day, 210), night);
        let pants = lerp_color(pants_day, scale_color(pants_day, 160), night);
        let skin = lerp_color(
            Color::rgb(0xF2, 0xC2, 0x9C),
            Color::rgb(0xC6, 0x9A, 0x7C),
            night,
        );
        let hair = HAIR_COLORS[guest.hair_style() as usize % HAIR_COLORS.len()];

        // Legs stepping to the beat
        let step_shift = if (phase & 2) == 0 { 1 } else { 0 };
        canvas.rect(x - 2, fy - 4, 2, 4, pants);
        canvas.rect(x + 1, fy - 4 + step_shift, 2, 4 - step_shift, pants);

        // Torso
        canvas.rect(x - 2, fy - 9, 5, 5, shirt);

        // Dancing arms raised in celebration!
        let arms_mode = (phase / 2) & 3;
        match arms_mode {
            0 => {
                // Both hands in the air!
                canvas.rect(x - 4, fy - 13, 2, 5, skin);
                canvas.rect(x + 3, fy - 13, 2, 5, skin);
            }
            1 => {
                // Left hand up, right swaying
                canvas.rect(x - 4, fy - 12, 2, 4, skin);
                canvas.rect(x + 3, fy - 8, 2, 3, skin);
            }
            2 => {
                // Right hand up, left swaying
                canvas.rect(x - 4, fy - 8, 2, 3, skin);
                canvas.rect(x + 3, fy - 12, 2, 4, skin);
            }
            _ => {
                // Wide party wave!
                canvas.rect(x - 5, fy - 10, 3, 2, skin);
                canvas.rect(x + 3, fy - 10, 3, 2, skin);
            }
        }

        // Head & hair
        canvas.rect(x - 2, fy - 13, 5, 4, skin);
        canvas.rect(x - 2, fy - 14, 5, 2, hair);
    }

    fn draw_string_lights_and_railing<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        sx: i32,
        bob: i32,
        night: u16,
    ) {
        let rail = lerp_color(
            Color::rgb(0xEC, 0xF0, 0xF6),
            Color::rgb(0x88, 0x98, 0xB8),
            night,
        );
        // Open upper sun deck safety railing (`y = 105..110`).
        canvas.rect(sx + 16, 105 + bob, 116, 1, rail);
        for post in (18..=130).step_by(14) {
            canvas.rect(sx + post, 105 + bob, 1, 5, rail);
        }

        // Festive party string lights (Lichterkette) draped from stern pole to bridge!
        let wire = lerp_color(
            Color::rgb(0x46, 0x4E, 0x5C),
            Color::rgb(0x28, 0x30, 0x44),
            night,
        );
        let bulb_count = 11i32;
        for i in 0..bulb_count {
            let bx = sx + 18 + i * 11;
            let sag = 4 - ((i - 5).abs() * 4) / 5;
            let by = 89 + bob + sag;
            canvas.rect(bx - 5, by, 11, 1, wire);

            let color =
                PARTY_LIGHTS[((i as usize) + (self.scene.frame as usize / 6)) % PARTY_LIGHTS.len()];
            if self.scene.lights_on() {
                // Bright glowing halo at dusk and night!
                canvas.rect(bx - 2, by, 5, 4, scale_color(color, 130));
                canvas.rect(bx - 1, by + 1, 3, 2, color);
                canvas.px(bx, by + 1, Color::rgb(0xFF, 0xFE, 0xF0));
            } else {
                canvas.rect(bx - 1, by + 1, 3, 2, color);
            }
        }
    }

    fn draw_wake_foam<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        sx: i32,
        bob: i32,
        night: u16,
    ) {
        let foam = lerp_color(
            Color::rgb(0xE6, 0xF6, 0xFF),
            Color::rgb(0x5A, 0x76, 0x9C),
            night,
        );
        let moving = matches!(
            self.scene.ship_phase(),
            ShipPhase::Approaching { .. } | ShipPhase::Departing { .. }
        );
        // Subtle hull waterline shimmer
        for i in 0..8i32 {
            let wx = sx + 14 + i * 20 + ((self.scene.frame as i32 / 2) % 6);
            canvas.rect(wx, 133 + bob, 10, 1, foam);
        }
        // Longer foamy wake trailing behind the stern while cruising!
        if moving {
            let phase = (self.scene.frame as i32) % 6;
            canvas.rect(sx - 18 + phase, 131 + bob, 24, 2, foam);
            canvas.rect(sx - 30 + phase, 133 + bob, 18, 1, scale_color(foam, 190));
        }
    }

    fn draw_confetti<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        for &mote in self.scene.confetti() {
            let col = PARTY_LIGHTS[mote.color_idx() as usize % PARTY_LIGHTS.len()];
            canvas.rect(mote.x(), mote.y(), 2, 1, col);
        }
    }
}
