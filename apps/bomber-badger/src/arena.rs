//! Classic 15×13 SNES Battle Arena map, tile grid, sub-tile coordinates, and hidden power-ups.

/// Arena width in tiles (classic Bomber Badger SNES Battle Mode: 15 columns).
pub const ARENA_COLS: usize = 15;
/// Arena height in tiles (classic Bomber Badger SNES Battle Mode: 13 rows).
pub const ARENA_ROWS: usize = 13;
/// Total tiles in the arena grid (`15 × 13 = 195`).
pub const ARENA_CELLS: usize = ARENA_COLS * ARENA_ROWS;

/// Logical pixels per tile on the procedural `MediaSurface`.
pub const TILE_SIZE: u32 = 20;
/// Logical surface width in pixels (`15 × 20 = 300`).
pub const SURFACE_WIDTH: u32 = (ARENA_COLS as u32) * TILE_SIZE;
/// Logical surface height in pixels (`13 × 20 = 260`).
pub const SURFACE_HEIGHT: u32 = (ARENA_ROWS as u32) * TILE_SIZE;

/// Sub-tile fixed-point resolution (`80` sub-units per tile for fine SNES speed tiers).
pub const SUB_SCALE: i32 = 80;
/// Half-tile sub-unit offset (exact tile center).
pub const SUB_HALF: i32 = SUB_SCALE / 2;

/// Four cardinal movement and blast directions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    /// All four cardinal directions in deterministic order.
    pub const ALL: [Self; 4] = [Self::Up, Self::Down, Self::Left, Self::Right];

    /// Unit tile delta `(dx, dy)` in grid coordinates.
    #[must_use]
    pub const fn delta(self) -> (i8, i8) {
        match self {
            Self::Up => (0, -1),
            Self::Down => (0, 1),
            Self::Left => (-1, 0),
            Self::Right => (1, 0),
        }
    }
}

/// Tile coordinate `(col, row)` inside the 15×13 arena.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GridPos {
    pub col: u8,
    pub row: u8,
}

impl GridPos {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(col: u8, row: u8) -> Self {
        Self { col, row }
    }

    /// Flat array index (`row * ARENA_COLS + col`), clamped safely inside the 15×13 grid.
    #[must_use]
    pub const fn index(self) -> usize {
        let c = if (self.col as usize) < ARENA_COLS {
            self.col as usize
        } else {
            ARENA_COLS - 1
        };
        let r = if (self.row as usize) < ARENA_ROWS {
            self.row as usize
        } else {
            ARENA_ROWS - 1
        };
        r * ARENA_COLS + c
    }

    /// Returns `true` when `self` lies inside one of the four 3-tile L-shaped safe corner zones.
    #[must_use]
    pub const fn is_spawn_safe_zone(self) -> bool {
        let c = self.col;
        let r = self.row;
        let left_top = (c == 1 && r == 1) || (c == 2 && r == 1) || (c == 1 && r == 2);
        let right_top = (c == 13 && r == 1) || (c == 12 && r == 1) || (c == 13 && r == 2);
        let left_bot = (c == 1 && r == 11) || (c == 2 && r == 11) || (c == 1 && r == 10);
        let right_bot = (c == 13 && r == 11) || (c == 12 && r == 11) || (c == 13 && r == 10);
        left_top || right_top || left_bot || right_bot
    }

    /// Steps one tile in `dir`, returning `None` if outside the 15×13 grid.
    #[must_use]
    pub const fn step(self, dir: Direction) -> Option<Self> {
        let (dx, dy) = dir.delta();
        let nx = (self.col as i16) + (dx as i16);
        let ny = (self.row as i16) + (dy as i16);
        if nx < 0 || ny < 0 || nx >= ARENA_COLS as i16 || ny >= ARENA_ROWS as i16 {
            None
        } else {
            Some(Self::new(nx as u8, ny as u8))
        }
    }

    /// Exact center of this tile in sub-tile units.
    #[must_use]
    pub const fn center_sub(self) -> SubPos {
        SubPos::new(
            (self.col as i32) * SUB_SCALE + SUB_HALF,
            (self.row as i32) * SUB_SCALE + SUB_HALF,
        )
    }

    /// Manhattan distance to `other` in tiles.
    #[must_use]
    pub const fn manhattan(self, other: Self) -> u8 {
        self.col.abs_diff(other.col) + self.row.abs_diff(other.row)
    }
}

/// Fixed-point sub-tile position (`SUB_SCALE = 80` per tile).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SubPos {
    pub x: i32,
    pub y: i32,
}

