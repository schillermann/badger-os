//! Encapsulated Bomber Badger domain entities: players, skull ailments, jump arcs, stationary &
//! moving bombs, flames, crumbles, lawnmowers, spotlights, and the O(1) [`EffectGrid`].

use crate::arena::{
    Direction, GridPos, PowerUpKind, StageRules, SubPos, ARENA_CELLS, ARENA_ROWS, MAX_ARENA_COLS,
    SPAWN_POSITIONS, SUB_HALF, SUB_SCALE,
};

/// Maximum simultaneous players in a match.
pub const MAX_PLAYERS: usize = 4;
/// Maximum bomb capacity per player (classic Battle Mode cap: 10).
pub const MAX_PLAYER_BOMBS: u8 = 10;
/// Maximum flame range per player in tiles (classic Battle Mode cap: 10).
pub const MAX_FLAME_RANGE: u8 = 10;
/// Maximum speed tier per player (0 = base speed, up to 5 collected Skate power-ups).
pub const MAX_SPEED_LEVEL: u8 = 5;
/// Maximum simultaneous bomb detonations queued in one step (`4 × 10 = 40`).
pub const MAX_DETONATIONS: usize = MAX_PLAYERS * (MAX_PLAYER_BOMBS as usize);
/// Maximum simultaneous sliding, punched-airborne, or sky-dropped bombs.
pub const MAX_MOVING_BOMBS: usize = 12;

/// Bomb fuse duration in milliseconds (~2.4 seconds, classic SNES pace).
pub const BOMB_FUSE_MS: u16 = 2400;
/// Neutral bomb owner ID for sky-dropped artillery bombs in [`crate::ArenaDesign::BombZone`].
pub const NEUTRAL_BOMB_OWNER: u8 = 0xFF;
/// Active flame persistence duration in milliseconds.
pub const FLAME_DURATION_MS: u16 = 480;
/// Soft-block crumble animation duration in milliseconds.
pub const CRUMBLE_DURATION_MS: u16 = 420;
/// Player death animation duration in milliseconds.
pub const DEATH_ANIM_MS: u16 = 600;
/// Duration of a [`SkullAilment`] curse in milliseconds (10 seconds).
pub const AILMENT_DURATION_MS: u16 = 10_000;
/// Duration of a spring-pad jump arc in milliseconds.
pub const JUMP_DURATION_MS: u16 = 550;
/// Post-teleport cooldown in milliseconds so players can step off the destination warp pad.
pub const WARP_COOLDOWN_MS: u16 = 900;
/// Sliding speed (sub-units per 25 ms tick) for kicked / mower-shoved bombs (`5 tiles/s`).
pub const KICK_SLIDE_SPEED: i32 = 10;
/// Sliding speed (sub-units per 25 ms tick) for Belt Zone conveyor bombs (`1.5 tiles/s`).
pub const BELT_SLIDE_SPEED: i32 = 3;
/// Sky-drop warning duration before a Bomb Zone bomb lands on the floor.
pub const SKY_DROP_DURATION_MS: u16 = 800;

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

/// Temporary contagious status ailment inflicted by [`PowerUpKind::Skull`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkullAilment {
    /// Ultra-slow movement speed.
    Snail,
    /// Uncontrollable maximum speed (keeps running in facing direction).
    TurboUncontrolled,
    /// Automatically drops bombs whenever standing on an empty tile.
    AutoDrop,
    /// Temporarily unable to place bombs.
    NoBombs,
    /// Temporarily invisible to other players.
    Invisible,
}

impl SkullAilment {
    /// Deterministic selection from a seed/hash value.
    #[must_use]
    pub const fn from_roll(roll: u32) -> Self {
        match roll % 5 {
            0 => Self::Snail,
            1 => Self::TurboUncontrolled,
            2 => Self::AutoDrop,
            3 => Self::NoBombs,
            _ => Self::Invisible,
        }
    }
}

/// Bitflags for special Battle Mode abilities (`BombKick`, `PowerGlove`).
const ABILITY_KICK: u8 = 1 << 0;
const ABILITY_PUNCH: u8 = 1 << 1;

