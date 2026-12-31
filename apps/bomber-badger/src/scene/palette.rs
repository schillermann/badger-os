//! Classic SNES Bomber Badger color palette, 12 per-stage [`StagePalette`] themes, and
//! [`PlayerOutfit`] value object.

use badger_compositor::{Color, HudFigureColors};

use crate::arena::ArenaDesign;

pub(crate) const ACCENT_GOLD: Color = Color::rgb(0xFF, 0xD8, 0x4A);
pub(crate) const PIP_GOLD_BORDER: Color = Color::rgb(0xC8, 0x84, 0x10);
pub(crate) const ROSTER_BG: Color = Color::rgb(0x0E, 0x14, 0x28);
pub(crate) const ROSTER_ROW_HI: Color = Color::rgb(0x1C, 0x2A, 0x52);
pub(crate) const ROSTER_BORDER: Color = Color::rgb(0x2A, 0x44, 0x88);
pub(crate) const PIP_EMPTY: Color = Color::rgb(0x28, 0x34, 0x54);

// --- Shared Bomb, Flame & Power-Up Palette ---
pub(crate) const BOMB_BODY: Color = Color::rgb(0x1E, 0x24, 0x34);
pub(crate) const BOMB_SHINE: Color = Color::rgb(0x82, 0x94, 0xB4);
pub(crate) const BOMB_OUTLINE: Color = Color::rgb(0x0C, 0x10, 0x18);
pub(crate) const FUSE_CORD: Color = Color::rgb(0xD2, 0xA4, 0x5C);
pub(crate) const SPARK_BRIGHT: Color = Color::rgb(0xFF, 0xF0, 0x66);
pub(crate) const SPARK_HOT: Color = Color::rgb(0xFF, 0x55, 0x22);

pub(crate) const FLAME_CORE: Color = Color::rgb(0xFF, 0xFC, 0xC4);
pub(crate) const FLAME_MID: Color = Color::rgb(0xFF, 0xB8, 0x24);
pub(crate) const FLAME_OUTER: Color = Color::rgb(0xE8, 0x3B, 0x18);

pub(crate) const BRICK_LIGHT: Color = Color::rgb(0xE6, 0x9A, 0x5E);
pub(crate) const BRICK_DARK: Color = Color::rgb(0x8E, 0x4A, 0x22);
pub(crate) const BORDER_DARK: Color = Color::rgb(0x2E, 0x3A, 0x4A);

pub(crate) const ITEM_BG_BOMB: Color = Color::rgb(0x2A, 0x78, 0xD4);
pub(crate) const ITEM_BG_FIRE: Color = Color::rgb(0xD8, 0x46, 0x24);
pub(crate) const ITEM_BG_FULL_FIRE: Color = Color::rgb(0xB8, 0x18, 0x18);
pub(crate) const ITEM_BG_SPEED: Color = Color::rgb(0x2C, 0xA8, 0x64);
pub(crate) const ITEM_BG_KICK: Color = Color::rgb(0x36, 0x90, 0xA8);
pub(crate) const ITEM_BG_GLOVE: Color = Color::rgb(0xC8, 0x54, 0x20);
pub(crate) const ITEM_BG_SKULL: Color = Color::rgb(0x52, 0x1E, 0x6E);
pub(crate) const ITEM_FRAME: Color = Color::rgb(0xF8, 0xE8, 0x68);
pub(crate) const ITEM_FRAME_BRIGHT: Color = Color::rgb(0xFF, 0xFF, 0xFF);
pub(crate) const SKULL_BONE: Color = Color::rgb(0xEE, 0xE8, 0xF8);
pub(crate) const CURSE_AURA: Color = Color::rgb(0xB8, 0x40, 0xF0);

pub(crate) const SHADOW_DARK: Color = Color::rgb(0x14, 0x18, 0x20);
pub(crate) const CLOCK_BG: Color = Color::rgb(0x0E, 0x14, 0x22);
pub(crate) const CLOCK_BORDER: Color = Color::rgb(0x16, 0x1E, 0x28);
pub(crate) const CLOCK_TEXT: Color = Color::rgb(0xFF, 0xF8, 0xE0);
pub(crate) const HURRY_BANNER_BG: Color = Color::rgb(0x1A, 0x0C, 0x1C);

pub(crate) const SPRITE_OUTLINE: Color = Color::rgb(0x14, 0x16, 0x1E);
const BADGER_FUR_WHITE: Color = Color::rgb(0xF6, 0xF8, 0xFC);
const BADGER_FUR_SILVER: Color = Color::rgb(0xDC, 0xE0, 0xE8);

