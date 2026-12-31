//! Pure `#![no_std]`, zero-heap retro pixel-art renderer for the Badger Arcade New York
//! High-Society Midnight Party screensaver: starry midnight Manhattan sky with crescent moon,
//! sweeping Art-Deco searchlights, iconic Empire State & Chrysler skyline with traveling
//! street-level emergency light reflections below, 3D perspective skyscraper rooftop terrace
//! with Art-Deco marble floor & stone balustrades, champagne bar, live jazz saxophonist,
//! animated high-society guests and dancing couples in tuxedos and evening gowns, and an
//! occasional silverback gorilla strolling across the rooftop.

use badger_compositor::{Color, Framebuffer};

use crate::midnight_audio::EmergencyVehicle;
use crate::midnight_screensaver::{
    EmergencyPass, MidnightScene, ParapetGorilla, SkyscraperGorilla, SkyscraperGorillaPose,
};
use crate::screensaver::VIRTUAL_WIDTH;

use super::screensaver::{scale_color, PixelCanvas};

/// 16-entry smooth integer wave (`-4..=4`) for searchlight sweeps, jazz sway, and shimmer.
const WAVE_16: [i32; 16] = [0, 2, 3, 4, 4, 4, 3, 2, 0, -2, -3, -4, -4, -4, -3, -2];

/// Midnight Manhattan sky gradient (`y = 0..96`, 8 px per band).
const NYC_SKY_BANDS: [Color; 12] = [
    Color::rgb(0x04, 0x05, 0x12), // Zenith obsidian midnight
    Color::rgb(0x07, 0x09, 0x1C), // Deep Manhattan night
    Color::rgb(0x0B, 0x0E, 0x28), // Midnight navy
    Color::rgb(0x10, 0x14, 0x34), // Upper skyline indigo
    Color::rgb(0x16, 0x1A, 0x40), // Art-Deco twilight blue
    Color::rgb(0x1C, 0x20, 0x48), // High-rise mist
    Color::rgb(0x23, 0x24, 0x4C), // Midtown violet-navy
    Color::rgb(0x2B, 0x28, 0x4E), // Distant cloud haze
    Color::rgb(0x34, 0x2D, 0x4C), // Warm city light pollution
    Color::rgb(0x3E, 0x31, 0x46), // Amber skyline aura
    Color::rgb(0x46, 0x34, 0x3E), // Golden avenue glow
    Color::rgb(0x32, 0x25, 0x34), // Deep street canyon rim
];

/// Twinkling night sky stars `(x, y, phase)`.
const STARS: [(i32, i32, u32); 20] = [
    (12, 8, 0),
    (34, 16, 4),
    (56, 6, 9),
    (78, 22, 2),
    (96, 10, 11),
    (118, 18, 6),
    (138, 7, 13),
    (168, 12, 3),
    (186, 6, 8),
    (204, 20, 15),
    (222, 9, 5),
    (242, 14, 10),
    (258, 7, 1),
    (298, 12, 7),
    (310, 24, 12),
    (22, 32, 14),
    (68, 36, 3),
    (194, 34, 9),
    (248, 30, 6),
    (304, 38, 11),
];

/// 3D perspective floor horizontal row boundaries (`y = 104..=180`), foreshortened toward back.
const FLOOR_ROW_Y: [i32; 10] = [104, 108, 113, 119, 126, 134, 143, 154, 166, 180];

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

/// 3D perspective depth tier for rooftop props and party guests.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DepthLayer {
    Midground,
    Foreground,
}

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
        let sway = WAVE_16[((frame / 7 + self.phase) as usize) % 16] / 3;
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
        let glide = WAVE_16[((t / 6) as usize) % 16] * 2;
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
            WAVE_16[((t / 2) as usize) % 16] / 2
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

/// Stateless retro pixel-art renderer for the New York High-Society Midnight Party scene.
pub(super) struct MidnightRenderer<'a, 'b, F: Framebuffer> {
    canvas: &'a mut PixelCanvas<'b, F>,
    scene: &'a MidnightScene,
}

impl<'a, 'b, F: Framebuffer> MidnightRenderer<'a, 'b, F> {
    pub(super) const fn new(canvas: &'a mut PixelCanvas<'b, F>, scene: &'a MidnightScene) -> Self {
        Self { canvas, scene }
    }

    #[inline]
    const fn frame(&self) -> u32 {
        self.scene.frame()
    }

    /// Renders the complete 3D New York penthouse rooftop Midnight Party frame.
    pub(super) fn draw(&mut self) {
        self.canvas.clear_black();
        self.draw_sky_and_moon();
        self.draw_searchlights();
        self.draw_distant_helicopter();
        self.draw_manhattan_skyline();
        if let Some(peek) = self.scene.parapet_gorilla() {
            self.draw_parapet_gorilla_behind(peek);
        }
        self.draw_3d_rooftop_floor();
        self.draw_3d_parapet_and_lamps();
        if let Some(peek) = self.scene.parapet_gorilla() {
            self.draw_parapet_gorilla_hands(peek);
        }
        self.draw_string_lights();
        self.draw_champagne_bar();
        self.draw_jazz_corner();
        self.draw_cocktail_table(154, 126, DepthLayer::Midground);
        self.draw_guests(DepthLayer::Midground);
        self.draw_dancing_couples();
        self.draw_cocktail_table(156, 158, DepthLayer::Foreground);
        self.draw_guests(DepthLayer::Foreground);
    }

    /// Computes the left and right 3D perspective edges of the skyscraper roof at `y` (`104..=180`).
    #[inline]
    const fn roof_edges(y: i32) -> (i32, i32) {
        let dy = y - 104;
        let left = 46 - (dy * 70) / 76;
        let right = 274 + (dy * 70) / 76;
        (left, right)
    }