/// Special abilities (`BombKick`, `PowerGlove`) and active [`SkullAilment`] (2 cohesive fields).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PlayerStatus {
    abilities: u8,
    ailment: Option<(SkullAilment, u16)>,
}

impl PlayerStatus {
    const fn can_kick(self) -> bool {
        (self.abilities & ABILITY_KICK) != 0
    }

    const fn can_punch(self) -> bool {
        (self.abilities & ABILITY_PUNCH) != 0
    }

    fn tick_ailment(&mut self, dt_ms: u16) {
        if let Some((kind, rem)) = self.ailment {
            self.ailment = if rem <= dt_ms {
                None
            } else {
                Some((kind, rem - dt_ms))
            };
        }
    }
}

/// Encapsulated player power-up stats, abilities/ailment status, and match wins (5 cohesive fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerStats {
    max_bombs: u8,
    flame_range: u8,
    speed_level: u8,
    wins: u8,
    status: PlayerStatus,
}

impl PlayerStats {
    /// Fresh round stats preserving cumulative match `wins` (starts at base speed: 0 skates).
    #[must_use]
    pub const fn fresh_round(wins: u8) -> Self {
        Self::fresh_round_with(wins, 1, 2, 0)
    }

    /// Fresh round stats initialized from stage-specific starting values.
    #[must_use]
    pub const fn fresh_round_with(
        wins: u8,
        start_bombs: u8,
        start_range: u8,
        start_speed: u8,
    ) -> Self {
        Self {
            max_bombs: start_bombs,
            flame_range: start_range,
            speed_level: start_speed,
            wins,
            status: PlayerStatus {
                abilities: 0,
                ailment: None,
            },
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

    /// Returns `true` when this player has collected [`PowerUpKind::BombKick`].
    #[must_use]
    pub const fn can_kick(self) -> bool {
        self.status.can_kick()
    }

    /// Returns `true` when this player has collected [`PowerUpKind::PowerGlove`].
    #[must_use]
    pub const fn can_punch(self) -> bool {
        self.status.can_punch()
    }

    /// Active [`SkullAilment`] and remaining duration in milliseconds, if cursed.
    #[must_use]
    pub const fn ailment(self) -> Option<(SkullAilment, u16)> {
        self.status.ailment
    }

    /// Active [`SkullAilment`] kind, if cursed.
    #[must_use]
    pub const fn ailment_kind(self) -> Option<SkullAilment> {
        match self.status.ailment {
            Some((kind, _)) => Some(kind),
            None => None,
        }
    }

    /// Applies one collected [`PowerUpKind`], clamping to Battle Mode caps.
    /// For [`PowerUpKind::Skull`], uses `curse_roll` to pick the ailment deterministically.
    pub fn apply_powerup_with_roll(&mut self, kind: PowerUpKind, curse_roll: u32) {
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
            PowerUpKind::FullFire => {
                self.flame_range = MAX_FLAME_RANGE;
            }
            PowerUpKind::SpeedUp => {
                if self.speed_level < MAX_SPEED_LEVEL {
                    self.speed_level += 1;
                }
            }
            PowerUpKind::BombKick => {
                self.status.abilities |= ABILITY_KICK;
            }
            PowerUpKind::PowerGlove => {
                self.status.abilities |= ABILITY_PUNCH;
            }
            PowerUpKind::Skull => {
                self.status.ailment =
                    Some((SkullAilment::from_roll(curse_roll), AILMENT_DURATION_MS));
            }
        }
    }

    /// Applies one collected [`PowerUpKind`] using a default deterministic roll (`0`).
    pub fn apply_powerup(&mut self, kind: PowerUpKind) {
        self.apply_powerup_with_roll(kind, 0);
    }

    /// Directly inflicts `ailment` for `duration_ms` (used for contact spread).
    pub fn inflict_ailment(&mut self, ailment: SkullAilment, duration_ms: u16) {
        self.status.ailment = Some((ailment, duration_ms));
    }

    /// Advances the active Skull ailment timer by `dt_ms`.
    pub fn tick_ailment(&mut self, dt_ms: u16) {
        self.status.tick_ailment(dt_ms);
    }

    /// Increments cumulative match wins (saturating).
    pub fn record_win(&mut self) {
        self.wins = self.wins.saturating_add(1);
    }

    /// Sub-tile units moved per 25 ms simulation step (`SUB_SCALE = 80`).
    #[must_use]
    pub const fn step_sub_units(self) -> i32 {
        match self.status.ailment {
            Some((SkullAilment::Snail, _)) => 2,
            Some((SkullAilment::TurboUncontrolled, _)) => 10,
            _ => match self.speed_level {
                0 => 4,
                1 => 5,
                2 => 6,
                3 => 7,
                4 => 8,
                _ => 9,
            },
        }
    }
}

/// Parabolic airborne jump trajectory launched by a [`crate::FloorFeature::SpringPad`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JumpArc {
    from: SubPos,
    to: SubPos,
    elapsed_ms: u16,
    duration_ms: u16,
}

