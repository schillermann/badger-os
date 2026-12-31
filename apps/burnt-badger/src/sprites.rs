//! 2.5D top-down pixel-art sprites, directional Badger Chefs, shaded kitchen stations,
//! and action VFX for **Burnt Badger** (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

use badger_compositor::Color;

use crate::engine::{Chef, PROGRESS_DONE, PROGRESS_WARN};
use crate::levels::{Biome, LevelDef, TileKind};
use crate::model::{
    CarryItem, Facing, Ingredient, MASK_BUN, MASK_CHEESE, MASK_LETTUCE, MASK_ONION_SOUP,
    MASK_PATTY, MASK_TOMATO, MASK_TOMATO_SOUP, MAX_PLAYERS,
};

pub(crate) const OUTLINE: Color = Color::rgb(0x14, 0x17, 0x22);
pub(crate) const TEXT_WHITE: Color = Color::rgb(0xF6, 0xF8, 0xFC);
pub(crate) const TEXT_GOLD: Color = Color::rgb(0xFF, 0xD6, 0x38);
pub(crate) const TEXT_RED: Color = Color::rgb(0xFF, 0x4E, 0x4E);
pub(crate) const TEXT_GREEN: Color = Color::rgb(0x44, 0xE6, 0x78);

pub(crate) const BADGER_LIGHT: Color = Color::rgb(0xEC, 0xF0, 0xF8);
const BADGER_SHADE: Color = Color::rgb(0xC2, 0xCA, 0xDA);
pub(crate) const BADGER_DARK: Color = Color::rgb(0x22, 0x26, 0x34);
pub(crate) const BADGER_NOSE: Color = Color::rgb(0x10, 0x12, 0x18);

const PATTY_BROWN: Color = Color::rgb(0x6E, 0x36, 0x1C);
const TOMATO_SOUP_RED: Color = Color::rgb(0xF0, 0x44, 0x34);
const ONION_SOUP_GOLD: Color = Color::rgb(0xE8, 0xB8, 0x44);
const SESAME_CREAM: Color = Color::rgb(0xFF, 0xF4, 0xD4);

pub(crate) const PLAYER_RING_COLORS: [Color; MAX_PLAYERS] = [
    Color::rgb(0x38, 0xD4, 0xFF), // P1 Cyan
    Color::rgb(0xFF, 0x56, 0x78), // P2 Coral
    Color::rgb(0x56, 0xEC, 0x78), // P3 Lime
    Color::rgb(0xFF, 0xD0, 0x36), // P4 Gold
];

/// Grid + tile-local pixel coordinates for sampling a `16 × 16` kitchen tile.
#[derive(Clone, Copy)]
pub(crate) struct TilePixel {
    pub tx: i32,
    pub ty: i32,
    pub lx: i32,
    pub ly: i32,
}

/// Visual burner state for a kitchen stove tile.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum StoveState {
    Idle,
    Active,
    Hot,
}

#[derive(Clone, Copy)]
struct CounterPalette {
    top_hi: Color,
    top_mid: Color,
    top_lip: Color,
    front_mid: Color,
    front_dark: Color,
}

impl CounterPalette {
    const fn from_base(base: Color) -> Self {
        Self {
            top_hi: brighten(base, 30),
            top_mid: brighten(base, 16),
            top_lip: darken(base, 14),
            front_mid: darken(base, 30),
            front_dark: darken(base, 48),
        }
    }

    fn sample(self, lx: i32, ly: i32, with_handle: bool) -> Color {
        if ly < 11 {
            if on_top_rim(lx, ly) {
                OUTLINE
            } else if ly == 10 {
                self.top_lip
            } else if ly == 1 || lx == 1 {
                self.top_hi
            } else {
                self.top_mid
            }
        } else {
            sample_cabinet_front(lx, ly, self.front_mid, self.front_dark, with_handle)
        }
    }
}

#[inline]
const fn brighten(c: Color, add: u8) -> Color {
    Color::rgb(
        c.red().saturating_add(add),
        c.green().saturating_add(add),
        c.blue().saturating_add(add),
    )
}

#[inline]
const fn darken(c: Color, sub: u8) -> Color {
    Color::rgb(
        c.red().saturating_sub(sub),
        c.green().saturating_sub(sub),
        c.blue().saturating_sub(sub),
    )
}

#[inline]
const fn on_top_rim(lx: i32, ly: i32) -> bool {
    lx == 0 || lx == 15 || ly == 0
}

#[inline]
const fn on_front_rim(lx: i32, ly: i32) -> bool {
    ly == 15 || lx == 0 || lx == 15
}

fn sample_cabinet_front(
    lx: i32,
    ly: i32,
    front_mid: Color,
    front_dark: Color,
    with_handle: bool,
) -> Color {
    if on_front_rim(lx, ly) {
        OUTLINE
    } else if ly == 11 {
        front_dark
    } else if with_handle && ly == 12 && (6..=9).contains(&lx) {
        Color::rgb(0xD8, 0xC8, 0x98)
    } else if lx == 2 || lx == 13 || ly == 14 {
        front_dark
    } else {
        front_mid
    }
}

// ===========================================================================
// 1. 2.5D Kitchen Tiles (3/4 Top-Down with Front Faces & Cast Floor Shadows)
// ===========================================================================

/// Samples a `16 × 16` kitchen tile in 3/4 top-down 2.5D perspective with
/// neighbor-aware floor cast shadows and shaded vertical front faces.
pub(crate) fn sample_kitchen_tile_25d(
    level: &LevelDef,
    tp: TilePixel,
    tick: u32,
    stove: StoveState,
) -> Color {
    match level.tile_at(tp.tx, tp.ty) {
        TileKind::Floor => sample_floor_25d(level, tp),
        TileKind::Wall => {
            if is_exterior_wall(level, tp.tx, tp.ty) {
                sample_biome_exterior(level, tp, tick)
            } else {
                sample_wall_25d(level.biome, tp.lx, tp.ly)
            }
        }
        TileKind::Counter => {
            CounterPalette::from_base(level.biome.counter_color()).sample(tp.lx, tp.ly, true)
        }
        TileKind::Crate(ing) => sample_crate_25d(ing, tp.lx, tp.ly),
        TileKind::CuttingBoard => sample_cutting_board_25d(level.biome, tp.lx, tp.ly),
        TileKind::Stove => sample_stove_25d(tp.lx, tp.ly, tick, stove),
        TileKind::PlateStack => sample_plate_stack_25d(level.biome, tp.lx, tp.ly),
        TileKind::Sink => sample_sink_25d(level.biome, tp.lx, tp.ly, tick),
        TileKind::ServingWindow => sample_serving_window_25d(tp.lx, tp.ly, tick),
        TileKind::TrashCan => sample_trash_25d(tp.lx, tp.ly),
        TileKind::Conveyor(dir) => sample_conveyor_25d(dir, tp.lx, tp.ly, tick),
        TileKind::ExtinguisherStand => sample_extinguisher_stand_25d(tp.lx, tp.ly),
    }
}

