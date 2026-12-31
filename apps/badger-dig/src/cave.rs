//! Subterranean 20×14 tile cave grid, entity types, and 4 handcrafted deterministic caves
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

/// Number of tile columns in every cave.
pub const CAVE_COLS: usize = 20;
/// Number of tile rows in every cave.
pub const CAVE_ROWS: usize = 14;
/// Pixel width and height of one square tile.
pub const TILE_SIZE: u32 = 16;
/// Surface width in pixels (`20 × 16 = 320`).
pub const SURFACE_WIDTH: u32 = (CAVE_COLS as u32) * TILE_SIZE;
/// Surface height in pixels (`14 × 16 = 224`).
pub const SURFACE_HEIGHT: u32 = (CAVE_ROWS as u32) * TILE_SIZE;
/// Maximum number of patrolling [`CaveBug`] enemies per cave.
pub const MAX_BUGS: usize = 6;
/// Number of handcrafted caves before cycling with higher speed/bonus.
pub const CAVE_COUNT: u8 = 4;

/// Cardinal 4-way movement direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    /// Column and row delta `(dc, dr)` for one tile step in this direction.
    #[must_use]
    pub const fn delta(self) -> (i8, i8) {
        match self {
            Self::Up => (0, -1),
            Self::Down => (0, 1),
            Self::Left => (-1, 0),
            Self::Right => (1, 0),
        }
    }

    /// Returns the direction rotated 90° clockwise.
    #[must_use]
    pub const fn turn_right(self) -> Self {
        match self {
            Self::Up => Self::Right,
            Self::Right => Self::Down,
            Self::Down => Self::Left,
            Self::Left => Self::Up,
        }
    }

    /// Returns the direction rotated 90° counter-clockwise.
    #[must_use]
    pub const fn turn_left(self) -> Self {
        match self {
            Self::Up => Self::Left,
            Self::Left => Self::Down,
            Self::Down => Self::Right,
            Self::Right => Self::Up,
        }
    }

    /// Returns the opposite direction.
    #[must_use]
    pub const fn opposite(self) -> Self {
        match self {
            Self::Up => Self::Down,
            Self::Down => Self::Up,
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

/// Static or dynamic tile occupying one cell of [`CaveGrid`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Tile {
    /// Excavated open cavern air.
    Empty = 0,
    /// Soft subterranean soil that the badger can dig through.
    Dirt = 1,
    /// Indestructible riveted steel perimeter border.
    SteelWall = 2,
    /// Rounded masonry brick wall (boulders and diamonds roll off it).
    BrickWall = 3,
    /// Heavy round boulder subject to gravity and horizontal pushing.
    Boulder = 4,
    /// Sparkling collectible diamond subject to gravity.
    Diamond = 5,
    /// Locked exit door (opens once enough diamonds are collected).
    ExitClosed = 6,
    /// Unlocked glowing exit portal.
    ExitOpen = 7,
}

impl Tile {
    /// Returns `true` if this tile obeys gravity (`Boulder` or `Diamond`).
    #[must_use]
    pub const fn is_falling_object(self) -> bool {
        matches!(self, Self::Boulder | Self::Diamond)
    }

    /// Returns `true` if falling boulders/diamonds can roll sideways off this tile.
    #[must_use]
    pub const fn is_rounded(self) -> bool {
        matches!(self, Self::Boulder | Self::Diamond | Self::BrickWall)
    }
}

/// Patrolling subterranean bug enemy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaveBug {
    col: u8,
    row: u8,
    dir: Direction,
}

impl CaveBug {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(col: u8, row: u8, dir: Direction) -> Self {
        Self { col, row, dir }
    }

    /// Current column (`0..CAVE_COLS`).
    #[must_use]
    pub const fn col(self) -> usize {
        self.col as usize
    }

    /// Current row (`0..CAVE_ROWS`).
    #[must_use]
    pub const fn row(self) -> usize {
        self.row as usize
    }

    /// Current patrol heading.
    #[must_use]
    pub const fn dir(self) -> Direction {
        self.dir
    }

    /// Returns a copy moved to `(col, row)` facing `dir`.
    #[must_use]
    pub const fn moved(self, col: u8, row: u8, dir: Direction) -> Self {
        Self { col, row, dir }
    }
}

/// Player badger position and facing state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BadgerState {
    col: u8,
    row: u8,
    facing: Direction,
}

impl BadgerState {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(col: u8, row: u8, facing: Direction) -> Self {
        Self { col, row, facing }
    }