    fn draw_sky_and_moon(&mut self) {
        for (i, &color) in NYC_SKY_BANDS.iter().enumerate() {
            self.canvas
                .rect(0, (i as i32) * 8, VIRTUAL_WIDTH as i32, 8, color);
        }

        // Twinkling midnight stars.
        let frame = self.frame();
        for &(x, y, phase) in &STARS {
            let cyc = (frame / 5 + phase) % 16;
            let color = match cyc {
                0 => Color::rgb(0xFF, 0xFA, 0xE6),
                1 | 15 => Color::rgb(0x98, 0xA8, 0xD4),
                _ => Color::rgb(0x46, 0x52, 0x7A),
            };
            self.canvas.px(x, y, color);
        }

        // Glowing Art-Deco crescent moon in the upper right sky.
        let mx = 278;
        let my = 18;
        self.canvas
            .rect(mx - 6, my - 5, 13, 11, Color::rgb(0x1E, 0x22, 0x42));
        self.canvas
            .rect(mx - 4, my - 4, 9, 9, Color::rgb(0xF6, 0xEC, 0xC4));
        self.canvas
            .rect(mx - 3, my - 5, 7, 1, Color::rgb(0xF6, 0xEC, 0xC4));
        self.canvas
            .rect(mx - 3, my + 5, 7, 1, Color::rgb(0xF6, 0xEC, 0xC4));
        self.canvas
            .rect(mx - 5, my - 3, 1, 7, Color::rgb(0xF6, 0xEC, 0xC4));
        self.canvas
            .rect(mx + 5, my - 3, 1, 7, Color::rgb(0xF6, 0xEC, 0xC4));
        // Carve crescent shadow on the upper-left side of the moon.
        self.canvas
            .rect(mx - 4, my - 4, 6, 7, Color::rgb(0x0B, 0x0E, 0x28));
        self.canvas
            .rect(mx - 2, my - 5, 4, 2, Color::rgb(0x0B, 0x0E, 0x28));
    }

    fn draw_searchlights(&mut self) {
        let frame = self.frame();
        let sway_a = WAVE_16[((frame / 6) as usize) % 16] * 7;
        let sway_b = WAVE_16[((frame / 7 + 6) as usize) % 16] * 8;
        self.draw_searchlight_beam(88, 66, 88 + sway_a, 0, Color::rgb(0x4E, 0x46, 0x62));
        self.draw_searchlight_beam(236, 66, 236 + sway_b, 0, Color::rgb(0x44, 0x48, 0x66));
    }

    fn draw_searchlight_beam(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: Color) {
        let steps = (y0 - y1).max(1);
        for s in 0..steps {
            let y = y0 - s;
            let x = x0 + ((x1 - x0) * s) / steps;
            let half_w = 1 + (s * 4) / steps;
            let intensity = 220u16.saturating_sub(((s * 120) / steps) as u16);
            self.canvas
                .rect(x - half_w, y, half_w * 2, 1, scale_color(color, intensity));
        }
    }

    fn draw_distant_helicopter(&mut self) {
        let frame = self.frame();
        let hx = ((frame / 2) % 420) as i32 - 40;
        if !(0..VIRTUAL_WIDTH as i32).contains(&hx) {
            return;
        }
        let hy = 24 + (WAVE_16[((frame / 8) as usize) % 16] / 3);
        let body = Color::rgb(0x28, 0x2C, 0x44);
        self.canvas.rect(hx, hy, 6, 2, body);
        self.canvas.rect(hx - 4, hy, 4, 1, body);
        // Spinning rotor pixels.
        let rotor_w = if (frame % 2) == 0 { 9 } else { 5 };
        self.canvas.rect(
            hx + 3 - rotor_w / 2,
            hy - 1,
            rotor_w,
            1,
            Color::rgb(0x6E, 0x76, 0x98),
        );
        // Blinking red/white aircraft strobe.
        if (frame / 6) % 2 == 0 {
            self.canvas.px(hx + 1, hy + 1, Color::rgb(0xFF, 0x32, 0x40));
            self.canvas.px(hx - 4, hy, Color::rgb(0xFF, 0xF4, 0xD8));
        }
    }

    fn draw_manhattan_skyline(&mut self) {
        let frame = self.frame();
        let sky_gorilla = self.scene.skyscraper_gorilla();
        for (idx, tower) in MANHATTAN_TOWERS.iter().enumerate() {
            // Draw peeking gorilla head BEHIND Tower 8 (x=178..198, top_y=48) so the
            // skyscraper cleanly occludes everything below its nose.
            if idx == 8 {
                if let Some(climb) = sky_gorilla {
                    self.draw_skyscraper_gorilla_behind(climb);
                }
            }
            tower.draw(self.canvas, frame, idx);
            // Draw climbing silhouette on Tower 8's outer wall or knuckles gripping its roof ledge.
            if idx == 8 {
                if let Some(climb) = sky_gorilla {
                    self.draw_skyscraper_gorilla_front(climb);
                }
            }
        }

        // Iconic Empire State Building (center-left focal landmark).
        self.draw_empire_state_building(146);

        // Iconic Chrysler Building (right Art-Deco crown landmark).
        self.draw_chrysler_building(226);

        // Warm golden city canyon glow rising from Manhattan streets far below.
        self.canvas
            .rect(0, 92, VIRTUAL_WIDTH as i32, 6, Color::rgb(0x46, 0x30, 0x2C));
        self.canvas
            .rect(0, 96, VIRTUAL_WIDTH as i32, 8, Color::rgb(0x28, 0x1E, 0x2A));

        // Street-level emergency vehicle light reflections pulsing far down on the avenue!
        if let Some(pass) = self.scene.emergency_pass() {
            self.draw_street_emergency_glow(pass);
        }
    }

