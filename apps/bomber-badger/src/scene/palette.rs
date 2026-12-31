//! Classic SNES Bomber Badger color palette and [`PlayerOutfit`] value object.

use badger_compositor::{Color, HudFigureColors};

pub(crate) const ACCENT_GOLD: Color = Color::rgb(0xFF, 0xD8, 0x4A);
pub(crate) const PIP_GOLD_BORDER: Color = Color::rgb(0xC8, 0x84, 0x10);
pub(crate) const ROSTER_BG: Color = Color::rgb(0x0E, 0x14, 0x28);
pub(crate) const ROSTER_ROW_HI: Color = Color::rgb(0x1C, 0x2A, 0x52);
pub(crate) const ROSTER_BORDER: Color = Color::rgb(0x2A, 0x44, 0x88);
pub(crate) const PIP_EMPTY: Color = Color::rgb(0x28, 0x34, 0x54);

// --- Terrain & Arena Palette ---
pub(crate) const GRASS_LIGHT: Color = Color::rgb(0x46, 0xA8, 0x48);
pub(crate) const GRASS_DARK: Color = Color::rgb(0x3B, 0x96, 0x3D);
pub(crate) const GRASS_SHADOW: Color = Color::rgb(0x28, 0x6C, 0x2B);

pub(crate) const BORDER_BASE: Color = Color::rgb(0x52, 0x64, 0x7A);
pub(crate) const BORDER_LIGHT: Color = Color::rgb(0x88, 0x9C, 0xB4);
pub(crate) const BORDER_DARK: Color = Color::rgb(0x2E, 0x3A, 0x4A);

pub(crate) const PILLAR_FACE: Color = Color::rgb(0x98, 0xA2, 0xAE);
pub(crate) const PILLAR_TOP: Color = Color::rgb(0xCE, 0xD6, 0xE0);
pub(crate) const PILLAR_SHADOW: Color = Color::rgb(0x52, 0x5B, 0x66);
pub(crate) const PILLAR_RIVET: Color = Color::rgb(0x3D, 0x45, 0x4E);

pub(crate) const BRICK_FACE: Color = Color::rgb(0xC8, 0x74, 0x3C);
pub(crate) const BRICK_LIGHT: Color = Color::rgb(0xE6, 0x9A, 0x5E);
pub(crate) const BRICK_DARK: Color = Color::rgb(0x8E, 0x4A, 0x22);
pub(crate) const BRICK_MORTAR: Color = Color::rgb(0x5A, 0x32, 0x1A);

// --- Bomb, Flame & Power-Up Palette ---
pub(crate) const BOMB_BODY: Color = Color::rgb(0x1E, 0x24, 0x34);
pub(crate) const BOMB_SHINE: Color = Color::rgb(0x82, 0x94, 0xB4);
pub(crate) const BOMB_OUTLINE: Color = Color::rgb(0x0C, 0x10, 0x18);
pub(crate) const FUSE_CORD: Color = Color::rgb(0xD2, 0xA4, 0x5C);
pub(crate) const SPARK_BRIGHT: Color = Color::rgb(0xFF, 0xF0, 0x66);
pub(crate) const SPARK_HOT: Color = Color::rgb(0xFF, 0x55, 0x22);

pub(crate) const FLAME_CORE: Color = Color::rgb(0xFF, 0xFC, 0xC4);
pub(crate) const FLAME_MID: Color = Color::rgb(0xFF, 0xB8, 0x24);
pub(crate) const FLAME_OUTER: Color = Color::rgb(0xE8, 0x3B, 0x18);

pub(crate) const ITEM_BG_BOMB: Color = Color::rgb(0x2A, 0x78, 0xD4);
pub(crate) const ITEM_BG_FIRE: Color = Color::rgb(0xD8, 0x46, 0x24);
pub(crate) const ITEM_BG_SPEED: Color = Color::rgb(0x2C, 0xA8, 0x64);
pub(crate) const ITEM_FRAME: Color = Color::rgb(0xF8, 0xE8, 0x68);
pub(crate) const ITEM_FRAME_BRIGHT: Color = Color::rgb(0xFF, 0xFF, 0xFF);

pub(crate) const TIMER_SAFE: Color = Color::rgb(0x4E, 0xD8, 0x64);
pub(crate) const TIMER_EMPTY: Color = Color::rgb(0x1E, 0x26, 0x30);

pub(crate) const SPRITE_OUTLINE: Color = Color::rgb(0x14, 0x16, 0x1E);
const SPRITE_SKIN: Color = Color::rgb(0xFD, 0xD2, 0xA8);

/// Immutable outfit palette for one of the 4 classic SNES Bomber Badger players.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PlayerOutfit {
    pub(crate) helmet: Color,
    pub(crate) body: Color,
    pub(crate) accent: Color,
    pub(crate) skin: Color,
}

impl PlayerOutfit {
    const SLOTS: [Self; 4] = [
        // P1: White Bomber Badger (classic blue suit + pink boots/antenna)
        Self {
            helmet: Color::rgb(0xF6, 0xF8, 0xFC),
            body: Color::rgb(0x32, 0x6C, 0xD8),
            accent: Color::rgb(0xF0, 0x58, 0x94),
            skin: SPRITE_SKIN,
        },
        // P2: Black Bomber Badger (charcoal helmet + yellow/gold visor & boots)
        Self {
            helmet: Color::rgb(0x2A, 0x2E, 0x38),
            body: Color::rgb(0x46, 0x4C, 0x5E),
            accent: Color::rgb(0xF4, 0xC4, 0x28),
            skin: SPRITE_SKIN,
        },
        // P3: Red Bomber Badger (crimson helmet + white/gold accents)
        Self {
            helmet: Color::rgb(0xE0, 0x32, 0x32),
            body: Color::rgb(0xA8, 0x1E, 0x24),
            accent: Color::rgb(0xFF, 0xD8, 0x4A),
            skin: SPRITE_SKIN,
        },
        // P4: Blue/Cyan Bomber Badger (cobalt helmet + cyan accents)
        Self {
            helmet: Color::rgb(0x26, 0x94, 0xE8),
            body: Color::rgb(0x1C, 0x5C, 0xB0),
            accent: Color::rgb(0x70, 0xF0, 0xFF),
            skin: SPRITE_SKIN,
        },
    ];

    #[must_use]
    pub(crate) const fn for_slot(idx: usize) -> Self {
        Self::SLOTS[idx % Self::SLOTS.len()]
    }

    #[must_use]
    pub(crate) const fn dimmed(self) -> Self {
        Self {
            helmet: dim_color(self.helmet, 2),
            body: dim_color(self.body, 2),
            accent: dim_color(self.accent, 2),
            skin: dim_color(self.skin, 2),
        }
    }

    #[must_use]
    pub(crate) const fn figure_colors(self) -> HudFigureColors {
        HudFigureColors::new(self.helmet, self.body, self.accent)
    }
}

#[must_use]
const fn dim_color(c: Color, divisor: u8) -> Color {
    Color::rgb(c.red() / divisor, c.green() / divisor, c.blue() / divisor)
}
