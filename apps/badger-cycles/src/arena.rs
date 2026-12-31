//! Compact nibble-packed 64×48 neon arena grid, cardinal directions, player palettes, and
//! light-cycle entities (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

use badger_compositor::Color;

/// Arena width in grid cells.
pub const ARENA_COLS: usize = 64;
/// Arena height in grid cells.
pub const ARENA_ROWS: usize = 48;
/// Pixel size of each arena cell (`5×5` px).
pub const CELL_SIZE: u32 = 5;
/// Procedural surface width in pixels (`64 * 5 = 320`).
pub const SURFACE_WIDTH: u32 = (ARENA_COLS as u32) * CELL_SIZE;
/// Procedural surface height in pixels (`48 * 5 = 240`).
pub const SURFACE_HEIGHT: u32 = (ARENA_ROWS as u32) * CELL_SIZE;
/// Maximum simultaneous light-cycle players in the arena.
pub const MAX_PLAYERS: usize = 4;
/// Maximum turbo boost gauge units per cycle.
pub const MAX_BOOST: u8 = 24;
/// Number of simulation ticks a crash spark burst animates.
pub const CRASH_ANIM_TICKS: u8 = 16;

const PACKED_BYTES: usize = (ARENA_COLS * ARENA_ROWS) / 2;

/// Cardinal heading of a light cycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// Moving toward decreasing row (`dy = -1`).
    Up,
    /// Moving toward increasing row (`dy = +1`).
    Down,
    /// Moving toward decreasing column (`dx = -1`).
    Left,
    /// Moving toward increasing column (`dx = +1`).
    Right,
}

impl Direction {
    /// Returns the `(dcol, drow)` step vector for this direction.
    #[must_use]
    pub const fn delta(self) -> (i16, i16) {
        match self {
            Self::Up => (0, -1),
            Self::Down => (0, 1),
            Self::Left => (-1, 0),
            Self::Right => (1, 0),
        }
    }

    /// Returns the 180° opposite direction.
    #[must_use]
    pub const fn opposite(self) -> Self {
        match self {
            Self::Up => Self::Down,
            Self::Down => Self::Up,
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }

    /// Returns `true` when `other` is the exact 180° opposite of `self`.
    #[must_use]
    pub const fn is_opposite(self, other: Self) -> bool {
        matches!(
            (self, other),
            (Self::Up, Self::Down)
                | (Self::Down, Self::Up)
                | (Self::Left, Self::Right)
                | (Self::Right, Self::Left)
        )
    }

    /// Returns the 90° counter-clockwise direction.
    #[must_use]
    pub const fn turn_left(self) -> Self {
        match self {
            Self::Up => Self::Left,
            Self::Left => Self::Down,
            Self::Down => Self::Right,
            Self::Right => Self::Up,
        }
    }

    /// Returns the 90° clockwise direction.
    #[must_use]
    pub const fn turn_right(self) -> Self {
        match self {
            Self::Up => Self::Right,
            Self::Right => Self::Down,
            Self::Down => Self::Left,
            Self::Left => Self::Up,
        }
    }
}

/// Neon color triad for one player's light cycle and trail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerPalette {
    /// Primary saturated neon color.
    pub neon: Color,
    /// Bright white-tinted centerline core.
    pub core: Color,
    /// Deep outer bloom glow.
    pub glow: Color,
}

/// Canonical 4-player neon palettes: P1 Cyan, P2 Magenta, P3 Gold, P4 Lime.
pub const PLAYER_PALETTES: [PlayerPalette; MAX_PLAYERS] = [
    PlayerPalette {
        neon: Color::rgb(0x28, 0xE6, 0xFF),
        core: Color::rgb(0xDC, 0xFC, 0xFF),
        glow: Color::rgb(0x0E, 0x5E, 0x72),
    },
    PlayerPalette {
        neon: Color::rgb(0xFF, 0x3C, 0x9E),
        core: Color::rgb(0xFF, 0xD8, 0xEE),
        glow: Color::rgb(0x6E, 0x16, 0x44),
    },
    PlayerPalette {
        neon: Color::rgb(0xFF, 0xD2, 0x1E),
        core: Color::rgb(0xFF, 0xF6, 0xCC),
        glow: Color::rgb(0x6E, 0x58, 0x0C),
    },
    PlayerPalette {
        neon: Color::rgb(0x4C, 0xFF, 0x5C),
        core: Color::rgb(0xD8, 0xFF, 0xDE),
        glow: Color::rgb(0x18, 0x6B, 0x22),
    },
];

