//! Depth-sorted high-society rooftop party guests in tuxedos and evening gowns, and ballroom /
//! jazz-swing dancing couples gliding across the marble terrace floor.

use badger_compositor::{Color, Framebuffer};

use super::super::super::canvas::{PixelCanvas, Wave16};
use super::DepthLayer;

/// Horizontal orientation of a party guest holding a champagne flute.
#[derive(Clone, Copy)]
enum Facing {
    Left,
    Right,
}

impl Facing {
    const fn sign(self) -> i32 {
        match self {
            Self::Left => -1,
            Self::Right => 1,
        }
    }
}

/// High-society attire style for rooftop party guests.
#[derive(Clone, Copy)]
enum GuestAttire {
    /// Classic black-tie tuxedo with crisp white shirt front and bow tie.
    Tuxedo { jacket: Color, bowtie: Color },
    /// Glamorous retro evening gown with pearl necklace and gold headband.
    EveningGown { gown: Color, accent: Color },
}

/// Depth-sorted high-society rooftop party guest.
#[derive(Clone, Copy)]
struct PartyGuest {
    x: i32,
    feet_y: i32,
    layer: DepthLayer,
    phase: u32,
    skin: Color,
    hair: Color,
    attire: GuestAttire,
    facing: Facing,
}

impl PartyGuest {
    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, frame: u32) {
        let sway = Wave16::STANDARD.at((frame / 7 + self.phase) as usize) / 3;
        let toasting = ((frame / 14 + self.phase) % 5) == 0;
        let cx = self.x + sway;
        let fy = self.feet_y;
        let dir = self.facing.sign();

        match self.layer {
            DepthLayer::Foreground => {
                let head_y = fy - 27;
                canvas.rect(cx - 3, head_y, 6, 5, self.skin);
                canvas.rect(cx - 3, head_y - 2, 6, 3, self.hair);
                match self.attire {
                    GuestAttire::Tuxedo { jacket, bowtie } => {
                        canvas.rect(cx - 5, head_y + 5, 10, 11, jacket);
                        canvas.rect(cx - 2, head_y + 5, 4, 7, Color::rgb(0xF6, 0xF4, 0xEE));
                        canvas.rect(cx - 2, head_y + 6, 4, 1, bowtie);
                        canvas.rect(cx - 4, head_y + 16, 3, 10, jacket);
                        canvas.rect(cx + 1, head_y + 16, 3, 10, jacket);
                        canvas.rect(cx - 4, fy - 2, 4, 2, Color::rgb(0x0E, 0x10, 0x18));
                        canvas.rect(cx + 1, fy - 2, 4, 2, Color::rgb(0x0E, 0x10, 0x18));
                    }
                    GuestAttire::EveningGown { gown, accent } => {
                        canvas.rect(cx - 3, head_y, 6, 1, accent);
                        canvas.rect(cx - 2, head_y + 5, 4, 1, Color::rgb(0xFF, 0xFA, 0xF0));
                        canvas.rect(cx - 4, head_y + 6, 8, 8, gown);
                        canvas.rect(cx - 5, head_y + 14, 10, 12, gown);
                        canvas.rect(cx - 5, head_y + 14, 10, 1, accent);
                    }
                }
                let arm_y = if toasting { head_y + 4 } else { head_y + 8 };
                canvas.rect(cx + dir * 5, arm_y, 3, 2, self.skin);
                let glass_x = cx + dir * 7;
                canvas.rect(glass_x, arm_y - 4, 2, 4, Color::rgb(0xFF, 0xEC, 0xA2));
                if toasting {
                    canvas.px(glass_x, arm_y - 6, Color::rgb(0xFF, 0xFF, 0xF0));
                }
            }
            DepthLayer::Midground => {
                let head_y = fy - 19;
                canvas.rect(cx - 2, head_y, 4, 4, self.skin);
                canvas.rect(cx - 2, head_y - 1, 4, 2, self.hair);
                match self.attire {
                    GuestAttire::Tuxedo { jacket, bowtie } => {
                        canvas.rect(cx - 3, head_y + 4, 6, 8, jacket);
                        canvas.rect(cx - 1, head_y + 4, 2, 5, Color::rgb(0xF6, 0xF4, 0xEE));
                        canvas.px(cx, head_y + 5, bowtie);
                        canvas.rect(cx - 2, head_y + 12, 2, 7, jacket);
                        canvas.rect(cx + 1, head_y + 12, 2, 7, jacket);
                    }
                    GuestAttire::EveningGown { gown, accent } => {
                        canvas.rect(cx - 2, head_y, 4, 1, accent);
                        canvas.rect(cx - 3, head_y + 4, 6, 6, gown);
                        canvas.rect(cx - 4, head_y + 10, 8, 9, gown);
                        canvas.rect(cx - 3, head_y + 10, 6, 1, accent);
                    }
                }
                let arm_y = if toasting { head_y + 3 } else { head_y + 6 };
                let glass_x = cx + dir * 4;
                canvas.rect(glass_x, arm_y - 2, 1, 3, Color::rgb(0xFF, 0xEC, 0xA2));
                if toasting {
                    canvas.px(glass_x, arm_y - 4, Color::rgb(0xFF, 0xFF, 0xF0));
                }
            }
        }
    }
}

