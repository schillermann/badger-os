//! Classic 15×13 SNES Battle Arena map, 12 themed Battle Zones, floor features, sub-tile
//! coordinates, and hidden/exposed power-ups.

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

/// Number of teleporters in [`ArenaDesign::WarpZone`].
pub const WARP_PAD_COUNT: usize = 5;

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

    /// Returns `true` when `self` lies inside one of the four classic 3-tile L-shaped corner zones.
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

    /// Steps one tile inside the playable interior (`col 1..=13`, `row 1..=11`), wrapping around
    /// the opposite arena edge (used by [`PowerUpKind::PowerGlove`] punched bombs).
    #[must_use]
    pub const fn step_wrapped_interior(self, dir: Direction) -> Self {
        let min_c = 1i16;
        let max_c = (ARENA_COLS - 2) as i16;
        let min_r = 1i16;
        let max_r = (ARENA_ROWS - 2) as i16;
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

/// Static & destructible terrain tile in the 15×13 battle arena.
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

/// Classic 4-corner spawn positions (SNES Battle Mode standard).
pub const SPAWN_POSITIONS: [GridPos; 4] = [
    GridPos::new(1, 1),   // Player 1: Top-Left (White)
    GridPos::new(13, 11), // Player 2: Bottom-Right (Black)
    GridPos::new(13, 1),  // Player 3: Top-Right (Red)
    GridPos::new(1, 11),  // Player 4: Bottom-Left (Blue)
];

/// Tight central corral spawns for [`ArenaDesign::WesternZone`].
const WESTERN_SPAWNS: [GridPos; 4] = [
    GridPos::new(5, 4),
    GridPos::new(9, 8),
    GridPos::new(9, 4),
    GridPos::new(5, 8),
];

/// Interior soft-block cage spawns for [`ArenaDesign::DuelZone`].
const DUEL_SPAWNS: [GridPos; 4] = [
    GridPos::new(3, 3),
    GridPos::new(11, 9),
    GridPos::new(11, 3),
    GridPos::new(3, 9),
];

/// Five fixed warp pad coordinates for [`ArenaDesign::WarpZone`] in cyclic rotation order.
pub const WARP_PAD_POSITIONS: [GridPos; WARP_PAD_COUNT] = [
    GridPos::new(3, 3),
    GridPos::new(11, 3),
    GridPos::new(11, 9),
    GridPos::new(3, 9),
    GridPos::new(7, 6),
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

    /// Stage-specific spawns and starting stats.
    #[must_use]
    pub const fn rules(self) -> StageRules {
        match self {
            Self::WesternZone => StageRules::new(WESTERN_SPAWNS, 1, 2, 0),
            Self::DuelZone => StageRules::new(DUEL_SPAWNS, 1, 2, 0),
            Self::PowerZone => StageRules::new(SPAWN_POSITIONS, 10, 10, 0),
            Self::SpeedZone => StageRules::new(SPAWN_POSITIONS, 1, 2, 5),
            _ => StageRules::new(SPAWN_POSITIONS, 1, 2, 0),
        }
    }

    /// Returns `true` when interior tile `(col, row)` is an indestructible hard pillar.
    const fn is_hard_pillar(self, col: usize, row: usize) -> bool {
        match self {
            Self::WesternZone => {
                // Standard outer pillars, plus a clear central corral (cols 5..=9, rows 4..=8)
                // framed by corner posts at (4,3), (10,3), (4,9), (10,9).
                let in_corral = col >= 5 && col <= 9 && row >= 4 && row <= 8;
                if in_corral {
                    false
                } else {
                    col.is_multiple_of(2) && row.is_multiple_of(2)
                }
            }
            Self::BeltZone => {
                // Keep the conveyor loop track (cols 3..=11, rows 3..=9 border) clear of pillars.
                let on_belt_horiz = (row == 3 || row == 9) && col >= 3 && col <= 11;
                let on_belt_vert = (col == 3 || col == 11) && row >= 3 && row <= 9;
                if on_belt_horiz || on_belt_vert {
                    false
                } else {
                    col.is_multiple_of(2) && row.is_multiple_of(2)
                }
            }
            Self::FlowerZone => {
                // Keep mower patrol lanes (row 5 and row 7) clear of pillars.
                if row == 5 || row == 7 {
                    false
                } else {
                    col.is_multiple_of(2) && row.is_multiple_of(2)
                }
            }
            _ => col.is_multiple_of(2) && row.is_multiple_of(2),
        }
    }

    /// Static [`FloorFeature`] at interior `(col, row)` for this stage.
    const fn floor_feature(self, col: usize, row: usize) -> FloorFeature {
        match self {
            Self::JumpZone => {
                let is_spring = (col == 3 && row == 3)
                    || (col == 11 && row == 3)
                    || (col == 7 && row == 6)
                    || (col == 3 && row == 9)
                    || (col == 11 && row == 9)
                    || (col == 7 && row == 1)
                    || (col == 7 && row == 11);
                if is_spring {
                    FloorFeature::SpringPad
                } else {
                    FloorFeature::None
                }
            }
            Self::BeltZone => {
                if row == 3 && col >= 3 && col < 11 {
                    FloorFeature::Conveyor(Direction::Right)
                } else if col == 11 && row >= 3 && row < 9 {
                    FloorFeature::Conveyor(Direction::Down)
                } else if row == 9 && col > 3 && col <= 11 {
                    FloorFeature::Conveyor(Direction::Left)
                } else if col == 3 && row > 3 && row <= 9 {
                    FloorFeature::Conveyor(Direction::Up)
                } else {
                    FloorFeature::None
                }
            }
            Self::TunnelZone => {
                let horiz = (row == 3 || row == 9) && col >= 5 && col <= 9;
                let vert = (col == 3 || col == 11) && row >= 4 && row <= 8;
                if horiz || vert {
                    FloorFeature::TunnelArch
                } else {
                    FloorFeature::None
                }
            }
            Self::WarpZone => {
                let mut i = 0;
                while i < WARP_PAD_COUNT {
                    if WARP_PAD_POSITIONS[i].col as usize == col
                        && WARP_PAD_POSITIONS[i].row as usize == row
                    {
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
    const fn is_safe_spawn_tile(self, pos: GridPos) -> bool {
        let c = pos.col;
        let r = pos.row;
        match self {
            Self::WesternZone => {
                // Tight 2-tile alcoves inside the central 5×5 corral; center cross is open.
                let p1 = (c == 5 && r == 4) || (c == 6 && r == 4) || (c == 5 && r == 5);
                let p2 = (c == 9 && r == 8) || (c == 8 && r == 8) || (c == 9 && r == 7);
                let p3 = (c == 9 && r == 4) || (c == 8 && r == 4) || (c == 9 && r == 5);
                let p4 = (c == 5 && r == 8) || (c == 6 && r == 8) || (c == 5 && r == 7);
                p1 || p2 || p3 || p4
            }
            Self::DuelZone => {
                // Each player starts inside a 3-tile L-pocket walled off by soft blocks so
                // both humans and non-suicidal CPUs can blast out safely.
                let p1 = (c == 3 && r == 3) || (c == 4 && r == 3) || (c == 3 && r == 4);
                let p2 = (c == 11 && r == 9) || (c == 10 && r == 9) || (c == 11 && r == 8);
                let p3 = (c == 11 && r == 3) || (c == 10 && r == 3) || (c == 11 && r == 4);
                let p4 = (c == 3 && r == 9) || (c == 4 && r == 9) || (c == 3 && r == 8);
                p1 || p2 || p3 || p4
            }
            _ => pos.is_spawn_safe_zone(),
        }
    }

    /// Soft-block fill probability (`0..=100`) for open interior tiles in this stage.
    const fn soft_block_pct(self, col: usize, row: usize) -> u32 {
        match self {
            Self::PowerZone => 0,
            Self::WesternZone => {
                // Dense corral border around cols 4..=10, rows 3..=9, sparser outside.
                let on_corral_wall = ((col == 4 || col == 10) && row >= 3 && row <= 9)
                    || ((row == 3 || row == 9) && col >= 4 && col <= 10);
                if on_corral_wall {
                    100
                } else {
                    58
                }
            }
            Self::DuelZone => {
                // Perimeter ring is exposed loot (0% soft blocks); interior is packed soft blocks!
                let on_perimeter =
                    col == 1 || col == ARENA_COLS - 2 || row == 1 || row == ARENA_ROWS - 2;
                if on_perimeter {
                    0
                } else {
                    88
                }
            }
            Self::FlowerZone => {
                // Keep mower patrol lanes open at start.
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

/// Complete 15×13 arena terrain, floor features, and hidden/revealed power-up layers (5 cohesive fields).
#[derive(Clone, Copy, Debug)]
pub struct ArenaMap {
    design: ArenaDesign,
    tiles: [Tile; ARENA_CELLS],
    features: [FloorFeature; ARENA_CELLS],
    hidden_items: [Option<PowerUpKind>; ARENA_CELLS],
    visible_items: [Option<PowerUpKind>; ARENA_CELLS],
}

impl ArenaMap {
    /// Generates the classic Stage 1 (`NormalZone`) arena deterministically from `seed`.
    #[must_use]
    pub fn generate(seed: u32) -> Self {
        Self::generate_with_design(ArenaDesign::NormalZone, seed)
    }

    /// Generates a 15×13 battle arena for the chosen [`ArenaDesign`] deterministically from `seed`.
    #[must_use]
    pub fn generate_with_design(design: ArenaDesign, seed: u32) -> Self {
        let mut tiles = [Tile::Floor; ARENA_CELLS];
        let mut features = [FloorFeature::None; ARENA_CELLS];
        let mut hidden_items = [None; ARENA_CELLS];
        let mut visible_items = [None; ARENA_CELLS];
        let mut rng = SeedRng::new(seed ^ ((design.index() as u32).wrapping_mul(0x517C_C1B7)));

        for row in 0..ARENA_ROWS {
            for col in 0..ARENA_COLS {
                let pos = GridPos::new(col as u8, row as u8);
                let idx = pos.index();
                if row == 0 || row == ARENA_ROWS - 1 || col == 0 || col == ARENA_COLS - 1 {
                    tiles[idx] = Tile::BorderWall;
                    continue;
                }
                if design.is_hard_pillar(col, row) {
                    tiles[idx] = Tile::HardPillar;
                    continue;
                }

                let feat = design.floor_feature(col, row);
                features[idx] = feat;

                // Never bury spring pads, warp pads, or conveyor tracks under soft blocks.
                let keep_open = design.is_safe_spawn_tile(pos)
                    || matches!(
                        feat,
                        FloorFeature::SpringPad
                            | FloorFeature::WarpPad(_)
                            | FloorFeature::Conveyor(_)
                    );

                if keep_open {
                    tiles[idx] = Tile::Floor;
                } else if (rng.next() % 100) < design.soft_block_pct(col, row) {
                    tiles[idx] = Tile::SoftBlock;
                    hidden_items[idx] = design.roll_hidden_item(rng.next() % 100);
                }

                // Stage 7 (Duel Zone): seed exposed power-ups around the outer perimeter ring!
                if design == ArenaDesign::DuelZone
                    && (col == 1 || col == ARENA_COLS - 2 || row == 1 || row == ARENA_ROWS - 2)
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
            design,
            tiles,
            features,
            hidden_items,
            visible_items,
        }
    }

    /// Active [`ArenaDesign`] for this map.
    #[must_use]
    pub const fn design(&self) -> ArenaDesign {
        self.design
    }

    /// Reads the terrain tile at `pos`.
    #[must_use]
    pub const fn tile(&self, pos: GridPos) -> Tile {
        self.tiles[pos.index()]
    }

    /// Reads the static [`FloorFeature`] at `pos`.
    #[must_use]
    pub const fn feature(&self, pos: GridPos) -> FloorFeature {
        self.features[pos.index()]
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

    /// Restores a regrown flower soft block at `pos` (used by [`ArenaDesign::FlowerZone`]).
    pub fn restore_soft_block(&mut self, pos: GridPos) {
        let idx = pos.index();
        if self.tiles[idx] == Tile::Floor {
            self.tiles[idx] = Tile::SoftBlock;
        }
    }

    /// Destroys any exposed power-up at `pos` when hit by a subsequent explosion.
    /// Returns `true` if an exposed item was destroyed.
    pub fn burn_item(&mut self, pos: GridPos) -> bool {
        self.visible_items[pos.index()].take().is_some()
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
