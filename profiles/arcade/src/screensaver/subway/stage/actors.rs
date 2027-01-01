//! Foreground animated U-Bahn platform characters:
//! - [`PlatformCrowd`]: depth-sorted commuters walking onto the platform, dancing energetically
//!   around the pulsing boombox (including occasional Badger mascot commuters), and boarding the
//!   open U-Bahn train doors, plus floating musical notes during the party
//! - [`StationAttendant`]: the uniformed railway attendant (*Bahnbediensteter* / *Zugabfertiger*)
//!   wearing a red-banded peaked cap (*Dienstmütze*) who holds up the round white-and-green
//!   departure paddle (*Abfahrtsstab*) when the U-Bahn is cleared to depart.

use badger_compositor::{Color, Framebuffer};

use crate::screensaver::canvas::{PixelCanvas, Wave16, VIRTUAL_WIDTH};

use super::super::{
    AttendantPose, GuestMode, PlatformGuest, ATTENDANT_FEET_Y, ATTENDANT_X, BOOMBOX_X, BOOMBOX_Y,
    MAX_GUESTS,
};

/// Vibrant urban streetwear jacket/shirt palettes `(primary, accent, pants, skin, hair)`.
#[derive(Clone, Copy)]
struct GuestStyle {
    jacket: Color,
    accent: Color,
    pants: Color,
    skin: Color,
    hair: Color,
}

const GUEST_STYLES: [GuestStyle; 8] = [
    GuestStyle {
        jacket: Color::rgb(0xFF, 0x36, 0x86),
        accent: Color::rgb(0xFF, 0xDC, 0x38),
        pants: Color::rgb(0x22, 0x34, 0x62),
        skin: Color::rgb(0xF4, 0xC4, 0x9C),
        hair: Color::rgb(0x2A, 0x1A, 0x14),
    },
    GuestStyle {
        jacket: Color::rgb(0x16, 0xC8, 0xF0),
        accent: Color::rgb(0xF4, 0xF8, 0xFF),
        pants: Color::rgb(0x24, 0x28, 0x3A),
        skin: Color::rgb(0xC6, 0x84, 0x56),
        hair: Color::rgb(0x1C, 0x16, 0x22),
    },
    GuestStyle {
        jacket: Color::rgb(0xFF, 0xB8, 0x24),
        accent: Color::rgb(0x22, 0x28, 0x3E),
        pants: Color::rgb(0x30, 0x58, 0x98),
        skin: Color::rgb(0xF0, 0xBC, 0x96),
        hair: Color::rgb(0xC8, 0x46, 0x26),
    },
    GuestStyle {
        jacket: Color::rgb(0x32, 0xD8, 0x7A),
        accent: Color::rgb(0x18, 0x24, 0x36),
        pants: Color::rgb(0x28, 0x2A, 0x44),
        skin: Color::rgb(0x8D, 0x56, 0x36),
        hair: Color::rgb(0x18, 0x14, 0x1E),
    },
    GuestStyle {
        jacket: Color::rgb(0xA4, 0x4C, 0xF2),
        accent: Color::rgb(0x46, 0xF0, 0xFF),
        pants: Color::rgb(0x1E, 0x26, 0x3C),
        skin: Color::rgb(0xF6, 0xC8, 0xA4),
        hair: Color::rgb(0xF0, 0xCC, 0x44),
    },
    GuestStyle {
        jacket: Color::rgb(0xF2, 0x58, 0x32),
        accent: Color::rgb(0xFF, 0xEC, 0x82),
        pants: Color::rgb(0x24, 0x3A, 0x5E),
        skin: Color::rgb(0xD8, 0x9C, 0x70),
        hair: Color::rgb(0x36, 0x22, 0x18),
    },
    GuestStyle {
        jacket: Color::rgb(0x2A, 0x78, 0xF0),
        accent: Color::rgb(0xFF, 0x56, 0x9C),
        pants: Color::rgb(0x1E, 0x22, 0x34),
        skin: Color::rgb(0xF2, 0xC0, 0x9A),
        hair: Color::rgb(0x48, 0x2C, 0x1E),
    },
    GuestStyle {
        jacket: Color::rgb(0xE8, 0x34, 0x4E),
        accent: Color::rgb(0xF6, 0xF8, 0xFC),
        pants: Color::rgb(0x2C, 0x38, 0x58),
        skin: Color::rgb(0xB4, 0x74, 0x4C),
        hair: Color::rgb(0x20, 0x18, 0x24),
    },
];

