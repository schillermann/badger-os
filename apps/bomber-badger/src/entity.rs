//! Encapsulated Bomber Badger domain entities: players, bombs, flames, crumbles, and the O(1)
//! [`EffectGrid`].

use crate::arena::{
    Direction, GridPos, PowerUpKind, SubPos, ARENA_CELLS, ARENA_COLS, ARENA_ROWS, SPAWN_POSITIONS,
    SUB_HALF, SUB_SCALE,
};

/// Maximum simultaneous players in a match.
pub const MAX_PLAYERS: usize = 4;
/// Maximum simultaneous bombs across all players (`4 × 6 = 24`).
pub const MAX_DETONATIONS: usize = MAX_PLAYERS * (MAX_PLAYER_BOMBS as usize);

/// Bomb fuse duration in milliseconds (~2.4 seconds, classic SNES pace).
pub const BOMB_FUSE_MS: u16 = 2400;
/// Active flame persistence duration in milliseconds.
pub const FLAME_DURATION_MS: u16 = 480;
/// Soft-block crumble animation duration in milliseconds.
pub const CRUMBLE_DURATION_MS: u16 = 420;
/// Player death animation duration in milliseconds.
pub const DEATH_ANIM_MS: u16 = 600;

/// Maximum bomb capacity per player.
pub const MAX_PLAYER_BOMBS: u8 = 6;
/// Maximum flame range per player (in tiles).
pub const MAX_FLAME_RANGE: u8 = 7;
/// Maximum speed tier per player (0 = base speed, up to 5 collected Skate power-ups).
pub const MAX_SPEED_LEVEL: u8 = 5;

/// Who controls a given Bomber Badger slot (`0..4`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControllerKind {
    /// Connected USB/virtual gamepad (`pad_id` in `0..4`).
    Gamepad(u8),
    /// Local keyboard fallback (assigned to Player 1 when 0 gamepads are connected).
    Keyboard,
    /// Built-in deterministic CPU AI.
    Cpu,
}

impl ControllerKind {
    /// Returns `true` when controlled by the computer AI.
    #[must_use]
    pub const fn is_cpu(self) -> bool {
        matches!(self, Self::Cpu)
    }
}

/// Visual life-cycle state of one Bomber Badger player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerLife {
    Alive,
    Dying { remaining_ms: u16 },
    Dead,
}

/// Encapsulated player power-up stats and match wins (4 cohesive fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerStats {
    max_bombs: u8,
    flame_range: u8,
    speed_level: u8,
    wins: u8,
}

impl PlayerStats {
    /// Fresh round stats preserving cumulative match `wins` (starts at base speed: 0 skates).
    #[must_use]
    pub const fn fresh_round(wins: u8) -> Self {
        Self {
            max_bombs: 1,
            flame_range: 2,
            speed_level: 0,
            wins,
        }
    }

    /// Maximum simultaneous bombs this player can place.
    #[must_use]
    pub const fn max_bombs(self) -> u8 {
        self.max_bombs
    }

    /// Explosion blast radius in tiles.
    #[must_use]
    pub const fn flame_range(self) -> u8 {
        self.flame_range
    }

    /// Collected skate speed tier (`0..=MAX_SPEED_LEVEL`).
    #[must_use]
    pub const fn speed_level(self) -> u8 {
        self.speed_level
    }

    /// Cumulative round wins in the current match.
    #[must_use]
    pub const fn wins(self) -> u8 {
        self.wins
    }

    /// Applies one collected [`PowerUpKind`], clamping to SNES caps.
    pub fn apply_powerup(&mut self, kind: PowerUpKind) {
        match kind {
            PowerUpKind::BombUp => {
                if self.max_bombs < MAX_PLAYER_BOMBS {
                    self.max_bombs += 1;
                }
            }
            PowerUpKind::FireUp => {
                if self.flame_range < MAX_FLAME_RANGE {
                    self.flame_range += 1;
                }
            }
            PowerUpKind::SpeedUp => {
                if self.speed_level < MAX_SPEED_LEVEL {
                    self.speed_level += 1;
                }
            }
        }
    }

