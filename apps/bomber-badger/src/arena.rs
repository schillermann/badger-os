//! Classic 15×13..23×13 SNES Battle Arena map, dynamic [`ArenaSize`], 12 themed Battle Zones,
//! floor features, sub-tile coordinates, and hidden/exposed power-ups.

/// Minimum & default classic arena width in tiles (SNES Battle Mode standard: 15 columns).
pub const ARENA_COLS: usize = 15;
/// Maximum supported widescreen arena width in tiles (23 columns = 21:9 ultrawide).
pub const MAX_ARENA_COLS: usize = 23;
/// Arena height in tiles (classic Bomber Badger SNES Battle Mode: 13 rows).
pub const ARENA_ROWS: usize = 13;
/// Maximum cell capacity backing fixed zero-heap grids (`23 × 13 = 299`).
pub const ARENA_CELLS: usize = MAX_ARENA_COLS * ARENA_ROWS;

/// Logical pixels per tile on the procedural `MediaSurface`.
pub const TILE_SIZE: u32 = 20;
/// Default classic logical surface width in pixels (`15 × 20 = 300`).
pub const SURFACE_WIDTH: u32 = (ARENA_COLS as u32) * TILE_SIZE;
/// Logical surface height in pixels (`13 × 20 = 260`).
pub const SURFACE_HEIGHT: u32 = (ARENA_ROWS as u32) * TILE_SIZE;

/// Sub-tile fixed-point resolution (`80` sub-units per tile for fine SNES speed tiers).
pub const SUB_SCALE: i32 = 80;
/// Half-tile sub-unit offset (exact tile center).
pub const SUB_HALF: i32 = SUB_SCALE / 2;

/// Number of teleporters in [`ArenaDesign::WarpZone`].
pub const WARP_PAD_COUNT: usize = 5;

/// Immutable active arena grid dimensions (always odd `cols` in `15..=23`, fixed `13` rows),
/// locked at session construction so the playfield size never changes mid-game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArenaSize {
    cols: u8,
}

impl ArenaSize {
    /// Classic 15×13 SNES Battle Arena dimensions (`300×260` px).
    pub const CLASSIC: Self = Self {
        cols: ARENA_COLS as u8,
    };

    /// Constructs a clamped odd-column [`ArenaSize`] (`cols` in `15..=23`, `rows = 13`).
    #[must_use]
    pub const fn new(cols: u8) -> Self {
        let clamped = if cols < ARENA_COLS as u8 {
            ARENA_COLS as u8
        } else if cols > MAX_ARENA_COLS as u8 {
            MAX_ARENA_COLS as u8
        } else {
            cols
        };
        // Round any even width up to the next odd column count (MAX_ARENA_COLS = 23 is odd).
        let odd = clamped | 1;
        Self { cols: odd }
    }

    /// Computes the optimal odd-column [`ArenaSize`] for a monitor of `screen_w × screen_h` pixels
    /// (reserving ~18% width for the right-side player standings HUD). Returns [`Self::CLASSIC`]
    /// when dimensions are zero or 4:3.
    #[must_use]
    pub const fn for_monitor(screen_w: u32, screen_h: u32) -> Self {
        if screen_w == 0 || screen_h == 0 {
            return Self::CLASSIC;
        }
        let playable_w = (screen_w * 82) / 100;
        let ideal_cols = ((ARENA_ROWS as u32) * playable_w + screen_h / 2) / screen_h;
        let capped = if ideal_cols > MAX_ARENA_COLS as u32 {
            MAX_ARENA_COLS as u8
        } else {
            ideal_cols as u8
        };
        // Round even widths down to the next odd column count so the arena never exceeds
        // the 82% playable budget and always leaves room on the right for the standings HUD.
        let odd_floor = if capped & 1 == 0 {
            capped.saturating_sub(1)
        } else {
            capped
        };
        Self::new(odd_floor)
    }

    /// Active column count (`15..=23`, always odd).
    #[must_use]
    pub const fn cols(self) -> u8 {
        self.cols
    }

    /// Active row count (`13`).
    #[must_use]
    pub const fn rows(self) -> u8 {
        ARENA_ROWS as u8
    }

    /// Playable surface width in logical pixels (`cols × TILE_SIZE`).
    #[must_use]
    pub const fn surface_width(self) -> u32 {
        (self.cols as u32) * TILE_SIZE
    }

    /// Playable surface height in logical pixels (`rows × TILE_SIZE`).
    #[must_use]
    pub const fn surface_height(self) -> u32 {
        (ARENA_ROWS as u32) * TILE_SIZE
    }

    /// Returns `true` when `pos` lies inside `0..cols` × `0..rows`.
    #[must_use]
    pub const fn contains(self, pos: GridPos) -> bool {
        pos.col < self.cols && (pos.row as usize) < ARENA_ROWS
    }
}

