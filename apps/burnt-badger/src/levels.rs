//! Handcrafted 8-kitchen campaign definitions and overworld level map geometry for
//! **Burnt Badger** (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

use badger_compositor::Color;

use crate::model::{DishKind, Facing, Ingredient, LEVEL_COUNT, MAX_PLAYERS};

/// Native surface width in pixels (`20` tiles × `16` px).
pub const SURFACE_WIDTH: u32 = 320;
/// Native surface height in pixels (`40` px order HUD + `10` tiles × `16` px).
pub const SURFACE_HEIGHT: u32 = 200;
/// Top HUD height reserved for active order tickets, shift clock, and score.
pub const HUD_H: u32 = 40;
/// Kitchen tile width/height in pixels (`16 × 16`).
pub const TILE_PX: u32 = 16;
/// Kitchen grid width in tiles.
pub const GRID_W: usize = 20;
/// Kitchen grid height in tiles.
pub const GRID_H: usize = 10;
/// Total tiles per kitchen (`20 × 10 = 200`).
pub const GRID_TILES: usize = GRID_W * GRID_H;

/// Visual biome theme for overworld regions and kitchen floors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Biome {
    Meadow = 0,
    Harbor = 1,
    Volcano = 2,
    Glacier = 3,
}

impl Biome {
    /// Checkerboard kitchen floor colors `(light, dark)`.
    #[must_use]
    pub const fn floor_colors(self) -> (Color, Color) {
        match self {
            Self::Meadow => (Color::rgb(0xE8, 0xDF, 0xC4), Color::rgb(0xDC, 0xD1, 0xB2)),
            Self::Harbor => (Color::rgb(0xC6, 0xD6, 0xE2), Color::rgb(0xB4, 0xC7, 0xD6)),
            Self::Volcano => (Color::rgb(0x52, 0x42, 0x46), Color::rgb(0x44, 0x36, 0x3A)),
            Self::Glacier => (Color::rgb(0xD8, 0xEC, 0xF8), Color::rgb(0xC4, 0xE0, 0xF2)),
        }
    }

    /// Countertop & wall accent color.
    #[must_use]
    pub const fn counter_color(self) -> Color {
        match self {
            Self::Meadow => Color::rgb(0xA6, 0x6E, 0x3E),
            Self::Harbor => Color::rgb(0x58, 0x72, 0x8C),
            Self::Volcano => Color::rgb(0x7A, 0x3A, 0x2E),
            Self::Glacier => Color::rgb(0x66, 0x8C, 0xB0),
        }
    }
}

/// Static tile type inside a kitchen layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileKind {
    Floor,
    Wall,
    Counter,
    Crate(Ingredient),
    CuttingBoard,
    Stove,
    PlateStack,
    Sink,
    ServingWindow,
    TrashCan,
    Conveyor(Facing),
    ExtinguisherStand,
}

impl TileKind {
    /// Whether chefs can walk on this tile.
    #[must_use]
    pub const fn is_walkable(self) -> bool {
        matches!(self, Self::Floor)
    }

    /// Whether loose items can sit on top of this tile.
    #[must_use]
    pub const fn holds_items(self) -> bool {
        matches!(
            self,
            Self::Counter
                | Self::CuttingBoard
                | Self::Stove
                | Self::Conveyor(_)
                | Self::ExtinguisherStand
        )
    }
}

/// Static definition of one campaign kitchen + its overworld map node.
#[derive(Clone, Copy, Debug)]
pub struct LevelDef {
    pub code: &'static str,
    pub name: &'static str,
    pub subtitle: &'static str,
    pub biome: Biome,
    /// Overworld map node coordinates `(x, y)` inside `320 × 200`.
    pub map_x: i32,
    pub map_y: i32,
    /// Cumulative campaign stars needed to unlock this kitchen.
    pub stars_required: u8,
    /// Base 1-player score thresholds for `[1★, 2★, 3★]` (scaled for 2–4 players).
    pub star_targets_1p: [u16; 3],
    /// Shift duration in seconds.
    pub shift_seconds: u16,
    /// Whether served plates return dirty and must be washed at a [`TileKind::Sink`].
    pub dirty_plates: bool,
    /// Speed multiplier for stove burning (`1` = normal, `2` = volcano fast-burn).
    pub burn_rate: u8,
    /// Menu of dishes ordered in this kitchen.
    pub menu: &'static [DishKind],
    /// Initial tile spawn positions `(tile_x, tile_y)` for `P1..P4`.
    pub spawns: [(u8, u8); MAX_PLAYERS],
    /// `20 × 10` tile layout.
    pub grid: [TileKind; GRID_TILES],
}

