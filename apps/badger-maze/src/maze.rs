//! Classic 19×21 arcade Badger Maze maze, immutable spatial value objects, and zero-heap bitset
//! pellet tracking.

/// Maze width in tiles.
pub const MAZE_COLS: usize = 19;
/// Maze height in tiles.
pub const MAZE_ROWS: usize = 21;
/// Pixel side length of a single square maze tile (`16 = 1 << 4` for division-free sampling).
pub const TILE_SIZE: u32 = 16;
/// Pixel height of the classic arcade top HUD strip (`SCORE`, `HIGH SCORE`, `LVL`, `LIVES`).
pub const HUD_HEIGHT: u16 = 24;
/// Pixel height of the playable 19×21 maze grid (`336 px`).
pub const MAZE_HEIGHT: u16 = (MAZE_ROWS as u16) * (TILE_SIZE as u16);
/// Pixel width of the Badger Maze [`badger_compositor::MediaSurfaceSource`] viewport (`304 px`).
pub const SURFACE_WIDTH: u16 = (MAZE_COLS as u16) * (TILE_SIZE as u16);
/// Pixel height of the Badger Maze [`badger_compositor::MediaSurfaceSource`] viewport (`360 px` =
/// `24 px` top arcade HUD + `336 px` maze, exact 1:1 on 360p and 2:1 on 720p TVs).
pub const SURFACE_HEIGHT: u16 = HUD_HEIGHT + MAZE_HEIGHT;

/// Row index of the horizontal wrap-around warp tunnel.
pub const TUNNEL_ROW: u8 = 9;
/// Initial Badger Maze tile position.
pub const PLAYER_SPAWN: GridPos = GridPos::new(9, 15);
/// Bonus fruit tile position (directly beneath the ghost house).
pub const FRUIT_TILE: GridPos = GridPos::new(9, 11);
/// Ghost house doorway tile (passable only by ghosts leaving or returning as eyes).
pub const GHOST_GATE: GridPos = GridPos::new(9, 8);
/// Tile directly above the ghost house doorway (target for exiting ghosts / Blinky spawn).
pub const GHOST_EXIT: GridPos = GridPos::new(9, 7);
/// Interior center tile of the ghost house (respawn destination for eaten ghost eyes).
pub const GHOST_HOME: GridPos = GridPos::new(9, 9);

/// Canonical 19×21 symmetric arcade Badger Maze layout.
const MAZE_ASCII: [&[u8; MAZE_COLS]; MAZE_ROWS] = [
    b"###################",
    b"#........#........#",
    b"#O##.###.#.###.##O#",
    b"#.................#",
    b"#.##.#.#####.#.##.#",
    b"#....#...#...#....#",
    b"####.### # ###.####",
    b"####.#       #.####",
    b"####.# ##-## #.####",
    b"    .  #GGG#  .    ",
    b"####.# ##### #.####",
    b"####.#       #.####",
    b"####.# ##### #.####",
    b"#........#........#",
    b"#.##.###.#.###.##.#",
    b"#O.#.....P.....#.O#",
    b"##.#.#.#####.#.#.##",
    b"#....#...#...#....#",
    b"#.######.#.######.#",
    b"#.................#",
    b"###################",
];

/// Immutable cardinal movement direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    /// Canonical tie-breaking priority order (classic arcade order: Up, Left, Down, Right).
    pub const ALL: [Self; 4] = [Self::Up, Self::Left, Self::Down, Self::Right];

    /// Horizontal unit delta (`-1`, `0`, or `1`).
    #[must_use]
    pub const fn dx(self) -> i16 {
        match self {
            Self::Left => -1,
            Self::Right => 1,
            Self::Up | Self::Down => 0,
        }
    }

    /// Vertical unit delta (`-1`, `0`, or `1`).
    #[must_use]
    pub const fn dy(self) -> i16 {
        match self {
            Self::Up => -1,
            Self::Down => 1,
            Self::Left | Self::Right => 0,
        }
    }

    /// Opposite 180-degree direction.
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