impl Default for ArenaSize {
    fn default() -> Self {
        Self::CLASSIC
    }
}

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

    /// Opposite cardinal direction.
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

/// Tile coordinate `(col, row)` inside the arena.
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

    /// Flat array index (`row * MAX_ARENA_COLS + col`), clamped safely inside `MAX_ARENA_COLS × ARENA_ROWS`.
    #[must_use]
    pub const fn index(self) -> usize {
        let c = if (self.col as usize) < MAX_ARENA_COLS {
            self.col as usize
        } else {
            MAX_ARENA_COLS - 1
        };
        let r = if (self.row as usize) < ARENA_ROWS {
            self.row as usize
        } else {
            ARENA_ROWS - 1
        };
        r * MAX_ARENA_COLS + c
    }

    /// Returns `true` when `self` lies inside one of the four 3-tile L-shaped corner zones for `size`.
    #[must_use]
    pub const fn is_corner_safe_zone(self, size: ArenaSize) -> bool {
        let c = self.col;
        let r = self.row;
        let max_c = size.cols() - 2;
        let max_r = size.rows() - 2;
        let left_top = (c == 1 && r == 1) || (c == 2 && r == 1) || (c == 1 && r == 2);
        let right_top =
            (c == max_c && r == 1) || (c == max_c - 1 && r == 1) || (c == max_c && r == 2);
        let left_bot =
            (c == 1 && r == max_r) || (c == 2 && r == max_r) || (c == 1 && r == max_r - 1);
        let right_bot = (c == max_c && r == max_r)
            || (c == max_c - 1 && r == max_r)
            || (c == max_c && r == max_r - 1);
        left_top || right_top || left_bot || right_bot
    }

    /// Classic 15×13 corner safe-zone helper.
    #[must_use]
    pub const fn is_spawn_safe_zone(self) -> bool {
        self.is_corner_safe_zone(ArenaSize::CLASSIC)
    }

    /// Steps one tile in `dir` within `MAX_ARENA_COLS × ARENA_ROWS`.
    #[must_use]
    pub const fn step(self, dir: Direction) -> Option<Self> {
        let (dx, dy) = dir.delta();
        let nx = (self.col as i16) + (dx as i16);
        let ny = (self.row as i16) + (dy as i16);
        if nx < 0 || ny < 0 || nx >= MAX_ARENA_COLS as i16 || ny >= ARENA_ROWS as i16 {
            None
        } else {
            Some(Self::new(nx as u8, ny as u8))
        }
    }

    /// Steps one tile inside the playable interior (`1..=cols-2`, `1..=rows-2`), wrapping around
    /// the opposite arena edge (used by [`PowerUpKind::PowerGlove`] punched bombs).
    #[must_use]
    pub const fn step_wrapped_interior_in(self, dir: Direction, size: ArenaSize) -> Self {
        let min_c = 1i16;
        let max_c = (size.cols() - 2) as i16;
        let min_r = 1i16;
        let max_r = (size.rows() - 2) as i16;
        let (dx, dy) = dir.delta();
        let mut nx = (self.col as i16) + (dx as i16);
        let mut ny = (self.row as i16) + (dy as i16);
        if nx < min_c {
            nx = max_c;
        } else if nx > max_c {
            nx = min_c;
        }
        if ny < min_r {
            ny = max_r;
        } else if ny > max_r {
            ny = min_r;
        }
        Self::new(nx as u8, ny as u8)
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
        } else if raw_col >= MAX_ARENA_COLS as i32 {
            (MAX_ARENA_COLS - 1) as u8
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

/// Classic Battle Mode power-up & hazard items revealed under destroyed soft blocks (or exposed
/// directly in [`ArenaDesign::DuelZone`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerUpKind {
    /// Increases maximum simultaneous bombs by +1 (up to 10).
    BombUp,
    /// Increases explosion blast radius by +1 tile (up to 10).
    FireUp,
    /// Instantly maximizes explosion blast radius to 10 tiles.
    FullFire,
    /// Increases player movement speed by +1 level.
    SpeedUp,
    /// Lets you kick planted bombs across the floor; secondary button stops your sliding bombs.
    BombKick,
    /// Lets you punch a bomb over obstacles (wrapping across screen edges) with secondary button.
    PowerGlove,
    /// Cursed Battle Mode item inflicting a temporary contagious status ailment.
    Skull,
}

/// Static & destructible terrain tile in the battle arena.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tile {
    /// Walkable floor tile.
    Floor,
    /// Indestructible outer arena border wall.
    BorderWall,
    /// Indestructible interior pillar.
    HardPillar,
    /// Destructible soft block (brick, crate, or regrowing flower depending on stage).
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