impl JumpArc {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(from: SubPos, to: SubPos) -> Self {
        Self {
            from,
            to,
            elapsed_ms: 0,
            duration_ms: JUMP_DURATION_MS,
        }
    }

    /// Interpolated ground position along the jump path.
    #[must_use]
    pub const fn current_pos(self) -> SubPos {
        let t = self.elapsed_ms as i32;
        let d = self.duration_ms as i32;
        if d <= 0 {
            return self.to;
        }
        SubPos::new(
            self.from.x + ((self.to.x - self.from.x) * t) / d,
            self.from.y + ((self.to.y - self.from.y) * t) / d,
        )
    }

    /// Parabolic vertical lift in logical pixels (`0..=18`).
    #[must_use]
    pub const fn lift_px(self) -> i32 {
        let t = self.elapsed_ms as i32;
        let d = self.duration_ms as i32;
        if d <= 0 {
            return 0;
        }
        (4 * 18 * t * (d - t)) / (d * d)
    }

    fn tick(&mut self, dt_ms: u16) -> bool {
        self.elapsed_ms = self.elapsed_ms.saturating_add(dt_ms);
        self.elapsed_ms >= self.duration_ms
    }
}

/// Encapsulated animation, facing, jump, warp cooldown, and life state (5 cohesive fields).
#[derive(Clone, Copy, Debug)]
struct PlayerMotion {
    walk_phase: Option<u8>,
    life: PlayerLife,
    facing: Direction,
    jump: Option<JumpArc>,
    warp_cooldown_ms: u16,
}

impl PlayerMotion {
    const fn alive() -> Self {
        Self {
            walk_phase: None,
            life: PlayerLife::Alive,
            facing: Direction::Down,
            jump: None,
            warp_cooldown_ms: 0,
        }
    }

    fn advance_walk(&mut self) {
        self.walk_phase = Some(self.walk_phase.map_or(1, |p| p.wrapping_add(1)));
    }