/// Typed permission governing whether a ghost may traverse the ghost-house gate & interior.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateAccess {
    Denied,
    Allowed,
}

/// Immutable tile coordinate inside the 19×21 maze.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GridPos {
    col: u8,
    row: u8,
}

impl GridPos {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(col: u8, row: u8) -> Self {
        Self { col, row }
    }

    /// Column index (`0..MAZE_COLS`).
    #[must_use]
    pub const fn col(self) -> u8 {
        self.col
    }

    /// Row index (`0..MAZE_ROWS`).
    #[must_use]
    pub const fn row(self) -> u8 {
        self.row
    }

    /// Tile center in pixel coordinates ([`SubPos`]).
    #[must_use]
    pub const fn center_px(self) -> SubPos {
        SubPos::new(
            (self.col as i16) * (TILE_SIZE as i16) + (TILE_SIZE as i16 / 2),
            (self.row as i16) * (TILE_SIZE as i16) + (TILE_SIZE as i16 / 2),
        )
    }

    /// Advances `tiles` steps in `dir`, clamped to maze bounds.
    #[must_use]
    pub fn offset_clamped(self, dir: Direction, tiles: i16) -> Self {
        let col = ((self.col as i16) + dir.dx() * tiles).clamp(0, (MAZE_COLS as i16) - 1) as u8;
        let row = ((self.row as i16) + dir.dy() * tiles).clamp(0, (MAZE_ROWS as i16) - 1) as u8;
        Self::new(col, row)
    }

    /// Advances one tile in `dir`, wrapping horizontally across the warp tunnel row.
    #[must_use]
    pub const fn step_wrapped(self, dir: Direction) -> Option<Self> {
        let next_col = (self.col as i16) + dir.dx();
        let next_row = (self.row as i16) + dir.dy();
        if next_row < 0 || next_row >= MAZE_ROWS as i16 {
            return None;
        }
        let wrapped_col = if next_col < 0 {
            if self.row == TUNNEL_ROW {
                (MAZE_COLS as i16) - 1
            } else {
                return None;
            }
        } else if next_col >= MAZE_COLS as i16 {
            if self.row == TUNNEL_ROW {
                0
            } else {
                return None;
            }
        } else {
            next_col
        };
        Some(Self::new(wrapped_col as u8, next_row as u8))
    }

    /// Squared Euclidean tile distance between `self` and `other`.
    #[must_use]
    pub const fn distance_sq(self, other: Self) -> u32 {
        let dc = (self.col as i32) - (other.col as i32);
        let dr = (self.row as i32) - (other.row as i32);
        (dc * dc + dr * dr) as u32
    }
}

/// Immutable pixel-resolution actor center inside the `304×336` maze viewport.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SubPos {
    x: i16,
    y: i16,
}

impl SubPos {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(x: i16, y: i16) -> Self {
        Self { x, y }
    }

    /// Horizontal center pixel coordinate (`0..SURFACE_WIDTH`).
    #[must_use]
    pub const fn x(self) -> i16 {
        self.x
    }

    /// Vertical center pixel coordinate (`0..SURFACE_HEIGHT`).
    #[must_use]
    pub const fn y(self) -> i16 {
        self.y
    }

    /// Returns `true` when aligned exactly on a tile center (`x % 16 == 8 && y % 16 == 8`).
    #[must_use]
    pub const fn is_tile_center(self) -> bool {
        let half = (TILE_SIZE as i16) / 2;
        self.x.rem_euclid(TILE_SIZE as i16) == half && self.y.rem_euclid(TILE_SIZE as i16) == half
    }

    /// Enclosing maze tile coordinate.
    #[must_use]
    pub const fn tile(self) -> GridPos {
        let col = self
            .x
            .div_euclid(TILE_SIZE as i16)
            .rem_euclid(MAZE_COLS as i16);
        let raw_row = self.y.div_euclid(TILE_SIZE as i16);
        let row = if raw_row < 0 {
            0
        } else if raw_row >= MAZE_ROWS as i16 {
            (MAZE_ROWS as i16) - 1
        } else {
            raw_row
        };
        GridPos::new(col as u8, row as u8)
    }