    /// Increments cumulative match wins (saturating).
    pub fn record_win(&mut self) {
        self.wins = self.wins.saturating_add(1);
    }

    /// Sub-tile units moved per 25 ms simulation step (`SUB_SCALE = 80`):
    /// - 0 skates: 4/80 × 40 Hz = 2.0 tiles/s (classic SNES base pace)
    /// - 1..5 skates: +0.5 tiles/s per skate up to 4.5 tiles/s
    #[must_use]
    pub const fn step_sub_units(self) -> i32 {
        match self.speed_level {
            0 => 4,
            1 => 5,
            2 => 6,
            3 => 7,
            4 => 8,
            _ => 9,
        }
    }
}

/// Encapsulated animation and life state of one player (3 cohesive fields).
#[derive(Clone, Copy, Debug)]
struct PlayerMotion {
    walk_phase: u8,
    life: PlayerLife,
    moving: bool,
}

/// Encapsulated state of one Bomber Badger player (5 cohesive fields).
#[derive(Clone, Copy, Debug)]
pub struct Player {
    id: u8,
    controller: ControllerKind,
    pos: SubPos,
    motion: PlayerMotion,
    stats: PlayerStats,
}

impl Player {
    /// Spawns player `id` (`0..4`) at its classic SNES corner with `controller` and preserved `wins`.
    #[must_use]
    pub const fn spawned(id: u8, controller: ControllerKind, wins: u8) -> Self {
        let spawn = SPAWN_POSITIONS[(id as usize) % MAX_PLAYERS];
        Self {
            id,
            controller,
            pos: spawn.center_sub(),
            motion: PlayerMotion {
                walk_phase: 0,
                life: PlayerLife::Alive,
                moving: false,
            },
            stats: PlayerStats::fresh_round(wins),
        }
    }

    /// Player index (`0..4`).
    #[must_use]
    pub const fn id(&self) -> u8 {
        self.id
    }

    /// Active controller assignment (`Gamepad`, `Keyboard`, or `Cpu`).
    #[must_use]
    pub const fn controller(&self) -> ControllerKind {
        self.controller
    }

    /// Reassigns who controls this player slot.
    pub fn assign_controller(&mut self, controller: ControllerKind) {
        self.controller = controller;
    }

    /// Current fixed-point sub-tile position.
    #[must_use]
    pub const fn pos(&self) -> SubPos {
        self.pos
    }

    /// Current tile coordinate.
    #[must_use]
    pub const fn tile(&self) -> GridPos {
        self.pos.tile()
    }

    /// Current player stats snapshot.
    #[must_use]
    pub const fn stats(&self) -> PlayerStats {
        self.stats
    }

    /// Current visual life state.
    #[must_use]
    pub const fn life(&self) -> PlayerLife {
        self.motion.life
    }

    /// Returns `true` when walking this tick.
    #[must_use]
    pub const fn is_moving(&self) -> bool {
        self.motion.moving
    }

    /// Current walk animation phase counter.
    #[must_use]
    pub const fn walk_phase(&self) -> u8 {
        self.motion.walk_phase
    }

    /// Returns `true` when alive and participating in the round.
    #[must_use]
    pub const fn is_alive(&self) -> bool {
        matches!(self.motion.life, PlayerLife::Alive)
    }

    /// Applies one collected [`PowerUpKind`].
    pub fn collect_powerup(&mut self, kind: PowerUpKind) {
        self.stats.apply_powerup(kind);
    }

    /// Records a round victory for this player.
    pub fn record_win(&mut self) {
        self.stats.record_win();
    }

    /// Clears movement animation when idle.
    pub fn stop(&mut self) {
        self.motion.moving = false;
    }