/// Floor checkerboard & cast-shadow colors (3 cohesive fields).
#[derive(Clone, Copy, Debug)]
pub(crate) struct FloorColors {
    pub(crate) light: Color,
    pub(crate) dark: Color,
    pub(crate) shadow: Color,
}

/// Outer arena border bevel colors (3 cohesive fields).
#[derive(Clone, Copy, Debug)]
pub(crate) struct BorderColors {
    pub(crate) base: Color,
    pub(crate) light: Color,
    pub(crate) dark: Color,
}

/// Interior hard-pillar colors (4 cohesive fields).
#[derive(Clone, Copy, Debug)]
pub(crate) struct PillarColors {
    pub(crate) face: Color,
    pub(crate) top: Color,
    pub(crate) shadow: Color,
    pub(crate) rivet: Color,
}

/// Soft-block brick/crate colors (4 cohesive fields).
#[derive(Clone, Copy, Debug)]
pub(crate) struct BrickColors {
    pub(crate) face: Color,
    pub(crate) light: Color,
    pub(crate) dark: Color,
    pub(crate) mortar: Color,
}

/// Complete terrain color scheme for one of the 12 Battle Stages (4 cohesive sub-palettes).
#[derive(Clone, Copy, Debug)]
pub(crate) struct StagePalette {
    pub(crate) floor: FloorColors,
    pub(crate) border: BorderColors,
    pub(crate) pillar: PillarColors,
    pub(crate) brick: BrickColors,
}