/// Per-tile static environmental feature layered onto walkable floor cells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FloorFeature {
    #[default]
    None,
    /// Spring pad ([`ArenaDesign::JumpZone`]): launches players to a random safe tile.
    SpringPad,
    /// Conveyor belt tile ([`ArenaDesign::BeltZone`]): drifts players and slides bombs in `dir`.
    Conveyor(Direction),
    /// Overhead tunnel roof ([`ArenaDesign::TunnelZone`]): hides players, bombs, and items below.
    TunnelArch,
    /// Teleporter pad `0..5` ([`ArenaDesign::WarpZone`]): rotates actors to `(id + 1) % 5`.
    WarpPad(u8),
}

/// Classic 4-corner spawn positions for a 15×13 arena.
pub const SPAWN_POSITIONS: [GridPos; 4] = [
    GridPos::new(1, 1),   // Player 1: Top-Left
    GridPos::new(13, 11), // Player 2: Bottom-Right
    GridPos::new(13, 1),  // Player 3: Top-Right
    GridPos::new(1, 11),  // Player 4: Bottom-Left
];

/// Five fixed warp pad coordinates for a classic 15×13 [`ArenaDesign::WarpZone`].
pub const WARP_PAD_POSITIONS: [GridPos; WARP_PAD_COUNT] = warp_pad_positions(ArenaSize::CLASSIC);

/// Computes the 5 cyclic Warp Zone teleporter coordinates for `size`.
#[must_use]
pub const fn warp_pad_positions(size: ArenaSize) -> [GridPos; WARP_PAD_COUNT] {
    let max_c = size.cols() - 4;
    let max_r = size.rows() - 4;
    [
        GridPos::new(3, 3),
        GridPos::new(max_c, 3),
        GridPos::new(max_c, max_r),
        GridPos::new(3, max_r),
        GridPos::new(size.cols() / 2, size.rows() / 2),
    ]
}

/// Computes the 4 corner spawn tiles for `size`.
#[must_use]
const fn corner_spawns(size: ArenaSize) -> [GridPos; 4] {
    let max_c = size.cols() - 2;
    let max_r = size.rows() - 2;
    [
        GridPos::new(1, 1),
        GridPos::new(max_c, max_r),
        GridPos::new(max_c, 1),
        GridPos::new(1, max_r),
    ]
}

/// Computes the tight central corral spawns for [`ArenaDesign::WesternZone`] centered in `size`.
#[must_use]
const fn western_spawns(size: ArenaSize) -> [GridPos; 4] {
    let mid_c = size.cols() / 2;
    let mid_r = size.rows() / 2;
    [
        GridPos::new(mid_c - 2, mid_r - 2),
        GridPos::new(mid_c + 2, mid_r + 2),
        GridPos::new(mid_c + 2, mid_r - 2),
        GridPos::new(mid_c - 2, mid_r + 2),
    ]
}

/// Computes the interior soft-block cage spawns for [`ArenaDesign::DuelZone`] scaled to `size`.
#[must_use]
const fn duel_spawns(size: ArenaSize) -> [GridPos; 4] {
    let max_c = size.cols() - 4;
    let max_r = size.rows() - 4;
    [
        GridPos::new(3, 3),
        GridPos::new(max_c, max_r),
        GridPos::new(max_c, 3),
        GridPos::new(3, max_r),
    ]
}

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

/// Immutable per-stage spawn and starting-stat rules (4 cohesive private fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StageRules {
    spawns: [GridPos; 4],
    start_bombs: u8,
    start_range: u8,
    start_speed: u8,
}

impl StageRules {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        spawns: [GridPos; 4],
        start_bombs: u8,
        start_range: u8,
        start_speed: u8,
    ) -> Self {
        Self {
            spawns,
            start_bombs,
            start_range,
            start_speed,
        }
    }

    /// All four player spawn tiles for this stage.
    #[must_use]
    pub const fn spawns(self) -> [GridPos; 4] {
        self.spawns
    }

    /// Spawn tile for `player_id` (`0..4`).
    #[must_use]
    pub const fn spawn_for(self, player_id: u8) -> GridPos {
        self.spawns[(player_id as usize) % self.spawns.len()]
    }

    /// Starting simultaneous bomb capacity.
    #[must_use]
    pub const fn start_bombs(self) -> u8 {
        self.start_bombs
    }

    /// Starting explosion blast radius in tiles.
    #[must_use]
    pub const fn start_range(self) -> u8 {
        self.start_range
    }

    /// Starting skate speed tier.
    #[must_use]
    pub const fn start_speed(self) -> u8 {
        self.start_speed
    }
}