    fn tick_death(&mut self, dt_ms: u16) {
        if let PlayerLife::Dying { remaining_ms } = self.life {
            self.life = if remaining_ms <= dt_ms {
                PlayerLife::Dead
            } else {
                PlayerLife::Dying {
                    remaining_ms: remaining_ms - dt_ms,
                }
            };
        }
    }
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
        Self::spawned_at(id, controller, spawn, PlayerStats::fresh_round(wins))
    }

    /// Spawns player `id` (`0..4`) using stage-specific [`StageRules`].
    #[must_use]
    pub const fn spawned_for_stage(
        id: u8,
        controller: ControllerKind,
        wins: u8,
        rules: StageRules,
    ) -> Self {
        let stats = PlayerStats::fresh_round_with(
            wins,
            rules.start_bombs(),
            rules.start_range(),
            rules.start_speed(),
        );
        Self::spawned_at(id, controller, rules.spawn_for(id), stats)
    }

    const fn spawned_at(
        id: u8,
        controller: ControllerKind,
        spawn: GridPos,
        stats: PlayerStats,
    ) -> Self {
        Self {
            id,
            controller,
            pos: spawn.center_sub(),
            motion: PlayerMotion::alive(),
            stats,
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

    /// Last cardinal direction faced by this player.
    #[must_use]
    pub const fn facing(&self) -> Direction {
        self.motion.facing
    }

    /// Current player stats snapshot.
    #[must_use]
    pub const fn stats(&self) -> PlayerStats {
        self.stats
    }

    /// Inflicts a [`SkullAilment`] for `duration_ms` (tell, don't ask).
    pub fn inflict_ailment(&mut self, ailment: SkullAilment, duration_ms: u16) {
        self.stats.inflict_ailment(ailment, duration_ms);
    }

    /// Current visual life state.
    #[must_use]
    pub const fn life(&self) -> PlayerLife {
        self.motion.life
    }

    /// Returns `true` when walking this tick.
    #[must_use]
    pub const fn is_moving(&self) -> bool {
        self.motion.walk_phase.is_some()
    }

    /// Current walk animation phase counter.
    #[must_use]
    pub const fn walk_phase(&self) -> u8 {
        match self.motion.walk_phase {
            Some(p) => p,
            None => 0,
        }
    }

    /// Returns `true` when alive and participating in the round.
    #[must_use]
    pub const fn is_alive(&self) -> bool {
        matches!(self.motion.life, PlayerLife::Alive)
    }

    /// Returns `true` while airborne on a [`JumpArc`] (immune to flames & tile collisions).
    #[must_use]
    pub const fn is_airborne(&self) -> bool {
        self.motion.jump.is_some()
    }

    /// Parabolic vertical lift in pixels when jumping (`0` on the ground).
    #[must_use]
    pub const fn jump_lift_px(&self) -> i32 {
        match self.motion.jump {
            Some(arc) => arc.lift_px(),
            None => 0,
        }
    }

    /// Remaining warp-pad cooldown in milliseconds.
    #[must_use]
    pub const fn warp_cooldown_ms(&self) -> u16 {
        self.motion.warp_cooldown_ms
    }

    /// Launches this player onto a parabolic [`JumpArc`] toward `dest`.
    pub fn start_jump(&mut self, dest: GridPos) {
        self.motion.jump = Some(JumpArc::new(self.pos, dest.center_sub()));
        self.motion.walk_phase = None;
    }

    /// Teleports this player to `dest` and arms the post-warp cooldown.
    pub fn warp_to(&mut self, dest: GridPos) {
        self.pos = dest.center_sub();
        self.motion.warp_cooldown_ms = WARP_COOLDOWN_MS;
    }

    /// Advances airborne jump trajectory, warp cooldown, and Skull ailment timers.
    pub fn tick_status(&mut self, dt_ms: u16) {
        self.stats.tick_ailment(dt_ms);
        self.motion.warp_cooldown_ms = self.motion.warp_cooldown_ms.saturating_sub(dt_ms);
        if let Some(mut arc) = self.motion.jump {
            let landed = arc.tick(dt_ms);
            self.pos = arc.current_pos();
            self.motion.jump = if landed { None } else { Some(arc) };
        }
    }

    /// Applies one collected [`PowerUpKind`] using `curse_roll` if it is a Skull.
    pub fn collect_powerup_with_roll(&mut self, kind: PowerUpKind, curse_roll: u32) {
        self.stats.apply_powerup_with_roll(kind, curse_roll);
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
        self.motion.walk_phase = None;
    }

    /// Triggers elimination if currently alive and not airborne; returns `true` if newly eliminated.
    pub fn eliminate(&mut self) -> bool {
        if self.is_alive() && !self.is_airborne() {
            self.motion.life = PlayerLife::Dying {
                remaining_ms: DEATH_ANIM_MS,
            };
            self.motion.walk_phase = None;
            true
        } else {
            false
        }
    }

    /// Advances death animation timer by `dt_ms`.
    pub fn tick_death(&mut self, dt_ms: u16) {
        self.motion.tick_death(dt_ms);
    }

    /// Applies passive conveyor-belt drift along `dir` by `amount` sub-units (without changing facing).
    pub fn apply_conveyor_drift<F>(&mut self, dir: Direction, amount: i32, is_blocked: F)
    where
        F: Fn(GridPos) -> bool,
    {
        if !self.is_alive() || self.is_airborne() {
            return;
        }
        let cur = self.pos.tile();
        let ahead_open = cur.step(dir).is_some_and(|next| !is_blocked(next));
        let (dx, dy) = dir.delta();
        if dx != 0 {
            let center_x = (cur.col as i32) * SUB_SCALE + SUB_HALF;
            if ahead_open {
                self.pos.x += i32::from(dx) * amount;
            } else if (dx > 0 && self.pos.x < center_x) || (dx < 0 && self.pos.x > center_x) {
                self.pos.x += (center_x - self.pos.x).clamp(-amount, amount);
            }
        } else {
            let center_y = (cur.row as i32) * SUB_SCALE + SUB_HALF;
            if ahead_open {
                self.pos.y += i32::from(dy) * amount;
            } else if (dy > 0 && self.pos.y < center_y) || (dy < 0 && self.pos.y > center_y) {
                self.pos.y += (center_y - self.pos.y).clamp(-amount, amount);
            }
        }
    }

    /// Resolves a simultaneous `(vert, horiz)` diagonal input into one cardinal direction.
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
        if !self.is_alive() || self.is_airborne() {
            return;
        }
        self.motion.facing = dir;
        let speed = self.stats.step_sub_units();
        let cur = self.pos.tile();
        let ahead_open = cur.step(dir).is_some_and(|next| !is_blocked(next));
        let (dx, dy) = dir.delta();

        if ahead_open {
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
        } else if dx != 0 {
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

        self.motion.advance_walk();
    }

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
            if (slide_col as usize) < MAX_ARENA_COLS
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

    /// Constructs a bomb with a custom remaining `fuse_ms` (for moving/sky-dropped bombs).
    #[must_use]
    pub const fn with_fuse(
        owner: u8,
        pos: GridPos,
        range: u8,
        pass_through_mask: u8,
        fuse_ms: u16,
    ) -> Self {
        Self {
            owner,
            pos,
            fuse_ms,
            range,
            pass_through_mask,
        }
    }

    /// Owning player index (`0..4`, or [`NEUTRAL_BOMB_OWNER`] for Bomb Zone drops).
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

/// Motion mode of a bomb currently travelling outside the stationary [`EffectGrid`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MovingBombKind {
    /// Sliding across the floor (Bomb Kick, Belt Zone conveyor, or Flower Zone lawnmower).
    Sliding {
        dir: Direction,
        speed: i32,
        kicker: u8,
        warp_cooldown_ms: u16,
    },
    /// Punched airborne by [`PowerUpKind::PowerGlove`]; flies over obstacles and wraps edges.
    Airborne {
        dir: Direction,
        cur_tile: GridPos,
        steps_left: u8,
        step_ms: u16,
    },
    /// Falling from outside the arena in [`crate::ArenaDesign::BombZone`].
    SkyDrop { target: GridPos, remaining_ms: u16 },
}

/// Encapsulated bomb temporarily sliding, flying through the air, or dropping from the sky
/// (5 cohesive private fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MovingBomb {
    owner: u8,
    range: u8,
    fuse_ms: u16,
    pos: SubPos,
    kind: MovingBombKind,
}