fn sample_floor_25d(level: &LevelDef, tp: TilePixel) -> Color {
    let (fl_a, fl_b) = level.biome.floor_colors();
    let mut c = if (tp.tx + tp.ty) % 2 == 0 { fl_a } else { fl_b };
    if tp.lx == 0 || tp.ly == 0 {
        c = darken(c, 12);
    } else if tp.lx == 1 && tp.ly == 1 {
        c = brighten(c, 10);
    }

    let above_solid = !level.tile_at(tp.tx, tp.ty - 1).is_walkable();
    let left_solid = !level.tile_at(tp.tx - 1, tp.ty).is_walkable();
    if above_solid {
        let sub = match tp.ly {
            0 => 48,
            1 => 32,
            2 => 16,
            _ => 0,
        };
        c = darken(c, sub);
    }
    if left_solid {
        let sub = match tp.lx {
            0 => 28,
            1 => 14,
            _ => 0,
        };
        c = darken(c, sub);
    }
    if !above_solid
        && !left_solid
        && !level.tile_at(tp.tx - 1, tp.ty - 1).is_walkable()
        && tp.lx < 2
        && tp.ly < 2
    {
        c = darken(c, 18);
    }
    c
}

fn is_exterior_wall(level: &LevelDef, tx: i32, ty: i32) -> bool {
    for dy in -1..=1 {
        for dx in -1..=1 {
            if (dx != 0 || dy != 0) && !matches!(level.tile_at(tx + dx, ty + dy), TileKind::Wall) {
                return false;
            }
        }
    }
    true
}

fn sample_biome_exterior(level: &LevelDef, tp: TilePixel, tick: u32) -> Color {
    // Soft exterior cast shadow when directly below or right of the kitchen perimeter wall.
    let shadow = !is_exterior_wall(level, tp.tx, tp.ty - 1) && tp.ly < 3
        || !is_exterior_wall(level, tp.tx - 1, tp.ty) && tp.lx < 2;
    let base = match level.biome {
        Biome::Meadow => {
            if tp.tx <= 3 {
                sample_street_side(tp)
            } else if tp.tx >= 16 {
                sample_dining_patio(tp, tick)
            } else {
                sample_meadow_grass(tp)
            }
        }
        Biome::Harbor => {
            let wave = (tp.lx + (tick as i32 / 3) + tp.ty * 5) & 7;
            if wave == 0 && (tp.ly == 4 || tp.ly == 11) {
                Color::rgb(0x8E, 0xD4, 0xF4)
            } else if (tp.tx + tp.ty) % 2 == 0 {
                Color::rgb(0x24, 0x6E, 0xAA)
            } else {
                Color::rgb(0x20, 0x64, 0x9C)
            }
        }
        Biome::Volcano => {
            if ((tp.lx + tp.ly * 2 + tp.tx * 7 + (tick as i32 / 5)) % 17) == 0 {
                Color::rgb(0xFF, 0x6E, 0x24)
            } else {
                Color::rgb(0x3A, 0x28, 0x2C)
            }
        }
        Biome::Glacier => {
            if (tp.lx + tp.ly + tp.tx * 3) % 13 == 0 {
                TEXT_WHITE
            } else if (tp.tx + tp.ty) % 2 == 0 {
                Color::rgb(0xB8, 0xDC, 0xF2)
            } else {
                Color::rgb(0xA8, 0xD0, 0xEA)
            }
        }
    };
    if shadow {
        darken(base, 26)
    } else {
        base
    }
}

fn sample_meadow_grass(tp: TilePixel) -> Color {
    let hash = (tp.tx * 17 + tp.ty * 31) & 15;
    if hash == 2 && (6..=8).contains(&tp.lx) && (6..=8).contains(&tp.ly) {
        if tp.lx == 7 && tp.ly == 7 {
            TEXT_GOLD
        } else {
            TEXT_WHITE
        }
    } else if hash == 9 && (5..=10).contains(&tp.lx) && (5..=10).contains(&tp.ly) {
        if tp.ly <= 6 {
            Color::rgb(0x38, 0x8E, 0x3A)
        } else {
            Color::rgb(0x28, 0x6E, 0x2C)
        }
    } else if (tp.lx + tp.ly * 3 + tp.tx * 5) % 11 == 0 {
        Color::rgb(0x5E, 0xB4, 0x52)
    } else if (tp.tx + tp.ty) % 2 == 0 {
        Color::rgb(0x4E, 0x9E, 0x46)
    } else {
        Color::rgb(0x46, 0x94, 0x40)
    }
}

/// Left-side exterior: grass verge (`tx = 0`), asphalt street with dashed center line (`tx = 1..=2`),
/// and cobblestone sidewalk (`tx = 3`).
fn sample_street_side(tp: TilePixel) -> Color {
    match tp.tx {
        0 => sample_meadow_grass(tp),
        1 | 2 => {
            // Curb lines at outer edges of asphalt
            if (tp.tx == 1 && tp.lx == 0) || (tp.tx == 2 && tp.lx == 15) {
                return Color::rgb(0x76, 0x7A, 0x86);
            }
            // Dashed white center lane marking between tx=1 and tx=2
            let on_center = (tp.tx == 1 && tp.lx == 15) || (tp.tx == 2 && tp.lx == 0);
            if on_center && (3..=11).contains(&tp.ly) {
                return Color::rgb(0xE8, 0xEC, 0xF2);
            }
            // Subtle asphalt grain
            if (tp.lx * 3 + tp.ly * 5 + tp.ty * 7) % 19 == 0 {
                Color::rgb(0x46, 0x4A, 0x58)
            } else {
                Color::rgb(0x3A, 0x3E, 0x4C)
            }
        }
        _ => {
            // Sidewalk tiles (`tx = 3`) with curb lip along `lx = 0..=1`
            if tp.lx == 0 {
                Color::rgb(0x7E, 0x7A, 0x70)
            } else if tp.lx == 1 {
                Color::rgb(0xD8, 0xD2, 0xC4)
            } else if tp.ly == 0 || tp.lx == 8 {
                Color::rgb(0xA6, 0x9E, 0x8E)
            } else {
                Color::rgb(0xC2, 0xBA, 0xA8)
            }
        }
    }
}

/// Right-side exterior: cozy wooden bistro patio with 2.5D tables, chairs, and seated guests.
fn sample_dining_patio(tp: TilePixel, tick: u32) -> Color {
    // Grass/hedge border around the patio (`tx == 19` or top/bottom rows)
    if tp.tx >= 19 || !(2..=7).contains(&tp.ty) {
        return sample_meadow_grass(tp);
    }

    // Two dining sets at `ty == 3` and `ty == 6` (`tx = 16` left guest, `17` table, `18` right guest)
    if tp.ty == 3 || tp.ty == 6 {
        let is_top_set = tp.ty == 3;
        if tp.tx == 17 {
            if let Some(c) = sample_bistro_table(tp.lx, tp.ly, is_top_set) {
                return c;
            }
        } else if tp.tx == 16 || tp.tx == 18 {
            let facing_right = tp.tx == 16;
            let shirt = match (is_top_set, facing_right) {
                (true, true) => Color::rgb(0x3A, 0x88, 0xD8), // Blue guest
                (true, false) => Color::rgb(0xE0, 0x52, 0x6A), // Rose guest
                (false, true) => Color::rgb(0x8E, 0x54, 0xC8), // Purple guest
                (false, false) => Color::rgb(0xE6, 0x8E, 0x2E), // Amber guest
            };
            if let Some(c) = sample_seated_guest(tp.lx, tp.ly, facing_right, shirt, tick) {
                return c;
            }
        }
    }

    // Warm wooden patio planks
    if tp.ly == 0 || tp.ly == 8 {
        Color::rgb(0x9A, 0x72, 0x4A)
    } else if (tp.tx + tp.ty) % 2 == 0 {
        Color::rgb(0xC6, 0x9A, 0x68)
    } else {
        Color::rgb(0xBC, 0x90, 0x60)
    }
}