/// All 12 selectable Bomber Badger Battle Game stages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ArenaDesign {
    /// Stage 1: Standard grid arena with evenly distributed Soft Blocks and no gimmicks.
    #[default]
    NormalZone,
    /// Stage 2: Spawns all 4 players tightly grouped inside a central boxed corral.
    WesternZone,
    /// Stage 3: Periodically drops live bombs from outside the arena onto random tiles.
    BombZone,
    /// Stage 4: Places spring pads on the floor that launch players to a random landing tile.
    JumpZone,
    /// Stage 5: Square conveyor belt loop in the center that carries players and bombs.
    BeltZone,
    /// Stage 6: Overhead tunnels that hide players and planted bombs from view.
    TunnelZone,
    /// Stage 7: Traps players inside Soft Blocks with exposed power-ups along the perimeter.
    DuelZone,
    /// Stage 8: Regrowing flower Soft Blocks alongside patrolling lawnmowers that push bombs.
    FlowerZone,
    /// Stage 9: Plunges the arena into darkness except for moving spotlights and flame glow.
    LightZone,
    /// Stage 10: No Soft Blocks; every player starts with maximum bomb capacity and firepower.
    PowerZone,
    /// Stage 11: Five teleporters that rotate players and sliding bombs between fixed points.
    WarpZone,
    /// Stage 12: Grants all players maximum movement speed from the start of the match.
    SpeedZone,
}

impl ArenaDesign {
    /// All 12 Battle Game stages in canonical order.
    pub const ALL: [Self; 12] = [
        Self::NormalZone,
        Self::WesternZone,
        Self::BombZone,
        Self::JumpZone,
        Self::BeltZone,
        Self::TunnelZone,
        Self::DuelZone,
        Self::FlowerZone,
        Self::LightZone,
        Self::PowerZone,
        Self::WarpZone,
        Self::SpeedZone,
    ];