impl LevelDef {
    /// Returns `[1★, 2★, 3★]` score thresholds scaled fairly for `player_count` (`1..=4`).
    #[must_use]
    pub const fn star_targets_for(self, player_count: usize) -> [u16; 3] {
        let num = match player_count {
            0 | 1 => 10,
            2 => 14,
            3 => 18,
            _ => 21,
        };
        [
            ((self.star_targets_1p[0] as u32 * num) / 10) as u16,
            ((self.star_targets_1p[1] as u32 * num) / 10) as u16,
            ((self.star_targets_1p[2] as u32 * num) / 10) as u16,
        ]
    }

    /// Computes earned stars (`0..=3`) for `score` with `player_count` chefs.
    #[must_use]
    pub const fn stars_for_score(self, score: u16, player_count: usize) -> u8 {
        let [s1, s2, s3] = self.star_targets_for(player_count);
        if score >= s3 {
            3
        } else if score >= s2 {
            2
        } else if score >= s1 {
            1
        } else {
            0
        }
    }

    /// Tile kind at `(tx, ty)`, returning [`TileKind::Wall`] out of bounds.
    #[must_use]
    pub const fn tile_at(&self, tx: i32, ty: i32) -> TileKind {
        if tx < 0 || ty < 0 || tx >= GRID_W as i32 || ty >= GRID_H as i32 {
            TileKind::Wall
        } else {
            self.grid[ty as usize * GRID_W + tx as usize]
        }
    }

    /// Active kitchen camera viewport `(x0, y0, w, h)` in kitchen-local pixels (`320 × 160`).
    /// Compact kitchens automatically zoom in uniformly while preserving a 1:1 pixel aspect ratio.
    #[must_use]
    pub const fn camera_viewport(&self) -> (i32, i32, i32, i32) {
        let mut min_x = GRID_W as i32;
        let mut max_x = -1i32;
        let mut min_y = GRID_H as i32;
        let mut max_y = -1i32;
        let mut y = 0i32;
        while y < GRID_H as i32 {
            let mut x = 0i32;
            while x < GRID_W as i32 {
                if !matches!(self.tile_at(x, y), TileKind::Wall) {
                    if x < min_x {
                        min_x = x;
                    }
                    if x > max_x {
                        max_x = x;
                    }
                    if y < min_y {
                        min_y = y;
                    }
                    if y > max_y {
                        max_y = y;
                    }
                }
                x += 1;
            }
            y += 1;
        }
        let view_w = SURFACE_WIDTH as i32;
        let view_h = (SURFACE_HEIGHT - HUD_H) as i32;
        if max_x < min_x || max_y < min_y {
            return (0, 0, view_w, view_h);
        }
        let box_w = (max_x - min_x + 1) * TILE_PX as i32;
        let box_h = (max_y - min_y + 1) * TILE_PX as i32;
        let (cam_w, cam_h) = if box_w * view_h >= box_h * view_w {
            (box_w, (box_w * view_h) / view_w)
        } else {
            ((box_h * view_w) / view_h, box_h)
        };
        let cx = min_x * TILE_PX as i32 + box_w / 2;
        let cy = min_y * TILE_PX as i32 + box_h / 2;
        let mut x0 = cx - cam_w / 2;
        let mut y0 = cy - cam_h / 2;
        if x0 < 0 {
            x0 = 0;
        }
        if y0 < 0 {
            y0 = 0;
        }
        if x0 + cam_w > view_w {
            x0 = view_w - cam_w;
        }
        if y0 + cam_h > view_h {
            y0 = view_h - cam_h;
        }
        (x0, y0, cam_w, cam_h)
    }
}