/// Returns the [`PlayerPalette`] for player index `id` (`0..4`, clamped safely).
#[must_use]
pub const fn player_palette(id: u8) -> PlayerPalette {
    PLAYER_PALETTES[(id as usize) % MAX_PLAYERS]
}

/// Occupancy state of a single cell in [`Arena`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellState {
    /// Unoccupied floor cell.
    Empty,
    /// Light trail owned by player `0..4`.
    Trail(u8),
}

impl CellState {
    const fn to_nibble(self) -> u8 {
        match self {
            Self::Empty => 0,
            Self::Trail(id) => (id & 0x03) + 1,
        }
    }

    const fn from_nibble(nibble: u8) -> Self {
        match nibble & 0x0F {
            1..=4 => Self::Trail((nibble & 0x0F) - 1),
            _ => Self::Empty,
        }
    }

    /// Returns `true` when the cell is unoccupied.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        matches!(self, Self::Empty)
    }
}

/// Compact nibble-packed 64×48 neon arena (`1,536` bytes on the stack).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arena {
    cells: [u8; PACKED_BYTES],
}

impl Arena {
    /// Creates an empty 64×48 arena.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            cells: [0; PACKED_BYTES],
        }
    }

    /// Clears all trails back to [`CellState::Empty`].
    pub fn clear(&mut self) {
        self.cells.fill(0);
    }

    /// Returns `true` when `(col, row)` lies inside the `64×48` arena bounds.
    #[must_use]
    pub const fn in_bounds(col: i16, row: i16) -> bool {
        col >= 0 && col < ARENA_COLS as i16 && row >= 0 && row < ARENA_ROWS as i16
    }

    /// Reads the cell at `(col, row)`; out-of-bounds coordinates return [`CellState::Empty`].
    #[must_use]
    pub const fn cell(&self, col: usize, row: usize) -> CellState {
        if col >= ARENA_COLS || row >= ARENA_ROWS {
            return CellState::Empty;
        }
        let idx = row * ARENA_COLS + col;
        let byte = self.cells[idx >> 1];
        let nibble = if (idx & 1) == 0 {
            byte & 0x0F
        } else {
            byte >> 4
        };
        CellState::from_nibble(nibble)
    }

    /// Returns `true` when `(col, row)` is inside bounds and unoccupied.
    #[must_use]
    pub const fn is_free(&self, col: i16, row: i16) -> bool {
        if !Self::in_bounds(col, row) {
            return false;
        }
        self.cell(col as usize, row as usize).is_empty()
    }

    /// Writes `state` to `(col, row)` if inside bounds.
    pub fn set_cell(&mut self, col: usize, row: usize, state: CellState) {
        if col >= ARENA_COLS || row >= ARENA_ROWS {
            return;
        }
        let idx = row * ARENA_COLS + col;
        let nibble = state.to_nibble();
        let byte = &mut self.cells[idx >> 1];
        if (idx & 1) == 0 {
            *byte = (*byte & 0xF0) | nibble;
        } else {
            *byte = (*byte & 0x0F) | (nibble << 4);
        }
    }
}

impl Default for Arena {
    fn default() -> Self {
        Self::empty()
    }
}

/// Symmetric starting `(col, row, Direction)` for players `0..4`.
const SPAWN_CONFIGS: [(u8, u8, Direction); MAX_PLAYERS] = [
    (10, 10, Direction::Right),
    (53, 37, Direction::Left),
    (53, 10, Direction::Down),
    (10, 37, Direction::Up),
];

/// State of one light cycle in the arena.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cycle {
    id: u8,
    col: u8,
    row: u8,
    dir: Direction,
    queued_dir: Direction,
    alive: bool,
    boost: u8,
    turbo_held: bool,
    crash_ticks: u8,
}

