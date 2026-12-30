//! Four classic Badger Maze ghost personalities (`Blinky`, `Pinky`, `Inky`, `Clyde`) behind a narrow
//! polymorphic [`GhostPersonality`] contract, plus deterministic [`FakePersonality`] and [`LcgRng`].

use badger_compositor::Color;

use crate::maze::{
    Direction, GateAccess, GridPos, MazeLayout, SubPos, GHOST_EXIT, GHOST_HOME, MAZE_COLS,
    MAZE_ROWS,
};

/// Typed global ghost pursuit wave (replaces naked `scatter: bool`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaveMode {
    Scatter,
    Chase,
}

/// Typed power-pellet vulnerability state (replaces naked `frightened_active: bool`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerState {
    Normal,
    Frightened,
}

/// Deterministic zero-heap LCG pseudo-random generator for frightened ghost turns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LcgRng(u32);

impl LcgRng {
    /// Code-free primary constructor seeded with `seed`.
    #[must_use]
    pub const fn new(seed: u32) -> Self {
        Self(seed)
    }

    /// Returns a deterministic pseudo-random index in `0..bound` (`bound > 0`).
    pub fn next_index(&mut self, bound: usize) -> usize {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        ((self.0 >> 16) as usize) % bound
    }
}

/// Immutable snapshot of player & Blinky positions supplied to [`GhostPersonality::chase_target`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChaseContext {
    player_tile: GridPos,
    player_dir: Direction,
    blinky_tile: GridPos,
}

impl ChaseContext {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(player_tile: GridPos, player_dir: Direction, blinky_tile: GridPos) -> Self {
        Self {
            player_tile,
            player_dir,
            blinky_tile,
        }
    }

    /// Badger Maze's current tile.
    #[must_use]
    pub const fn player_tile(self) -> GridPos {
        self.player_tile
    }

    /// Badger Maze's current facing direction.
    #[must_use]
    pub const fn player_dir(self) -> Direction {
        self.player_dir
    }

    /// Blinky's current tile (used by Inky's flanking vector).
    #[must_use]
    pub const fn blinky_tile(self) -> GridPos {
        self.blinky_tile
    }
}

/// Narrow 2-method polymorphic ghost targeting contract (Elegant Objects style).
pub trait GhostPersonality {
    /// Target maze tile during `Chase` waves.
    fn chase_target(&self, ctx: &ChaseContext, self_tile: GridPos) -> GridPos;

    /// Home corner target tile during `Scatter` waves.
    fn scatter_corner(&self) -> GridPos;
}

/// Deterministic [`GhostPersonality`] fake always targeting fixed tiles (for unit tests).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FakePersonality {
    chase: GridPos,
    scatter: GridPos,
}

impl FakePersonality {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(chase: GridPos, scatter: GridPos) -> Self {
        Self { chase, scatter }
    }
}

impl GhostPersonality for FakePersonality {
    fn chase_target(&self, _ctx: &ChaseContext, _self_tile: GridPos) -> GridPos {
        self.chase
    }

    fn scatter_corner(&self) -> GridPos {
        self.scatter
    }
}

/// Classic red direct chaser: always targets Badger Maze's current tile.
#[derive(Clone, Copy, Debug, Default)]
pub struct BlinkyPersonality;

impl GhostPersonality for BlinkyPersonality {
    fn chase_target(&self, ctx: &ChaseContext, _self_tile: GridPos) -> GridPos {
        ctx.player_tile()
    }

    fn scatter_corner(&self) -> GridPos {
        GridPos::new(17, 1)
    }
}

/// Classic pink ambusher: targets 4 tiles ahead of Badger Maze's facing direction.
#[derive(Clone, Copy, Debug, Default)]
pub struct PinkyPersonality;

impl GhostPersonality for PinkyPersonality {
    fn chase_target(&self, ctx: &ChaseContext, _self_tile: GridPos) -> GridPos {
        ctx.player_tile().offset_clamped(ctx.player_dir(), 4)
    }

    fn scatter_corner(&self) -> GridPos {
        GridPos::new(1, 1)
    }
}

/// Classic cyan flanker: mirrors Blinky across a pivot 2 tiles ahead of Badger Maze.
#[derive(Clone, Copy, Debug, Default)]
pub struct InkyPersonality;

impl GhostPersonality for InkyPersonality {
    fn chase_target(&self, ctx: &ChaseContext, _self_tile: GridPos) -> GridPos {
        let pivot = ctx.player_tile().offset_clamped(ctx.player_dir(), 2);
        let col = (2 * (pivot.col() as i16) - (ctx.blinky_tile().col() as i16))
            .clamp(0, (MAZE_COLS as i16) - 1) as u8;
        let row = (2 * (pivot.row() as i16) - (ctx.blinky_tile().row() as i16))
            .clamp(0, (MAZE_ROWS as i16) - 1) as u8;
        GridPos::new(col, row)
    }

    fn scatter_corner(&self) -> GridPos {
        GridPos::new(17, 19)
    }
}

/// Classic orange shy wanderer: chases Badger Maze from afar, retreats to bottom-left when within 6 tiles.
#[derive(Clone, Copy, Debug, Default)]
pub struct ClydePersonality;