impl StagePalette {
    /// Returns the themed 16-bit palette for `design`.
    #[must_use]
    pub(crate) const fn for_design(design: ArenaDesign) -> Self {
        match design {
            ArenaDesign::NormalZone => Self {
                floor: FloorColors {
                    light: Color::rgb(0x46, 0xA8, 0x48),
                    dark: Color::rgb(0x3B, 0x96, 0x3D),
                    shadow: Color::rgb(0x28, 0x6C, 0x2B),
                },
                border: BorderColors {
                    base: Color::rgb(0x52, 0x64, 0x7A),
                    light: Color::rgb(0x88, 0x9C, 0xB4),
                    dark: Color::rgb(0x2E, 0x3A, 0x4A),
                },
                pillar: PillarColors {
                    face: Color::rgb(0x98, 0xA2, 0xAE),
                    top: Color::rgb(0xCE, 0xD6, 0xE0),
                    shadow: Color::rgb(0x52, 0x5B, 0x66),
                    rivet: Color::rgb(0x3D, 0x45, 0x4E),
                },
                brick: BrickColors {
                    face: Color::rgb(0xC8, 0x74, 0x3C),
                    light: Color::rgb(0xE6, 0x9A, 0x5E),
                    dark: Color::rgb(0x8E, 0x4A, 0x22),
                    mortar: Color::rgb(0x5A, 0x32, 0x1A),
                },
            },
            ArenaDesign::WesternZone => Self {
                floor: FloorColors {
                    light: Color::rgb(0xD8, 0xB0, 0x6E),
                    dark: Color::rgb(0xC8, 0x9E, 0x5C),
                    shadow: Color::rgb(0x96, 0x72, 0x3E),
                },
                border: BorderColors {
                    base: Color::rgb(0x7A, 0x48, 0x28),
                    light: Color::rgb(0xAA, 0x6E, 0x42),
                    dark: Color::rgb(0x4C, 0x2A, 0x16),
                },
                pillar: PillarColors {
                    face: Color::rgb(0x8C, 0x58, 0x32),
                    top: Color::rgb(0xB8, 0x80, 0x52),
                    shadow: Color::rgb(0x56, 0x32, 0x1A),
                    rivet: Color::rgb(0x3A, 0x20, 0x10),
                },
                brick: BrickColors {
                    face: Color::rgb(0xB6, 0x7E, 0x40),
                    light: Color::rgb(0xDC, 0xA8, 0x64),
                    dark: Color::rgb(0x7E, 0x50, 0x22),
                    mortar: Color::rgb(0x4E, 0x2E, 0x12),
                },
            },
            ArenaDesign::BombZone => Self {
                floor: FloorColors {
                    light: Color::rgb(0x5C, 0x64, 0x70),
                    dark: Color::rgb(0x50, 0x58, 0x64),
                    shadow: Color::rgb(0x38, 0x3E, 0x48),
                },
                border: BorderColors {
                    base: Color::rgb(0x78, 0x36, 0x2C),
                    light: Color::rgb(0xB4, 0x56, 0x40),
                    dark: Color::rgb(0x44, 0x1C, 0x16),
                },
                pillar: PillarColors {
                    face: Color::rgb(0x84, 0x8C, 0x98),
                    top: Color::rgb(0xBC, 0xC4, 0xD0),
                    shadow: Color::rgb(0x48, 0x4E, 0x58),
                    rivet: Color::rgb(0x2A, 0x2E, 0x36),
                },
                brick: BrickColors {
                    face: Color::rgb(0x9E, 0x5E, 0x46),
                    light: Color::rgb(0xC6, 0x82, 0x66),
                    dark: Color::rgb(0x6E, 0x3A, 0x28),
                    mortar: Color::rgb(0x42, 0x22, 0x18),
                },
            },
            ArenaDesign::JumpZone => Self {
                floor: FloorColors {
                    light: Color::rgb(0x42, 0x9A, 0x78),
                    dark: Color::rgb(0x36, 0x88, 0x68),
                    shadow: Color::rgb(0x24, 0x5E, 0x48),
                },
                border: BorderColors {
                    base: Color::rgb(0x3E, 0x64, 0x5E),
                    light: Color::rgb(0x6C, 0x9A, 0x90),
                    dark: Color::rgb(0x22, 0x3A, 0x36),
                },
                pillar: PillarColors {
                    face: Color::rgb(0x74, 0x94, 0x8E),
                    top: Color::rgb(0xA8, 0xC8, 0xC0),
                    shadow: Color::rgb(0x40, 0x58, 0x54),
                    rivet: Color::rgb(0x28, 0x38, 0x36),
                },
                brick: BrickColors {
                    face: Color::rgb(0xB4, 0x82, 0x48),
                    light: Color::rgb(0xDA, 0xA8, 0x6A),
                    dark: Color::rgb(0x7E, 0x56, 0x28),
                    mortar: Color::rgb(0x4E, 0x34, 0x18),
                },
            },
            ArenaDesign::BeltZone => Self {
                floor: FloorColors {
                    light: Color::rgb(0x6A, 0x76, 0x82),
                    dark: Color::rgb(0x5E, 0x6A, 0x76),
                    shadow: Color::rgb(0x40, 0x4A, 0x54),
                },
                border: BorderColors {
                    base: Color::rgb(0x48, 0x56, 0x68),
                    light: Color::rgb(0x7C, 0x8E, 0xA4),
                    dark: Color::rgb(0x28, 0x32, 0x3E),
                },
                pillar: PillarColors {
                    face: Color::rgb(0x90, 0x9A, 0xA4),
                    top: Color::rgb(0xC8, 0xD2, 0xDC),
                    shadow: Color::rgb(0x50, 0x58, 0x62),
                    rivet: Color::rgb(0xD8, 0xA6, 0x28),
                },
                brick: BrickColors {
                    face: Color::rgb(0xA8, 0x6C, 0x3E),
                    light: Color::rgb(0xCE, 0x92, 0x5E),
                    dark: Color::rgb(0x74, 0x46, 0x22),
                    mortar: Color::rgb(0x48, 0x2A, 0x14),
                },
            },
            ArenaDesign::TunnelZone => Self {
                floor: FloorColors {
                    light: Color::rgb(0x4C, 0x8C, 0x44),
                    dark: Color::rgb(0x40, 0x7C, 0x38),
                    shadow: Color::rgb(0x2A, 0x56, 0x24),
                },
                border: BorderColors {
                    base: Color::rgb(0x5C, 0x4A, 0x3A),
                    light: Color::rgb(0x8C, 0x74, 0x5E),
                    dark: Color::rgb(0x36, 0x2A, 0x20),
                },
                pillar: PillarColors {
                    face: Color::rgb(0x7A, 0x6E, 0x62),
                    top: Color::rgb(0xAC, 0x9E, 0x90),
                    shadow: Color::rgb(0x48, 0x40, 0x38),
                    rivet: Color::rgb(0x2E, 0x28, 0x22),
                },
                brick: BrickColors {
                    face: Color::rgb(0xA8, 0x6E, 0x48),
                    light: Color::rgb(0xCE, 0x94, 0x6A),
                    dark: Color::rgb(0x74, 0x46, 0x2A),
                    mortar: Color::rgb(0x48, 0x2A, 0x18),
                },
            },
            ArenaDesign::DuelZone => Self {
                floor: FloorColors {
                    light: Color::rgb(0x58, 0x48, 0x82),
                    dark: Color::rgb(0x4C, 0x3C, 0x74),
                    shadow: Color::rgb(0x32, 0x26, 0x52),
                },
                border: BorderColors {
                    base: Color::rgb(0x84, 0x64, 0x28),
                    light: Color::rgb(0xD4, 0xA8, 0x44),
                    dark: Color::rgb(0x4C, 0x36, 0x14),
                },
                pillar: PillarColors {
                    face: Color::rgb(0x98, 0x88, 0xB4),
                    top: Color::rgb(0xCC, 0xBE, 0xE4),
                    shadow: Color::rgb(0x56, 0x4A, 0x6E),
                    rivet: Color::rgb(0xE8, 0xC0, 0x48),
                },
                brick: BrickColors {
                    face: Color::rgb(0x8E, 0x52, 0x78),
                    light: Color::rgb(0xB8, 0x78, 0xA0),
                    dark: Color::rgb(0x5E, 0x30, 0x4E),
                    mortar: Color::rgb(0x3A, 0x1C, 0x30),
                },
            },
            ArenaDesign::FlowerZone => Self {
                floor: FloorColors {
                    light: Color::rgb(0x58, 0xBE, 0x52),
                    dark: Color::rgb(0x4A, 0xAE, 0x46),
                    shadow: Color::rgb(0x32, 0x7E, 0x30),
                },
                border: BorderColors {
                    base: Color::rgb(0x3A, 0x7E, 0x3E),
                    light: Color::rgb(0x6C, 0xB8, 0x68),
                    dark: Color::rgb(0x20, 0x4E, 0x22),
                },
                pillar: PillarColors {
                    face: Color::rgb(0xB6, 0xB0, 0x9C),
                    top: Color::rgb(0xE2, 0xDC, 0xC8),
                    shadow: Color::rgb(0x74, 0x6E, 0x5E),
                    rivet: Color::rgb(0x4E, 0x4A, 0x3E),
                },
                brick: BrickColors {
                    face: Color::rgb(0x3C, 0x94, 0x3A),
                    light: Color::rgb(0x64, 0xC2, 0x5A),
                    dark: Color::rgb(0x26, 0x64, 0x26),
                    mortar: Color::rgb(0x1C, 0x48, 0x1C),
                },
            },
            ArenaDesign::LightZone => Self {
                floor: FloorColors {
                    light: Color::rgb(0x3A, 0x48, 0x6E),
                    dark: Color::rgb(0x30, 0x3E, 0x62),
                    shadow: Color::rgb(0x1E, 0x28, 0x44),
                },
                border: BorderColors {
                    base: Color::rgb(0x2A, 0x34, 0x52),
                    light: Color::rgb(0x52, 0x64, 0x8E),
                    dark: Color::rgb(0x16, 0x1C, 0x30),
                },
                pillar: PillarColors {
                    face: Color::rgb(0x66, 0x74, 0x96),
                    top: Color::rgb(0x98, 0xA8, 0xCC),
                    shadow: Color::rgb(0x36, 0x40, 0x58),
                    rivet: Color::rgb(0x22, 0x28, 0x3A),
                },
                brick: BrickColors {
                    face: Color::rgb(0x6E, 0x5E, 0x86),
                    light: Color::rgb(0x96, 0x84, 0xB0),
                    dark: Color::rgb(0x48, 0x3C, 0x5C),
                    mortar: Color::rgb(0x2A, 0x22, 0x38),
                },
            },
            ArenaDesign::PowerZone => Self {
                floor: FloorColors {
                    light: Color::rgb(0x4A, 0x40, 0x4C),
                    dark: Color::rgb(0x3E, 0x34, 0x40),
                    shadow: Color::rgb(0x28, 0x20, 0x2A),
                },
                border: BorderColors {
                    base: Color::rgb(0x96, 0x38, 0x24),
                    light: Color::rgb(0xDC, 0x64, 0x34),
                    dark: Color::rgb(0x54, 0x1C, 0x12),
                },
                pillar: PillarColors {
                    face: Color::rgb(0x88, 0x7A, 0x7E),
                    top: Color::rgb(0xC2, 0xB2, 0xB6),
                    shadow: Color::rgb(0x4E, 0x44, 0x48),
                    rivet: Color::rgb(0xFF, 0x98, 0x28),
                },
                brick: BrickColors {
                    face: Color::rgb(0xC8, 0x74, 0x3C),
                    light: Color::rgb(0xE6, 0x9A, 0x5E),
                    dark: Color::rgb(0x8E, 0x4A, 0x22),
                    mortar: Color::rgb(0x5A, 0x32, 0x1A),
                },
            },
            ArenaDesign::WarpZone => Self {
                floor: FloorColors {
                    light: Color::rgb(0x2C, 0x5A, 0x7A),
                    dark: Color::rgb(0x24, 0x4C, 0x6A),
                    shadow: Color::rgb(0x16, 0x32, 0x48),
                },
                border: BorderColors {
                    base: Color::rgb(0x22, 0x4A, 0x6E),
                    light: Color::rgb(0x48, 0xA8, 0xD8),
                    dark: Color::rgb(0x12, 0x28, 0x3E),
                },
                pillar: PillarColors {
                    face: Color::rgb(0x64, 0x8E, 0xAC),
                    top: Color::rgb(0x9A, 0xC8, 0xE4),
                    shadow: Color::rgb(0x34, 0x50, 0x66),
                    rivet: Color::rgb(0x48, 0xF0, 0xFF),
                },
                brick: BrickColors {
                    face: Color::rgb(0x4C, 0x78, 0x9E),
                    light: Color::rgb(0x74, 0xA8, 0xD0),
                    dark: Color::rgb(0x30, 0x50, 0x6E),
                    mortar: Color::rgb(0x1C, 0x32, 0x48),
                },
            },
            ArenaDesign::SpeedZone => Self {
                floor: FloorColors {
                    light: Color::rgb(0x48, 0x4E, 0x5A),
                    dark: Color::rgb(0x3E, 0x44, 0x50),
                    shadow: Color::rgb(0x28, 0x2C, 0x36),
                },
                border: BorderColors {
                    base: Color::rgb(0xC8, 0x2C, 0x2C),
                    light: Color::rgb(0xF4, 0xF4, 0xF4),
                    dark: Color::rgb(0x78, 0x18, 0x18),
                },
                pillar: PillarColors {
                    face: Color::rgb(0x94, 0x9C, 0xA8),
                    top: Color::rgb(0xD4, 0xDC, 0xE6),
                    shadow: Color::rgb(0x52, 0x58, 0x64),
                    rivet: Color::rgb(0xFF, 0xD8, 0x38),
                },
                brick: BrickColors {
                    face: Color::rgb(0xD4, 0x68, 0x28),
                    light: Color::rgb(0xF4, 0x92, 0x4A),
                    dark: Color::rgb(0x96, 0x42, 0x18),
                    mortar: Color::rgb(0x5C, 0x28, 0x10),
                },
            },
        }
    }
}