impl MovingBomb {
    /// Creates a sliding bomb kicked/pushed from `bomb` in `dir`.
    #[must_use]
    pub const fn sliding(bomb: Bomb, dir: Direction, speed: i32, kicker: u8) -> Self {
        Self {
            owner: bomb.owner(),
            range: bomb.range(),
            fuse_ms: bomb.fuse_ms(),
            pos: bomb.pos().center_sub(),
            kind: MovingBombKind::Sliding {
                dir,
                speed,
                kicker,
                warp_cooldown_ms: 0,
            },
        }
    }

    /// Creates an airborne bomb punched by [`PowerUpKind::PowerGlove`].
    #[must_use]
    pub const fn airborne(bomb: Bomb, dir: Direction, steps: u8) -> Self {
        Self {
            owner: bomb.owner(),
            range: bomb.range(),
            fuse_ms: bomb.fuse_ms(),
            pos: bomb.pos().center_sub(),
            kind: MovingBombKind::Airborne {
                dir,
                cur_tile: bomb.pos(),
                steps_left: steps,
                step_ms: 0,
            },
        }
    }

    /// Creates a sky-dropped neutral bomb targeting `target` in [`crate::ArenaDesign::BombZone`].
    #[must_use]
    pub const fn sky_drop(target: GridPos, range: u8) -> Self {
        Self {
            owner: NEUTRAL_BOMB_OWNER,
            range,
            fuse_ms: 1800,
            pos: target.center_sub(),
            kind: MovingBombKind::SkyDrop {
                target,
                remaining_ms: SKY_DROP_DURATION_MS,
            },
        }
    }