const fn parse_tile(ch: u8) -> TileKind {
    match ch {
        b'.' => TileKind::Floor,
        b'#' => TileKind::Wall,
        b'=' => TileKind::Counter,
        b'L' => TileKind::Crate(Ingredient::Lettuce),
        b'T' => TileKind::Crate(Ingredient::Tomato),
        b'O' => TileKind::Crate(Ingredient::Onion),
        b'M' => TileKind::Crate(Ingredient::Meat),
        b'B' => TileKind::Crate(Ingredient::Bun),
        b'G' => TileKind::Crate(Ingredient::Cheese),
        b'C' => TileKind::CuttingBoard,
        b'S' => TileKind::Stove,
        b'P' => TileKind::PlateStack,
        b'W' => TileKind::Sink,
        b'D' => TileKind::ServingWindow,
        b'X' => TileKind::TrashCan,
        b'F' => TileKind::ExtinguisherStand,
        b'>' => TileKind::Conveyor(Facing::Right),
        b'<' => TileKind::Conveyor(Facing::Left),
        b'^' => TileKind::Conveyor(Facing::Up),
        b'v' => TileKind::Conveyor(Facing::Down),
        _ => TileKind::Wall,
    }
}

const fn parse_grid(rows: [&[u8; GRID_W]; GRID_H]) -> [TileKind; GRID_TILES] {
    let mut out = [TileKind::Wall; GRID_TILES];
    let mut y = 0;
    while y < GRID_H {
        let mut x = 0;
        while x < GRID_W {
            out[y * GRID_W + x] = parse_tile(rows[y][x]);
            x += 1;
        }
        y += 1;
    }
    out
}

const MENU_SALAD: &[DishKind] = &[DishKind::GardenSalad];
const MENU_SOUP: &[DishKind] = &[DishKind::TomatoSoup, DishKind::OnionSoup];
const MENU_BURGER: &[DishKind] = &[DishKind::ClassicBurger, DishKind::CheeseBurger];
const MENU_SPLIT: &[DishKind] = &[
    DishKind::GardenSalad,
    DishKind::ClassicBurger,
    DishKind::DeluxeBurger,
];
const MENU_CONVEYOR: &[DishKind] = &[
    DishKind::TomatoSoup,
    DishKind::ClassicBurger,
    DishKind::CheeseBurger,
];
const MENU_HARBOR: &[DishKind] = &[
    DishKind::GardenSalad,
    DishKind::TomatoSoup,
    DishKind::OnionSoup,
];
const MENU_VOLCANO: &[DishKind] = &[
    DishKind::TomatoSoup,
    DishKind::CheeseBurger,
    DishKind::DeluxeBurger,
];
const MENU_BANQUET: &[DishKind] = &[
    DishKind::GardenSalad,
    DishKind::TomatoSoup,
    DishKind::OnionSoup,
    DishKind::ClassicBurger,
    DishKind::CheeseBurger,
    DishKind::DeluxeBurger,
];