const GUESTS: [PartyGuest; 8] = [
    // Mid-ground guests (smaller, near the back railing & bar)
    PartyGuest {
        x: 118,
        feet_y: 125,
        layer: DepthLayer::Midground,
        phase: 0,
        skin: Color::rgb(0xF0, 0xBC, 0x96),
        hair: Color::rgb(0x28, 0x1A, 0x14),
        attire: GuestAttire::Tuxedo {
            jacket: Color::rgb(0x14, 0x16, 0x22),
            bowtie: Color::rgb(0xD8, 0x28, 0x3C),
        },
        facing: Facing::Right,
    },
    PartyGuest {
        x: 132,
        feet_y: 126,
        layer: DepthLayer::Midground,
        phase: 2,
        skin: Color::rgb(0xF6, 0xC6, 0xA2),
        hair: Color::rgb(0xF0, 0xC8, 0x52),
        attire: GuestAttire::EveningGown {
            gown: Color::rgb(0x1C, 0x9E, 0x6E), // Emerald velvet
            accent: Color::rgb(0xFF, 0xE2, 0x8A),
        },
        facing: Facing::Left,
    },
    PartyGuest {
        x: 178,
        feet_y: 124,
        layer: DepthLayer::Midground,
        phase: 4,
        skin: Color::rgb(0xC2, 0x82, 0x54),
        hair: Color::rgb(0x1A, 0x12, 0x16),
        attire: GuestAttire::EveningGown {
            gown: Color::rgb(0xD8, 0x26, 0x54), // Ruby silk
            accent: Color::rgb(0xFF, 0xF0, 0xC2),
        },
        facing: Facing::Right,
    },
    PartyGuest {
        x: 194,
        feet_y: 125,
        layer: DepthLayer::Midground,
        phase: 6,
        skin: Color::rgb(0xE8, 0xAE, 0x84),
        hair: Color::rgb(0x46, 0x2C, 0x1C),
        attire: GuestAttire::Tuxedo {
            jacket: Color::rgb(0xF0, 0xEC, 0xE2), // Ivory dinner jacket
            bowtie: Color::rgb(0x14, 0x16, 0x22),
        },
        facing: Facing::Left,
    },
    // Foreground guests (larger 3D perspective scale, near the front terrace)
    PartyGuest {
        x: 68,
        feet_y: 162,
        layer: DepthLayer::Foreground,
        phase: 1,
        skin: Color::rgb(0xF2, 0xBE, 0x98),
        hair: Color::rgb(0xD6, 0x4E, 0x28),
        attire: GuestAttire::EveningGown {
            gown: Color::rgb(0xE8, 0xB8, 0x48), // Champagne gold sequin
            accent: Color::rgb(0xFF, 0xF8, 0xE0),
        },
        facing: Facing::Right,
    },
    PartyGuest {
        x: 88,
        feet_y: 164,
        layer: DepthLayer::Foreground,
        phase: 3,
        skin: Color::rgb(0x8E, 0x58, 0x38),
        hair: Color::rgb(0x18, 0x14, 0x1A),
        attire: GuestAttire::Tuxedo {
            jacket: Color::rgb(0x16, 0x18, 0x26),
            bowtie: Color::rgb(0xE8, 0xC2, 0x54),
        },
        facing: Facing::Left,
    },
    PartyGuest {
        x: 214,
        feet_y: 160,
        layer: DepthLayer::Foreground,
        phase: 5,
        skin: Color::rgb(0xF4, 0xC4, 0xA0),
        hair: Color::rgb(0x22, 0x18, 0x18),
        attire: GuestAttire::Tuxedo {
            jacket: Color::rgb(0x24, 0x12, 0x26), // Midnight burgundy velvet tux
            bowtie: Color::rgb(0xF4, 0xF0, 0xE6),
        },
        facing: Facing::Right,
    },
    PartyGuest {
        x: 236,
        feet_y: 163,
        layer: DepthLayer::Foreground,
        phase: 7,
        skin: Color::rgb(0xEA, 0xB4, 0x8C),
        hair: Color::rgb(0xF4, 0xD4, 0x68),
        attire: GuestAttire::EveningGown {
            gown: Color::rgb(0x28, 0x5C, 0xD8), // Sapphire satin
            accent: Color::rgb(0xF6, 0xF6, 0xFF),
        },
        facing: Facing::Left,
    },
];