impl SubPos {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }

    /// Current tile containing this sub-tile center.
    #[must_use]
    pub const fn tile(self) -> GridPos {
        let raw_col = self.x / SUB_SCALE;
        let raw_row = self.y / SUB_SCALE;
        let col = if raw_col < 0 {
            0
        } else if raw_col >= ARENA_COLS as i32 {
            (ARENA_COLS - 1) as u8
        } else {
            raw_col as u8
        };
        let row = if raw_row < 0 {
            0
        } else if raw_row >= ARENA_ROWS as i32 {
            (ARENA_ROWS - 1) as u8
        } else {
            raw_row as u8
        };
        GridPos::new(col, row)
    }

    /// Signed horizontal offset from current tile center (`-40..=+39`).
    #[must_use]
    pub const fn offset_x(self) -> i32 {
        (self.x % SUB_SCALE) - SUB_HALF
    }

    /// Signed vertical offset from current tile center (`-40..=+39`).
    #[must_use]
    pub const fn offset_y(self) -> i32 {
        (self.y % SUB_SCALE) - SUB_HALF
    }
}

/// Classic SNES Bomber Badger power-up items revealed under destroyed soft blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerUpKind {
    /// Increases maximum simultaneous bombs by +1 (up to 6).
    BombUp,
    /// Increases explosion blast radius by +1 tile (up to 7).
    FireUp,
    /// Increases player movement speed (up to 5 collected skates).
    SpeedUp,
}

/// Static & destructible terrain tile in the 15×13 battle arena.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tile {
    /// Walkable checkerboard grass floor.
    Floor,
    /// Indestructible outer arena stone border.
    BorderWall,
    /// Indestructible interior steel/stone pillar at even `(col, row)`.
    HardPillar,
    /// Destructible brick soft block (may conceal a [`PowerUpKind`]).
    SoftBlock,
}

impl Tile {
    /// Returns `true` when actors and explosion rays may enter this tile freely.
    #[must_use]
    pub const fn is_walkable(self) -> bool {
        matches!(self, Self::Floor)
    }

    /// Returns `true` when this tile is an indestructible wall or pillar.
    #[must_use]
    pub const fn is_solid_indestructible(self) -> bool {
        matches!(self, Self::BorderWall | Self::HardPillar)
    }
}

/// Classic 4-corner spawn positions (SNES Battle Mode standard).
pub const SPAWN_POSITIONS: [GridPos; 4] = [
    GridPos::new(1, 1),   // Player 1: Top-Left (White)
    GridPos::new(13, 11), // Player 2: Bottom-Right (Black)
    GridPos::new(13, 1),  // Player 3: Top-Right (Red)
    GridPos::new(1, 11),  // Player 4: Bottom-Left (Blue)
];

/// Deterministic xorshift32 PRNG for zero-heap soft-block and power-up placement.
#[derive(Clone, Copy, Debug)]
struct SeedRng(u32);

impl SeedRng {
    const fn new(seed: u32) -> Self {
        Self(if seed == 0 { 0xB0BB_1993 } else { seed })
    }

    fn next(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }
}

/// Selectable Battle Arena level design (no progressive level-up; chosen in the pre-match modal).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ArenaDesign {
    /// Classic SNES checkerboard hard pillars at even `(col, row)` with ~72% soft blocks.
    #[default]
    Classic,
    /// Wide-open arena with 5 anchor pillars and fast blast corridors.
    OpenArena,
    /// Central stone fortress ring with 4 doorways and dense outer soft blocks.
    Fortress,
    /// Open 3-tile-wide central crossroads flanked by fortified corner quadrants.
    Crossroads,
}

impl ArenaDesign {
    /// All selectable arena designs in deterministic cycle order.
    pub const ALL: [Self; 4] = [
        Self::Classic,
        Self::OpenArena,
        Self::Fortress,
        Self::Crossroads,
    ];

    /// Zero-based index into [`Self::ALL`].
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::Classic => 0,
            Self::OpenArena => 1,
            Self::Fortress => 2,
            Self::Crossroads => 3,
        }
    }

    /// Next arena design in cyclic order.
    #[must_use]
    pub const fn next(self) -> Self {
        Self::ALL[(self.index() + 1) % Self::ALL.len()]
    }

    /// Previous arena design in cyclic order.
    #[must_use]
    pub const fn prev(self) -> Self {
        Self::ALL[(self.index() + Self::ALL.len() - 1) % Self::ALL.len()]
    }

    /// Returns `true` when interior tile `(col, row)` is an indestructible hard pillar in this design.
    const fn is_hard_pillar(self, col: usize, row: usize) -> bool {
        match self {
            Self::Classic => col.is_multiple_of(2) && row.is_multiple_of(2),
            Self::OpenArena => {
                (col == 4 && row == 4)
                    || (col == 10 && row == 4)
                    || (col == 4 && row == 8)
                    || (col == 10 && row == 8)
                    || (col == 7 && row == 6)
            }
            Self::Fortress => {
                let corner_guards = (col == 2 || col == 12) && (row == 2 || row == 10);
                let fort_horiz =
                    (row == 4 || row == 8) && (col == 5 || col == 6 || col == 8 || col == 9);
                let fort_vert = (col == 5 || col == 9) && (row == 5 || row == 7);
                corner_guards || fort_horiz || fort_vert
            }
            Self::Crossroads => {
                let in_quadrant_col = col == 2 || col == 4 || col == 10 || col == 12;
                let in_quadrant_row = row == 2 || row == 4 || row == 8 || row == 10;
                in_quadrant_col && in_quadrant_row
            }
        }
    }

    /// Soft-block fill probability (`0..=100`) for open interior tiles in this design.
    const fn soft_block_pct(self, col: usize, row: usize) -> u32 {
        match self {
            Self::Classic => 72,
            Self::OpenArena => 62,
            Self::Fortress => {
                if matches!(col, 6..=8) && matches!(row, 5..=7) {
                    50
                } else {
                    74
                }
            }
            Self::Crossroads => {
                if col == 7 || row == 6 {
                    42
                } else {
                    76
                }
            }
        }
    }
}