    /// Triggers elimination if currently alive; returns `true` if newly eliminated.
    pub fn eliminate(&mut self) -> bool {
        if self.is_alive() {
            self.motion.life = PlayerLife::Dying {
                remaining_ms: DEATH_ANIM_MS,
            };
            self.motion.moving = false;
            true
        } else {
            false
        }
    }

    /// Advances death animation timer by `dt_ms`.
    pub fn tick_death(&mut self, dt_ms: u16) {
        if let PlayerLife::Dying { remaining_ms } = self.motion.life {
            if remaining_ms <= dt_ms {
                self.motion.life = PlayerLife::Dead;
            } else {
                self.motion.life = PlayerLife::Dying {
                    remaining_ms: remaining_ms - dt_ms,
                };
            }
        }
    }

    /// Resolves a simultaneous `(vert, horiz)` diagonal input into one cardinal direction:
    /// prefers an immediately open axis, never picks a corner-slide that pushes backwards
    /// against the other held axis, and uses `preferred` to break ties.
    pub fn resolve_diagonal<F>(
        &self,
        vert: Direction,
        horiz: Direction,
        preferred: Option<Direction>,
        is_blocked: F,
    ) -> Option<Direction>
    where
        F: Fn(GridPos) -> bool,
    {
        let fallback = match preferred {
            Some(p) if p == vert || p == horiz => p,
            _ => horiz,
        };
        let v_open = self.is_ahead_open(vert, &is_blocked);
        let h_open = self.is_ahead_open(horiz, &is_blocked);
        if v_open != h_open {
            return Some(if v_open { vert } else { horiz });
        }
        if v_open {
            return Some(fallback);
        }

        let v_slide = self.corner_slide_sign(vert, &is_blocked);
        let h_slide = self.corner_slide_sign(horiz, &is_blocked);
        let h_dx = i32::from(horiz.delta().0);
        let v_dy = i32::from(vert.delta().1);

        let v_forward = v_slide == h_dx;
        let h_forward = h_slide == v_dy;
        if v_forward != h_forward {
            return Some(if v_forward { vert } else { horiz });
        }

        match (v_slide == -h_dx, h_slide == -v_dy) {
            (false, true) => Some(vert),
            (true, false) => Some(horiz),
            (true, true) => None,
            (false, false) => Some(fallback),
        }
    }

    fn is_ahead_open<F>(&self, dir: Direction, is_blocked: &F) -> bool
    where
        F: Fn(GridPos) -> bool,
    {
        self.pos
            .tile()
            .step(dir)
            .is_some_and(|next| !is_blocked(next))
    }

    /// Moves the player along `dir` with SNES-style automatic corner-sliding around hard pillars.
    pub fn move_in_direction<F>(&mut self, dir: Direction, is_blocked: F)
    where
        F: Fn(GridPos) -> bool,
    {
        if !self.is_alive() {
            return;
        }
        let speed = self.stats.step_sub_units();
        let cur = self.pos.tile();
        let ahead_open = cur.step(dir).is_some_and(|next| !is_blocked(next));
        let (dx, dy) = dir.delta();

        if ahead_open {
            // Pull perpendicular axis smoothly toward corridor center (SNES lane assist).
            if dx != 0 {
                let oy = self.pos.offset_y();
                let center_y = (cur.row as i32) * SUB_SCALE + SUB_HALF;
                self.pos.y = if oy.abs() <= speed {
                    center_y
                } else {
                    self.pos.y - oy.signum() * speed
                };
                self.pos.x += i32::from(dx) * speed;
            } else {
                let ox = self.pos.offset_x();
                let center_x = (cur.col as i32) * SUB_SCALE + SUB_HALF;
                self.pos.x = if ox.abs() <= speed {
                    center_x
                } else {
                    self.pos.x - ox.signum() * speed
                };
                self.pos.y += i32::from(dy) * speed;
            }
        } else {
            // Advance up to the current tile center along the blocked axis...
            if dx != 0 {
                let center_x = (cur.col as i32) * SUB_SCALE + SUB_HALF;
                if (dx > 0 && self.pos.x < center_x) || (dx < 0 && self.pos.x > center_x) {
                    self.pos.x += (center_x - self.pos.x).clamp(-speed, speed);
                }
                let slide = self.corner_slide_sign(dir, &is_blocked);
                self.pos.y += slide * speed;
            } else {
                let center_y = (cur.row as i32) * SUB_SCALE + SUB_HALF;
                if (dy > 0 && self.pos.y < center_y) || (dy < 0 && self.pos.y > center_y) {
                    self.pos.y += (center_y - self.pos.y).clamp(-speed, speed);
                }
                let slide = self.corner_slide_sign(dir, &is_blocked);
                self.pos.x += slide * speed;
            }
        }

        self.motion.moving = true;
        self.motion.walk_phase = self.motion.walk_phase.wrapping_add(1);
    }