/// Depth-filtered view of the high-society party guests mingling on a terrace tier.
pub(super) struct PartyGuests {
    layer: DepthLayer,
    frame: u32,
}

impl PartyGuests {
    pub(super) const fn new(layer: DepthLayer, frame: u32) -> Self {
        Self { layer, frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        for guest in &GUESTS {
            if guest.layer == self.layer {
                guest.draw(canvas, self.frame);
            }
        }
    }
}

/// High-society ballroom / jazz-swing dancing couple gliding across the rooftop marble floor.
#[derive(Clone, Copy)]
struct DancingCouple {
    center_x: i32,
    feet_y: i32,
    phase: u32,
    leader_skin: Color,
    leader_hair: Color,
    leader_jacket: Color,
    leader_bowtie: Color,
    partner_skin: Color,
    partner_hair: Color,
    partner_gown: Color,
    partner_accent: Color,
}

impl DancingCouple {
    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>, frame: u32) {
        let t = frame + self.phase * 13;
        let glide = Wave16::STANDARD.at((t / 6) as usize) * 2;
        let beat = (t / 5) % 4;
        let bob = match beat {
            1 | 3 => -1,
            _ => 0,
        };
        let step = match beat {
            0 => -1,
            2 => 1,
            _ => 0,
        };
        let twirling = (t % 64) < 16;
        let sep = if twirling { 7 } else { 5 };

        let cx = self.center_x + glide;
        let fy = self.feet_y;
        let lx = cx - sep;
        let px = cx + sep;
        let shoe = Color::rgb(0x0E, 0x10, 0x18);

        // Subtle floor shadow beneath the dancing couple.
        canvas.rect(cx - 12, fy - 1, 24, 2, Color::rgb(0x0C, 0x0E, 0x18));

        // Leader in tuxedo.
        let l_head_y = fy - 24 + bob;
        canvas.rect(lx - 2, l_head_y - 2, 5, 2, self.leader_hair);
        canvas.rect(lx - 2, l_head_y, 5, 4, self.leader_skin);
        canvas.rect(lx - 4, l_head_y + 4, 8, 9, self.leader_jacket);
        canvas.rect(lx - 1, l_head_y + 4, 3, 6, Color::rgb(0xF6, 0xF4, 0xEE));
        canvas.rect(lx - 1, l_head_y + 5, 3, 1, self.leader_bowtie);
        // Stepping tuxedo legs & dress shoes.
        canvas.rect(lx - 3 + step, l_head_y + 13, 3, 9, self.leader_jacket);
        canvas.rect(lx + 1 - step, l_head_y + 13, 3, 9, self.leader_jacket);
        canvas.rect(lx - 3 + step, fy - 2, 3, 2, shoe);
        canvas.rect(lx + 1 - step, fy - 2, 3, 2, shoe);

        // Partner in glamorous evening gown.
        let p_head_y = fy - 23 + bob;
        canvas.rect(px - 2, p_head_y - 2, 5, 3, self.partner_hair);
        canvas.rect(px - 2, p_head_y, 5, 1, self.partner_accent);
        canvas.rect(px - 2, p_head_y + 1, 5, 3, self.partner_skin);
        canvas.rect(px - 1, p_head_y + 4, 3, 1, Color::rgb(0xFF, 0xFA, 0xF0));
        canvas.rect(px - 3, p_head_y + 5, 6, 6, self.partner_gown);
        let flare = if twirling { 2 } else { 0 };
        let skirt_shift = if twirling {
            Wave16::STANDARD.at((t / 2) as usize) / 2
        } else {
            step
        };
        canvas.rect(
            px - 4 - flare + skirt_shift / 2,
            p_head_y + 11,
            8 + flare * 2,
            10,
            self.partner_gown,
        );
        canvas.rect(
            px - 4 - flare + skirt_shift / 2,
            p_head_y + 11,
            8 + flare * 2,
            1,
            self.partner_accent,
        );
        canvas.rect(
            px - 5 - flare + skirt_shift,
            fy - 4,
            10 + flare * 2,
            2,
            self.partner_gown,
        );
        // Dancing heels peeking beneath the swaying gown hem.
        canvas.rect(px - 2 - step, fy - 2, 2, 2, self.partner_accent);
        canvas.rect(px + 1 + step, fy - 2, 2, 2, self.partner_accent);

        // Linked dance arms & periodic overhead jazz swing twirl.
        if twirling {
            canvas.rect(lx + 3, l_head_y - 3, 2, 8, self.leader_jacket);
            canvas.rect(px - 4, p_head_y - 3, 2, 7, self.partner_skin);
            canvas.rect(cx - 2, l_head_y - 4, 5, 2, self.partner_skin);
            if (frame / 2) % 2 == 0 {
                canvas.px(cx, l_head_y - 6, Color::rgb(0xFF, 0xF4, 0xB8));
            }
        } else {
            canvas.rect(lx + 4, l_head_y + 7, 5, 2, self.leader_jacket);
            canvas.rect(px - 6, p_head_y + 5, 3, 2, self.partner_skin);
            canvas.rect(lx - 6, l_head_y + 5, 2, 2, self.leader_skin);
            canvas.rect(px + 3, p_head_y + 6, 2, 2, self.partner_skin);
        }
    }
}