    /// Owning player index (`0..4` or [`NEUTRAL_BOMB_OWNER`]).
    #[must_use]
    pub const fn owner(&self) -> u8 {
        self.owner
    }

    /// Blast radius in tiles.
    #[must_use]
    pub const fn range(&self) -> u8 {
        self.range
    }

    /// Remaining fuse in milliseconds.
    #[must_use]
    pub const fn fuse_ms(&self) -> u16 {
        self.fuse_ms
    }

    /// Current sub-tile position.
    #[must_use]
    pub const fn pos(&self) -> SubPos {
        self.pos
    }

    /// Active motion kind.
    #[must_use]
    pub const fn kind(&self) -> MovingBombKind {
        self.kind
    }

    /// Returns `true` when rendered above players (`Airborne` or `SkyDrop`).
    #[must_use]
    pub const fn is_high_layer(&self) -> bool {
        matches!(
            self.kind,
            MovingBombKind::Airborne { .. } | MovingBombKind::SkyDrop { .. }
        )
    }

    /// Returns `true` when `player_id` can stop this sliding bomb with the secondary button.
    #[must_use]
    pub const fn can_be_stopped_by(&self, player_id: u8) -> bool {
        match self.kind {
            MovingBombKind::Sliding { kicker, .. } => {
                kicker == player_id || self.owner == player_id
            }
            _ => false,
        }
    }

    /// Converts this moving bomb back into a stationary [`Bomb`] at `tile`.
    #[must_use]
    pub const fn into_bomb(self, tile: GridPos, pass_mask: u8, fuse_ms: u16) -> Bomb {
        Bomb::with_fuse(self.owner, tile, self.range, pass_mask, fuse_ms)
    }

    /// Returns a copy with decremented fuse and updated `(pos, kind)`.
    #[must_use]
    pub const fn updated(self, fuse_ms: u16, pos: SubPos, kind: MovingBombKind) -> Self {
        Self {
            owner: self.owner,
            range: self.range,
            fuse_ms,
            pos,
            kind,
        }
    }
}

/// Fixed-size zero-heap pool of active [`MovingBomb`]s.
#[derive(Clone, Copy, Debug)]
pub struct MovingBombPool {
    slots: [Option<MovingBomb>; MAX_MOVING_BOMBS],
}

impl MovingBombPool {
    /// Empty pool.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            slots: [None; MAX_MOVING_BOMBS],
        }
    }

    /// Inserts a moving bomb into the first free slot; returns `true` on success.
    pub fn push(&mut self, bomb: MovingBomb) -> bool {
        for slot in &mut self.slots {
            if slot.is_none() {
                *slot = Some(bomb);
                return true;
            }
        }
        false
    }

    /// Reads slot `idx`.
    #[must_use]
    pub const fn get(&self, idx: usize) -> Option<MovingBomb> {
        self.slots[idx]
    }

    /// Replaces slot `idx` with `bomb` (or clears it when `None`).
    pub fn set_at(&mut self, idx: usize, bomb: Option<MovingBomb>) {
        self.slots[idx] = bomb;
    }

    /// Counts active moving bombs owned by `owner`.
    #[must_use]
    pub fn active_for(&self, owner: u8) -> u8 {
        let mut count = 0u8;
        for b in self.slots.iter().flatten() {
            if b.owner() == owner {
                count += 1;
            }
        }
        count
    }

    /// Read-only slice of all slots.
    #[must_use]
    pub const fn slots(&self) -> &[Option<MovingBomb>; MAX_MOVING_BOMBS] {
        &self.slots
    }
}