    /// Advances `step_px` pixels in `dir`, wrapping smoothly across the horizontal warp tunnel.
    #[must_use]
    pub const fn advance(self, dir: Direction, step_px: i16) -> Self {
        let w = SURFACE_WIDTH as i16;
        let mut nx = self.x + dir.dx() * step_px;
        let ny = self.y + dir.dy() * step_px;
        if nx < 0 {
            nx += w;
        } else if nx >= w {
            nx -= w;
        }
        Self::new(nx, ny)
    }

    /// Squared pixel distance between two actor centers.
    #[must_use]
    pub const fn distance_sq(self, other: Self) -> u32 {
        let dx = (self.x as i32) - (other.x as i32);
        let dy = (self.y as i32) - (other.y as i32);
        (dx * dx + dy * dy) as u32
    }
}

/// Static structural tile kind of the classic Badger Maze maze.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tile {
    Wall,
    Empty,
    Dot,
    PowerPellet,
    GhostHouse,
    GhostGate,
}

/// Stateless immutable accessor for the canonical 19×21 arcade maze geometry.
#[derive(Clone, Copy, Debug, Default)]
pub struct MazeLayout;

impl MazeLayout {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// Returns the static [`Tile`] at `(col, row)`, treating out-of-bounds as [`Tile::Wall`].
    #[must_use]
    pub const fn tile_at(self, col: usize, row: usize) -> Tile {
        if col >= MAZE_COLS || row >= MAZE_ROWS {
            return Tile::Wall;
        }
        match MAZE_ASCII[row][col] {
            b'#' => Tile::Wall,
            b'.' => Tile::Dot,
            b'O' => Tile::PowerPellet,
            b'-' => Tile::GhostGate,
            b'G' => Tile::GhostHouse,
            _ => Tile::Empty,
        }
    }

    /// Returns `true` if `(col, row)` is a solid maze wall (out-of-bounds also counts as wall).
    #[must_use]
    pub const fn is_wall(self, col: usize, row: usize) -> bool {
        matches!(self.tile_at(col, row), Tile::Wall)
    }

    /// Returns `true` if signed tile coordinate `(col, row)` is an open non-wall tile.
    #[must_use]
    pub const fn is_open(self, col: isize, row: isize) -> bool {
        col >= 0
            && row >= 0
            && (col as usize) < MAZE_COLS
            && (row as usize) < MAZE_ROWS
            && !self.is_wall(col as usize, row as usize)
    }

    /// Returns `true` if Badger Maze may move into `pos`.
    #[must_use]
    pub const fn is_passable_for_player(self, pos: GridPos) -> bool {
        !matches!(
            self.tile_at(pos.col() as usize, pos.row() as usize),
            Tile::Wall | Tile::GhostGate | Tile::GhostHouse
        )
    }

    /// Returns `true` if a ghost with `gate` access may move into `pos`.
    #[must_use]
    pub const fn is_passable_for_ghost(self, pos: GridPos, gate: GateAccess) -> bool {
        match self.tile_at(pos.col() as usize, pos.row() as usize) {
            Tile::Wall => false,
            Tile::GhostGate | Tile::GhostHouse => matches!(gate, GateAccess::Allowed),
            Tile::Empty | Tile::Dot | Tile::PowerPellet => true,
        }
    }

    /// Returns `true` if moving one tile from `pos` in `dir` is legal for Badger Maze.
    #[must_use]
    pub const fn can_player_move(self, pos: GridPos, dir: Direction) -> bool {
        match pos.step_wrapped(dir) {
            Some(next) => self.is_passable_for_player(next),
            None => false,
        }
    }