const DANCING_COUPLES: [DancingCouple; 3] = [
    // Left-center marble dance floor couple (midnight navy tux & rose-crimson gown).
    DancingCouple {
        center_x: 112,
        feet_y: 146,
        phase: 0,
        leader_skin: Color::rgb(0xF0, 0xBC, 0x96),
        leader_hair: Color::rgb(0x20, 0x16, 0x14),
        leader_jacket: Color::rgb(0x14, 0x1A, 0x2E),
        leader_bowtie: Color::rgb(0xE8, 0xC4, 0x52),
        partner_skin: Color::rgb(0xF6, 0xC4, 0x9E),
        partner_hair: Color::rgb(0xF2, 0xCC, 0x5A),
        partner_gown: Color::rgb(0xDC, 0x2C, 0x64),
        partner_accent: Color::rgb(0xFF, 0xEC, 0xA8),
    },
    // Right-center marble dance floor couple (ivory dinner jacket & turquoise satin gown).
    DancingCouple {
        center_x: 196,
        feet_y: 147,
        phase: 3,
        leader_skin: Color::rgb(0x9C, 0x62, 0x40),
        leader_hair: Color::rgb(0x16, 0x12, 0x18),
        leader_jacket: Color::rgb(0xEE, 0xEA, 0xE0),
        leader_bowtie: Color::rgb(0x16, 0x18, 0x24),
        partner_skin: Color::rgb(0xD8, 0x9C, 0x72),
        partner_hair: Color::rgb(0x1C, 0x14, 0x18),
        partner_gown: Color::rgb(0x20, 0xB8, 0xB0),
        partner_accent: Color::rgb(0xFF, 0xF6, 0xD2),
    },
    // Jazz-side couple swinging near the saxophonist (classic black tux & lavender silk gown).
    DancingCouple {
        center_x: 272,
        feet_y: 150,
        phase: 6,
        leader_skin: Color::rgb(0xEA, 0xB4, 0x8E),
        leader_hair: Color::rgb(0x4E, 0x32, 0x1E),
        leader_jacket: Color::rgb(0x16, 0x16, 0x22),
        leader_bowtie: Color::rgb(0xD8, 0x2A, 0x42),
        partner_skin: Color::rgb(0xF4, 0xC6, 0xA4),
        partner_hair: Color::rgb(0xC8, 0x48, 0x28),
        partner_gown: Color::rgb(0x98, 0x56, 0xE0),
        partner_accent: Color::rgb(0xF8, 0xF0, 0xFF),
    },
];

/// Ensemble of high-society couples gliding and swinging across the rooftop dance floor.
pub(super) struct DancingCouples {
    frame: u32,
}

impl DancingCouples {
    pub(super) const fn new(frame: u32) -> Self {
        Self { frame }
    }

    pub(super) fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        for couple in &DANCING_COUPLES {
            couple.draw(canvas, self.frame);
        }
    }
}