fn sample_bistro_table(lx: i32, ly: i32, alt_cloth: bool) -> Option<Color> {
    // 2.5D tabletop (`x = 1..15`, `y = 2..11`) + front table skirt & legs (`y = 11..15`)
    if !(1..15).contains(&lx) || !(2..15).contains(&ly) {
        return None;
    }
    // Table legs beneath skirt
    if ly >= 12 {
        return if lx == 2 || lx == 3 || lx == 12 || lx == 13 {
            Some(Color::rgb(0x5A, 0x38, 0x1E))
        } else {
            None
        };
    }
    if lx == 1 || lx == 14 || ly == 2 || ly == 11 {
        return Some(OUTLINE);
    }
    // Tiny ceramic plate & drink on top of table
    if (4..=6).contains(&lx) && (5..=7).contains(&ly) {
        return Some(TEXT_WHITE);
    }
    if (10..=11).contains(&lx) && (4..=6).contains(&ly) {
        return Some(if alt_cloth {
            Color::rgb(0x56, 0xC8, 0xF4)
        } else {
            TEXT_GOLD
        });
    }
    // Checkered bistro tablecloth (shaded on front lip `ly == 10`)
    let check = ((lx / 2) + (ly / 2)) % 2 == 0;
    let cloth = if check {
        Color::rgb(0xF6, 0xF2, 0xEA)
    } else if alt_cloth {
        Color::rgb(0xD8, 0x3C, 0x3C)
    } else {
        Color::rgb(0x36, 0x8E, 0x52)
    };
    Some(if ly == 10 { darken(cloth, 36) } else { cloth })
}

fn sample_seated_guest(
    lx: i32,
    ly: i32,
    facing_right: bool,
    shirt: Color,
    tick: u32,
) -> Option<Color> {
    // Mirror X so left-chair (`facing_right = true`) and right-chair share one clean sprite.
    let x = if facing_right { lx } else { 15 - lx };
    let bob = i32::from(((tick / 14) + u32::from(facing_right)) % 2 == 0);
    let y = ly + bob;

    // Wooden chair backrest behind guest (`x = 2..=4`, `y = 3..=12`)
    if (2..=4).contains(&x) && (3..=12).contains(&ly) {
        if x == 2 || ly == 3 || ly == 12 {
            return Some(OUTLINE);
        }
        return Some(if x == 3 {
            Color::rgb(0x9E, 0x68, 0x36)
        } else {
            Color::rgb(0x76, 0x4A, 0x24)
        });
    }
    // Chair seat & front leg (`x = 4..=10`, `ly = 11..=13`)
    if (4..=10).contains(&x) && (11..=13).contains(&ly) {
        if ly == 13 {
            return if x == 4 || x == 9 {
                Some(Color::rgb(0x5A, 0x38, 0x1E))
            } else {
                None
            };
        }
        return Some(if ly == 11 {
            Color::rgb(0x9E, 0x68, 0x36)
        } else {
            OUTLINE
        });
    }
    // Seated guest head (outlined badger/diner silhouette at `x = 5..=11`, `y = 2..=7`)
    if (5..=11).contains(&x) && (2..=7).contains(&y) {
        if x == 5 || x == 11 || y == 2 || y == 7 {
            return Some(OUTLINE);
        }
        if x == 9 && y == 4 {
            return Some(BADGER_NOSE); // eye looking toward table
        }
        if (7..=8).contains(&x) && y <= 5 {
            return Some(BADGER_DARK); // badger stripe
        }
        return Some(BADGER_LIGHT);
    }
    // Seated guest torso (`x = 5..=11`, `y = 8..=11`)
    if (5..=11).contains(&x) && (8..=11).contains(&y) {
        if x == 5 || x == 11 || y == 11 {
            return Some(OUTLINE);
        }
        return Some(if x <= 7 { brighten(shirt, 20) } else { shirt });
    }
    None
}

fn sample_wall_25d(biome: Biome, lx: i32, ly: i32) -> Color {
    let wall_top = match biome {
        Biome::Meadow => Color::rgb(0x52, 0x5A, 0x6E),
        Biome::Harbor => Color::rgb(0x46, 0x5A, 0x72),
        Biome::Volcano => Color::rgb(0x4A, 0x34, 0x38),
        Biome::Glacier => Color::rgb(0x5E, 0x7A, 0x98),
    };
    if ly == 0 || ly == 15 {
        OUTLINE
    } else if ly < 8 {
        if ly == 1 || lx == 0 {
            brighten(wall_top, 22)
        } else if ly == 7 {
            darken(wall_top, 18)
        } else {
            wall_top
        }
    } else if ly == 8 {
        darken(wall_top, 34)
    } else if ly == 12 || ((lx + (ly / 3) * 4) % 8 == 0) {
        darken(wall_top, 38)
    } else {
        darken(wall_top, 22)
    }
}

fn sample_crate_25d(ing: Ingredient, lx: i32, ly: i32) -> Color {
    let wood_hi = Color::rgb(0xBC, 0x84, 0x48);
    let wood_mid = Color::rgb(0x9A, 0x66, 0x32);
    let wood_dark = Color::rgb(0x6C, 0x44, 0x20);
    let wood_front = Color::rgb(0x58, 0x36, 0x18);

    if ly < 11 {
        if let Some(c) = sample_item(CarryItem::Raw(ing), lx - 3, ly - 1) {
            return c;
        }
        if on_top_rim(lx, ly) {
            wood_dark
        } else if ly == 10 {
            wood_front
        } else if lx == 1 || ly == 1 {
            wood_hi
        } else if ly == 5 || lx == 2 || lx == 13 {
            wood_dark
        } else {
            wood_mid
        }
    } else if on_front_rim(lx, ly) {
        OUTLINE
    } else if ly == 11 {
        wood_dark
    } else if lx == 4 || lx == 11 {
        darken(wood_front, 12)
    } else {
        wood_front
    }
}

fn sample_cutting_board_25d(biome: Biome, lx: i32, ly: i32) -> Color {
    if (2..14).contains(&lx) && (1..10).contains(&ly) {
        if lx == 11 && (2..7).contains(&ly) {
            return Color::rgb(0xDC, 0xE6, 0xF2);
        }
        if lx == 12 && (2..7).contains(&ly) {
            return Color::rgb(0x9A, 0xA6, 0xB8);
        }
        if (11..=12).contains(&lx) && (7..9).contains(&ly) {
            return Color::rgb(0x2E, 0x24, 0x20);
        }
        if ly == 9 {
            return Color::rgb(0xB4, 0x8E, 0x5C);
        }
        if lx == 2 || ly == 1 {
            return Color::rgb(0xF6, 0xDF, 0xB4);
        }
        if lx == 13 {
            return Color::rgb(0xC6, 0xA4, 0x72);
        }
        if ly == 4 || ly == 7 {
            return Color::rgb(0xDC, 0xBC, 0x88);
        }
        return Color::rgb(0xEC, 0xCE, 0x9C);
    }
    CounterPalette::from_base(biome.counter_color()).sample(lx, ly, true)
}