/// Depth-sorted commuters walking, dancing, and boarding on the U-Bahn platform.
pub(super) struct PlatformCrowd<'a> {
    frame: u32,
    guests: &'a [PlatformGuest; MAX_GUESTS],
    boombox_on_floor: bool,
    party_live: bool,
    accent: Color,
}

impl<'a> PlatformCrowd<'a> {
    pub(super) const fn new(
        frame: u32,
        guests: &'a [PlatformGuest; MAX_GUESTS],
        boombox_on_floor: bool,
        party_live: bool,
        accent: Color,
    ) -> Self {
        Self {
            frame,
            guests,
            boombox_on_floor,
            party_live,
            accent,
        }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        // Stable back-to-front depth sort by feet Y coordinate (fixed size 6, zero-heap).
        let mut order: [usize; MAX_GUESTS] = [0, 1, 2, 3, 4, 5];
        for i in 1..MAX_GUESTS {
            let key = order[i];
            let key_y = self.guests[key].y();
            let mut j = i;
            while j > 0 && self.guests[order[j - 1]].y() > key_y {
                order[j] = order[j - 1];
                j -= 1;
            }
            order[j] = key;
        }

        for idx in order {
            let guest = self.guests[idx];
            if !guest.is_on_platform() {
                continue;
            }
            let x = guest.x();
            if x < -14 || x > VIRTUAL_WIDTH as i32 + 14 {
                continue;
            }
            if guest.is_badger() {
                self.draw_badger_commuter(canvas, guest);
            } else {
                self.draw_human_commuter(canvas, guest);
            }
        }

        if self.party_live {
            self.draw_floating_notes(canvas);
        }
    }