    /// Returns `-1` or `+1` along the perpendicular axis when corner-sliding around a blocked tile
    /// into an open adjacent lane, or `0` if centered or no adjacent lane is open.
    fn corner_slide_sign<F>(&self, dir: Direction, is_blocked: &F) -> i32
    where
        F: Fn(GridPos) -> bool,
    {
        let cur = self.pos.tile();
        let Some(next) = cur.step(dir) else {
            return 0;
        };
        let (dx, _) = dir.delta();
        if dx != 0 {
            let oy = self.pos.offset_y();
            if oy == 0 {
                return 0;
            }
            let slide_row = if oy > 0 {
                cur.row.saturating_add(1)
            } else {
                cur.row.saturating_sub(1)
            };
            if (slide_row as usize) < ARENA_ROWS
                && !is_blocked(GridPos::new(cur.col, slide_row))
                && !is_blocked(GridPos::new(next.col, slide_row))
            {
                oy.signum()
            } else {
                0
            }
        } else {
            let ox = self.pos.offset_x();
            if ox == 0 {
                return 0;
            }
            let slide_col = if ox > 0 {
                cur.col.saturating_add(1)
            } else {
                cur.col.saturating_sub(1)
            };
            if (slide_col as usize) < ARENA_COLS
                && !is_blocked(GridPos::new(slide_col, cur.row))
                && !is_blocked(GridPos::new(slide_col, next.row))
            {
                ox.signum()
            } else {
                0
            }
        }
    }
}

/// Encapsulated ticking bomb placed on an arena tile (5 cohesive fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bomb {
    owner: u8,
    pos: GridPos,
    fuse_ms: u16,
    range: u8,
    pass_through_mask: u8,
}

impl Bomb {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(owner: u8, pos: GridPos, range: u8, pass_through_mask: u8) -> Self {
        Self {
            owner,
            pos,
            fuse_ms: BOMB_FUSE_MS,
            range,
            pass_through_mask,
        }
    }

    /// Owning player index (`0..4`).
    #[must_use]
    pub const fn owner(&self) -> u8 {
        self.owner
    }

    /// Grid tile coordinate of this bomb.
    #[must_use]
    pub const fn pos(&self) -> GridPos {
        self.pos
    }

    /// Remaining fuse time in milliseconds.
    #[must_use]
    pub const fn fuse_ms(&self) -> u16 {
        self.fuse_ms
    }

    /// Blast radius in tiles.
    #[must_use]
    pub const fn range(&self) -> u8 {
        self.range
    }

    /// Returns `true` when `player_id` is blocked by this bomb.
    #[must_use]
    pub const fn blocks_player(&self, player_id: u8) -> bool {
        (self.pass_through_mask & (1u8 << player_id)) == 0
    }