/// Autonomous patrolling lawnmower in [`crate::ArenaDesign::FlowerZone`] that shoves bombs
/// (2 cohesive private fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lawnmower {
    pos: SubPos,
    dir: Direction,
}

impl Lawnmower {
    /// Creates a lawnmower patrolling horizontally along `row`.
    #[must_use]
    pub const fn new(col: u8, row: u8, dir: Direction) -> Self {
        Self {
            pos: GridPos::new(col, row).center_sub(),
            dir,
        }
    }

    /// Current fixed-point sub-tile position.
    #[must_use]
    pub const fn pos(&self) -> SubPos {
        self.pos
    }

    /// Current patrol direction (`Left` or `Right`).
    #[must_use]
    pub const fn dir(&self) -> Direction {
        self.dir
    }

    /// Current tile occupied by this lawnmower.
    #[must_use]
    pub const fn tile(&self) -> GridPos {
        self.pos.tile()
    }

    /// Advances the lawnmower one tick, bouncing cleanly off the inner arena borders for `cols`.
    pub fn step(&mut self, cols: u8) {
        let (dx, _) = self.dir.delta();
        self.pos.x += i32::from(dx) * 3;
        let min_x = SUB_SCALE + SUB_HALF;
        let max_x = ((cols as i32) - 2) * SUB_SCALE + SUB_HALF;
        if self.pos.x <= min_x {
            self.pos.x = min_x;
            self.dir = Direction::Right;
        } else if self.pos.x >= max_x {
            self.pos.x = max_x;
            self.dir = Direction::Left;
        }
    }
}

/// Drifting circular spotlight in [`crate::ArenaDesign::LightZone`] (5 private fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spotlight {
    x: i32,
    y: i32,
    vx: i32,
    vy: i32,
    radius_sq: i32,
}

impl Spotlight {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(x: i32, y: i32, vx: i32, vy: i32, radius: i32) -> Self {
        Self {
            x,
            y,
            vx,
            vy,
            radius_sq: radius * radius,
        }
    }

    /// Advances the spotlight and bounces cleanly off interior arena bounds.
    pub fn step(&mut self, min_x: i32, max_x: i32, min_y: i32, max_y: i32) {
        self.x += self.vx;
        self.y += self.vy;
        if self.x <= min_x || self.x >= max_x {
            self.vx = -self.vx;
            self.x = self.x.clamp(min_x, max_x);
        }
        if self.y <= min_y || self.y >= max_y {
            self.vy = -self.vy;
            self.y = self.y.clamp(min_y, max_y);
        }
    }

    /// Illumination level at pixel `(px, py)`: `2` = full light, `1` = penumbra, `0` = dark.
    #[must_use]
    pub const fn illumination_at(&self, px: i32, py: i32) -> u8 {
        let dx = px - self.x;
        let dy = py - self.y;
        let d2 = dx * dx + dy * dy;
        if d2 <= self.radius_sq {
            2
        } else if d2 <= self.radius_sq + 1400 {
            1
        } else {
            0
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

/// Encapsulated crumble animation where a soft block was just destroyed (1 cohesive field).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crumble {
    remaining_ms: u16,
}

impl Crumble {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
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

impl Default for Crumble {
    fn default() -> Self {
        Self::new()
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

    /// Places `bomb` on `bomb.pos` if the tile has no active bomb or flame.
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
        self.cells[pos.index()] = CellEffect::Crumble(Crumble::new());
    }

    /// Clears any active bomb, flame, or crumble animation at `pos`.
    pub fn clear_at(&mut self, pos: GridPos) {
        self.cells[pos.index()] = CellEffect::Empty;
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