    fn draw_human_commuter<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        guest: PlatformGuest,
    ) {
        let style = GUEST_STYLES[(guest.palette_idx() as usize) % GUEST_STYLES.len()];
        let dancing = guest.mode() == GuestMode::Dancing;
        let beat = (self.frame / 5) + u32::from(guest.dance_phase());
        let pose = beat % 4;

        let sway_x = if dancing {
            match pose {
                0 => 1,
                2 => -1,
                _ => 0,
            }
        } else {
            0
        };
        let bounce_y = if dancing {
            match pose {
                1 => 1,
                3 => -1,
                _ => 0,
            }
        } else {
            0
        };

        let cx = guest.x() + sway_x;
        let feet_y = guest.y();
        let hip_y = feet_y - 8 + bounce_y;
        let torso_top = hip_y - 8;
        let head_top = torso_top - 6;

        // Ground shadow.
        canvas.rect(cx - 4, feet_y, 8, 2, Color::rgb(0x18, 0x1C, 0x28));

        // Legs & sneakers (walking stride vs funky dance stance).
        if dancing {
            let (lx, rx) = match pose {
                0 => (cx - 4, cx + 2),
                2 => (cx - 4, cx + 1),
                3 => (cx - 5, cx + 2),
                _ => (cx - 3, cx + 1),
            };
            canvas.rect(cx - 3, hip_y, 2, 4, style.pants);
            canvas.rect(cx + 1, hip_y, 2, 4, style.pants);
            canvas.rect(lx, hip_y + 4, 3, 3 - bounce_y.max(0), style.pants);
            canvas.rect(rx, hip_y + 4, 3, 3 - bounce_y.max(0), style.pants);
            canvas.rect(lx, feet_y - 1, 3, 2, Color::rgb(0xF0, 0xF4, 0xFC));
            canvas.rect(rx, feet_y - 1, 3, 2, Color::rgb(0xF0, 0xF4, 0xFC));
        } else {
            let walk = ((self.frame / 4) + u32::from(guest.dance_phase())) % 2;
            let l_step = if walk == 0 { -1 } else { 1 };
            let r_step = -l_step;
            canvas.rect(cx - 3 + l_step, hip_y, 2, 7, style.pants);
            canvas.rect(cx + 1 + r_step, hip_y, 2, 7, style.pants);
            canvas.rect(
                cx - 3 + l_step,
                feet_y - 1,
                3,
                2,
                Color::rgb(0xF0, 0xF4, 0xFC),
            );
            canvas.rect(
                cx + 1 + r_step,
                feet_y - 1,
                3,
                2,
                Color::rgb(0xF0, 0xF4, 0xFC),
            );
        }

        // Urban hoodie / jacket & accent stripe.
        canvas.rect(cx - 3, torso_top, 6, 8, style.jacket);
        canvas.rect(cx - 1, torso_top + 1, 2, 5, style.accent);

        // Arms: energetic dance moves when partying, carried boombox when entering/boarding.
        if dancing {
            self.draw_dance_arms(canvas, cx, torso_top, style, pose);
        } else {
            canvas.rect(cx - 5, torso_top + 1, 2, 5, style.jacket);
            canvas.rect(cx + 3, torso_top + 1, 2, 5, style.jacket);
            canvas.rect(cx - 5, torso_top + 6, 2, 2, style.skin);
            canvas.rect(cx + 3, torso_top + 6, 2, 2, style.skin);

            // Carrier holds the boombox on their shoulder while entering or boarding!
            if guest.carries_boombox() && !self.boombox_on_floor {
                let bx = if guest.facing_right() {
                    cx + 3
                } else {
                    cx - 12
                };
                let by = torso_top - 4;
                canvas.rect(bx, by, 10, 5, Color::rgb(0x28, 0x30, 0x42));
                canvas.rect(bx + 1, by + 1, 3, 3, self.accent);
                canvas.rect(bx + 6, by + 1, 3, 3, self.accent);
            }
        }

        // Head & eyes.
        canvas.rect(cx - 2, head_top, 4, 5, style.skin);
        canvas.px(cx - 1, head_top + 2, Color::rgb(0x16, 0x18, 0x24));
        canvas.px(cx + 1, head_top + 2, Color::rgb(0x16, 0x18, 0x24));

        // Distinct hairstyle / beanie / headphones.
        match guest.hair_style() % 5 {
            0 => {
                // Retro afro puff.
                canvas.rect(cx - 4, head_top - 2, 8, 3, style.hair);
                canvas.rect(cx - 3, head_top - 3, 6, 1, style.hair);
            }
            1 => {
                // Streetwear beanie cap.
                canvas.rect(cx - 3, head_top - 2, 6, 3, style.accent);
                canvas.rect(cx - 2, head_top - 3, 4, 1, style.jacket);
            }
            2 => {
                // Headphones over short hair!
                canvas.rect(cx - 2, head_top - 1, 4, 2, style.hair);
                canvas.rect(cx - 3, head_top - 2, 6, 1, Color::rgb(0xE8, 0xF0, 0xFA));
                canvas.rect(cx - 3, head_top, 1, 3, self.accent);
                canvas.rect(cx + 2, head_top, 1, 3, self.accent);
            }
            3 => {
                // Bob cut.
                canvas.rect(cx - 3, head_top - 1, 6, 2, style.hair);
                canvas.rect(cx - 3, head_top + 1, 1, 4, style.hair);
                canvas.rect(cx + 2, head_top + 1, 1, 4, style.hair);
            }
            _ => {
                // Spiky retro hair.
                canvas.rect(cx - 3, head_top - 1, 6, 2, style.hair);
                canvas.px(cx - 2, head_top - 2, style.hair);
                canvas.px(cx, head_top - 3, style.hair);
                canvas.px(cx + 2, head_top - 2, style.hair);
            }
        }
    }

    fn draw_dance_arms<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        cx: i32,
        torso_top: i32,
        style: GuestStyle,
        pose: u32,
    ) {
        match pose {
            0 => {
                // Right arm pointing high, left arm bent at waist.
                canvas.rect(cx + 3, torso_top - 1, 2, 3, style.jacket);
                canvas.rect(cx + 5, torso_top - 4, 2, 3, style.skin);
                canvas.rect(cx - 5, torso_top + 2, 2, 3, style.jacket);
                canvas.rect(cx - 4, torso_top + 4, 2, 2, style.skin);
            }
            1 => {
                // Both arms pumping outward to the bassline.
                canvas.rect(cx - 5, torso_top + 1, 2, 3, style.jacket);
                canvas.rect(cx - 6, torso_top - 1, 2, 2, style.skin);
                canvas.rect(cx + 3, torso_top + 1, 2, 3, style.jacket);
                canvas.rect(cx + 4, torso_top - 1, 2, 2, style.skin);
            }
            2 => {
                // Left arm pointing high, right arm low.
                canvas.rect(cx - 5, torso_top - 1, 2, 3, style.jacket);
                canvas.rect(cx - 7, torso_top - 4, 2, 3, style.skin);
                canvas.rect(cx + 3, torso_top + 2, 2, 3, style.jacket);
                canvas.rect(cx + 2, torso_top + 4, 2, 2, style.skin);
            }
            _ => {
                // Both hands raised up in full platform party mode!
                canvas.rect(cx - 5, torso_top - 2, 2, 4, style.jacket);
                canvas.rect(cx - 6, torso_top - 5, 2, 3, style.skin);
                canvas.rect(cx + 3, torso_top - 2, 2, 4, style.jacket);
                canvas.rect(cx + 4, torso_top - 5, 2, 3, style.skin);
            }
        }
    }

    /// Cheerful Arcade Badger mascot commuter wearing a neon hoodie and dancing with the crowd!
    fn draw_badger_commuter<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        guest: PlatformGuest,
    ) {
        let dancing = guest.mode() == GuestMode::Dancing;
        let beat = (self.frame / 5) + u32::from(guest.dance_phase());
        let bounce = if dancing && (beat % 2 == 0) { -1 } else { 0 };
        let cx = guest.x();
        let feet_y = guest.y();
        let y = feet_y - 6 + bounce;

        let white = Color::rgb(0xF6, 0xF8, 0xFC);
        let charcoal = Color::rgb(0x1E, 0x22, 0x2E);
        let hoodie = self.accent;

        canvas.rect(cx - 4, feet_y, 9, 2, Color::rgb(0x18, 0x1C, 0x28));
        // Legs.
        let step = ((self.frame / 4) % 2) as i32;
        canvas.rect(cx - 3, feet_y - 5, 3, 5 - step, charcoal);
        canvas.rect(cx + 1, feet_y - 5, 3, 5 - (1 - step), charcoal);
        // Plump hoodie torso.
        canvas.rect(cx - 4, y - 6, 9, 7, hoodie);
        canvas.rect(cx - 1, y - 6, 3, 6, Color::rgb(0xFF, 0xE0, 0x58));
        // Raised dancing paws!
        let arm_y = if dancing && (beat % 2 == 1) {
            y - 10
        } else {
            y - 6
        };
        canvas.rect(cx - 6, arm_y, 2, 5, charcoal);
        canvas.rect(cx + 5, arm_y, 2, 5, charcoal);
        // Iconic black-and-white striped Badger face + round ears!
        canvas.rect(cx - 4, y - 13, 9, 7, white);
        canvas.rect(cx - 4, y - 15, 2, 2, charcoal);
        canvas.rect(cx + 3, y - 15, 2, 2, charcoal);
        canvas.rect(cx - 3, y - 12, 2, 5, charcoal);
        canvas.rect(cx + 2, y - 12, 2, 5, charcoal);
        canvas.px(cx - 2, y - 11, white);
        canvas.px(cx + 2, y - 11, white);
        canvas.rect(cx - 1, y - 8, 3, 2, charcoal);
    }

    fn draw_floating_notes<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let note_colors = [
            self.accent,
            Color::rgb(0xFF, 0xE0, 0x42),
            Color::rgb(0x46, 0xF0, 0xFF),
        ];
        for idx in 0..3u32 {
            let phase = (self.frame + idx * 14) % 42;
            let rise = (phase as i32) * 3 / 4;
            let sway = Wave16::GENTLE.at(((self.frame / 3) + idx * 5) as usize);
            let nx = BOOMBOX_X - 18 + (idx as i32) * 18 + sway;
            let ny = BOOMBOX_Y - 12 - rise;
            let col = note_colors[(idx as usize) % note_colors.len()];
            // Tiny crisp 8th-note glyph (`♪`).
            canvas.rect(nx, ny + 2, 2, 2, col);
            canvas.rect(nx + 1, ny - 2, 1, 5, col);
            canvas.rect(nx + 2, ny - 2, 2, 1, col);
        }
    }
}