/// All 8 progressive kitchens on the **Burnt Badger** overworld map.
pub const LEVELS: [LevelDef; LEVEL_COUNT] = [
    // 1-1: Meadow Bistro (Compact Overcooked-style starter kitchen, Salads only)
    LevelDef {
        code: "1-1",
        name: "MEADOW BISTRO",
        subtitle: "FRESH GARDEN SALADS",
        biome: Biome::Meadow,
        map_x: 34,
        map_y: 152,
        stars_required: 0,
        star_targets_1p: [80, 140, 220],
        shift_seconds: 120,
        dirty_plates: false,
        burn_rate: 1,
        menu: MENU_SALAD,
        spawns: [(7, 4), (12, 4), (7, 5), (12, 5)],
        grid: parse_grid([
            b"####################",
            b"####################",
            b"#####==L==T==P=#####",
            b"#####=........=#####",
            b"#####C........D#####",
            b"#####C........D#####",
            b"#####=........X#####",
            b"#####===C==P===#####",
            b"####################",
            b"####################",
        ]),
    },
    // 1-2: Soup Shack (Stoves + Burning + Extinguisher)
    LevelDef {
        code: "1-2",
        name: "SOUP SHACK",
        subtitle: "WATCH THE BOILING POTS",
        biome: Biome::Meadow,
        map_x: 78,
        map_y: 124,
        stars_required: 1,
        star_targets_1p: [90, 160, 250],
        shift_seconds: 120,
        dirty_plates: false,
        burn_rate: 1,
        menu: MENU_SOUP,
        spawns: [(5, 4), (14, 4), (5, 6), (14, 6)],
        grid: parse_grid([
            b"###==T==O==S==S==###",
            b"#=................=#",
            b"#C................P#",
            b"#C....===SS===....P#",
            b"#=................D#",
            b"#=................D#",
            b"#C....========....X#",
            b"#F................=#",
            b"#=................=#",
            b"###==T==O==C==C==###",
        ]),
    },
    // 1-3: Burger Barn (Buns, Meat, Cheese, Stoves)
    LevelDef {
        code: "1-3",
        name: "BURGER BARN",
        subtitle: "SIZZLING PATTIES & CHEESE",
        biome: Biome::Meadow,
        map_x: 118,
        map_y: 152,
        stars_required: 2,
        star_targets_1p: [110, 190, 290],
        shift_seconds: 120,
        dirty_plates: false,
        burn_rate: 1,
        menu: MENU_BURGER,
        spawns: [(5, 3), (14, 3), (5, 6), (14, 6)],
        grid: parse_grid([
            b"###==M==B==G==P==###",
            b"#=................=#",
            b"#C................S#",
            b"#C................S#",
            b"#=....==CC==SS....D#",
            b"#=................D#",
            b"#B................X#",
            b"#G................F#",
            b"#=................=#",
            b"###==M==C==P==S==###",
        ]),
    },
    // 1-4: Split Pass (Two halves with pass-through center island!)
    LevelDef {
        code: "1-4",
        name: "SPLIT PASS",
        subtitle: "PASS INGREDIENTS ACROSS",
        biome: Biome::Harbor,
        map_x: 158,
        map_y: 118,
        stars_required: 4,
        star_targets_1p: [120, 210, 320],
        shift_seconds: 120,
        dirty_plates: false,
        burn_rate: 1,
        menu: MENU_SPLIT,
        spawns: [(4, 4), (15, 4), (4, 6), (15, 6)],
        grid: parse_grid([
            b"###==L==T==M==B==###",
            b"#=.......==.......=#",
            b"#C.......==.......S#",
            b"#C.......==.......S#",
            b"#=.......==.......D#",
            b"#=................D#",
            b"#P.......==.......X#",
            b"#F.......==.......P#",
            b"#=.......==.......=#",
            b"###==C==B==S==M==###",
        ]),
    },
    // 2-1: Conveyor Cafe (Moving belts across the kitchen!)
    LevelDef {
        code: "2-1",
        name: "CONVEYOR CAFE",
        subtitle: "RIDE THE BELTS",
        biome: Biome::Harbor,
        map_x: 198,
        map_y: 88,
        stars_required: 6,
        star_targets_1p: [130, 230, 350],
        shift_seconds: 120,
        dirty_plates: false,
        burn_rate: 1,
        menu: MENU_CONVEYOR,
        spawns: [(4, 2), (15, 2), (4, 7), (15, 7)],
        grid: parse_grid([
            b"###==T==M==B==G==###",
            b"#=................=#",
            b"#C................S#",
            b"#C................S#",
            b"#=..>>>>>>>>>>>>..D#",
            b"#=..<<<<<<<<<<<<..D#",
            b"#P................X#",
            b"#F................P#",
            b"#=................=#",
            b"###==C==C==S==S==###",
        ]),
    },
    // 2-2: Harbor Galley (Dirty plates + Sink dishwashing!)
    LevelDef {
        code: "2-2",
        name: "HARBOR GALLEY",
        subtitle: "WASH THOSE DIRTY PLATES",
        biome: Biome::Harbor,
        map_x: 238,
        map_y: 126,
        stars_required: 8,
        star_targets_1p: [140, 240, 360],
        shift_seconds: 120,
        dirty_plates: true,
        burn_rate: 1,
        menu: MENU_HARBOR,
        spawns: [(5, 3), (14, 3), (5, 6), (14, 6)],
        grid: parse_grid([
            b"###==L==T==O==P==###",
            b"#=................=#",
            b"#C................S#",
            b"#C................S#",
            b"#=...===WWWW===...D#",
            b"#=................D#",
            b"#F................X#",
            b"#W................P#",
            b"#=................=#",
            b"###==C==S==S==C==###",
        ]),
    },
    // 2-3: Volcano Grill (Double burn speed! Fire extinguisher vital!)
    LevelDef {
        code: "2-3",
        name: "VOLCANO GRILL",
        subtitle: "BLAZING FAST STOVES",
        biome: Biome::Volcano,
        map_x: 274,
        map_y: 94,
        stars_required: 11,
        star_targets_1p: [160, 270, 400],
        shift_seconds: 120,
        dirty_plates: true,
        burn_rate: 2,
        menu: MENU_VOLCANO,
        spawns: [(4, 3), (15, 3), (4, 6), (15, 6)],
        grid: parse_grid([
            b"###==L==T==M==B==###",
            b"#=................=#",
            b"#C................S#",
            b"#C...===SS===.....S#",
            b"#G................D#",
            b"#F................D#",
            b"#P...===WW===.....X#",
            b"#F................P#",
            b"#=................=#",
            b"###==C==C==S==G==###",
        ]),
    },
    // 2-4: Royal Banquet (Grand Finale: all dishes, conveyors, sink & blazing stoves!)
    LevelDef {
        code: "2-4",
        name: "ROYAL BANQUET",
        subtitle: "THE ULTIMATE BADGER FEAST",
        biome: Biome::Glacier,
        map_x: 292,
        map_y: 54,
        stars_required: 14,
        star_targets_1p: [180, 310, 460],
        shift_seconds: 135,
        dirty_plates: true,
        burn_rate: 2,
        menu: MENU_BANQUET,
        spawns: [(4, 2), (15, 2), (4, 7), (15, 7)],
        grid: parse_grid([
            b"###=L=T=O=M=B=G==###",
            b"#=................=#",
            b"#C................S#",
            b"#C................S#",
            b"#=..>>>>====<<<<..D#",
            b"#=................D#",
            b"#P...==WW==SS==...X#",
            b"#F................P#",
            b"#=................=#",
            b"###==C==C==S==F==###",
        ]),
    },
];