    /// Returns `true` if moving one tile from `pos` in `dir` is legal for a ghost.
    #[must_use]
    pub const fn can_ghost_move(self, pos: GridPos, dir: Direction, gate: GateAccess) -> bool {
        match pos.step_wrapped(dir) {
            Some(next) => self.is_passable_for_ghost(next, gate),
            None => false,
        }
    }
}

/// Outcome of eating whatever collectible sits on a maze tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EatenPellet {
    None,
    Dot,
    PowerPellet,
}

/// Compact zero-heap bitset tracking every remaining regular dot and power pellet in the maze.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PelletField {
    dots: [u32; MAZE_ROWS],
    powers: [u32; MAZE_ROWS],
    remaining: u16,
}

impl PelletField {
    const INITIAL: Self = Self::build_initial();

    const fn build_initial() -> Self {
        let layout = MazeLayout::new();
        let mut dots = [0u32; MAZE_ROWS];
        let mut powers = [0u32; MAZE_ROWS];
        let mut remaining = 0u16;
        let mut r = 0;
        while r < MAZE_ROWS {
            let mut c = 0;
            while c < MAZE_COLS {
                match layout.tile_at(c, r) {
                    Tile::Dot => {
                        dots[r] |= 1u32 << c;
                        remaining += 1;
                    }
                    Tile::PowerPellet => {
                        powers[r] |= 1u32 << c;
                        remaining += 1;
                    }
                    _ => {}
                }
                c += 1;
            }
            r += 1;
        }
        Self {
            dots,
            powers,
            remaining,
        }
    }

    /// Returns a fresh precomputed [`PelletField`] (O(1) copy).
    #[must_use]
    pub const fn initial() -> Self {
        Self::INITIAL
    }

    /// Returns `true` when a regular dot sits at `(col, row)`.
    #[must_use]
    pub const fn has_dot(&self, col: usize, row: usize) -> bool {
        col < MAZE_COLS && row < MAZE_ROWS && (self.dots[row] & (1u32 << col)) != 0
    }

    /// Returns `true` when a power pellet sits at `(col, row)`.
    #[must_use]
    pub const fn has_power(&self, col: usize, row: usize) -> bool {
        col < MAZE_COLS && row < MAZE_ROWS && (self.powers[row] & (1u32 << col)) != 0
    }

    /// Total pellets (regular + power) still uncollected in this level.
    #[must_use]
    pub const fn remaining(&self) -> u16 {
        self.remaining
    }

    /// Total pellets collected in this level so far (derived without a redundant field).
    #[must_use]
    pub const fn eaten_count(&self) -> u16 {
        Self::INITIAL.remaining.saturating_sub(self.remaining)
    }

    /// Coarse level completion in tenths (`0..=10`) for compositor `UiNode::Progress` dots.
    #[must_use]
    pub const fn progress_tenths(&self) -> u16 {
        let total = Self::INITIAL.remaining as u32;
        match (self.eaten_count() as u32 * 10).checked_div(total) {
            Some(tenths) => tenths as u16,
            None => 10,
        }
    }

    /// Returns `true` once every pellet in the level has been eaten.
    #[must_use]
    pub const fn is_cleared(&self) -> bool {
        self.remaining == 0
    }

    /// Consumes any pellet at `pos` and reports what was eaten.
    pub fn eat(&mut self, pos: GridPos) -> EatenPellet {
        let c = pos.col() as usize;
        let r = pos.row() as usize;
        if c >= MAZE_COLS || r >= MAZE_ROWS {
            return EatenPellet::None;
        }
        let mask = 1u32 << c;
        if (self.dots[r] & mask) != 0 {
            self.dots[r] &= !mask;
            self.remaining = self.remaining.saturating_sub(1);
            return EatenPellet::Dot;
        }
        if (self.powers[r] & mask) != 0 {
            self.powers[r] &= !mask;
            self.remaining = self.remaining.saturating_sub(1);
            return EatenPellet::PowerPellet;
        }
        EatenPellet::None
    }
}