    fn draw_empire_state_building(&mut self, cx: i32) {
        let stone = Color::rgb(0x1C, 0x20, 0x38);
        let lit_edge = Color::rgb(0x30, 0x36, 0x54);
        let gold_crown = Color::rgb(0xFF, 0xC8, 0x58);

        // Lower broad base.
        self.canvas.rect(cx - 14, 58, 28, 46, stone);
        // Mid Art-Deco setback.
        self.canvas.rect(cx - 10, 40, 20, 18, stone);
        self.canvas.rect(cx - 10, 40, 1, 18, lit_edge);
        // Upper tower & glowing observation deck.
        self.canvas.rect(cx - 6, 28, 12, 12, stone);
        self.canvas.rect(cx - 5, 30, 10, 2, gold_crown);
        // Crown & Art-Deco mast.
        self.canvas.rect(cx - 3, 23, 6, 5, lit_edge);
        self.canvas.rect(cx - 1, 18, 2, 5, gold_crown);
        self.canvas.rect(cx, 11, 1, 8, Color::rgb(0xD8, 0xE2, 0xF8));
        // Blinking red aviation warning beacon at the very tip.
        if (self.frame() / 7) % 2 == 0 {
            self.canvas
                .rect(cx - 1, 10, 3, 2, Color::rgb(0xFF, 0x24, 0x32));
            self.canvas.px(cx, 10, Color::rgb(0xFF, 0xD8, 0xD8));
        }

        // Illuminated vertical Art-Deco window strips.
        let mut wy = 44;
        while wy < 94 {
            for dx in [-8i32, -4, 0, 4, 8] {
                if wy < 58 && dx.abs() > 4 {
                    continue;
                }
                if ((wy + dx) % 3) != 0 {
                    self.canvas
                        .rect(cx + dx, wy, 2, 2, Color::rgb(0xFF, 0xDC, 0x86));
                }
            }
            wy += 4;
        }
    }

    fn draw_chrysler_building(&mut self, cx: i32) {
        let steel = Color::rgb(0x1E, 0x24, 0x3E);
        let silver = Color::rgb(0xC8, 0xD4, 0xEC);
        let warm_arch = Color::rgb(0xFF, 0xE2, 0x9C);

        // Main shaft.
        self.canvas.rect(cx - 8, 46, 16, 58, steel);
        // Iconic terraced Art-Deco sunburst crown arches.
        self.canvas.rect(cx - 7, 42, 14, 4, steel);
        self.canvas.rect(cx - 6, 43, 12, 1, warm_arch);
        self.canvas.rect(cx - 5, 38, 10, 4, steel);
        self.canvas.rect(cx - 4, 39, 8, 1, silver);
        self.canvas.rect(cx - 3, 34, 6, 4, steel);
        self.canvas.rect(cx - 2, 35, 4, 1, warm_arch);
        self.canvas.rect(cx - 1, 29, 2, 5, silver);
        self.canvas.rect(cx, 22, 1, 7, silver);

        // Crisp Chrysler windows.
        let mut wy = 50;
        while wy < 94 {
            self.canvas.rect(cx - 5, wy, 2, 2, warm_arch);
            self.canvas.rect(cx - 1, wy, 2, 2, silver);
            self.canvas.rect(cx + 3, wy, 2, 2, warm_arch);
            wy += 5;
        }
    }

    fn draw_street_emergency_glow(&mut self, pass: EmergencyPass) {
        let sx = pass.street_x();
        let flash_a = (self.frame() / 3) % 2 == 0;
        let (primary, secondary) = match pass.kind() {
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
        self.canvas.rect(sx - 26, 86, 52, 10, soft);
        self.canvas
            .rect(sx - 14, 90, 28, 6, scale_color(active, 185));
        self.canvas.rect(sx - 5, 93, 10, 3, active);
    }

    fn draw_3d_rooftop_floor(&mut self) {
        let tile_dark = Color::rgb(0x13, 0x15, 0x24);
        let tile_light = Color::rgb(0x1E, 0x22, 0x38);
        let gold_grout = Color::rgb(0x52, 0x44, 0x30);
        let cols = 12i32;

        for row in 0..(FLOOR_ROW_Y.len() - 1) {
            let y0 = FLOOR_ROW_Y[row];
            let y1 = FLOOR_ROW_Y[row + 1];
            for y in y0..y1 {
                let (lx, rx) = Self::roof_edges(y);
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
                    self.canvas.rect(x0, y, w, 1, color);
                    // Crisp Art-Deco gold perspective line separating columns.
                    self.canvas.px(x0, y, gold_grout);
                }
            }
        }
    }

    fn draw_3d_parapet_and_lamps(&mut self) {
        let stone_top = Color::rgb(0x6E, 0x72, 0x8A);
        let stone_face = Color::rgb(0x36, 0x3A, 0x52);
        let stone_shadow = Color::rgb(0x1E, 0x20, 0x32);
        let gold_trim = Color::rgb(0xE0, 0xB6, 0x52);

        // Back Art-Deco parapet balustrade (y = 96..104, x = 44..276).
        self.canvas.rect(44, 96, 232, 2, stone_top);
        self.canvas.rect(44, 98, 232, 1, gold_trim);
        self.canvas.rect(44, 102, 232, 2, stone_face);
        // Balusters with subtle openings showing the glowing NYC canyon behind.
        let mut bx = 48;
        while bx < 272 {
            self.canvas.rect(bx, 99, 3, 3, stone_face);
            self.canvas.px(bx + 3, 99, stone_shadow);
            bx += 7;
        }

        // 3D angled side parapets descending toward the left and right foreground edges.
        for y in 98..146 {
            let (lx, rx) = Self::roof_edges(y + 6);
            // Left angled stone wall & gold rail.
            self.canvas.rect(lx - 8, y, 8, 2, stone_face);
            self.canvas.rect(lx - 8, y - 2, 8, 2, stone_top);
            self.canvas.px(lx - 1, y - 1, gold_trim);
            // Right angled stone wall & gold rail.
            self.canvas.rect(rx, y, 8, 2, stone_face);
            self.canvas.rect(rx, y - 2, 8, 2, stone_top);
            self.canvas.px(rx, y - 1, gold_trim);
        }

        // Back terrace Art-Deco stone pillars + warm glowing globe lamps.
        for &px in &[44, 118, 202, 276] {
            self.draw_terrace_pillar(px, 94, DepthLayer::Midground);
        }
        // Foreground 3D side pillars (larger scale for depth).
        self.draw_terrace_pillar(14, 122, DepthLayer::Foreground);
        self.draw_terrace_pillar(306, 122, DepthLayer::Foreground);
    }