    /// Updates pass-through bits for players who have walked off the bomb tile and ticks the fuse.
    /// Returns `true` when the fuse expires.
    fn tick(&mut self, dt_ms: u16, players: &[Player; MAX_PLAYERS]) -> bool {
        let mut new_mask = 0u8;
        for (idx, p) in players.iter().enumerate() {
            if (self.pass_through_mask & (1u8 << idx)) != 0 && p.is_alive() && p.tile() == self.pos
            {
                new_mask |= 1u8 << idx;
            }
        }
        self.pass_through_mask = new_mask;
        if self.fuse_ms <= dt_ms {
            self.fuse_ms = 0;
            true
        } else {
            self.fuse_ms -= dt_ms;
            false
        }
    }
}

/// Visual segment shape of an active explosion flame cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlameKind {
    Center,
    Horizontal,
    Vertical,
    TipUp,
    TipDown,
    TipLeft,
    TipRight,
}

/// Encapsulated explosion flame occupying one tile (3 cohesive fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Flame {
    pos: GridPos,
    kind: FlameKind,
    remaining_ms: u16,
}

impl Flame {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(pos: GridPos, kind: FlameKind) -> Self {
        Self {
            pos,
            kind,
            remaining_ms: FLAME_DURATION_MS,
        }
    }

    /// Tile coordinate of this flame.
    #[must_use]
    pub const fn pos(&self) -> GridPos {
        self.pos
    }

    /// Visual segment shape.
    #[must_use]
    pub const fn kind(&self) -> FlameKind {
        self.kind
    }

    /// Remaining flame duration in milliseconds.
    #[must_use]
    pub const fn remaining_ms(&self) -> u16 {
        self.remaining_ms
    }

    fn tick(&mut self, dt_ms: u16) -> bool {
        if self.remaining_ms <= dt_ms {
            self.remaining_ms = 0;
            true
        } else {
            self.remaining_ms -= dt_ms;
            false
        }
    }
}

/// Encapsulated crumble animation where a soft block was just destroyed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crumble {
    pos: GridPos,
    remaining_ms: u16,
}

impl Crumble {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(pos: GridPos) -> Self {
        Self {
            pos,
            remaining_ms: CRUMBLE_DURATION_MS,
        }
    }

    /// Remaining crumble duration in milliseconds.
    #[must_use]
    pub const fn remaining_ms(&self) -> u16 {
        self.remaining_ms
    }

    fn tick(&mut self, dt_ms: u16) -> bool {
        if self.remaining_ms <= dt_ms {
            self.remaining_ms = 0;
            true
        } else {
            self.remaining_ms -= dt_ms;
            false
        }
    }
}

/// Dynamic per-tile overlay (at most one active effect per cell -> O(1) lookup, zero duplication).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CellEffect {
    #[default]
    Empty,
    Bomb(Bomb),
    Flame(Flame),
    Crumble(Crumble),
}

/// Encapsulated 15×13 O(1) grid of active bombs, explosion flames, and soft-block crumbles.
#[derive(Clone, Copy, Debug)]
pub struct EffectGrid {
    cells: [CellEffect; ARENA_CELLS],
}