    /// Current column (`0..CAVE_COLS`).
    #[must_use]
    pub const fn col(self) -> usize {
        self.col as usize
    }

    /// Current row (`0..CAVE_ROWS`).
    #[must_use]
    pub const fn row(self) -> usize {
        self.row as usize
    }

    /// Last movement direction.
    #[must_use]
    pub const fn facing(self) -> Direction {
        self.facing
    }

    /// Returns a copy moved to `(col, row)` facing `facing`.
    #[must_use]
    pub const fn moved(self, col: u8, row: u8, facing: Direction) -> Self {
        Self { col, row, facing }
    }

    /// Returns a copy with updated facing direction.
    #[must_use]
    pub const fn with_facing(self, facing: Direction) -> Self {
        Self { facing, ..self }
    }
}

/// Compact 20×14 tile grid with per-cell falling state bitmask (`< 350 bytes`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaveGrid {
    tiles: [Tile; CAVE_COLS * CAVE_ROWS],
    falling_mask: [u32; CAVE_ROWS],
}

impl CaveGrid {
    /// Creates an empty grid surrounded by [`Tile::SteelWall`] borders.
    #[must_use]
    pub const fn empty_bordered() -> Self {
        let mut tiles = [Tile::Empty; CAVE_COLS * CAVE_ROWS];
        let mut c = 0;
        while c < CAVE_COLS {
            tiles[c] = Tile::SteelWall;
            tiles[(CAVE_ROWS - 1) * CAVE_COLS + c] = Tile::SteelWall;
            c += 1;
        }
        let mut r = 1;
        while r + 1 < CAVE_ROWS {
            tiles[r * CAVE_COLS] = Tile::SteelWall;
            tiles[r * CAVE_COLS + (CAVE_COLS - 1)] = Tile::SteelWall;
            r += 1;
        }
        Self {
            tiles,
            falling_mask: [0; CAVE_ROWS],
        }
    }

    /// Returns the tile at `(col, row)`, or [`Tile::SteelWall`] if out of bounds.
    #[must_use]
    pub const fn tile(&self, col: usize, row: usize) -> Tile {
        if col < CAVE_COLS && row < CAVE_ROWS {
            self.tiles[row * CAVE_COLS + col]
        } else {
            Tile::SteelWall
        }
    }

    /// Sets the tile at `(col, row)` if in bounds and clears its falling bit.
    pub fn set_tile(&mut self, col: usize, row: usize, tile: Tile) {
        if col < CAVE_COLS && row < CAVE_ROWS {
            self.tiles[row * CAVE_COLS + col] = tile;
            self.set_falling(col, row, false);
        }
    }

    /// Returns `true` if the object at `(col, row)` is currently falling.
    #[must_use]
    pub const fn is_falling(&self, col: usize, row: usize) -> bool {
        if col < CAVE_COLS && row < CAVE_ROWS {
            (self.falling_mask[row] & (1u32 << col)) != 0
        } else {
            false
        }
    }

    /// Sets or clears the falling flag at `(col, row)`.
    pub fn set_falling(&mut self, col: usize, row: usize, falling: bool) {
        if col < CAVE_COLS && row < CAVE_ROWS {
            if falling {
                self.falling_mask[row] |= 1u32 << col;
            } else {
                self.falling_mask[row] &= !(1u32 << col);
            }
        }
    }

    /// Converts every [`Tile::ExitClosed`] in the cave into [`Tile::ExitOpen`].
    pub fn open_exit(&mut self) {
        for tile in &mut self.tiles {
            if *tile == Tile::ExitClosed {
                *tile = Tile::ExitOpen;
            }
        }
    }

    /// Counts the number of tiles matching `target`.
    #[must_use]
    pub fn count_tiles(&self, target: Tile) -> usize {
        let mut count = 0;
        for &tile in &self.tiles {
            if tile == target {
                count += 1;
            }
        }
        count
    }
}

/// Parsed initial state for one handcrafted cave.
#[derive(Clone, Copy, Debug)]
pub struct LoadedCave {
    /// Initial 20×14 tile grid.
    pub grid: CaveGrid,
    /// Starting badger position and facing.
    pub badger: BadgerState,
    /// Initial patrolling cave bug enemies.
    pub bugs: [Option<CaveBug>; MAX_BUGS],
    /// Number of diamonds required to unlock the cave exit.
    pub gems_required: u8,
}