fn sample_stove_25d(lx: i32, ly: i32, tick: u32, stove: StoveState) -> Color {
    let steel_hi = Color::rgb(0x6E, 0x76, 0x88);
    let steel_mid = Color::rgb(0x4E, 0x55, 0x66);
    let steel_dark = Color::rgb(0x2E, 0x33, 0x40);
    if ly < 11 {
        if on_top_rim(lx, ly) {
            return OUTLINE;
        }
        if ly == 10 {
            return steel_dark;
        }
        let dx = lx - 8;
        let dy = ly - 5;
        let r2 = dx * dx + dy * dy;
        if r2 <= 18 && (dx == 0 || dy == 0) && r2 >= 4 {
            return Color::rgb(0x22, 0x26, 0x30);
        }
        if (9..=18).contains(&r2) {
            return match stove {
                StoveState::Hot => {
                    if (tick / 3) % 2 == 0 {
                        Color::rgb(0xFF, 0x44, 0x1E)
                    } else {
                        Color::rgb(0xFF, 0xAA, 0x28)
                    }
                }
                StoveState::Active => Color::rgb(0xFF, 0x7A, 0x22),
                StoveState::Idle => Color::rgb(0x88, 0x44, 0x2E),
            };
        }
        if r2 < 9 {
            return if stove != StoveState::Idle {
                Color::rgb(0x52, 0x2A, 0x20)
            } else {
                Color::rgb(0x2C, 0x30, 0x3C)
            };
        }
        if lx == 1 || ly == 1 {
            steel_hi
        } else {
            steel_mid
        }
    } else if on_front_rim(lx, ly) {
        OUTLINE
    } else if ly == 11 {
        if lx == 3 || lx == 8 || lx == 12 {
            TEXT_WHITE
        } else {
            steel_dark
        }
    } else if (3..13).contains(&lx) && (12..15).contains(&ly) {
        if ly == 12 {
            Color::rgb(0x8A, 0x92, 0xA4)
        } else if stove != StoveState::Idle {
            Color::rgb(0xCC, 0x62, 0x28)
        } else {
            Color::rgb(0x1E, 0x22, 0x2C)
        }
    } else {
        steel_dark
    }
}

fn sample_plate_stack_25d(biome: Biome, lx: i32, ly: i32) -> Color {
    let dx = lx - 8;
    if ly < 11 {
        let rim_shadow = Color::rgb(0x88, 0x98, 0xB2);
        let dish_well = Color::rgb(0xC6, 0xD4, 0xE6);
        // 3D stack of 3 outlined ceramic plates:
        // Top plate oval centered at (8, 4), plus 2 stacked plate rims peeking at y = 6..9.
        let dy_top = ly - 4;
        let r_top = dx * dx + dy_top * dy_top * 3;
        if r_top <= 30 {
            if r_top >= 22 {
                return OUTLINE;
            }
            if r_top <= 8 {
                return dish_well; // concave inner well
            }
            return if dy_top < 0 {
                TEXT_WHITE // lit top rim
            } else {
                Color::rgb(0xE2, 0xEA, 0xF5)
            };
        }
        // Lower stacked plate edges (y = 6..=9) with crisp dark outline & rim shadows
        if (6..=9).contains(&ly) && dx.abs() <= 5 {
            if ly == 9 || dx.abs() == 5 {
                return OUTLINE;
            }
            return if ly == 7 { rim_shadow } else { TEXT_WHITE };
        }
    }
    CounterPalette::from_base(biome.counter_color()).sample(lx, ly, true)
}

fn sample_sink_25d(biome: Biome, lx: i32, ly: i32, tick: u32) -> Color {
    if ly < 11 {
        let metal_hi = Color::rgb(0xC0, 0xCC, 0xDA);
        let metal_mid = Color::rgb(0x88, 0x96, 0xA8);
        let metal_dark = Color::rgb(0x56, 0x62, 0x74);
        if (7..=8).contains(&lx) && (0..=3).contains(&ly) {
            return if lx == 7 { TEXT_WHITE } else { metal_mid };
        }
        if (6..=9).contains(&lx) && ly == 0 {
            return metal_dark;
        }
        if (2..14).contains(&lx) && (2..9).contains(&ly) {
            if ly == 2 {
                return Color::rgb(0x22, 0x4E, 0x76);
            }
            if lx == 2 {
                return Color::rgb(0x2A, 0x62, 0x94);
            }
            if (lx + ly * 2 + (tick as i32 / 4)) % 6 == 0 {
                return Color::rgb(0xC4, 0xF0, 0xFF);
            }
            return Color::rgb(0x34, 0x96, 0xD8);
        }
        if on_top_rim(lx, ly) {
            return OUTLINE;
        }
        if ly == 10 {
            return metal_dark;
        }
        if lx == 1 || ly == 1 {
            return metal_hi;
        }
        return metal_mid;
    }
    CounterPalette::from_base(biome.counter_color()).sample(lx, ly, true)
}

fn sample_serving_window_25d(lx: i32, ly: i32, tick: u32) -> Color {
    if ly < 11 {
        if on_top_rim(lx, ly) {
            return OUTLINE;
        }
        if (12..=14).contains(&lx) && (1..=3).contains(&ly) {
            return if ly == 1 && lx == 13 {
                TEXT_WHITE
            } else {
                TEXT_GOLD
            };
        }
        if (1..15).contains(&lx) && (2..10).contains(&ly) {
            let shift = (tick as i32 / 2) & 7;
            let cy = (ly - 6).abs();
            let chevron = (lx - shift - cy).rem_euclid(6);
            return if chevron == 0 || chevron == 1 {
                TEXT_GOLD
            } else {
                Color::rgb(0x26, 0x2A, 0x36)
            };
        }
        Color::rgb(0xE8, 0xB2, 0x28)
    } else if on_front_rim(lx, ly) {
        OUTLINE
    } else if ((lx + ly) / 3) % 2 == 0 {
        Color::rgb(0xD8, 0x9E, 0x1E)
    } else {
        Color::rgb(0x2C, 0x2C, 0x36)
    }
}

fn sample_trash_25d(lx: i32, ly: i32) -> Color {
    let bin_hi = Color::rgb(0x88, 0x92, 0xA6);
    let bin_mid = Color::rgb(0x5E, 0x66, 0x78);
    let bin_dark = Color::rgb(0x36, 0x3C, 0x4A);
    if ly < 10 {
        if (3..13).contains(&lx) && (2..8).contains(&ly) {
            if ly == 2 || lx == 3 {
                return Color::rgb(0x10, 0x12, 0x1A);
            }
            let d1 = (lx - 3) - (ly - 2);
            let d2 = (12 - lx) - (ly - 2);
            if (d1 == 1 || d2 == 1) && (3..7).contains(&ly) {
                return Color::rgb(0x74, 0x2C, 0x30);
            }
            return Color::rgb(0x1C, 0x20, 0x2A);
        }
        if on_top_rim(lx, ly) {
            OUTLINE
        } else if lx == 1 || ly == 1 {
            bin_hi
        } else {
            bin_mid
        }
    } else if on_front_rim(lx, ly) {
        OUTLINE
    } else if ly == 10 {
        bin_hi
    } else if lx % 3 == 0 {
        bin_dark
    } else {
        bin_mid
    }
}

fn sample_conveyor_25d(dir: Facing, lx: i32, ly: i32, tick: u32) -> Color {
    if ly < 11 {
        if on_top_rim(lx, ly) {
            return OUTLINE;
        }
        if ly == 1 || ly == 10 {
            return Color::rgb(0x7E, 0x88, 0x9C);
        }
        let shift = (tick as i32 / 2) & 7;
        let on_arrow = match dir {
            Facing::Right => {
                let cy = (ly - 5).abs();
                (lx - shift + cy).rem_euclid(6) == 0 && cy <= 3
            }
            Facing::Left => {
                let cy = (ly - 5).abs();
                (lx + shift - cy).rem_euclid(6) == 0 && cy <= 3
            }
            Facing::Down => {
                let cx = (lx - 8).abs();
                (ly - shift + cx).rem_euclid(6) == 0 && cx <= 4
            }
            Facing::Up => {
                let cx = (lx - 8).abs();
                (ly + shift - cx).rem_euclid(6) == 0 && cx <= 4
            }
        };
        if on_arrow {
            Color::rgb(0xB8, 0xC8, 0xDC)
        } else {
            Color::rgb(0x34, 0x3A, 0x48)
        }
    } else if on_front_rim(lx, ly) {
        OUTLINE
    } else if ly == 12 && (lx == 3 || lx == 8 || lx == 12) {
        Color::rgb(0x98, 0xA4, 0xB8)
    } else {
        Color::rgb(0x46, 0x4E, 0x60)
    }
}