impl EffectGrid {
    /// Empty grid with no active effects.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            cells: [CellEffect::Empty; ARENA_CELLS],
        }
    }

    /// Reads the [`CellEffect`] at `pos` in O(1).
    #[must_use]
    pub const fn get(&self, pos: GridPos) -> CellEffect {
        self.cells[pos.index()]
    }

    /// Returns the active [`Bomb`] at `pos`, if any (O(1)).
    #[must_use]
    pub const fn bomb_at(&self, pos: GridPos) -> Option<&Bomb> {
        match &self.cells[pos.index()] {
            CellEffect::Bomb(bomb) => Some(bomb),
            _ => None,
        }
    }

    /// Returns the active [`Flame`] at `pos`, if any (O(1)).
    #[must_use]
    pub const fn flame_at(&self, pos: GridPos) -> Option<&Flame> {
        match &self.cells[pos.index()] {
            CellEffect::Flame(flame) => Some(flame),
            _ => None,
        }
    }

    /// Returns `true` when a ticking bomb occupies `pos` (O(1)).
    #[must_use]
    pub const fn has_bomb_at(&self, pos: GridPos) -> bool {
        matches!(self.cells[pos.index()], CellEffect::Bomb(_))
    }

    /// Returns `true` when an active flame occupies `pos` (O(1)).
    #[must_use]
    pub const fn has_flame_at(&self, pos: GridPos) -> bool {
        matches!(self.cells[pos.index()], CellEffect::Flame(_))
    }

    /// Returns `true` when a bomb at `pos` blocks `player_id` (O(1)).
    #[must_use]
    pub const fn bomb_blocks_player(&self, pos: GridPos, player_id: u8) -> bool {
        match self.cells[pos.index()] {
            CellEffect::Bomb(bomb) => bomb.blocks_player(player_id),
            _ => false,
        }
    }

    /// Counts active ticking bombs owned by `owner`.
    #[must_use]
    pub fn active_bombs_for(&self, owner: u8) -> u8 {
        let mut count = 0u8;
        for cell in self.cells {
            if let CellEffect::Bomb(bomb) = cell {
                if bomb.owner() == owner {
                    count += 1;
                }
            }
        }
        count
    }

    /// Places `bomb` on `bomb.pos` if the tile has no active bomb or flame (allows placing on
    /// freshly opened floor tiles whose soft-block crumble visual is still fading).
    pub fn place_bomb(&mut self, bomb: Bomb) -> bool {
        let idx = bomb.pos().index();
        if !matches!(self.cells[idx], CellEffect::Empty | CellEffect::Crumble(_)) {
            return false;
        }
        self.cells[idx] = CellEffect::Bomb(bomb);
        true
    }

    /// Removes and returns a ticking bomb at `pos`, if present.
    pub fn take_bomb(&mut self, pos: GridPos) -> Option<Bomb> {
        let idx = pos.index();
        match self.cells[idx] {
            CellEffect::Bomb(bomb) => {
                self.cells[idx] = CellEffect::Empty;
                Some(bomb)
            }
            _ => None,
        }
    }

    /// Spawns or refreshes a flame at `pos`.
    pub fn set_flame(&mut self, pos: GridPos, kind: FlameKind) {
        let idx = pos.index();
        let next_kind = match self.cells[idx] {
            CellEffect::Flame(existing) if existing.kind() == FlameKind::Center => {
                FlameKind::Center
            }
            _ => kind,
        };
        self.cells[idx] = CellEffect::Flame(Flame::new(pos, next_kind));
    }

    /// Spawns a soft-block crumble animation at `pos`.
    pub fn set_crumble(&mut self, pos: GridPos) {
        self.cells[pos.index()] = CellEffect::Crumble(Crumble::new(pos));
    }

    /// Advances all per-tile timers by `dt_ms`, writing expired bomb positions into `detonations`
    /// and returning the count of expired bombs (`0..=MAX_DETONATIONS`).
    pub fn tick(
        &mut self,
        dt_ms: u16,
        players: &[Player; MAX_PLAYERS],
        detonations: &mut [GridPos; MAX_DETONATIONS],
    ) -> usize {
        let mut det_count = 0usize;
        for cell in &mut self.cells {
            match cell {
                CellEffect::Empty => {}
                CellEffect::Bomb(bomb) => {
                    if bomb.tick(dt_ms, players) && det_count < detonations.len() {
                        detonations[det_count] = bomb.pos();
                        det_count += 1;
                    }
                }
                CellEffect::Flame(flame) => {
                    if flame.tick(dt_ms) {
                        *cell = CellEffect::Empty;
                    }
                }
                CellEffect::Crumble(crumble) => {
                    if crumble.tick(dt_ms) {
                        *cell = CellEffect::Empty;
                    }
                }
            }
        }
        det_count
    }

    /// Read-only slice of all cells in row-major order.
    #[must_use]
    pub const fn cells(&self) -> &[CellEffect; ARENA_CELLS] {
        &self.cells
    }
}