impl GhostPersonality for ClydePersonality {
    fn chase_target(&self, ctx: &ChaseContext, self_tile: GridPos) -> GridPos {
        if self_tile.distance_sq(ctx.player_tile()) > 36 {
            ctx.player_tile()
        } else {
            self.scatter_corner()
        }
    }

    fn scatter_corner(&self) -> GridPos {
        GridPos::new(1, 19)
    }
}

/// Identifies one of the four arcade ghosts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GhostKind {
    Blinky,
    Pinky,
    Inky,
    Clyde,
}

impl GhostKind {
    /// Canonical body color of this ghost.
    #[must_use]
    pub const fn color(self) -> Color {
        match self {
            Self::Blinky => Color::rgb(255, 59, 48),
            Self::Pinky => Color::rgb(255, 133, 192),
            Self::Inky => Color::rgb(0, 229, 255),
            Self::Clyde => Color::rgb(255, 167, 38),
        }
    }

    /// Initial spawn tile at the start of a life or level.
    #[must_use]
    pub const fn spawn_tile(self) -> GridPos {
        match self {
            Self::Blinky => GHOST_EXIT,
            Self::Pinky => GHOST_HOME,
            Self::Inky => GridPos::new(8, 9),
            Self::Clyde => GridPos::new(10, 9),
        }
    }

    /// Initial release delay (in 40 Hz game ticks) before leaving the ghost house.
    #[must_use]
    pub const fn release_delay(self, level: u16) -> u16 {
        let base: u16 = match self {
            Self::Blinky => 0,
            Self::Pinky => 40,
            Self::Inky => 140,
            Self::Clyde => 240,
        };
        let reduction = level.saturating_sub(1).saturating_mul(25);
        base.saturating_sub(reduction)
    }

    /// Dispatches to this ghost's polymorphic [`GhostPersonality`].
    #[must_use]
    pub fn target_tile(self, wave: WaveMode, ctx: &ChaseContext, self_tile: GridPos) -> GridPos {
        let personality: &dyn GhostPersonality = match self {
            Self::Blinky => &BlinkyPersonality,
            Self::Pinky => &PinkyPersonality,
            Self::Inky => &InkyPersonality,
            Self::Clyde => &ClydePersonality,
        };
        match wave {
            WaveMode::Scatter => personality.scatter_corner(),
            WaveMode::Chase => personality.chase_target(ctx, self_tile),
        }
    }
}

/// Lifecycle mode of an individual ghost.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GhostMode {
    /// Waiting inside the ghost house until `release_ticks` reaches zero.
    InHouse { release_ticks: u16 },
    /// Moving through the pink gate up to [`GHOST_EXIT`].
    Exiting,
    /// Actively chasing or scattering across the maze.
    Active,
    /// Vulnerable blue state triggered by a power pellet.
    Frightened,
    /// Eaten by Badger Maze; eyes racing back to [`GHOST_HOME`] to respawn.
    Eyes,
}

impl GhostMode {
    /// Number of 2-pixel sub-steps this ghost takes on game tick `tick` at `level`.
    #[must_use]
    pub const fn steps_on_tick(self, tick: u32, level: u16) -> u8 {
        match self {
            Self::Eyes => 2,
            Self::Frightened => {
                if tick.is_multiple_of(2) {
                    1
                } else {
                    0
                }
            }
            Self::InHouse { .. } | Self::Exiting => 1,
            Self::Active => {
                let skip_every: u32 = match level {
                    1 => 4,
                    2 => 5,
                    3 => 6,
                    _ => 8,
                };
                if tick.is_multiple_of(skip_every) {
                    0
                } else {
                    1
                }
            }
        }
    }
}

/// Single ghost actor state inside [`crate::BadgerMazeSession`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ghost {
    kind: GhostKind,
    pos: SubPos,
    dir: Direction,
    mode: GhostMode,
}

impl Ghost {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(kind: GhostKind, pos: SubPos, dir: Direction, mode: GhostMode) -> Self {
        Self {
            kind,
            pos,
            dir,
            mode,
        }
    }

    /// Spawns a ghost at its canonical starting tile and release delay for `level`.
    #[must_use]
    pub const fn spawned(kind: GhostKind, level: u16) -> Self {
        let (mode, dir) = match kind {
            GhostKind::Blinky => (GhostMode::Active, Direction::Left),
            _ => (
                GhostMode::InHouse {
                    release_ticks: kind.release_delay(level),
                },
                Direction::Up,
            ),
        };
        Self::new(kind, kind.spawn_tile().center_px(), dir, mode)
    }

    /// Spawns the canonical 4-ghost squad (`Blinky`, `Pinky`, `Inky`, `Clyde`) for `level`.
    #[must_use]
    pub const fn squad(level: u16) -> [Self; 4] {
        [
            Self::spawned(GhostKind::Blinky, level),
            Self::spawned(GhostKind::Pinky, level),
            Self::spawned(GhostKind::Inky, level),
            Self::spawned(GhostKind::Clyde, level),
        ]
    }