/// Uniformed German U-Bahn railway attendant (*Bahnbediensteter* / *Zugabfertiger*) standing at
/// the front end of the platform. Holds up the iconic round white-and-green departure paddle
/// (*Abfahrtsstab* / *Kelle*) high overhead when the train is cleared to depart!
pub(super) struct StationAttendant {
    pose: AttendantPose,
    frame: u32,
}

impl StationAttendant {
    pub(super) const fn new(pose: AttendantPose, frame: u32) -> Self {
        Self { pose, frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        let cx = ATTENDANT_X;
        let feet_y = ATTENDANT_FEET_Y;
        let hip_y = feet_y - 9;
        let torso_top = hip_y - 9;
        let head_top = torso_top - 6;

        let navy_dark = Color::rgb(0x18, 0x24, 0x42);
        let navy = Color::rgb(0x22, 0x38, 0x66);
        let vest_yellow = Color::rgb(0xFF, 0xDC, 0x2E);
        let cap_red = Color::rgb(0xE8, 0x2A, 0x3A);
        let skin = Color::rgb(0xF4, 0xC4, 0x9C);
        let shoe = Color::rgb(0x12, 0x16, 0x20);

        // Ground shadow.
        canvas.rect(cx - 5, feet_y, 10, 2, Color::rgb(0x16, 0x1A, 0x26));

        // Pressed navy uniform trousers & polished shoes.
        canvas.rect(cx - 3, hip_y, 2, 8, navy_dark);
        canvas.rect(cx + 1, hip_y, 2, 8, navy_dark);
        canvas.rect(cx - 4, feet_y - 1, 3, 2, shoe);
        canvas.rect(cx + 1, feet_y - 1, 3, 2, shoe);

        // Crisp railway uniform jacket with high-vis yellow sash & brass buttons.
        canvas.rect(cx - 4, torso_top, 8, 9, navy);
        canvas.rect(cx - 4, torso_top + 2, 8, 2, vest_yellow);
        canvas.rect(cx - 4, torso_top + 6, 8, 1, vest_yellow);
        canvas.px(cx - 1, torso_top + 1, Color::rgb(0xFF, 0xEC, 0x80));
        canvas.px(cx - 1, torso_top + 4, Color::rgb(0xFF, 0xEC, 0x80));

        // Face (looking left toward the platform & train doors).
        canvas.rect(cx - 2, head_top, 5, 6, skin);
        canvas.px(cx - 1, head_top + 2, Color::rgb(0x14, 0x18, 0x24));
        canvas.px(cx + 1, head_top + 2, Color::rgb(0x14, 0x18, 0x24));

        // Iconic German railway dispatcher peaked cap (*Dienstmütze* with bright red band!).
        canvas.rect(cx - 3, head_top - 3, 7, 2, navy);
        canvas.rect(cx - 3, head_top - 1, 7, 1, cap_red);
        canvas.rect(cx - 4, head_top, 5, 1, Color::rgb(0x12, 0x16, 0x22)); // Left-facing visor
        canvas.px(cx - 1, head_top - 2, Color::rgb(0xFF, 0xDC, 0x48)); // Gold cap badge

        // Right arm resting smartly at side.
        canvas.rect(cx + 4, torso_top + 1, 2, 6, navy);
        canvas.rect(cx + 4, torso_top + 7, 2, 2, skin);

        // Left arm & iconic white-and-green departure sign/paddle (*Abfahrtsstab / Kelle*)!
        match self.pose {
            AttendantPose::Watching => {
                // Resting pose: arm down, paddle held neatly downward at his side.
                canvas.rect(cx - 6, torso_top + 1, 2, 6, navy);
                canvas.rect(cx - 6, torso_top + 7, 2, 2, skin);
                // Paddle handle pointing down-left.
                canvas.rect(cx - 8, torso_top + 8, 2, 5, Color::rgb(0xC8, 0xD2, 0xE2));
                self.draw_departure_paddle(canvas, cx - 8, torso_top + 15, false);
            }
            AttendantPose::CheckingDoors => {
                // Checking boarding passengers: arm held forward at waist height, paddle ready.
                canvas.rect(cx - 7, torso_top + 2, 3, 2, navy);
                canvas.rect(cx - 9, torso_top + 2, 2, 2, skin);
                canvas.rect(cx - 10, torso_top - 4, 2, 7, Color::rgb(0xC8, 0xD2, 0xE2));
                self.draw_departure_paddle(canvas, cx - 9, torso_top - 8, false);
            }
            AttendantPose::SignRaised => {
                // Arm raised straight up holding the white-and-green departure sign high!
                let pulse = ((self.frame / 4) & 1) == 0;
                canvas.rect(cx - 6, torso_top - 5, 2, 7, navy);
                canvas.rect(cx - 6, torso_top - 7, 2, 2, skin);
                // Silver staff rising high above his head (`y = torso_top - 18 .. torso_top - 7`).
                canvas.rect(cx - 6, torso_top - 18, 2, 11, Color::rgb(0xE0, 0xE8, 0xF4));
                self.draw_departure_paddle(canvas, cx - 5, torso_top - 22, true);

                // Tiny silver whistle & animated acoustic wave pixels beside his face!
                canvas.rect(cx - 4, head_top + 3, 2, 1, Color::rgb(0xE6, 0xF0, 0xFC));
                if pulse {
                    let wave_col = Color::rgb(0x88, 0xFF, 0xC4);
                    canvas.px(cx - 7, head_top + 2, wave_col);
                    canvas.px(cx - 9, head_top + 1, wave_col);
                    canvas.px(cx - 9, head_top + 4, wave_col);
                }
            }
        }
    }

    /// Draws the classic German round white-rimmed, green-centered railway departure sign
    /// (*Abfahrtskelle* / *Befehlsstab*) centered at `(px, py)`.
    fn draw_departure_paddle<F: Framebuffer>(
        &self,
        canvas: &mut PixelCanvas<'_, F>,
        px: i32,
        py: i32,
        highlighted: bool,
    ) {
        let outline = Color::rgb(0x14, 0x1A, 0x26);
        let white = Color::rgb(0xF8, 0xFC, 0xFF);
        let green = if highlighted {
            Color::rgb(0x22, 0xEE, 0x66)
        } else {
            Color::rgb(0x18, 0xA8, 0x4C)
        };

        // Crisp rounded `9 × 9` pixel disc silhouette with dark outline.
        canvas.rect(px - 4, py - 2, 9, 5, outline);
        canvas.rect(px - 2, py - 4, 5, 9, outline);
        canvas.rect(px - 3, py - 3, 7, 7, outline);

        // Bright white reflective outer ring (`7 × 7` rounded).
        canvas.rect(px - 3, py - 1, 7, 3, white);
        canvas.rect(px - 1, py - 3, 3, 7, white);
        canvas.rect(px - 2, py - 2, 5, 5, white);

        // Vivid green departure disc center (`3 × 3` + cross).
        canvas.rect(px - 1, py - 1, 3, 3, green);
        canvas.px(px, py - 2, green);
        canvas.px(px, py + 2, green);
        canvas.px(px - 2, py, green);
        canvas.px(px + 2, py, green);

        // Animated bright gleam rays when held high for departure!
        if highlighted {
            canvas.px(px - 1, py - 1, Color::rgb(0xD8, 0xFF, 0xE6));
            let sparkle = if ((self.frame / 3) & 1) == 0 {
                Color::rgb(0x9C, 0xFF, 0xC4)
            } else {
                Color::rgb(0xFF, 0xF8, 0xB8)
            };
            canvas.px(px - 6, py - 4, sparkle);
            canvas.px(px + 6, py - 4, sparkle);
            canvas.px(px, py - 6, sparkle);
        }
    }
}