    /// Zero-based index into [`Self::ALL`] (`0..12`).
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::NormalZone => 0,
            Self::WesternZone => 1,
            Self::BombZone => 2,
            Self::JumpZone => 3,
            Self::BeltZone => 4,
            Self::TunnelZone => 5,
            Self::DuelZone => 6,
            Self::FlowerZone => 7,
            Self::LightZone => 8,
            Self::PowerZone => 9,
            Self::WarpZone => 10,
            Self::SpeedZone => 11,
        }
    }

    /// Next stage in cyclic order.
    #[must_use]
    pub const fn next(self) -> Self {
        Self::ALL[(self.index() + 1) % Self::ALL.len()]
    }

    /// Previous stage in cyclic order.
    #[must_use]
    pub const fn prev(self) -> Self {
        Self::ALL[(self.index() + Self::ALL.len() - 1) % Self::ALL.len()]
    }

    /// Stage-specific spawns and starting stats for a classic 15×13 arena.
    #[must_use]
    pub const fn rules(self) -> StageRules {
        self.rules_for(ArenaSize::CLASSIC)
    }

    /// Stage-specific spawns and starting stats scaled to `size`.
    #[must_use]
    pub const fn rules_for(self, size: ArenaSize) -> StageRules {
        match self {
            Self::WesternZone => StageRules::new(western_spawns(size), 1, 2, 0),
            Self::DuelZone => StageRules::new(duel_spawns(size), 1, 2, 0),
            Self::PowerZone => StageRules::new(corner_spawns(size), 10, 10, 0),
            Self::SpeedZone => StageRules::new(corner_spawns(size), 1, 2, 5),
            _ => StageRules::new(corner_spawns(size), 1, 2, 0),
        }
    }

    /// Returns `true` when interior tile `(col, row)` is an indestructible hard pillar for `size`.
    const fn is_hard_pillar(self, col: usize, row: usize, size: ArenaSize) -> bool {
        let mid_c = (size.cols() / 2) as usize;
        let mid_r = (size.rows() / 2) as usize;
        let right_belt = (size.cols() - 4) as usize;
        let bot_belt = (size.rows() - 4) as usize;
        match self {
            Self::WesternZone => {
                let in_corral =
                    col >= mid_c - 2 && col <= mid_c + 2 && row >= mid_r - 2 && row <= mid_r + 2;
                if in_corral {
                    false
                } else {
                    col.is_multiple_of(2) && row.is_multiple_of(2)
                }
            }
            Self::BeltZone => {
                let on_belt_horiz = (row == 3 || row == bot_belt) && col >= 3 && col <= right_belt;
                let on_belt_vert = (col == 3 || col == right_belt) && row >= 3 && row <= bot_belt;
                if on_belt_horiz || on_belt_vert {
                    false
                } else {
                    col.is_multiple_of(2) && row.is_multiple_of(2)
                }
            }
            Self::FlowerZone => {
                if row == 5 || row == 7 {
                    false
                } else {
                    col.is_multiple_of(2) && row.is_multiple_of(2)
                }
            }
            Self::WarpZone | Self::JumpZone => {
                // Keep the center tile open on 17×13 / 21×13 arenas where mid_c is even.
                if col == mid_c && row == mid_r {
                    false
                } else {
                    col.is_multiple_of(2) && row.is_multiple_of(2)
                }
            }
            _ => col.is_multiple_of(2) && row.is_multiple_of(2),
        }
    }

    /// Static [`FloorFeature`] at interior `(col, row)` for this stage and `size`.
    const fn floor_feature(self, col: usize, row: usize, size: ArenaSize) -> FloorFeature {
        let mid_c = (size.cols() / 2) as usize;
        let mid_r = (size.rows() / 2) as usize;
        let right_inner = (size.cols() - 4) as usize;
        let bot_inner = (size.rows() - 4) as usize;
        match self {
            Self::JumpZone => {
                let is_spring = (col == 3 && row == 3)
                    || (col == right_inner && row == 3)
                    || (col == mid_c && row == mid_r)
                    || (col == 3 && row == bot_inner)
                    || (col == right_inner && row == bot_inner)
                    || (col == mid_c && row == 1)
                    || (col == mid_c && row == (size.rows() - 2) as usize);
                if is_spring {
                    FloorFeature::SpringPad
                } else {
                    FloorFeature::None
                }
            }
            Self::BeltZone => {
                if row == 3 && col >= 3 && col < right_inner {
                    FloorFeature::Conveyor(Direction::Right)
                } else if col == right_inner && row >= 3 && row < bot_inner {
                    FloorFeature::Conveyor(Direction::Down)
                } else if row == bot_inner && col > 3 && col <= right_inner {
                    FloorFeature::Conveyor(Direction::Left)
                } else if col == 3 && row > 3 && row <= bot_inner {
                    FloorFeature::Conveyor(Direction::Up)
                } else {
                    FloorFeature::None
                }
            }
            Self::TunnelZone => {
                let horiz = (row == 3 || row == bot_inner) && col >= mid_c - 2 && col <= mid_c + 2;
                let vert = (col == 3 || col == right_inner) && row >= 4 && row < bot_inner;
                if horiz || vert {
                    FloorFeature::TunnelArch
                } else {
                    FloorFeature::None
                }
            }
            Self::WarpZone => {
                let pads = warp_pad_positions(size);
                let mut i = 0;
                while i < WARP_PAD_COUNT {
                    if pads[i].col as usize == col && pads[i].row as usize == row {
                        return FloorFeature::WarpPad(i as u8);
                    }
                    i += 1;
                }
                FloorFeature::None
            }
            _ => FloorFeature::None,
        }
    }

    /// Returns `true` when `pos` must remain open floor at round start for player movement safety.
    const fn is_safe_spawn_tile(self, pos: GridPos, size: ArenaSize) -> bool {
        let c = pos.col;
        let r = pos.row;
        match self {
            Self::WesternZone => {
                let mid_c = size.cols() / 2;
                let mid_r = size.rows() / 2;
                let p1 = (c == mid_c - 2 && r == mid_r - 2)
                    || (c == mid_c - 1 && r == mid_r - 2)
                    || (c == mid_c - 2 && r == mid_r - 1);
                let p2 = (c == mid_c + 2 && r == mid_r + 2)
                    || (c == mid_c + 1 && r == mid_r + 2)
                    || (c == mid_c + 2 && r == mid_r + 1);
                let p3 = (c == mid_c + 2 && r == mid_r - 2)
                    || (c == mid_c + 1 && r == mid_r - 2)
                    || (c == mid_c + 2 && r == mid_r - 1);
                let p4 = (c == mid_c - 2 && r == mid_r + 2)
                    || (c == mid_c - 1 && r == mid_r + 2)
                    || (c == mid_c - 2 && r == mid_r + 1);
                p1 || p2 || p3 || p4
            }
            Self::DuelZone => {
                let max_c = size.cols() - 4;
                let max_r = size.rows() - 4;
                let p1 = (c == 3 && r == 3) || (c == 4 && r == 3) || (c == 3 && r == 4);
                let p2 = (c == max_c && r == max_r)
                    || (c == max_c - 1 && r == max_r)
                    || (c == max_c && r == max_r - 1);
                let p3 =
                    (c == max_c && r == 3) || (c == max_c - 1 && r == 3) || (c == max_c && r == 4);
                let p4 =
                    (c == 3 && r == max_r) || (c == 4 && r == max_r) || (c == 3 && r == max_r - 1);
                p1 || p2 || p3 || p4
            }
            _ => pos.is_corner_safe_zone(size),
        }
    }

    /// Soft-block fill probability (`0..=100`) for open interior tiles in this stage.
    const fn soft_block_pct(self, col: usize, row: usize, size: ArenaSize) -> u32 {
        let mid_c = (size.cols() / 2) as usize;
        let mid_r = (size.rows() / 2) as usize;
        let max_c = (size.cols() - 2) as usize;
        let max_r = (size.rows() - 2) as usize;
        match self {
            Self::PowerZone => 0,
            Self::WesternZone => {
                let on_corral_wall = ((col == mid_c - 3 || col == mid_c + 3)
                    && row >= mid_r - 3
                    && row <= mid_r + 3)
                    || ((row == mid_r - 3 || row == mid_r + 3)
                        && col >= mid_c - 3
                        && col <= mid_c + 3);
                if on_corral_wall {
                    100
                } else {
                    58
                }
            }
            Self::DuelZone => {
                let on_perimeter = col == 1 || col == max_c || row == 1 || row == max_r;
                if on_perimeter {
                    0
                } else {
                    88
                }
            }
            Self::FlowerZone => {
                if row == 5 || row == 7 {
                    25
                } else {
                    70
                }
            }
            Self::BeltZone | Self::JumpZone | Self::WarpZone => 66,
            _ => 72,
        }
    }

    /// Rolls a stage-appropriate hidden power-up from `roll` (`0..100`).
    const fn roll_hidden_item(self, roll: u32) -> Option<PowerUpKind> {
        let base = match roll {
            0..=10 => Some(PowerUpKind::BombUp),
            11..=21 => Some(PowerUpKind::FireUp),
            22..=23 => Some(PowerUpKind::FullFire),
            24..=30 => Some(PowerUpKind::SpeedUp),
            31..=35 => Some(PowerUpKind::BombKick),
            36..=39 => Some(PowerUpKind::PowerGlove),
            40..=43 => Some(PowerUpKind::Skull),
            _ => None,
        };
        if matches!(self, Self::SpeedZone) && matches!(base, Some(PowerUpKind::SpeedUp)) {
            Some(if roll % 2 == 0 {
                PowerUpKind::BombKick
            } else {
                PowerUpKind::PowerGlove
            })
        } else {
            base
        }
    }
}