fn sample_extinguisher_stand_25d(lx: i32, ly: i32) -> Color {
    if ly < 11 {
        if on_top_rim(lx, ly) {
            OUTLINE
        } else if (2..14).contains(&lx) && (2..9).contains(&ly) {
            if (lx == 8 && (3..8).contains(&ly)) || (ly == 5 && (5..11).contains(&lx)) {
                Color::rgb(0xF0, 0xD8, 0xD8)
            } else {
                Color::rgb(0xA4, 0x26, 0x2A)
            }
        } else {
            Color::rgb(0x64, 0x22, 0x26)
        }
    } else {
        sample_cabinet_front(
            lx,
            ly,
            Color::rgb(0x68, 0x20, 0x24),
            Color::rgb(0x46, 0x16, 0x1A),
            false,
        )
    }
}

// ===========================================================================
// 2. Crisp 10x10 Outlined 3D Item Sprites & 9x9 HUD Icons
// ===========================================================================

/// Samples a `10 × 10` outlined pixel-art item sprite (`lx, ly` in `0..10`).
pub(crate) fn sample_item(item: CarryItem, lx: i32, ly: i32) -> Option<Color> {
    if !(0..10).contains(&lx) || !(0..10).contains(&ly) {
        return None;
    }
    let dx = lx - 5;
    let dy = ly - 5;
    let r2 = dx * dx + dy * dy;

    match item {
        CarryItem::None => None,
        CarryItem::Raw(ing) => sample_raw_ingredient(ing, lx, ly, r2),
        CarryItem::Chopped(ing) => {
            let c_main = brighten(ing.color(), 18);
            let c_hi = brighten(ing.color(), 48);
            let c_sh = darken(ing.color(), 34);
            for (cx, cy) in [(2, 3), (6, 2), (4, 6)] {
                let rx = lx - cx;
                let ry = ly - cy;
                if (0..=3).contains(&rx) && (0..=2).contains(&ry) {
                    if rx == 0 || rx == 3 || ry == 0 || ry == 2 {
                        return Some(OUTLINE);
                    }
                    return Some(if rx == 1 {
                        c_hi
                    } else if ry == 1 {
                        c_main
                    } else {
                        c_sh
                    });
                }
            }
            None
        }
        CarryItem::CookedPatty => {
            if !(1..=8).contains(&lx) || !(2..=7).contains(&ly) {
                return None;
            }
            if (lx == 1 || lx == 8) && (ly == 2 || ly == 7) {
                return None;
            }
            if lx == 1 || lx == 8 || ly == 2 || ly == 7 {
                return Some(OUTLINE);
            }
            if (lx + ly) % 3 == 0 && (3..=5).contains(&ly) {
                Some(Color::rgb(0x38, 0x1A, 0x0E))
            } else if ly == 3 {
                Some(Color::rgb(0x98, 0x54, 0x2E))
            } else {
                Some(PATTY_BROWN)
            }
        }
        CarryItem::TomatoSoup | CarryItem::OnionSoup => {
            let (soup_main, soup_hi) = if item == CarryItem::TomatoSoup {
                (TOMATO_SOUP_RED, Color::rgb(0xFF, 0x9A, 0x76))
            } else {
                (ONION_SOUP_GOLD, Color::rgb(0xFF, 0xEC, 0x9C))
            };
            if (lx == 0 || lx == 9) && (4..=5).contains(&ly) {
                return Some(Color::rgb(0x62, 0x6C, 0x7E));
            }
            if r2 > 18 {
                return None;
            }
            if r2 >= 14 {
                return Some(OUTLINE);
            }
            if r2 >= 10 {
                return Some(if ly < 5 {
                    Color::rgb(0xC8, 0xD2, 0xE2)
                } else {
                    Color::rgb(0x78, 0x84, 0x98)
                });
            }
            Some(if lx == 4 && ly == 4 {
                soup_hi
            } else {
                soup_main
            })
        }
        CarryItem::BurntMess => {
            if r2 > 16 {
                return None;
            }
            if r2 >= 12 {
                return Some(OUTLINE);
            }
            Some(if (lx + ly) % 3 == 0 {
                Color::rgb(0x4A, 0x46, 0x4C)
            } else {
                Color::rgb(0x20, 0x1C, 0x22)
            })
        }
        CarryItem::DirtyPlate => {
            if r2 > 20 {
                return None;
            }
            if r2 >= 16 {
                return Some(OUTLINE);
            }
            if (lx == 4 && ly == 4) || (lx == 6 && ly == 5) || (lx == 5 && ly == 6) {
                Some(Color::rgb(0x7A, 0x56, 0x32))
            } else if r2 <= 9 {
                Some(Color::rgb(0xAE, 0xA8, 0x9A))
            } else {
                Some(Color::rgb(0xCA, 0xC4, 0xB8))
            }
        }
        CarryItem::Plate(mask) => sample_plated_dish(mask, lx, ly, r2),
        CarryItem::Extinguisher => {
            if (4..=6).contains(&lx) && ly == 1 {
                return Some(Color::rgb(0xD4, 0xDC, 0xE8));
            }
            if lx == 7 && (1..=3).contains(&ly) {
                return Some(OUTLINE);
            }
            if (2..=7).contains(&lx) && (2..=9).contains(&ly) {
                if lx == 2 || lx == 7 || ly == 2 || ly == 9 {
                    return Some(OUTLINE);
                }
                if lx == 3 {
                    return Some(Color::rgb(0xFF, 0x68, 0x5C));
                }
                if ly == 5 {
                    return Some(TEXT_WHITE);
                }
                return Some(Color::rgb(0xDC, 0x26, 0x26));
            }
            None
        }
    }
}