/// Precomputed camera viewports for all 8 kitchens (`O(1)` lookup per pixel at runtime).
const LEVEL_CAMERAS: [(i32, i32, i32, i32); LEVEL_COUNT] = [
    LEVELS[0].camera_viewport(),
    LEVELS[1].camera_viewport(),
    LEVELS[2].camera_viewport(),
    LEVELS[3].camera_viewport(),
    LEVELS[4].camera_viewport(),
    LEVELS[5].camera_viewport(),
    LEVELS[6].camera_viewport(),
    LEVELS[7].camera_viewport(),
];

/// Returns the [`LevelDef`] for `index` (clamped safely to `0..LEVEL_COUNT`).
#[must_use]
pub const fn level_def(index: usize) -> &'static LevelDef {
    let idx = if index < LEVEL_COUNT {
        index
    } else {
        LEVEL_COUNT - 1
    };
    &LEVELS[idx]
}

/// Returns the precomputed auto-zoom camera viewport `(x0, y0, w, h)` for `index`.
#[must_use]
pub const fn level_camera_viewport(index: usize) -> (i32, i32, i32, i32) {
    let idx = if index < LEVEL_COUNT {
        index
    } else {
        LEVEL_COUNT - 1
    };
    LEVEL_CAMERAS[idx]
}