/// Immutable stage identity + locked dimensions (2 cohesive fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MapSpec {
    design: ArenaDesign,
    size: ArenaSize,
}

/// Complete battle arena terrain, floor features, and hidden/revealed power-up layers (5 fields).
#[derive(Clone, Copy, Debug)]
pub struct ArenaMap {
    spec: MapSpec,
    tiles: [Tile; ARENA_CELLS],
    features: [FloorFeature; ARENA_CELLS],
    hidden_items: [Option<PowerUpKind>; ARENA_CELLS],
    visible_items: [Option<PowerUpKind>; ARENA_CELLS],
}

impl ArenaMap {
    /// Generates the classic 15×13 Stage 1 (`NormalZone`) arena deterministically from `seed`.
    #[must_use]
    pub fn generate(seed: u32) -> Self {
        Self::generate_with_size(ArenaDesign::NormalZone, ArenaSize::CLASSIC, seed)
    }

    /// Generates a classic 15×13 arena for `design` deterministically from `seed`.
    #[must_use]
    pub fn generate_with_design(design: ArenaDesign, seed: u32) -> Self {
        Self::generate_with_size(design, ArenaSize::CLASSIC, seed)
    }

    /// Generates a `size.cols() × size.rows()` battle arena for `design` deterministically from `seed`.
    #[must_use]
    pub fn generate_with_size(design: ArenaDesign, size: ArenaSize, seed: u32) -> Self {
        let mut tiles = [Tile::BorderWall; ARENA_CELLS];
        let mut features = [FloorFeature::None; ARENA_CELLS];
        let mut hidden_items = [None; ARENA_CELLS];
        let mut visible_items = [None; ARENA_CELLS];
        let mut rng = SeedRng::new(
            seed ^ ((design.index() as u32).wrapping_mul(0x517C_C1B7))
                ^ ((size.cols() as u32).wrapping_mul(0x27D4_EB2D)),
        );

        let cols = size.cols() as usize;
        let rows = size.rows() as usize;

        for row in 0..rows {
            for col in 0..cols {
                let pos = GridPos::new(col as u8, row as u8);
                let idx = pos.index();
                if row == 0 || row == rows - 1 || col == 0 || col == cols - 1 {
                    tiles[idx] = Tile::BorderWall;
                    continue;
                }
                if design.is_hard_pillar(col, row, size) {
                    tiles[idx] = Tile::HardPillar;
                    continue;
                }

                tiles[idx] = Tile::Floor;
                let feat = design.floor_feature(col, row, size);
                features[idx] = feat;

                let keep_open = design.is_safe_spawn_tile(pos, size)
                    || matches!(
                        feat,
                        FloorFeature::SpringPad
                            | FloorFeature::WarpPad(_)
                            | FloorFeature::Conveyor(_)
                    );

                if !keep_open && (rng.next() % 100) < design.soft_block_pct(col, row, size) {
                    tiles[idx] = Tile::SoftBlock;
                    hidden_items[idx] = design.roll_hidden_item(rng.next() % 100);
                }

                // Stage 7 (Duel Zone): seed exposed power-ups around the outer perimeter ring.
                if design == ArenaDesign::DuelZone
                    && (col == 1 || col == cols - 2 || row == 1 || row == rows - 2)
                    && ((col + row) % 2 == 1)
                {
                    let pick = match rng.next() % 7 {
                        0 | 1 => PowerUpKind::BombUp,
                        2 | 3 => PowerUpKind::FireUp,
                        4 => PowerUpKind::SpeedUp,
                        5 => PowerUpKind::BombKick,
                        _ => PowerUpKind::PowerGlove,
                    };
                    visible_items[idx] = Some(pick);
                }
            }
        }

        Self {
            spec: MapSpec { design, size },
            tiles,
            features,
            hidden_items,
            visible_items,
        }
    }