fn sample_raw_ingredient(ing: Ingredient, lx: i32, ly: i32, r2: i32) -> Option<Color> {
    match ing {
        Ingredient::Lettuce => {
            if r2 > 18 || (lx == 1 && ly == 1) || (lx == 8 && ly == 8) {
                return None;
            }
            if r2 >= 13 {
                return Some(OUTLINE);
            }
            if (lx == 4 && ly == 3) || (lx == 6 && ly == 4) || (lx == 3 && ly == 5) {
                Some(Color::rgb(0x98, 0xF4, 0x7A))
            } else if ly >= 6 || lx >= 7 {
                Some(Color::rgb(0x28, 0x94, 0x36))
            } else {
                Some(Color::rgb(0x48, 0xCE, 0x52))
            }
        }
        Ingredient::Tomato => {
            if (4..=5).contains(&lx) && ly == 1 {
                return Some(Color::rgb(0x36, 0xB8, 0x44));
            }
            if (3..=6).contains(&lx) && ly == 2 {
                return Some(Color::rgb(0x28, 0x8E, 0x34));
            }
            if r2 > 16 || ly < 2 {
                return None;
            }
            if r2 >= 12 {
                return Some(OUTLINE);
            }
            if lx == 3 && ly == 4 {
                Some(Color::rgb(0xFF, 0xB8, 0xB8))
            } else if ly >= 7 || lx >= 7 {
                Some(Color::rgb(0xAC, 0x1E, 0x22))
            } else {
                Some(Color::rgb(0xEC, 0x36, 0x36))
            }
        }
        Ingredient::Onion => {
            if lx == 5 && ly == 1 {
                return Some(Color::rgb(0x52, 0xA8, 0x40));
            }
            if (4..=5).contains(&lx) && ly == 2 {
                return Some(Color::rgb(0xC2, 0x8E, 0x38));
            }
            if r2 > 15 || ly < 2 {
                return None;
            }
            if r2 >= 11 {
                return Some(OUTLINE);
            }
            if lx == 3 && ly == 4 {
                Some(Color::rgb(0xFF, 0xE8, 0xB4))
            } else if lx == 5 && (3..=7).contains(&ly) {
                Some(Color::rgb(0xC8, 0x92, 0x3C))
            } else if ly >= 7 {
                Some(Color::rgb(0xB4, 0x7A, 0x2C))
            } else {
                Some(Color::rgb(0xE8, 0xB6, 0x5C))
            }
        }
        Ingredient::Meat => {
            if !(1..=8).contains(&lx) || !(2..=7).contains(&ly) {
                return None;
            }
            if (lx == 1 || lx == 8) && (ly == 2 || ly == 7) {
                return None;
            }
            if lx == 1 || lx == 8 || ly == 2 || ly == 7 {
                return Some(OUTLINE);
            }
            if (lx == 3 && ly == 4) || (lx == 4 && ly == 5) || (lx == 6 && ly == 4) {
                Some(Color::rgb(0xF6, 0xDC, 0xD8))
            } else if ly == 6 {
                Some(Color::rgb(0x96, 0x2A, 0x2E))
            } else {
                Some(Color::rgb(0xD8, 0x42, 0x44))
            }
        }
        Ingredient::Bun => {
            if !(1..=8).contains(&lx) || !(2..=8).contains(&ly) {
                return None;
            }
            if (ly == 2 && !(3..=6).contains(&lx)) || (ly == 8 && !(2..=7).contains(&lx)) {
                return None;
            }
            if ly == 2 || ly == 8 || lx == 1 || lx == 8 || (ly == 3 && (lx == 2 || lx == 7)) {
                return Some(OUTLINE);
            }
            if (lx == 4 && ly == 3) || (lx == 6 && ly == 4) || (lx == 3 && ly == 4) {
                Some(SESAME_CREAM)
            } else if ly >= 6 {
                Some(Color::rgb(0xB8, 0x76, 0x2E))
            } else {
                Some(Color::rgb(0xEE, 0xAC, 0x52))
            }
        }
        Ingredient::Cheese => {
            if !(1..=8).contains(&lx) || !(2..=7).contains(&ly) {
                return None;
            }
            let min_y = 6 - ((lx - 1) * 4) / 7;
            if ly < min_y {
                return None;
            }
            if ly == min_y || ly == 7 || lx == 8 || lx == 1 {
                return Some(OUTLINE);
            }
            if (lx == 5 && ly == 5) || (lx == 7 && ly == 4) {
                Some(Color::rgb(0xC6, 0x8E, 0x16))
            } else if ly == min_y + 1 {
                Some(Color::rgb(0xFF, 0xF0, 0x7A))
            } else {
                Some(Color::rgb(0xFF, 0xD4, 0x28))
            }
        }
    }
}

fn sample_plated_dish(mask: u8, lx: i32, ly: i32, r2: i32) -> Option<Color> {
    if r2 > 22 {
        return None;
    }
    if r2 >= 18 {
        return Some(OUTLINE);
    }
    if mask == 0 {
        return Some(if r2 <= 9 {
            Color::rgb(0xD4, 0xDF, 0xEE)
        } else if ly < 5 {
            TEXT_WHITE
        } else {
            Color::rgb(0xBE, 0xCA, 0xDC)
        });
    }
    if (mask & MASK_TOMATO_SOUP) != 0 && r2 <= 10 {
        return Some(if lx == 4 && ly == 4 {
            Color::rgb(0xFF, 0x98, 0x76)
        } else {
            TOMATO_SOUP_RED
        });
    }
    if (mask & MASK_ONION_SOUP) != 0 && r2 <= 10 {
        return Some(if lx == 4 && ly == 4 {
            Color::rgb(0xFF, 0xEA, 0x9A)
        } else {
            ONION_SOUP_GOLD
        });
    }
    if (mask & (MASK_BUN | MASK_PATTY)) != 0 && (2..=7).contains(&lx) {
        if (mask & MASK_BUN) != 0 && (2..=3).contains(&ly) && (3..=6).contains(&lx) {
            return Some(if lx == 4 && ly == 2 {
                SESAME_CREAM
            } else {
                Ingredient::Bun.color()
            });
        }
        if ly == 4 {
            if (mask & MASK_TOMATO) != 0 && lx >= 5 {
                return Some(Ingredient::Tomato.color());
            }
            if (mask & MASK_LETTUCE) != 0 {
                return Some(Ingredient::Lettuce.color());
            }
            if (mask & MASK_CHEESE) != 0 {
                return Some(Ingredient::Cheese.color());
            }
        }
        if (mask & MASK_PATTY) != 0 && (5..=6).contains(&ly) {
            return Some(PATTY_BROWN);
        }
        if (mask & MASK_BUN) != 0 && ly == 7 && (3..=6).contains(&lx) {
            return Some(Color::rgb(0xC6, 0x84, 0x38));
        }
    } else if r2 <= 11 {
        if (mask & MASK_TOMATO) != 0 && ((lx == 6 && ly == 4) || (lx == 4 && ly == 6)) {
            return Some(Ingredient::Tomato.color());
        }
        if (mask & MASK_LETTUCE) != 0 {
            return Some(if (lx + ly) % 2 == 0 {
                Color::rgb(0x64, 0xDE, 0x62)
            } else {
                Color::rgb(0x36, 0xAE, 0x42)
            });
        }
        if (mask & MASK_TOMATO) != 0 {
            return Some(Ingredient::Tomato.color());
        }
        if (mask & MASK_CHEESE) != 0 {
            return Some(Ingredient::Cheese.color());
        }
    }
    Some(if ly < 5 {
        TEXT_WHITE
    } else {
        Color::rgb(0xC6, 0xD2, 0xE2)
    })
}

/// Full `9 × 9` outlined ingredient icon for HUD order tickets (`lx, ly` in `0..9`).
pub(crate) fn sample_hud_ingredient(ing: Ingredient, lx: i32, ly: i32) -> Option<Color> {
    if !(0..9).contains(&lx) || !(0..9).contains(&ly) {
        return None;
    }
    sample_item(CarryItem::Raw(ing), lx + 1, ly + 1)
}

// ===========================================================================
// 3. 2.5D Directional Badger Chef Sprite (with Outline, Animation & Depth)
// ===========================================================================