impl Cycle {
    /// Spawns player `id` (`0..4`) at its symmetric arena corner facing inward.
    #[must_use]
    pub const fn spawn(id: u8) -> Self {
        let idx = (id as usize) % MAX_PLAYERS;
        let (col, row, dir) = SPAWN_CONFIGS[idx];
        Self {
            id: idx as u8,
            col,
            row,
            dir,
            queued_dir: dir,
            alive: true,
            boost: MAX_BOOST,
            turbo_held: false,
            crash_ticks: 0,
        }
    }

    /// Player index (`0..4`).
    #[must_use]
    pub const fn id(&self) -> u8 {
        self.id
    }

    /// Current arena column (`0..64`).
    #[must_use]
    pub const fn col(&self) -> u8 {
        self.col
    }

    /// Current arena row (`0..48`).
    #[must_use]
    pub const fn row(&self) -> u8 {
        self.row
    }

    /// Last-committed movement direction.
    #[must_use]
    pub const fn dir(&self) -> Direction {
        self.dir
    }

    /// Next queued movement direction (guaranteed non-opposite to [`Self::dir`]).
    #[must_use]
    pub const fn queued_dir(&self) -> Direction {
        self.queued_dir
    }

    /// Returns `true` while the cycle is still riding.
    #[must_use]
    pub const fn is_alive(&self) -> bool {
        self.alive
    }

    /// Current turbo boost gauge (`0..=MAX_BOOST`).
    #[must_use]
    pub const fn boost(&self) -> u8 {
        self.boost
    }

    /// Returns `true` when turbo is held and boost gauge is non-empty.
    #[must_use]
    pub const fn is_turbo_active(&self) -> bool {
        self.alive && self.turbo_held && self.boost > 0
    }

    /// Remaining crash spark animation ticks (`0` when idle).
    #[must_use]
    pub const fn crash_ticks(&self) -> u8 {
        self.crash_ticks
    }

    /// Requests steering to `new_dir`, ignoring exact 180° reversals relative to [`Self::dir`].
    /// Returns `true` when `queued_dir` changed.
    pub fn steer(&mut self, new_dir: Direction) -> bool {
        if !self.alive || self.dir.is_opposite(new_dir) || self.queued_dir == new_dir {
            return false;
        }
        self.queued_dir = new_dir;
        true
    }

    /// Updates whether the turbo trigger is currently held.
    pub fn set_turbo_held(&mut self, held: bool) {
        self.turbo_held = held;
    }

    /// Commits `queued_dir` as `dir` and returns the next `(col, row)` coordinate.
    #[must_use]
    pub fn next_step_pos(&mut self) -> (i16, i16) {
        self.dir = self.queued_dir;
        let (dc, dr) = self.dir.delta();
        (i16::from(self.col) + dc, i16::from(self.row) + dr)
    }

    /// Returns the next `(col, row)` coordinate along `dir` without changing `dir`.
    #[must_use]
    pub const fn continued_step_pos(&self) -> (i16, i16) {
        let (dc, dr) = self.dir.delta();
        (self.col as i16 + dc, self.row as i16 + dr)
    }

    /// Moves the cycle to `(col, row)` after a collision-free step.
    pub fn advance_to(&mut self, col: u8, row: u8) {
        self.col = col;
        self.row = row;
    }

    /// Consumes boost during a turbo tick or recharges when released.
    pub fn update_boost(&mut self, used_turbo: bool, recharge: bool) {
        if used_turbo {
            self.boost = self.boost.saturating_sub(2);
        } else if recharge && self.boost < MAX_BOOST {
            self.boost += 1;
        }
    }

    /// Marks the cycle as crashed and starts the spark burst countdown.
    pub fn crash(&mut self) {
        if self.alive {
            self.alive = false;
            self.turbo_held = false;
            self.crash_ticks = CRASH_ANIM_TICKS;
        }
    }

    /// Advances the crash spark countdown by one tick.
    pub fn tick_crash_anim(&mut self) {
        self.crash_ticks = self.crash_ticks.saturating_sub(1);
    }
}