    /// Active [`ArenaDesign`] for this map.
    #[must_use]
    pub const fn design(&self) -> ArenaDesign {
        self.spec.design
    }

    /// Locked [`ArenaSize`] for this map.
    #[must_use]
    pub const fn size(&self) -> ArenaSize {
        self.spec.size
    }

    /// Active column count (`15..=23`).
    #[must_use]
    pub const fn cols(&self) -> u8 {
        self.spec.size.cols()
    }

    /// Active row count (`13`).
    #[must_use]
    pub const fn rows(&self) -> u8 {
        self.spec.size.rows()
    }

    /// Reads the terrain tile at `pos` (out-of-bounds reads safely as [`Tile::BorderWall`]).
    #[must_use]
    pub const fn tile(&self, pos: GridPos) -> Tile {
        if self.spec.size.contains(pos) {
            self.tiles[pos.index()]
        } else {
            Tile::BorderWall
        }
    }

    /// Reads the static [`FloorFeature`] at `pos`.
    #[must_use]
    pub const fn feature(&self, pos: GridPos) -> FloorFeature {
        if self.spec.size.contains(pos) {
            self.features[pos.index()]
        } else {
            FloorFeature::None
        }
    }

    /// Reads the visible power-up on the floor at `pos`, if any.
    #[must_use]
    pub const fn item(&self, pos: GridPos) -> Option<PowerUpKind> {
        if self.spec.size.contains(pos) {
            self.visible_items[pos.index()]
        } else {
            None
        }
    }

    /// Destroys a soft block at `pos`, revealing any concealed power-up onto the floor.
    pub fn destroy_soft_block(&mut self, pos: GridPos) -> bool {
        if !self.spec.size.contains(pos) {
            return false;
        }
        let idx = pos.index();
        if self.tiles[idx] != Tile::SoftBlock {
            return false;
        }
        self.tiles[idx] = Tile::Floor;
        self.visible_items[idx] = self.hidden_items[idx].take();
        true
    }

    /// Restores a regrown flower soft block at `pos` (used by [`ArenaDesign::FlowerZone`]).
    pub fn restore_soft_block(&mut self, pos: GridPos) {
        if !self.spec.size.contains(pos) {
            return;
        }
        let idx = pos.index();
        if self.tiles[idx] == Tile::Floor {
            self.tiles[idx] = Tile::SoftBlock;
        }
    }

    /// Permanently seals `pos` into an indestructible [`Tile::BorderWall`] during sudden-death
    /// spiral closing, clearing any floor feature and hidden or exposed power-up.
    pub fn seal_border_wall(&mut self, pos: GridPos) {
        if !self.spec.size.contains(pos) {
            return;
        }
        let idx = pos.index();
        self.tiles[idx] = Tile::BorderWall;
        self.features[idx] = FloorFeature::None;
        self.hidden_items[idx] = None;
        self.visible_items[idx] = None;
    }

    /// Destroys any exposed power-up at `pos` when hit by a subsequent explosion.
    pub fn burn_item(&mut self, pos: GridPos) -> bool {
        if !self.spec.size.contains(pos) {
            return false;
        }
        self.visible_items[pos.index()].take().is_some()
    }

    /// Picks up and removes the visible power-up at `pos`, if present.
    pub fn take_item(&mut self, pos: GridPos) -> Option<PowerUpKind> {
        if !self.spec.size.contains(pos) {
            return None;
        }
        self.visible_items[pos.index()].take()
    }

    /// Counts remaining destructible soft blocks on the map.
    #[must_use]
    pub fn soft_block_count(&self) -> u16 {
        let mut n = 0u16;
        for row in 1..(self.spec.size.rows() - 1) {
            for col in 1..(self.spec.size.cols() - 1) {
                if self.tiles[GridPos::new(col, row).index()] == Tile::SoftBlock {
                    n += 1;
                }
            }
        }
        n
    }
}

/// Inclusive interior rectangle `(min_c..=max_c, min_r..=max_r)` remaining for [`SpiralCloser`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SpiralBounds {
    min_c: u8,
    max_c: u8,
    min_r: u8,
    max_r: u8,
}