/// Complete 15×13 arena terrain + hidden & revealed power-up layers (3 cohesive fields).
#[derive(Clone, Copy, Debug)]
pub struct ArenaMap {
    tiles: [Tile; ARENA_CELLS],
    hidden_items: [Option<PowerUpKind>; ARENA_CELLS],
    visible_items: [Option<PowerUpKind>; ARENA_CELLS],
}

impl ArenaMap {
    /// Generates the classic SNES Battle Arena deterministically from `seed`.
    #[must_use]
    pub fn generate(seed: u32) -> Self {
        Self::generate_with_design(ArenaDesign::Classic, seed)
    }

    /// Generates a 15×13 battle arena for the chosen [`ArenaDesign`] deterministically from `seed`.
    #[must_use]
    pub fn generate_with_design(design: ArenaDesign, seed: u32) -> Self {
        let mut tiles = [Tile::Floor; ARENA_CELLS];
        let mut hidden_items = [None; ARENA_CELLS];
        let mut rng = SeedRng::new(seed ^ ((design.index() as u32).wrapping_mul(0x517C_C1B7)));

        for row in 0..ARENA_ROWS {
            for col in 0..ARENA_COLS {
                let pos = GridPos::new(col as u8, row as u8);
                let idx = pos.index();
                if row == 0 || row == ARENA_ROWS - 1 || col == 0 || col == ARENA_COLS - 1 {
                    tiles[idx] = Tile::BorderWall;
                } else if design.is_hard_pillar(col, row) {
                    tiles[idx] = Tile::HardPillar;
                } else if pos.is_spawn_safe_zone() {
                    tiles[idx] = Tile::Floor;
                } else if (rng.next() % 100) < design.soft_block_pct(col, row) {
                    tiles[idx] = Tile::SoftBlock;
                    // ~36% of soft blocks conceal a classic power-up.
                    let roll = rng.next() % 100;
                    if roll < 14 {
                        hidden_items[idx] = Some(PowerUpKind::BombUp);
                    } else if roll < 28 {
                        hidden_items[idx] = Some(PowerUpKind::FireUp);
                    } else if roll < 36 {
                        hidden_items[idx] = Some(PowerUpKind::SpeedUp);
                    }
                }
            }
        }

        Self {
            tiles,
            hidden_items,
            visible_items: [None; ARENA_CELLS],
        }
    }

    /// Reads the terrain tile at `pos`.
    #[must_use]
    pub const fn tile(&self, pos: GridPos) -> Tile {
        self.tiles[pos.index()]
    }

    /// Reads the visible power-up on the floor at `pos`, if any.
    #[must_use]
    pub const fn item(&self, pos: GridPos) -> Option<PowerUpKind> {
        self.visible_items[pos.index()]
    }

    /// Destroys a soft block at `pos`, revealing any concealed power-up onto the floor.
    /// Returns `true` if a soft block was destroyed.
    pub fn destroy_soft_block(&mut self, pos: GridPos) -> bool {
        let idx = pos.index();
        if self.tiles[idx] != Tile::SoftBlock {
            return false;
        }
        self.tiles[idx] = Tile::Floor;
        self.visible_items[idx] = self.hidden_items[idx].take();
        true
    }

    /// Destroys any exposed power-up at `pos` when hit by a subsequent explosion.
    pub fn burn_item(&mut self, pos: GridPos) {
        self.visible_items[pos.index()] = None;
    }

    /// Picks up and removes the visible power-up at `pos`, if present.
    pub fn take_item(&mut self, pos: GridPos) -> Option<PowerUpKind> {
        self.visible_items[pos.index()].take()
    }

    /// Counts remaining destructible soft blocks on the map.
    #[must_use]
    pub fn soft_block_count(&self) -> u16 {
        let mut n = 0u16;
        for tile in self.tiles {
            if tile == Tile::SoftBlock {
                n += 1;
            }
        }
        n
    }
}