const PLAYER_OUTFITS: [HudFigureColors; 4] = [
    // P1: Classic White/Charcoal Badger (blue tunic + pink boots & cuffs)
    HudFigureColors::new(
        BADGER_FUR_WHITE,
        Color::rgb(0x36, 0x3C, 0x4A),
        Color::rgb(0x32, 0x6C, 0xD8),
        Color::rgb(0xF0, 0x58, 0x94),
    ),
    // P2: Shadow Badger (silver-white fur, charcoal stripes, slate tunic + gold boots & cuffs)
    HudFigureColors::new(
        BADGER_FUR_SILVER,
        Color::rgb(0x32, 0x36, 0x42),
        Color::rgb(0x46, 0x4C, 0x5E),
        Color::rgb(0xF4, 0xC4, 0x28),
    ),
    // P3: Crimson Badger (white fur, crimson stripes, dark red tunic + gold boots & cuffs)
    HudFigureColors::new(
        BADGER_FUR_WHITE,
        Color::rgb(0xC8, 0x2C, 0x2C),
        Color::rgb(0xA8, 0x1E, 0x24),
        Color::rgb(0xFF, 0xD8, 0x4A),
    ),
    // P4: Cobalt Badger (white fur, cobalt stripes, deep blue tunic + cyan boots & cuffs)
    HudFigureColors::new(
        BADGER_FUR_WHITE,
        Color::rgb(0x26, 0x78, 0xD8),
        Color::rgb(0x1C, 0x5C, 0xB0),
        Color::rgb(0x70, 0xF0, 0xFF),
    ),
];

/// Returns the immutable 4-tone badger outfit palette for player slot `idx` (`0..4`).
#[must_use]
pub(crate) const fn player_outfit(idx: usize) -> HudFigureColors {
    PLAYER_OUTFITS[idx % PLAYER_OUTFITS.len()]
}

#[must_use]
pub(crate) const fn dim_half(c: Color) -> Color {
    Color::rgb(c.red() >> 1, c.green() >> 1, c.blue() >> 1)
}