impl SpiralBounds {
    const fn step(&mut self, mut pos: GridPos, dir: Direction) -> (GridPos, Direction) {
        match dir {
            Direction::Up if pos.row > self.min_r => {
                pos.row -= 1;
                (pos, dir)
            }
            Direction::Up => {
                self.min_c += 1;
                pos.col = self.min_c;
                (pos, Direction::Right)
            }
            Direction::Right if pos.col < self.max_c => {
                pos.col += 1;
                (pos, dir)
            }
            Direction::Right => {
                self.min_r += 1;
                pos.row = self.min_r;
                (pos, Direction::Down)
            }
            Direction::Down if pos.row < self.max_r => {
                pos.row += 1;
                (pos, dir)
            }
            Direction::Down => {
                self.max_c -= 1;
                pos.col = self.max_c;
                (pos, Direction::Left)
            }
            Direction::Left if pos.col > self.min_c => {
                pos.col -= 1;
                (pos, dir)
            }
            Direction::Left => {
                self.max_r -= 1;
                pos.row = self.max_r;
                (pos, Direction::Up)
            }
        }
    }
}

/// Deterministic clockwise inward spiral cursor starting at bottom-left `(1, rows - 2)` inside
/// the arena border and covering every interior tile exactly once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SpiralCloser {
    bounds: SpiralBounds,
    cursor: GridPos,
    dir: Direction,
    placed: u16,
    total: u16,
}

impl SpiralCloser {
    /// Constructs a fresh [`SpiralCloser`] for `size` starting at bottom-left `(1, rows - 2)`.
    #[must_use]
    pub(crate) const fn for_size(size: ArenaSize) -> Self {
        let min_c = 1u8;
        let max_c = size.cols() - 2;
        let min_r = 1u8;
        let max_r = size.rows() - 2;
        let inner_w = (max_c - min_c + 1) as u16;
        let inner_h = (max_r - min_r + 1) as u16;
        Self {
            bounds: SpiralBounds {
                min_c,
                max_c,
                min_r,
                max_r,
            },
            cursor: GridPos::new(min_c, max_r),
            dir: Direction::Up,
            placed: 0,
            total: inner_w * inner_h,
        }
    }

    /// Returns `true` once every interior tile inside the border has been sealed.
    #[must_use]
    pub(crate) const fn is_complete(&self) -> bool {
        self.placed >= self.total
    }

    /// Yields the next due tile for `elapsed_ms` out of `duration_ms`, pacing evenly from the
    /// first tile at `elapsed_ms == 0` to completion at `elapsed_ms >= duration_ms`.
    pub(crate) fn next_due(&mut self, elapsed_ms: u32, duration_ms: u32) -> Option<GridPos> {
        if self.is_complete() {
            return None;
        }
        let total = u32::from(self.total);
        let target = if elapsed_ms >= duration_ms {
            total
        } else {
            let span = total.saturating_sub(1);
            1 + ((u64::from(elapsed_ms) * u64::from(span)) / u64::from(duration_ms.max(1))) as u32
        }
        .min(total) as u16;

        if self.placed < target {
            self.next_tile()
        } else {
            None
        }
    }

    /// Yields the next interior tile in clockwise spiral order, advancing the cursor inward.
    fn next_tile(&mut self) -> Option<GridPos> {
        if self.is_complete() {
            return None;
        }
        let pos = self.cursor;
        self.placed += 1;
        if !self.is_complete() {
            let (next_pos, next_dir) = self.bounds.step(self.cursor, self.dir);
            self.cursor = next_pos;
            self.dir = next_dir;
        }
        Some(pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spiral_closer_starts_bottom_left_and_covers_every_interior_tile_once() {
        for cols in [15u8, 17, 19, 21, 23] {
            let size = ArenaSize::new(cols);
            let mut closer = SpiralCloser::for_size(size);
            let expected_total = u16::from(size.cols() - 2) * u16::from(size.rows() - 2);

            let mut visited = [false; ARENA_CELLS];
            let first = closer.next_tile().expect("first tile");
            assert_eq!(
                first,
                GridPos::new(1, size.rows() - 2),
                "spiral must start at bottom-left inside the border"
            );
            visited[first.index()] = true;

            let second = closer.next_tile().expect("second tile");
            assert_eq!(
                second,
                GridPos::new(1, size.rows() - 3),
                "spiral must proceed clockwise upward from bottom-left"
            );
            visited[second.index()] = true;

            let mut count = 2u16;
            while let Some(pos) = closer.next_tile() {
                assert!(pos.col >= 1 && pos.col <= size.cols() - 2);
                assert!(pos.row >= 1 && pos.row <= size.rows() - 2);
                assert!(
                    !visited[pos.index()],
                    "duplicate spiral tile {:?} for width {}",
                    pos,
                    cols
                );
                visited[pos.index()] = true;
                count += 1;
            }
            assert_eq!(count, expected_total);
            assert!(closer.is_complete());

            for row in 1..(size.rows() - 1) {
                for col in 1..(size.cols() - 1) {
                    assert!(
                        visited[GridPos::new(col, row).index()],
                        "missed interior tile ({col}, {row}) for width {cols}"
                    );
                }
            }
        }
    }
}