    fn draw_terrace_pillar(&mut self, cx: i32, top_y: i32, layer: DepthLayer) {
        let stone = Color::rgb(0x4A, 0x4E, 0x68);
        let cap = Color::rgb(0x84, 0x8A, 0xA4);
        let brass = Color::rgb(0xE8, 0xBC, 0x56);
        let halo = Color::rgb(0x64, 0x4C, 0x26);
        let globe = Color::rgb(0xFF, 0xEE, 0xB8);
        let core = Color::rgb(0xFF, 0xFC, 0xEE);

        match layer {
            DepthLayer::Foreground => {
                self.canvas.rect(cx - 5, top_y, 10, 18, stone);
                self.canvas.rect(cx - 6, top_y, 12, 2, cap);
                self.canvas.rect(cx - 4, top_y + 2, 8, 1, brass);
                // Warm Art-Deco globe lantern.
                self.canvas.rect(cx - 5, top_y - 9, 10, 8, halo);
                self.canvas.rect(cx - 3, top_y - 8, 6, 6, globe);
                self.canvas.rect(cx - 2, top_y - 7, 4, 4, core);
                self.canvas.rect(cx - 2, top_y - 2, 4, 2, brass);
            }
            DepthLayer::Midground => {
                self.canvas.rect(cx - 3, top_y, 6, 11, stone);
                self.canvas.rect(cx - 4, top_y, 8, 1, cap);
                self.canvas.rect(cx - 3, top_y + 1, 6, 1, brass);
                self.canvas.rect(cx - 3, top_y - 6, 6, 5, halo);
                self.canvas.rect(cx - 2, top_y - 5, 4, 4, globe);
                self.canvas.rect(cx - 1, top_y - 4, 2, 2, core);
                self.canvas.rect(cx - 1, top_y - 1, 2, 1, brass);
            }
        }
    }