/// Samples the directional 3/4-view Badger Chef sprite, held item, dash trail,
/// and ground ring. When `body_occluded` is `true` (standing behind a foreground
/// counter), only a downward-held item resting over the counter top stays visible.
pub(crate) fn sample_kitchen_chef(
    chef: Chef,
    slot_idx: usize,
    px: i32,
    ky: i32,
    tick: u32,
    body_occluded: bool,
) -> Option<Color> {
    let cx = chef.px_x();
    let cy = chef.px_y();
    let (fdx, fdy) = chef.facing.delta();
    let bob = if chef.work_ticks > 0 {
        -i32::from((tick & 1) == 0)
    } else {
        -i32::from((chef.anim_step & 2) != 0)
    };

    // Held item drawn IN FRONT of chef when facing Down / Left / Right
    if chef.held != CarryItem::None && chef.facing != Facing::Up {
        let ix = cx + fdx * 7 - 5;
        let iy = cy + fdy * 5 - 4 + bob;
        if let Some(c) = sample_item(chef.held, px - ix, ky - iy) {
            return Some(c);
        }
    }
    if body_occluded {
        return None;
    }

    let dx = px - cx;
    let dy = ky - cy;

    // Dash speed dust puffs trailing opposite to facing direction
    if chef.dash_ticks > 0 {
        let ddx = px - (cx - fdx * 8);
        let ddy = ky - (cy - fdy * 6 + 3);
        if ddx * ddx + ddy * ddy <= 9 && ((px + ky + tick as i32) & 1) == 0 {
            return Some(Color::rgb(0xEA, 0xF2, 0xFA));
        }
    }

    if dx.abs() <= 9 && (-12..=10).contains(&dy) {
        if let Some(c) = sample_chef_body(chef, dx, dy - bob, tick) {
            return Some(c);
        }
    }

    // Held item drawn BEHIND chef's head/hat when facing Up
    if chef.held != CarryItem::None && chef.facing == Facing::Up {
        let ix = cx - 5;
        let iy = cy - 11 + bob;
        if let Some(c) = sample_item(chef.held, px - ix, ky - iy) {
            return Some(c);
        }
    }

    // Ground contact drop shadow + colored player ring + facing arrow at feet
    if dx.abs() <= 9 && (2..=10).contains(&dy) {
        let ring_col = PLAYER_RING_COLORS[slot_idx];
        let arrow_hit = match chef.facing {
            Facing::Down => {
                (dy == 8 && dx.abs() <= 2) || (dy == 9 && dx.abs() <= 1) || (dy == 10 && dx == 0)
            }
            Facing::Up => dy == 2 && dx.abs() <= 2,
            Facing::Left => {
                (dy - 6).abs() <= (dx + 9).max(0) && (-9..=-7).contains(&dx) && (dy - 6).abs() <= 2
            }
            Facing::Right => {
                (dy - 6).abs() <= (9 - dx).max(0) && (7..=9).contains(&dx) && (dy - 6).abs() <= 2
            }
        };
        if arrow_hit {
            return Some(ring_col);
        }
        let rdy = dy - 6;
        let ell = dx * dx + rdy * rdy * 3;
        if (34..=52).contains(&ell) {
            return Some(ring_col);
        }
        if ell < 34 {
            return Some(Color::rgb(0x18, 0x1C, 0x28));
        }
    }

    None
}

fn sample_chef_body(chef: Chef, dx: i32, dy: i32, tick: u32) -> Option<Color> {
    if dx.abs() > 7 || !(-11..=6).contains(&dy) {
        return None;
    }
    let pal = chef.character.palette();
    let hat_hi = brighten(pal.hat, 24);
    let hat_sh = darken(pal.hat, 34);
    let apron_hi = brighten(pal.apron, 24);
    let apron_sh = darken(pal.apron, 34);

    // Mirror X for Right-facing side profiles so Left/Right share one implementation.
    let side_view = matches!(chef.facing, Facing::Left | Facing::Right);
    let sx = if chef.facing == Facing::Right {
        -dx
    } else {
        dx
    };

    // 1. Animated alternating dark badger paws at bottom (dy = 5..=6)
    let stride = if (chef.anim_step & 4) != 0 { 1 } else { -1 };
    if dy == 6 {
        let left_foot = (dx == -3 || dx == -2) && stride < 0;
        let right_foot = (dx == 2 || dx == 3) && stride > 0;
        if left_foot || right_foot {
            return Some(OUTLINE);
        }
    }
    if dy == 5 && (dx == -3 || dx == -2 || dx == 2 || dx == 3) {
        return Some(BADGER_DARK);
    }

    // 2. Tall puffy 3D Chef Toque (dy = -11..=-5)
    if (-11..=-5).contains(&dy) {
        let half_w = match dy {
            -11 => 3,
            -10 => 4,
            -9..=-6 => 5,
            _ => 4,
        };
        if dx.abs() <= half_w {
            if dy == -11 || dx.abs() == half_w {
                return Some(OUTLINE);
            }
            if dy == -5 {
                return Some(pal.accent);
            }
            if dy == -10 || dx == -(half_w - 1) || (dx == 0 && dy == -8) {
                return Some(hat_hi);
            }
            if dx >= half_w - 2 || dy == -6 {
                return Some(hat_sh);
            }
            return Some(pal.hat);
        }
    }

    // 3. Rounded Badger Ears peeking below hat (dy = -5..=-4)
    if (-5..=-4).contains(&dy) {
        let ear_hit = if side_view {
            sx == 4 || sx == 5
        } else {
            dx.abs() == 5 || (dy == -5 && dx.abs() == 4)
        };
        if ear_hit {
            return Some(if sx.abs() == 5 { OUTLINE } else { BADGER_DARK });
        }
    }

    // 4. Directional Badger Head (dy = -4..=0)
    if (-4..=0).contains(&dy) {
        let (min_x, max_x) = if side_view { (-6, 4) } else { (-5, 5) };
        if sx >= min_x && sx <= max_x {
            if dy == 0 && (sx == min_x || sx == max_x) {
                return None;
            }
            if sx == min_x || sx == max_x || dy == 0 {
                return Some(OUTLINE);
            }
            if side_view {
                if sx == -5 && dy == -1 {
                    return Some(BADGER_NOSE);
                }
                if sx == -3 && dy == -2 {
                    return Some(TEXT_WHITE);
                }
                if (-3..=-1).contains(&sx) && dy <= -1 {
                    return Some(BADGER_DARK);
                }
                return Some(if sx >= 2 { BADGER_SHADE } else { BADGER_LIGHT });
            }
            if chef.facing == Facing::Up {
                return Some(if dx.abs() <= 1 {
                    BADGER_SHADE
                } else {
                    BADGER_DARK
                });
            }
            if dy == -1 && dx.abs() <= 1 {
                return Some(BADGER_NOSE);
            }
            if dy == -2 && (dx == -2 || dx == 2) {
                return Some(TEXT_WHITE);
            }
            if (dx.abs() == 2 || dx.abs() == 3) && dy <= -1 {
                return Some(BADGER_DARK);
            }
            return Some(if dx >= 3 { BADGER_SHADE } else { BADGER_LIGHT });
        }
    }

    // 5. Shaded 3D Apron Torso + Paws (dy = 1..=5)
    if (1..=5).contains(&dy) {
        let arm_shift = -i32::from(chef.work_ticks > 0 && (tick & 1) == 0);
        if side_view && sx == -6 && (dy == 2 + arm_shift || dy == 3 + arm_shift) {
            return Some(BADGER_LIGHT);
        }
        let half_w = if dy == 5 { 4 } else { 5 };
        if dx.abs() <= half_w {
            if dx.abs() == half_w || dy == 5 {
                return Some(OUTLINE);
            }
            if chef.facing == Facing::Up {
                if dy == 3 && dx.abs() <= 1 {
                    return Some(pal.accent);
                }
            } else if dy == 1 && dx.abs() <= 2 {
                return Some(pal.accent);
            } else if dy == 3 && dx.abs() <= 1 {
                return Some(apron_hi);
            }
            return Some(if dx <= -(half_w - 2) {
                apron_hi
            } else if dx >= half_w - 2 {
                apron_sh
            } else {
                pal.apron
            });
        }
    }

    None
}