    /// Ghost identity (`Blinky`, `Pinky`, `Inky`, `Clyde`).
    #[must_use]
    pub const fn kind(self) -> GhostKind {
        self.kind
    }

    /// Current pixel center coordinate.
    #[must_use]
    pub const fn pos(self) -> SubPos {
        self.pos
    }

    /// Current travel direction.
    #[must_use]
    pub const fn dir(self) -> Direction {
        self.dir
    }

    /// Current [`GhostMode`].
    #[must_use]
    pub const fn mode(self) -> GhostMode {
        self.mode
    }

    /// Switches an active ghost into [`GhostMode::Frightened`] and reverses its travel direction.
    pub fn frighten(&mut self) {
        if matches!(self.mode, GhostMode::Active | GhostMode::Frightened) {
            self.mode = GhostMode::Frightened;
            self.dir = self.dir.opposite();
        }
    }

    /// Ends [`GhostMode::Frightened`] when the power timer expires.
    pub fn calm(&mut self) {
        if self.mode == GhostMode::Frightened {
            self.mode = GhostMode::Active;
        }
    }

    /// Reverses an active ghost's direction on a Scatter ↔ Chase wave transition.
    pub fn reverse_if_active(&mut self) {
        if self.mode == GhostMode::Active {
            self.dir = self.dir.opposite();
        }
    }

    /// Marks this ghost as eaten, switching it to fast [`GhostMode::Eyes`] returning home.
    pub fn mark_eaten(&mut self) {
        self.mode = GhostMode::Eyes;
    }

    /// Advances this ghost by one 2-pixel sub-step (or ticks its house release timer).
    pub fn step_once(
        &mut self,
        layout: MazeLayout,
        wave: WaveMode,
        power: PowerState,
        ctx: &ChaseContext,
        rng: &mut LcgRng,
    ) {
        match self.mode {
            GhostMode::InHouse { release_ticks } => {
                self.mode = if release_ticks == 0 {
                    GhostMode::Exiting
                } else {
                    GhostMode::InHouse {
                        release_ticks: release_ticks - 1,
                    }
                };
                return;
            }
            GhostMode::Exiting => {
                if self.pos == GHOST_EXIT.center_px() {
                    self.mode = match power {
                        PowerState::Frightened => GhostMode::Frightened,
                        PowerState::Normal => GhostMode::Active,
                    };
                    self.dir = Direction::Left;
                } else if self.pos.is_tile_center() {
                    self.dir = self.choose_best_dir(layout, GHOST_EXIT, GateAccess::Allowed);
                }
                self.pos = self.pos.advance(self.dir, 2);
                return;
            }
            GhostMode::Eyes => {
                if self.pos == GHOST_HOME.center_px() {
                    self.mode = GhostMode::Exiting;
                    self.dir = Direction::Up;
                    return;
                }
                if self.pos.is_tile_center() {
                    self.dir = self.choose_best_dir(layout, GHOST_HOME, GateAccess::Allowed);
                }
                self.pos = self.pos.advance(self.dir, 2);
                return;
            }
            GhostMode::Active | GhostMode::Frightened => {}
        }

        if self.pos.is_tile_center() {
            let tile = self.pos.tile();
            self.dir = if self.mode == GhostMode::Frightened {
                self.choose_random_dir(layout, rng)
            } else {
                let target = self.kind.target_tile(wave, ctx, tile);
                self.choose_best_dir(layout, target, GateAccess::Denied)
            };
        }

        if self.pos.is_tile_center()
            && !layout.can_ghost_move(self.pos.tile(), self.dir, GateAccess::Denied)
        {
            return;
        }
        self.pos = self.pos.advance(self.dir, 2);
    }

    fn choose_best_dir(self, layout: MazeLayout, target: GridPos, gate: GateAccess) -> Direction {
        let tile = self.pos.tile();
        let opposite = self.dir.opposite();
        let mut best_dir = None;
        let mut best_dist = u32::MAX;

        for dir in Direction::ALL {
            if dir == opposite {
                continue;
            }
            if let Some(next) = tile.step_wrapped(dir) {
                if layout.is_passable_for_ghost(next, gate) {
                    let d = next.distance_sq(target);
                    if d < best_dist {
                        best_dist = d;
                        best_dir = Some(dir);
                    }
                }
            }
        }

        if let Some(dir) = best_dir {
            dir
        } else if layout.can_ghost_move(tile, opposite, gate) {
            opposite
        } else {
            self.dir
        }
    }

    fn choose_random_dir(self, layout: MazeLayout, rng: &mut LcgRng) -> Direction {
        let tile = self.pos.tile();
        let opposite = self.dir.opposite();
        let mut candidates = [Direction::Up; 4];
        let mut count = 0usize;

        for dir in Direction::ALL {
            if dir == opposite {
                continue;
            }
            if layout.can_ghost_move(tile, dir, GateAccess::Denied) {
                candidates[count] = dir;
                count += 1;
            }
        }

        if count > 0 {
            candidates[rng.next_index(count)]
        } else if layout.can_ghost_move(tile, opposite, GateAccess::Denied) {
            opposite
        } else {
            self.dir
        }
    }
}