    fn draw_string_lights(&mut self) {
        // Gentle catenary fairy-light strands draped across the back terrace pillars.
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
                self.canvas.rect(bx - 3, by - 1, 6, 1, wire);
                let twinkle = ((self.frame() / 6 + (span_idx as u32) * 3 + i as u32) % 6) == 0;
                let color = if twinkle {
                    Color::rgb(0xFF, 0xFA, 0xE6)
                } else {
                    Color::rgb(0xFF, 0xCE, 0x6C)
                };
                self.canvas.rect(bx, by, 2, 2, color);
            }
        }
    }

    fn draw_champagne_bar(&mut self) {
        let bx = 56;
        let by = 104;
        let mahogany = Color::rgb(0x3A, 0x1E, 0x1C);
        let marble_top = Color::rgb(0xE8, 0xE2, 0xD4);
        let gold = Color::rgb(0xE8, 0xBC, 0x52);

        // Bartender in crisp white tuxedo jacket behind the bar shaking a silver cocktail shaker.
        let shake = if (self.frame() / 3) % 2 == 0 { -1 } else { 1 };
        let tx = bx + 20;
        let ty = by - 9;
        self.canvas
            .rect(tx - 2, ty, 5, 4, Color::rgb(0xF0, 0xBE, 0x98)); // Head
        self.canvas
            .rect(tx - 2, ty - 1, 5, 2, Color::rgb(0x22, 0x18, 0x18)); // Slicked hair
        self.canvas
            .rect(tx - 3, ty + 4, 7, 6, Color::rgb(0xF2, 0xF0, 0xEA)); // White tux jacket
        self.canvas.px(tx, ty + 5, Color::rgb(0x16, 0x18, 0x24)); // Bow tie
                                                                  // Cocktail shaker glinting in hand.
        self.canvas
            .rect(tx + 4, ty + 2 + shake, 2, 4, Color::rgb(0xD6, 0xE2, 0xF4));

        // Backlit bottle display & Art-Deco champagne bar counter.
        self.canvas.rect(bx, by, 44, 12, mahogany);
        self.canvas.rect(bx - 1, by, 46, 2, marble_top);
        self.canvas.rect(bx, by + 2, 44, 1, gold);
        // Art-Deco gold chevron trim on front of bar.
        for dx in (4..40).step_by(8) {
            self.canvas.rect(bx + dx, by + 5, 4, 1, gold);
            self.canvas.rect(bx + dx + 1, by + 7, 2, 2, gold);
        }

        // Golden champagne pyramid & bottles on the marble bar top.
        self.canvas
            .rect(bx + 5, by - 4, 2, 4, Color::rgb(0x2C, 0xA8, 0x62)); // Emerald champagne bottle
        self.canvas
            .rect(bx + 8, by - 3, 2, 3, Color::rgb(0xE8, 0xA4, 0x38)); // Amber cognac bottle
        self.canvas
            .rect(bx + 32, by - 2, 6, 2, Color::rgb(0xFF, 0xE8, 0x98)); // Champagne flutes base
        self.canvas
            .rect(bx + 33, by - 4, 4, 2, Color::rgb(0xFF, 0xF2, 0xB8));
        self.canvas
            .rect(bx + 34, by - 6, 2, 2, Color::rgb(0xFF, 0xFA, 0xDC));
    }

    fn draw_jazz_corner(&mut self) {
        let jx = 238;
        let jy = 104;
        // Velvet-draped mini stage riser on back-right rooftop corner.
        self.canvas
            .rect(jx - 14, jy + 8, 34, 6, Color::rgb(0x4E, 0x16, 0x26));
        self.canvas
            .rect(jx - 14, jy + 8, 34, 1, Color::rgb(0xE6, 0xBC, 0x54));

        // Upright double bass leaning on the right side of the jazz riser.
        let ux = jx + 12;
        let uy = jy - 4;
        self.canvas
            .rect(ux, uy, 1, 13, Color::rgb(0x8A, 0x4C, 0x26)); // Neck
        self.canvas
            .rect(ux - 2, uy + 5, 5, 7, Color::rgb(0x74, 0x38, 0x1C)); // Body
        self.canvas
            .rect(ux, uy + 5, 1, 7, Color::rgb(0xE8, 0xD2, 0x9C)); // Strings

        // Swaying jazz saxophonist in black tuxedo & fedora.
        let frame = self.frame();
        let sway = WAVE_16[((frame / 5) as usize) % 16] / 2;
        let sx = jx - 2 + sway;
        let sy = jy - 8;
        self.canvas
            .rect(sx - 3, sy - 2, 7, 1, Color::rgb(0x14, 0x16, 0x22)); // Fedora brim
        self.canvas
            .rect(sx - 2, sy - 4, 5, 2, Color::rgb(0x1C, 0x1E, 0x2E)); // Fedora crown
        self.canvas
            .rect(sx - 2, sy - 1, 4, 4, Color::rgb(0x9E, 0x64, 0x40)); // Face
        self.canvas
            .rect(sx - 3, sy + 3, 6, 8, Color::rgb(0x14, 0x16, 0x24)); // Tuxedo torso
        self.canvas
            .rect(sx - 1, sy + 3, 2, 3, Color::rgb(0xF2, 0xF0, 0xE8)); // White shirt
        self.canvas
            .rect(sx - 2, sy + 11, 2, 5, Color::rgb(0x10, 0x12, 0x1C)); // Left leg
        self.canvas
            .rect(sx + 1, sy + 11, 2, 5, Color::rgb(0x10, 0x12, 0x1C)); // Right leg
                                                                        // Gleaming golden brass saxophone.
        self.canvas
            .rect(sx + 2, sy + 2, 2, 5, Color::rgb(0xF4, 0xC6, 0x46));
        self.canvas
            .rect(sx + 3, sy + 6, 3, 2, Color::rgb(0xFF, 0xE4, 0x82));
        // Floating golden musical sparkle drifting upward on the beat.
        let note_y = sy - 6 - ((frame / 4) % 8) as i32;
        self.canvas.px(sx + 6, note_y, Color::rgb(0xFF, 0xE2, 0x84));
        self.canvas
            .px(sx + 7, note_y - 1, Color::rgb(0xFF, 0xF6, 0xCC));
    }

    fn draw_cocktail_table(&mut self, cx: i32, feet_y: i32, layer: DepthLayer) {
        let gold = Color::rgb(0xE2, 0xB8, 0x52);
        let cloth = Color::rgb(0xF2, 0xEC, 0xE0);
        let shadow = Color::rgb(0xC6, 0xBC, 0xAE);
        let flame = if (self.frame() / 3) % 2 == 0 {
            Color::rgb(0xFF, 0xF0, 0x9C)
        } else {
            Color::rgb(0xFF, 0xB8, 0x44)
        };

        match layer {
            DepthLayer::Foreground => {
                // Pedestal & base.
                self.canvas.rect(cx - 5, feet_y - 2, 10, 2, gold);
                self.canvas.rect(cx - 1, feet_y - 15, 2, 13, gold);
                // Round ivory-cloth & gold-rimmed cocktail tabletop.
                self.canvas.rect(cx - 12, feet_y - 19, 24, 4, cloth);
                self.canvas.rect(cx - 10, feet_y - 15, 20, 2, shadow);
                self.canvas.rect(cx - 12, feet_y - 16, 24, 1, gold);
                // Glowing table candle & two champagne flutes.
                self.canvas
                    .rect(cx - 1, feet_y - 22, 2, 3, Color::rgb(0xFF, 0xF8, 0xE8));
                self.canvas.rect(cx - 1, feet_y - 24, 2, 2, flame);
                self.canvas
                    .rect(cx - 7, feet_y - 23, 2, 4, Color::rgb(0xFF, 0xE8, 0x9C));
                self.canvas
                    .rect(cx + 6, feet_y - 23, 2, 4, Color::rgb(0xFF, 0xE8, 0x9C));
            }
            DepthLayer::Midground => {
                self.canvas.rect(cx - 3, feet_y - 1, 6, 1, gold);
                self.canvas.rect(cx, feet_y - 10, 1, 9, gold);
                self.canvas.rect(cx - 7, feet_y - 13, 14, 3, cloth);
                self.canvas.rect(cx - 7, feet_y - 11, 14, 1, gold);
                self.canvas.px(cx, feet_y - 15, flame);
            }
        }
    }

    fn draw_guests(&mut self, layer: DepthLayer) {
        let frame = self.frame();
        for guest in &GUESTS {
            if guest.layer == layer {
                guest.draw(self.canvas, frame);
            }
        }
    }

    fn draw_dancing_couples(&mut self) {
        let frame = self.frame();
        for couple in &DANCING_COUPLES {
            couple.draw(self.canvas, frame);
        }
    }

    /// Draws a colossal King-Kong-scale gorilla rising behind the rooftop terrace so the floor and
    /// back balustrade (`y = 96..104`) occlude its body while its massive face peeks upward over
    /// the railing up to its nose.
    fn draw_parapet_gorilla_behind(&mut self, peek: ParapetGorilla) {
        let rise = peek.rise();
        if rise <= 0 {
            return;
        }
        let frame = self.frame();
        let cx = peek.x();
        let parapet_y = 96;
        let hy = parapet_y - rise;

        let fur_deep = Color::rgb(0x0B, 0x0C, 0x12);
        let fur_dark = Color::rgb(0x16, 0x17, 0x20);
        let fur_mid = Color::rgb(0x28, 0x2B, 0x36);
        let fur_hi = Color::rgb(0x3C, 0x40, 0x50);
        let silverback = Color::rgb(0x88, 0x90, 0xA4);
        let face_skin = Color::rgb(0x3E, 0x3A, 0x42);
        let face_hi = Color::rgb(0x54, 0x4E, 0x5A);
        let eye_white = Color::rgb(0xF4, 0xEE, 0xDC);
        let eye_amber = Color::rgb(0xD8, 0x92, 0x2C);

        // Colossal looming shoulders behind the balustrade (occluded below y = 96 by terrace).
        if rise >= 28 {
            let sy = parapet_y - (rise - 28) / 3;
            self.canvas.rect(cx - 68, sy, 136, 32, fur_dark);
            self.canvas.rect(cx - 60, sy, 120, 8, silverback);
        }

        // Colossal domed gorilla skull, sagittal crest, furry cheeks & ears.
        self.canvas.rect(cx - 12, hy - 12, 24, 4, fur_dark); // Top crest tuft
        self.canvas.rect(cx - 22, hy - 8, 44, 8, fur_dark); // Sagittal crest
        self.canvas.rect(cx - 16, hy - 6, 32, 4, fur_mid);
        self.canvas.rect(cx - 36, hy, 72, 72, fur_dark); // Colossal head (clipped at parapet_y)
        self.canvas.rect(cx - 42, hy + 12, 84, 48, fur_dark); // Broad furry cheeks
        self.canvas.rect(cx - 44, hy + 24, 88, 32, fur_mid); // Cheek fur texture
        self.canvas.rect(cx - 34, hy + 2, 68, 6, fur_mid); // Crown sheen

        // Huge gorilla ears on both sides of the head.
        self.canvas.rect(cx - 48, hy + 20, 8, 16, face_skin);
        self.canvas.rect(cx - 46, hy + 24, 4, 8, fur_deep);
        self.canvas.rect(cx + 40, hy + 20, 8, 16, face_skin);
        self.canvas.rect(cx + 42, hy + 24, 4, 8, fur_deep);

        // Massive overhanging Kong brow ridge.
        self.canvas.rect(cx - 32, hy + 12, 64, 10, fur_mid);
        self.canvas.rect(cx - 28, hy + 12, 56, 2, fur_hi);
        self.canvas.rect(cx - 30, hy + 22, 60, 4, fur_deep);

        // Colossal expressive Kong eyes glancing across the rooftop party (with occasional blink).
        self.canvas.rect(cx - 26, hy + 24, 20, 12, fur_deep);
        self.canvas.rect(cx + 6, hy + 24, 20, 12, fur_deep);
        let blinking = (frame % 43) < 2;
        if blinking {
            self.canvas.rect(cx - 24, hy + 30, 16, 2, fur_mid);
            self.canvas.rect(cx + 8, hy + 30, 16, 2, fur_mid);
        } else {
            let look = match (frame / 16) % 4 {
                0 => -2,
                2 => 2,
                _ => 0,
            };
            self.canvas.rect(cx - 22, hy + 26, 12, 8, eye_white);
            self.canvas.rect(cx + 10, hy + 26, 12, 8, eye_white);
            // Intense amber iris + dark pupil + bright glint.
            self.canvas.rect(cx - 18 + look, hy + 26, 6, 8, eye_amber);
            self.canvas.rect(cx + 14 + look, hy + 26, 6, 8, eye_amber);
            self.canvas.rect(cx - 18 + look, hy + 28, 4, 4, fur_deep);
            self.canvas.rect(cx + 14 + look, hy + 28, 4, 4, fur_deep);
            self.canvas.rect(cx - 20 + look, hy + 26, 2, 2, eye_white);
            self.canvas.rect(cx + 12 + look, hy + 26, 2, 2, eye_white);
        }

        // Colossal broad gorilla nose & flared nostrils resting right above the stone balustrade.
        self.canvas.rect(cx - 10, hy + 34, 20, 12, face_skin); // Nose bridge
        self.canvas.rect(cx - 26, hy + 44, 52, 28, face_skin); // Broad flared nose & upper muzzle
        self.canvas.rect(cx - 20, hy + 44, 40, 4, face_hi); // Nose ridge highlight
        self.canvas.rect(cx - 16, hy + 52, 8, 6, fur_deep); // Left colossal nostril
        self.canvas.rect(cx + 8, hy + 52, 8, 6, fur_deep); // Right colossal nostril
        self.canvas.rect(cx - 2, hy + 50, 4, 12, fur_mid); // Nasal septum
    }

    /// Draws the colossal gorilla's massive furry hands gripping the top of the back balustrade.
    fn draw_parapet_gorilla_hands(&mut self, peek: ParapetGorilla) {
        if peek.rise() < 16 {
            return;
        }
        let cx = peek.x();
        let rail_y = 96;
        let fur_deep = Color::rgb(0x0B, 0x0C, 0x12);
        let fur_dark = Color::rgb(0x16, 0x17, 0x20);
        let fur_mid = Color::rgb(0x28, 0x2B, 0x36);
        let face_skin = Color::rgb(0x3E, 0x3A, 0x42);

        // Colossal left & right Kong paws hooked over the stone & gold balustrade rail.
        for &hx in &[cx - 68, cx + 40] {
            self.canvas.rect(hx, rail_y - 4, 28, 10, fur_dark);
            self.canvas.rect(hx + 4, rail_y - 4, 20, 4, fur_mid);
            // Four huge curled gorilla fingers gripping down over the front of the parapet.
            for f in 0..4 {
                let fx = hx + 2 + f * 6;
                self.canvas.rect(fx, rail_y + 4, 4, 8, face_skin);
                self.canvas.rect(fx + 4, rail_y + 6, 2, 4, fur_deep);
            }
        }
    }

    /// Draws a colossal King-Kong-scale gorilla head rising from behind Tower 8
    /// (`x = 178..198, top_y = 48`) up to its nose; Tower 8 occludes everything below the nostrils.
    fn draw_skyscraper_gorilla_behind(&mut self, climb: SkyscraperGorilla) {
        let SkyscraperGorillaPose::Peeking { rise } = climb.pose() else {
            return;
        };
        if rise <= 0 {
            return;
        }
        let frame = self.frame();
        let cx = 188;
        let roof_y = 48;
        let hy = roof_y - rise;

        let fur_deep = Color::rgb(0x0B, 0x0C, 0x12);
        let fur_dark = Color::rgb(0x16, 0x17, 0x20);
        let fur_mid = Color::rgb(0x28, 0x2B, 0x36);
        let face_skin = Color::rgb(0x3E, 0x3A, 0x42);
        let face_hi = Color::rgb(0x54, 0x4E, 0x5A);
        let eye_white = Color::rgb(0xF4, 0xEE, 0xDC);
        let eye_amber = Color::rgb(0xD8, 0x92, 0x2C);

        // Colossal domed Kong skull, crest, ears & heavy brow ridge looming over the skyscraper.
        self.canvas.rect(cx - 12, hy - 6, 24, 6, fur_dark); // Sagittal crest
        self.canvas.rect(cx - 22, hy, 44, 40, fur_dark); // Colossal head (occluded below roof_y)
        self.canvas.rect(cx - 26, hy + 8, 52, 24, fur_dark); // Broad furry cheeks
        self.canvas.rect(cx - 30, hy + 10, 4, 10, face_skin); // Left ear
        self.canvas.rect(cx + 26, hy + 10, 4, 10, face_skin); // Right ear
        self.canvas.rect(cx - 20, hy + 6, 40, 6, fur_mid); // Heavy brow ridge
        self.canvas.rect(cx - 18, hy + 12, 36, 2, fur_deep);

        // Expressive eyes glancing left/right over the Manhattan skyline (with occasional blink).
        let blinking = (frame % 47) < 2;
        if blinking {
            self.canvas.rect(cx - 14, hy + 16, 10, 2, fur_mid);
            self.canvas.rect(cx + 4, hy + 16, 10, 2, fur_mid);
        } else {
            let look = if ((frame / 16) % 2) == 0 { 0 } else { 2 };
            self.canvas.rect(cx - 14, hy + 14, 8, 6, eye_white);
            self.canvas.rect(cx + 6, hy + 14, 8, 6, eye_white);
            self.canvas.rect(cx - 12 + look, hy + 14, 4, 6, eye_amber);
            self.canvas.rect(cx + 8 + look, hy + 14, 4, 6, eye_amber);
            self.canvas.rect(cx - 12 + look, hy + 16, 2, 2, fur_deep);
            self.canvas.rect(cx + 8 + look, hy + 16, 2, 2, fur_deep);
        }

        // Broad gorilla nose & nostrils resting right at the roofline (mouth stays hidden behind).
        self.canvas.rect(cx - 14, hy + 22, 28, 16, face_skin);
        self.canvas.rect(cx - 10, hy + 22, 20, 2, face_hi);
        self.canvas.rect(cx - 10, hy + 28, 6, 4, fur_deep);
        self.canvas.rect(cx + 4, hy + 28, 6, 4, fur_deep);
    }

    /// Draws the colossal King Kong gorilla climbing up/down Tower 8's left wall (`x = 178`), or
    /// its massive paws gripping both edges of the skyscraper roofline (`y = 48`) while peeking.
    fn draw_skyscraper_gorilla_front(&mut self, climb: SkyscraperGorilla) {
        let fur_dark = Color::rgb(0x16, 0x17, 0x20);
        let fur_mid = Color::rgb(0x28, 0x2B, 0x36);
        let silverback = Color::rgb(0x88, 0x90, 0xA4);
        let face_skin = Color::rgb(0x3E, 0x3A, 0x42);
        let eye_white = Color::rgb(0xF4, 0xEE, 0xDC);

        match climb.pose() {
            SkyscraperGorillaPose::Climbing { y } => {
                let wall_x = 178;
                let step = if ((self.frame() / 4) % 2) == 0 { 0 } else { 6 };

                // Colossal King Kong climbing hand-over-hand up the skyscraper facade.
                self.canvas.rect(wall_x - 26, y, 26, 30, fur_dark); // Colossal torso
                self.canvas.rect(wall_x - 26, y + 4, 14, 18, silverback); // Silverback mantle
                self.canvas.rect(wall_x - 22, y - 16, 18, 16, fur_dark); // Colossal domed head
                self.canvas.rect(wall_x - 18, y - 20, 10, 4, fur_dark); // Sagittal crest
                self.canvas.rect(wall_x - 12, y - 12, 10, 8, face_skin); // Broad muzzle
                self.canvas.rect(wall_x - 10, y - 12, 4, 2, eye_white); // Eye
                                                                        // Colossal alternating arms & legs gripping onto the skyscraper facade.
                self.canvas.rect(wall_x - 12, y - 8 + step, 18, 8, fur_mid); // Upper arm
                self.canvas.rect(wall_x + 2, y - 8 + step, 6, 8, face_skin); // Upper fist
                self.canvas.rect(wall_x - 16, y + 22 - step, 18, 8, fur_mid); // Lower leg
                self.canvas.rect(wall_x - 2, y + 22 - step, 6, 8, face_skin); // Foot
            }
            SkyscraperGorillaPose::Peeking { rise } if rise >= 10 => {
                // Colossal furry Kong paws gripping both corners of Tower 8's roofline.
                let roof_y = 48;
                self.canvas.rect(171, roof_y - 2, 14, 8, fur_dark);
                self.canvas.rect(174, roof_y + 4, 10, 4, face_skin);
                self.canvas.rect(191, roof_y - 2, 14, 8, fur_dark);
                self.canvas.rect(192, roof_y + 4, 10, 4, face_skin);
            }
            SkyscraperGorillaPose::Peeking { .. } => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screensaver::{VIRTUAL_HEIGHT, VIRTUAL_WIDTH};

    struct TestFb {
        pixels: [Color; (VIRTUAL_WIDTH * VIRTUAL_HEIGHT) as usize],
    }

    impl TestFb {
        const fn new() -> Self {
            Self {
                pixels: [Color::rgb(0, 0, 0); (VIRTUAL_WIDTH * VIRTUAL_HEIGHT) as usize],
            }
        }
    }

    impl Framebuffer for TestFb {
        fn width(&self) -> u32 {
            VIRTUAL_WIDTH
        }

        fn height(&self) -> u32 {
            VIRTUAL_HEIGHT
        }

        fn put_pixel(&mut self, x: u32, y: u32, color: Color) {
            if x < VIRTUAL_WIDTH && y < VIRTUAL_HEIGHT {
                self.pixels[(y * VIRTUAL_WIDTH + x) as usize] = color;
            }
        }

        fn get_pixel(&self, x: u32, y: u32) -> Color {
            if x < VIRTUAL_WIDTH && y < VIRTUAL_HEIGHT {
                self.pixels[(y * VIRTUAL_WIDTH + x) as usize]
            } else {
                Color::rgb(0, 0, 0)
            }
        }
    }

    #[test]
    fn renders_dancing_couples_and_gorilla_cameo_on_rooftop() {
        let mut scene = MidnightScene::seeded(0);
        let mut fb_a = TestFb::new();
        {
            let mut canvas = PixelCanvas::new(&mut fb_a);
            MidnightRenderer::new(&mut canvas, &scene).draw();
        }

        // Advance several frames so dancing couples glide & step across the marble floor.
        for _ in 0..12 {
            scene.step();
        }
        let mut fb_b = TestFb::new();
        {
            let mut canvas = PixelCanvas::new(&mut fb_b);
            MidnightRenderer::new(&mut canvas, &scene).draw();
        }

        // Verify pixels in the left-center dance floor region changed due to dancing couples.
        let mut dance_diff = 0u32;
        for y in 120..148 {
            for x in 94..132 {
                if fb_a.get_pixel(x, y) != fb_b.get_pixel(x, y) {
                    dance_diff += 1;
                }
            }
        }
        assert!(
            dance_diff > 20,
            "dancing couples must visibly animate on the rooftop dance floor (diff={dance_diff})"
        );

        // Advance until the colossal gorilla peeks over the back balustrade up to its nose.
        let mut parapet_x = None;
        for _ in 0..400 {
            scene.step();
            if let Some(peek) = scene.parapet_gorilla() {
                if peek.rise() == 64 {
                    parapet_x = Some(peek.x());
                    break;
                }
            }
        }
        let px = parapet_x.expect("gorilla must rise behind the rooftop parapet up to its nose");

        let mut fb_parapet = TestFb::new();
        {
            let mut canvas = PixelCanvas::new(&mut fb_parapet);
            MidnightRenderer::new(&mut canvas, &scene).draw();
        }

        // Colossal gorilla nose pixels must appear right above the balustrade (y=76..96) while the
        // stone parapet (y=96..98) stays cleanly in front of the gorilla's lower face.
        let face_skin = Color::rgb(0x3E, 0x3A, 0x42);
        let stone_top = Color::rgb(0x6E, 0x72, 0x8A);
        let mut parapet_nose_pixels = 0u32;
        for y in 76..96 {
            for x in (px - 26) as u32..(px + 26) as u32 {
                if fb_parapet.get_pixel(x, y) == face_skin {
                    parapet_nose_pixels += 1;
                }
            }
        }
        assert!(
            parapet_nose_pixels >= 400,
            "colossal peeking gorilla nose must appear right above the back balustrade (pixels={parapet_nose_pixels})"
        );
        assert_eq!(
            fb_parapet.get_pixel(px as u32, 96),
            stone_top,
            "rooftop parapet rail must occlude the gorilla below its nose"
        );

        // Advance until the gorilla climbs Tower 8 and peeks out from behind its roof up to its nose.
        let mut saw_skyscraper_peek = false;
        for _ in 0..900 {
            scene.step();
            if let Some(climb) = scene.skyscraper_gorilla() {
                if climb.pose() == (SkyscraperGorillaPose::Peeking { rise: 36 }) {
                    saw_skyscraper_peek = true;
                    break;
                }
            }
        }
        assert!(
            saw_skyscraper_peek,
            "gorilla must climb the skyscraper and peek out from behind its roof"
        );

        let mut fb_peek = TestFb::new();
        {
            let mut canvas = PixelCanvas::new(&mut fb_peek);
            MidnightRenderer::new(&mut canvas, &scene).draw();
        }
        let mut nose_pixels = 0u32;
        for y in 34..48 {
            for x in 174..202 {
                if fb_peek.get_pixel(x, y) == face_skin {
                    nose_pixels += 1;
                }
            }
        }
        assert!(
            nose_pixels >= 150,
            "colossal peeking gorilla nose must appear right above Tower 8's roofline (nose_pixels={nose_pixels})"
        );
    }
}