// ===========================================================================
// 4. Action VFX: Target Highlight, Steam, Chopping, Washing, Progress, Fire
// ===========================================================================

/// Pulsing 2.5D target highlight frame on the top surface of an interacted station tile.
pub(crate) fn sample_interact_highlight(
    lx: i32,
    ly: i32,
    ring_col: Color,
    tick: u32,
) -> Option<Color> {
    let on_edge = ((ly == 1 || ly == 10) && (1..=14).contains(&lx))
        || ((lx == 1 || lx == 14) && (1..=10).contains(&ly));
    if !on_edge {
        return None;
    }
    let corner = (lx <= 3 || lx >= 12) && (ly <= 3 || ly >= 8);
    if corner {
        Some(if (tick / 4) % 2 == 0 {
            TEXT_WHITE
        } else {
            ring_col
        })
    } else if ((lx + ly + (tick as i32 / 3)) & 1) == 0 {
        Some(ring_col)
    } else {
        None
    }
}

/// Animated rising steam wisps & flashing `!` overcook alert above an active stove.
pub(crate) fn sample_stove_steam(lx: i32, ly: i32, tick: u32, warn: bool) -> Option<Color> {
    if warn && (tick / 3) % 2 == 0 && (6..=9).contains(&lx) && (1..=7).contains(&ly) {
        if (lx == 7 || lx == 8) && ((1..=4).contains(&ly) || ly == 6) {
            return Some(TEXT_RED);
        }
        if lx == 6 || lx == 9 || ly == 5 {
            return Some(TEXT_GOLD);
        }
    }
    let rise = (tick as i32 / 2) % 8;
    let sy1 = 7 - rise;
    let sy2 = 7 - ((rise + 4) % 8);
    let sx1 = 5 + ((tick as i32 / 4) & 1);
    let sx2 = 10 - ((tick as i32 / 4) & 1);
    if (lx == sx1 && (ly == sy1 || ly == sy1 + 1)) || (lx == sx2 && (ly == sy2 || ly == sy2 + 1)) {
        return Some(Color::rgb(0xEA, 0xF2, 0xFC));
    }
    None
}

/// Animated chopping knife slash & flying ingredient chips on a cutting board.
pub(crate) fn sample_chop_vfx(lx: i32, ly: i32, tick: u32, ing_color: Color) -> Option<Color> {
    let phase = (tick & 3) as i32;
    let ky = 2 + (phase % 2) * 2;
    if (8..=9).contains(&lx) && (ky..=ky + 3).contains(&ly) {
        return Some(if lx == 8 {
            TEXT_WHITE
        } else {
            Color::rgb(0x98, 0xA6, 0xBC)
        });
    }
    if (lx == 4 + phase && ly == 3 - (phase & 1)) || (lx == 11 - phase && ly == 4) {
        return Some(brighten(ing_color, 40));
    }
    None
}

/// Animated soap bubbles above a sink while washing dirty plates.
pub(crate) fn sample_wash_vfx(lx: i32, ly: i32, tick: u32) -> Option<Color> {
    let t = (tick as i32 / 2) % 6;
    let b1 = (lx - (5 + (t & 1))).abs() <= 1 && (ly - (6 - t / 2)).abs() <= 1;
    let b2 = (lx - (10 - (t & 1))).abs() <= 1 && (ly - (5 - ((t + 2) % 6) / 2)).abs() <= 1;
    if b1 || b2 {
        Some(Color::rgb(0xDC, 0xF6, 0xFF))
    } else {
        None
    }
}

/// Compact high-contrast framed progress bar at top of station tile (`y = 0..4`).
pub(crate) fn sample_station_progress(lx: i32, ly: i32, prog: u8, tick: u32) -> Option<Color> {
    if !(1..15).contains(&lx) || !(0..5).contains(&ly) {
        return None;
    }
    if lx == 1 || lx == 14 || ly == 0 || ly == 4 {
        return Some(OUTLINE);
    }
    if prog >= PROGRESS_WARN {
        return Some(if (tick / 3) % 2 == 0 {
            TEXT_RED
        } else {
            TEXT_GOLD
        });
    }
    let fill = ((prog.min(PROGRESS_DONE) as i32) * 12) / PROGRESS_DONE as i32;
    Some(if lx - 2 < fill {
        if prog >= PROGRESS_DONE {
            TEXT_GOLD
        } else {
            TEXT_GREEN
        }
    } else {
        Color::rgb(0x1E, 0x24, 0x32)
    })
}

/// Rising comic gibberish swear symbols (`#`, `!`, `*`, `@`) floating above a cursing chef.
pub(crate) fn sample_curse_fx(chef: Chef, kx: i32, ky: i32, tick: u32) -> Option<Color> {
    if chef.curse_ticks == 0 {
        return None;
    }
    // 5x5 bitmaps for `#`, `!`, `*`, `@`
    const GLYPHS: [[u8; 5]; 4] = [
        [0b01010, 0b11111, 0b01010, 0b11111, 0b01010], // #
        [0b00100, 0b00100, 0b00100, 0b00000, 0b00100], // !
        [0b10101, 0b01110, 0b11111, 0b01110, 0b10101], // *
        [0b01110, 0b10001, 0b10111, 0b10000, 0b01110], // @
    ];
    const COLORS: [Color; 3] = [TEXT_RED, TEXT_GOLD, TEXT_WHITE];

    let elapsed = (24 - chef.curse_ticks.min(24)) as i32;
    let cx = chef.px_x();
    let base_y = chef.px_y() - 15 - (elapsed / 2);

    // 3 staggered rising comic symbols drifting upward & wobbling gently
    for i in 0..3i32 {
        let sway = (((tick as i32 + i * 5) / 3) & 1) * 2 - 1;
        let gx0 = cx - 9 + i * 7 + sway;
        let gy0 = base_y - (i % 2) * 3;
        let lx = kx - gx0;
        let ly = ky - gy0;
        if !(-1..=5).contains(&lx) || !(-1..=5).contains(&ly) {
            continue;
        }
        let glyph = &GLYPHS[((i + (tick as i32 / 6)) as usize) & 3];
        let lit = |x: i32, y: i32| -> bool {
            (0..5).contains(&x) && (0..5).contains(&y) && ((glyph[y as usize] >> (4 - x)) & 1) != 0
        };
        if lit(lx, ly) {
            return Some(COLORS[i as usize]);
        }
        // Crisp 1px dark comic outline around each floating symbol
        if lit(lx - 1, ly) || lit(lx + 1, ly) || lit(lx, ly - 1) || lit(lx, ly + 1) {
            return Some(OUTLINE);
        }
    }
    None
}

/// Layered flickering 3D fire flames when a stove catches fire (`prog >= PROGRESS_FIRE`).
pub(crate) fn sample_fire_fx(lx: i32, ly: i32, tick: u32) -> Option<Color> {
    let wave = ((tick as i32 * 3 + lx * 5) & 3) - 1;
    let cx = 8 + wave / 2;
    let dx = (lx - cx).abs();
    let height = 13 - dx * 2;
    if ly >= 14 - height && ly <= 13 && dx <= 5 {
        if ly >= 9 && dx <= 2 {
            Some(Color::rgb(0xFF, 0xFA, 0x98))
        } else if ly >= 6 && dx <= 3 {
            Some(Color::rgb(0xFF, 0x9C, 0x1E))
        } else {
            Some(Color::rgb(0xF0, 0x32, 0x1E))
        }
    } else {
        None
    }
}