struct CaveBlueprint {
    rows: [&'static str; CAVE_ROWS],
    gems_required: u8,
}

const CAVE_BLUEPRINTS: [CaveBlueprint; CAVE_COUNT as usize] = [
    // Cave 1: Timber Burrow (9 diamonds, 6 required, 1 patrolling bug)
    CaveBlueprint {
        gems_required: 6,
        rows: [
            "####################",
            "#@..O..*....O..*...#",
            "#...===.....===....#",
            "#.*...O..*....O..*.#",
            "#.....===.....===..#",
            "#..O.......O.......#",
            "#...       ...===..#",
            "#... B     ...*....#",
            "#...       ........#",
            "#..===...O...O..*..#",
            "#.*......===.......#",
            "#....O .......O..E.#",
            "#........*.........#",
            "####################",
        ],
    },
    // Cave 2: Boulder Vault (11 diamonds, 8 required, 2 patrolling bugs)
    CaveBlueprint {
        gems_required: 8,
        rows: [
            "####################",
            "#@..*..O....O..*...#",
            "#..====......====..#",
            "#..*...O..*.O...*..#",
            "#......======......#",
            "#.O..         ..O..#",
            "#.... B       .....#",
            "#....     *   .....#",
            "#..====..O..====...#",
            "#.*......*......*..#",
            "#..O  .......  O...#",
            "#....   B  ...===E.#",
            "#.*.........*......#",
            "####################",
        ],
    },
    // Cave 3: Crystal Shafts (13 diamonds, 9 required, 3 patrolling bugs)
    CaveBlueprint {
        gems_required: 9,
        rows: [
            "####################",
            "#@.O.*..O..*..O.*..#",
            "#..=...===..===.=..#",
            "#.*....*....*....*.#",
            "#.===..O....O..===.#",
            "#..   ........   ..#",
            "#.. B ..*..*.. B ..#",
            "#..   ..====..   ..#",
            "#.===....O.....===.#",
            "#.*..O.......O..*..#",
            "#....===   ===.....#",
            "#..*.... B ....*E..#",
            "#....O.......O.....#",
            "####################",
        ],
    },
    // Cave 4: Obsidian Deep (16 diamonds, 10 required, 4 patrolling bugs)
    CaveBlueprint {
        gems_required: 10,
        rows: [
            "####################",
            "#@..O.*..O..*.O..*.#",
            "#...=....=....=....#",
            "#.*..O..*.*..O..*..#",
            "#..===..===..===...#",
            "#.O..   ...   ..O..#",
            "#.*.. B .*. B ..*..#",
            "#....   ...   .....#",
            "#..===.O...O.===...#",
            "#.*....=...=....*..#",
            "#..   ..*.*..   ...#",
            "#.. B ..===.. B .E.#",
            "#.*...O.....O...*..#",
            "####################",
        ],
    },
];

/// Loads deterministic cave `cave_number` (`1`-based; cycles across the 4 handcrafted caves).
#[must_use]
pub fn load_cave(cave_number: u8) -> LoadedCave {
    let idx = usize::from(cave_number.saturating_sub(1)) % CAVE_BLUEPRINTS.len();
    let blueprint = &CAVE_BLUEPRINTS[idx];

    let mut grid = CaveGrid::empty_bordered();
    let mut badger = BadgerState::new(1, 1, Direction::Right);
    let mut bugs = [None; MAX_BUGS];
    let mut bug_count = 0usize;

    for (r, row_str) in blueprint.rows.iter().enumerate() {
        for (c, &ch) in row_str.as_bytes().iter().take(CAVE_COLS).enumerate() {
            let tile = match ch {
                b'#' => Tile::SteelWall,
                b'=' => Tile::BrickWall,
                b'.' => Tile::Dirt,
                b'O' => Tile::Boulder,
                b'*' => Tile::Diamond,
                b'E' => Tile::ExitClosed,
                b'@' => {
                    badger = BadgerState::new(c as u8, r as u8, Direction::Right);
                    Tile::Empty
                }
                b'B' => {
                    if bug_count < MAX_BUGS {
                        let initial_dir = if bug_count % 2 == 0 {
                            Direction::Right
                        } else {
                            Direction::Left
                        };
                        bugs[bug_count] = Some(CaveBug::new(c as u8, r as u8, initial_dir));
                        bug_count += 1;
                    }
                    Tile::Empty
                }
                _ => Tile::Empty,
            };
            grid.set_tile(c, r, tile);
        }
    }

    LoadedCave {
        grid,
        badger,
        bugs,
        gems_required: blueprint.gems_required,
    }
}
