//! Deterministic, zero-heap 4-player SNES Bomber Badger simulation engine ([`BomberBadgerSession`])
//! supporting all 12 Battle Stages, moving bombs, Bomb Kick, Power Glove, and Skull ailments.

use badger_abi::{AudioSource, LanguageTag};
use badger_compositor::{
    AppInput, ArcadeGame, GamepadState, TickEffect, UiFault, UiTree, UiTreeSource, MAX_GAMEPADS,
};

use crate::ai::CpuBrain;
use crate::arena::{
    warp_pad_positions, ArenaDesign, ArenaMap, ArenaSize, Direction, FloorFeature, GridPos,
    PowerUpKind, SpiralCloser, Tile, ARENA_CELLS, MAX_ARENA_COLS, TILE_SIZE, WARP_PAD_COUNT,
};
use crate::entity::{
    Bomb, CellEffect, ControllerKind, EffectGrid, Flame, FlameKind, Lawnmower, MovingBomb,
    MovingBombKind, MovingBombPool, Player, SkullAilment, Spotlight, AILMENT_DURATION_MS,
    BELT_SLIDE_SPEED, KICK_SLIDE_SPEED, MAX_DETONATIONS, MAX_MOVING_BOMBS, MAX_PLAYERS,
    WARP_COOLDOWN_MS,
};
use crate::sound::{BomberBadgerSynth, SoundToggle};
use crate::ui::BomberBadgerUi;

/// Fixed simulation step period in milliseconds (40 Hz smooth SNES pacing).
pub const STEP_INTERVAL_MS: u64 = 25;
/// Round countdown duration in milliseconds (2:00 = 120 seconds).
pub const ROUND_DURATION_MS: u32 = 120_000;
/// Remaining round time in milliseconds when `Hurry Up` triggers (40 seconds left).
pub const HURRY_UP_TRIGGER_MS: u32 = 40_000;
/// Duration in milliseconds that the `Hurry Up` banner is briefly displayed.
pub const HURRY_UP_BANNER_MS: u32 = 2_000;
/// Remaining round time in milliseconds when spiral border closing begins (after the banner).
pub const SPIRAL_CLOSE_START_MS: u32 = HURRY_UP_TRIGGER_MS - HURRY_UP_BANNER_MS;
/// Duration in milliseconds over which all interior tiles are sealed (completes at 1.0 s left).
const SPIRAL_CLOSE_DURATION_MS: u32 = SPIRAL_CLOSE_START_MS - 1_000;
/// Deterministic initial arena seed for round 1 and setup previews.
const INITIAL_ARENA_SEED: u32 = 0xB0BB_0001;
/// Grace window after `<= 1` player remains alive so simultaneous KOs count as a Draw.
const ROUND_FINISH_GRACE_MS: u16 = 600;
/// Keyboard movement hold window (ms) so tap-and-hold auto-repeat glides cleanly without key-up.
const KBD_HOLD_MS: u16 = 210;
/// Flower Zone regrowth delay in 100 ms units (`85` = 8.5 seconds).
const FLOWER_REGROW_TICKS: u8 = 85;
/// Initial Bomb Zone sky-drop interval in milliseconds.
const BOMB_DROP_INTERVAL_MS: u16 = 2600;
/// Airborne Power Glove step duration in milliseconds per tile.
const AIRBORNE_STEP_MS: u16 = 100;
/// Default number of tiles a Power Glove punch flies before attempting to land.
const POWER_GLOVE_FLY_TILES: u8 = 3;

/// Minimum selectable wins needed to win a match.
pub const MIN_TARGET_WINS: u8 = 1;
/// Maximum selectable wins needed to win a match.
pub const MAX_TARGET_WINS: u8 = 9;
/// Default wins needed to win a match.
pub const DEFAULT_TARGET_WINS: u8 = 3;
/// Duration in milliseconds for the match winner figure to slide in from the right to the center.
pub const WINNER_SLIDE_MS: u32 = 1200;

/// Tactile button action IDs emitted by [`BomberBadgerUi`].
pub const ACTION_START_PAUSE: u16 = 1;
pub const ACTION_NEXT_ROUND: u16 = 2;
pub const ACTION_RESET_MATCH: u16 = 3;
pub const ACTION_TOGGLE_MUTE: u16 = 4;
pub const ACTION_DESIGN_NEXT: u16 = 5;
pub const ACTION_WINS_DEC: u16 = 6;
pub const ACTION_WINS_INC: u16 = 7;
pub const ACTION_SHOW_ITEMS: u16 = 8;

/// Focused option row inside the pre-match setup modal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupField {
    Design,
    TargetWins,
    Items,
}

impl SetupField {
    /// Moves focus to the next row in the setup modal (wrapping around).
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Design => Self::TargetWins,
            Self::TargetWins => Self::Items,
            Self::Items => Self::Design,
        }
    }

    /// Moves focus to the previous row in the setup modal (wrapping around).
    #[must_use]
    pub const fn prev(self) -> Self {
        match self {
            Self::Design => Self::Items,
            Self::TargetWins => Self::Design,
            Self::Items => Self::TargetWins,
        }
    }

    /// Zero-based modal row index (`0`, `1`, or `2`).
    #[must_use]
    pub const fn row_index(self) -> u8 {
        match self {
            Self::Design => 0,
            Self::TargetWins => 1,
            Self::Items => 2,
        }
    }
}

/// High-level match & round lifecycle phase.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GamePhase {
    /// Pre-match setup modal: select stage, max wins, or open the items guide before starting.
    Setup {
        focus: SetupField,
    },
    /// Read-only reference modal listing all Bomber Badger items and their descriptions.
    Items,
    Playing,
    Paused,
    RoundOver {
        winner: Option<u8>,
    },
    /// Match finished: `winner` reached `target_wins` and enters from the right as a large figure.
    MatchOver {
        winner: u8,
        anim_ms: u32,
    },
}

/// Stage-specific dynamic runtime state (zero-heap, `Copy`, mutated in-place by reference).
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Copy, Debug)]
enum StageRuntime {
    None,
    /// Stage 3: periodic sky-dropped bombs.
    BombZone {
        drop_cooldown_ms: u16,
    },
    /// Stage 8: regrowing flower soft blocks (in 100 ms units) + 2 patrolling lawnmowers.
    FlowerZone {
        regrow_ticks: [u8; ARENA_CELLS],
        accum_ms: u16,
        mowers: [Lawnmower; 2],
    },
    /// Stage 9: 3 drifting circular spotlights illuminating a darkened cavern.
    LightZone {
        spots: [Spotlight; 3],
    },
}

impl StageRuntime {
    const fn for_design(design: ArenaDesign, size: ArenaSize) -> Self {
        match design {
            ArenaDesign::BombZone => Self::BombZone {
                drop_cooldown_ms: 1800,
            },
            ArenaDesign::FlowerZone => Self::FlowerZone {
                regrow_ticks: [0; ARENA_CELLS],
                accum_ms: 0,
                mowers: [
                    Lawnmower::new(1, 5, Direction::Right),
                    Lawnmower::new(size.cols() - 2, 7, Direction::Left),
                ],
            },
            ArenaDesign::LightZone => {
                let w = size.surface_width() as i32;
                let h = size.surface_height() as i32;
                Self::LightZone {
                    spots: [
                        Spotlight::new(w / 4, h / 4, 2, 1, 46),
                        Spotlight::new((w * 3) / 4, (h * 3) / 4, -2, -1, 46),
                        Spotlight::new(w / 2, h / 2, 1, -2, 42),
                    ],
                }
            }
            _ => Self::None,
        }
    }
}

/// Per-round dynamic stage runtime paired with the sudden-death [`SpiralCloser`] (2 fields).
#[derive(Clone, Copy, Debug)]
struct ArenaDynamics {
    stage: StageRuntime,
    closer: SpiralCloser,
}

impl ArenaDynamics {
    const fn for_stage(design: ArenaDesign, size: ArenaSize) -> Self {
        Self {
            stage: StageRuntime::for_design(design, size),
            closer: SpiralCloser::for_size(size),
        }
    }

    const fn is_spiral_complete(&self) -> bool {
        self.closer.is_complete()
    }

    fn next_spiral_tile(&mut self, round_ms_left: u32) -> Option<GridPos> {
        if round_ms_left > SPIRAL_CLOSE_START_MS {
            return None;
        }
        let elapsed = SPIRAL_CLOSE_START_MS - round_ms_left;
        self.closer.next_due(elapsed, SPIRAL_CLOSE_DURATION_MS)
    }

    fn clear_flower_regrow(&mut self, pos: GridPos) {
        if let StageRuntime::FlowerZone {
            ref mut regrow_ticks,
            ..
        } = self.stage
        {
            regrow_ticks[pos.index()] = 0;
        }
    }
}

/// Complete arena simulation state (5 cohesive fields, O(1) effect grid + moving bombs + dynamics).
#[derive(Clone, Copy, Debug)]
struct ArenaWorld {
    map: ArenaMap,
    players: [Player; MAX_PLAYERS],
    effects: EffectGrid,
    moving: MovingBombPool,
    dynamics: ArenaDynamics,
}

impl ArenaWorld {
    fn new(
        design: ArenaDesign,
        size: ArenaSize,
        seed: u32,
        connected_gamepads: u8,
        wins: [u8; MAX_PLAYERS],
    ) -> Self {
        let rules = design.rules_for(size);
        let mut players = [
            Player::spawned_for_stage(0, ControllerKind::Cpu, wins[0], rules),
            Player::spawned_for_stage(1, ControllerKind::Cpu, wins[1], rules),
            Player::spawned_for_stage(2, ControllerKind::Cpu, wins[2], rules),
            Player::spawned_for_stage(3, ControllerKind::Cpu, wins[3], rules),
        ];
        Self::assign_controllers(&mut players, connected_gamepads);
        Self {
            map: ArenaMap::generate_with_size(design, size, seed),
            players,
            effects: EffectGrid::empty(),
            moving: MovingBombPool::empty(),
            dynamics: ArenaDynamics::for_stage(design, size),
        }
    }

    fn assign_controllers(players: &mut [Player; MAX_PLAYERS], connected_gamepads: u8) {
        let mask = connected_gamepads & 0x0F;
        for (i, player) in players.iter_mut().enumerate() {
            let kind = if (mask & (1u8 << i)) != 0 {
                ControllerKind::Gamepad(i as u8)
            } else if mask == 0 && i == 0 {
                ControllerKind::Keyboard
            } else {
                ControllerKind::Cpu
            };
            player.assign_controller(kind);
        }
    }

    fn is_blocked_for(&self, player_id: u8, pos: GridPos) -> bool {
        !self.map.tile(pos).is_walkable() || self.effects.bomb_blocks_player(pos, player_id)
    }

    fn is_occupied_by_alive_player(&self, pos: GridPos) -> bool {
        self.players
            .iter()
            .any(|p| p.is_alive() && !p.is_airborne() && p.tile() == pos)
    }

    fn pass_mask_at(&self, tile: GridPos) -> u8 {
        let mut mask = 0u8;
        for (idx, p) in self.players.iter().enumerate() {
            if p.is_alive() && !p.is_airborne() && p.tile() == tile {
                mask |= 1u8 << idx;
            }
        }
        mask
    }

    fn place_bomb(&mut self, owner: u8) -> bool {
        let player = self.players[owner as usize];
        if !player.is_alive()
            || player.is_airborne()
            || player.stats().ailment_kind() == Some(SkullAilment::NoBombs)
        {
            return false;
        }
        let pos = player.tile();
        let active = self.effects.active_bombs_for(owner) + self.moving.active_for(owner);
        if active >= player.stats().max_bombs() || self.effects.has_bomb_at(pos) {
            return false;
        }
        let pass_mask = self.pass_mask_at(pos);
        self.effects.place_bomb(Bomb::new(
            owner,
            pos,
            player.stats().flame_range(),
            pass_mask,
        ))
    }

    /// Atomically lifts a stationary bomb at `pos` into `self.moving`, rolling back if the pool is full.
    fn launch_bomb(&mut self, pos: GridPos, make: impl FnOnce(Bomb) -> MovingBomb) -> bool {
        let Some(bomb) = self.effects.take_bomb(pos) else {
            return false;
        };
        if self.moving.push(make(bomb)) {
            true
        } else {
            let _ = self.effects.place_bomb(bomb);
            false
        }
    }

    /// Attempts to kick a blocking bomb at `target` in `dir` when `kicker` has `BombKick`.
    fn try_kick_bomb(&mut self, kicker: u8, target: GridPos, dir: Direction) -> bool {
        if !self.players[kicker as usize].stats().can_kick()
            || !self.effects.bomb_blocks_player(target, kicker)
        {
            return false;
        }
        let Some(next) = target.step(dir) else {
            return false;
        };
        if !self.map.tile(next).is_walkable()
            || self.effects.has_bomb_at(next)
            || self.is_occupied_by_alive_player(next)
        {
            return false;
        }
        self.launch_bomb(target, |b| {
            MovingBomb::sliding(b, dir, KICK_SLIDE_SPEED, kicker)
        })
    }

    /// Secondary action (`B2/B4` or `E`): stops any sliding bomb kicked/owned by `player_id`, or
    /// punches a bomb under/ahead of `player_id` with [`PowerUpKind::PowerGlove`].
    fn try_secondary_action(&mut self, player_id: u8) -> bool {
        let player = self.players[player_id as usize];
        if !player.is_alive() || player.is_airborne() {
            return false;
        }

        // 1. Stop any sliding bomb kicked or owned by this player.
        let mut stopped_any = false;
        for idx in 0..MAX_MOVING_BOMBS {
            let Some(mb) = self.moving.get(idx) else {
                continue;
            };
            if mb.can_be_stopped_by(player_id) {
                let tile = mb.pos().tile();
                if self.map.tile(tile).is_walkable() && !self.effects.has_bomb_at(tile) {
                    let pass_mask = self.pass_mask_at(tile);
                    let _ = self
                        .effects
                        .place_bomb(mb.into_bomb(tile, pass_mask, mb.fuse_ms()));
                    self.moving.set_at(idx, None);
                    stopped_any = true;
                }
            }
        }
        if stopped_any {
            return true;
        }

        // 2. Power Glove punch: launch a bomb on player's tile (or 1 tile ahead) airborne!
        if !player.stats().can_punch() {
            return false;
        }
        let dir = player.facing();
        for cand in [Some(player.tile()), player.tile().step(dir)]
            .into_iter()
            .flatten()
        {
            if self.launch_bomb(cand, |b| {
                MovingBomb::airborne(b, dir, POWER_GLOVE_FLY_TILES)
            }) {
                return true;
            }
        }
        false
    }

    /// Picks a deterministic pseudo-random safe walkable tile for Jump Zone / Bomb Zone.
    fn pick_random_open_tile(&self, seed: u32, avoid_players: bool) -> Option<GridPos> {
        let cols = self.map.cols() as usize;
        let rows = self.map.rows() as usize;
        let mut open_count = 0u16;
        for row in 1..(rows - 1) {
            for col in 1..(cols - 1) {
                if self.is_open_landing_tile(GridPos::new(col as u8, row as u8), avoid_players) {
                    open_count += 1;
                }
            }
        }
        if open_count == 0 {
            return None;
        }
        let target_idx = (seed % u32::from(open_count)) as u16;
        let mut seen = 0u16;
        for row in 1..(rows - 1) {
            for col in 1..(cols - 1) {
                let pos = GridPos::new(col as u8, row as u8);
                if self.is_open_landing_tile(pos, avoid_players) {
                    if seen == target_idx {
                        return Some(pos);
                    }
                    seen += 1;
                }
            }
        }
        None
    }

    fn is_open_landing_tile(&self, pos: GridPos, avoid_players: bool) -> bool {
        if !self.map.tile(pos).is_walkable()
            || self.effects.has_bomb_at(pos)
            || self.effects.has_flame_at(pos)
            || matches!(self.map.feature(pos), FloorFeature::SpringPad)
        {
            return false;
        }
        !avoid_players || !self.is_occupied_by_alive_player(pos)
    }

    /// Picks the next available Warp Zone pad in cyclic order `(pad_id + 1) % 5`.
    fn next_warp_destination(&self, pad_id: u8) -> GridPos {
        let pads = warp_pad_positions(self.map.size());
        for offset in 1..=WARP_PAD_COUNT {
            let dest = pads[(usize::from(pad_id) + offset) % WARP_PAD_COUNT];
            if !self.effects.has_flame_at(dest) && !self.effects.has_bomb_at(dest) {
                return dest;
            }
        }
        pads[(usize::from(pad_id) + 1) % WARP_PAD_COUNT]
    }

    /// Picks up stationary bombs sitting on Belt Zone conveyor tiles without scanning empty cells.
    fn sweep_conveyor_bombs(&mut self) {
        if self.map.design() != ArenaDesign::BeltZone {
            return;
        }
        let mut to_launch = [(GridPos::default(), Direction::Up); MAX_MOVING_BOMBS];
        let mut count = 0usize;
        for &cell in self.effects.cells() {
            let CellEffect::Bomb(bomb) = cell else {
                continue;
            };
            let pos = bomb.pos();
            if let FloorFeature::Conveyor(dir) = self.map.feature(pos) {
                if let Some(next) = pos.step(dir) {
                    if self.map.tile(next).is_walkable()
                        && !self.effects.has_bomb_at(next)
                        && !self.is_occupied_by_alive_player(next)
                        && count < MAX_MOVING_BOMBS
                    {
                        to_launch[count] = (pos, dir);
                        count += 1;
                    }
                }
            }
        }
        for &(pos, dir) in &to_launch[..count] {
            let _ = self.launch_bomb(pos, |b| {
                MovingBomb::sliding(b, dir, BELT_SLIDE_SPEED, b.owner())
            });
        }
    }

    /// Advances all sliding, airborne, and sky-drop bombs in `self.moving`.
    fn tick_moving_bombs(
        &mut self,
        dt_ms: u16,
        detonations: &mut [GridPos; MAX_DETONATIONS],
        mut det_count: usize,
    ) -> usize {
        self.sweep_conveyor_bombs();
        for idx in 0..MAX_MOVING_BOMBS {
            let Some(mb) = self.moving.get(idx) else {
                continue;
            };
            let (next_slot, exploded_tile) = match mb.kind() {
                MovingBombKind::SkyDrop {
                    target,
                    remaining_ms,
                } => (self.step_sky_drop(mb, target, remaining_ms, dt_ms), None),
                MovingBombKind::Sliding {
                    dir,
                    speed,
                    kicker,
                    warp_cooldown_ms,
                } => self.step_sliding_bomb(mb, dir, speed, kicker, warp_cooldown_ms, dt_ms),
                MovingBombKind::Airborne {
                    dir,
                    cur_tile,
                    steps_left,
                    step_ms,
                } => (
                    self.step_airborne_bomb(mb, dir, cur_tile, steps_left, step_ms, dt_ms),
                    None,
                ),
            };
            self.moving.set_at(idx, next_slot);
            if let Some(pos) = exploded_tile {
                if det_count < detonations.len() {
                    detonations[det_count] = pos;
                    det_count += 1;
                }
            }
        }
        det_count
    }

    fn step_sky_drop(
        &mut self,
        mb: MovingBomb,
        target: GridPos,
        remaining_ms: u16,
        dt_ms: u16,
    ) -> Option<MovingBomb> {
        if remaining_ms <= dt_ms {
            if self.map.tile(target).is_walkable() {
                let pass_mask = self.pass_mask_at(target);
                let _ = self
                    .effects
                    .place_bomb(mb.into_bomb(target, pass_mask, mb.fuse_ms()));
            }
            None
        } else {
            Some(mb.updated(
                mb.fuse_ms(),
                mb.pos(),
                MovingBombKind::SkyDrop {
                    target,
                    remaining_ms: remaining_ms - dt_ms,
                },
            ))
        }
    }

    fn step_sliding_bomb(
        &mut self,
        mb: MovingBomb,
        mut dir: Direction,
        speed: i32,
        kicker: u8,
        warp_cooldown_ms: u16,
        dt_ms: u16,
    ) -> (Option<MovingBomb>, Option<GridPos>) {
        let fuse_ms = mb.fuse_ms().saturating_sub(dt_ms);
        let pos = mb.pos();
        let cur_tile = pos.tile();
        let next_warp_cd = warp_cooldown_ms.saturating_sub(dt_ms);

        // Detonate immediately if fuse expired or bomb slid into an active flame.
        if fuse_ms == 0 || self.effects.has_flame_at(cur_tile) {
            let pass_mask = self.pass_mask_at(cur_tile);
            let _ = self
                .effects
                .place_bomb(mb.into_bomb(cur_tile, pass_mask, 0));
            return (None, Some(cur_tile));
        }

        // Redirect around Belt Zone conveyor corners when crossing tile center.
        let centered = pos.offset_x().abs() <= speed && pos.offset_y().abs() <= speed;
        if centered {
            if let FloorFeature::Conveyor(belt_dir) = self.map.feature(cur_tile) {
                dir = belt_dir;
            } else if next_warp_cd == 0 {
                if let FloorFeature::WarpPad(pad_id) = self.map.feature(cur_tile) {
                    let dest = self.next_warp_destination(pad_id);
                    return (
                        Some(mb.updated(
                            fuse_ms,
                            dest.center_sub(),
                            MovingBombKind::Sliding {
                                dir,
                                speed,
                                kicker,
                                warp_cooldown_ms: WARP_COOLDOWN_MS,
                            },
                        )),
                        None,
                    );
                }
            }
        }

        let (dx, dy) = dir.delta();
        let next_pos =
            crate::arena::SubPos::new(pos.x + i32::from(dx) * speed, pos.y + i32::from(dy) * speed);
        let center = cur_tile.center_sub();
        let past_center = (dx > 0 && next_pos.x > center.x)
            || (dx < 0 && next_pos.x < center.x)
            || (dy > 0 && next_pos.y > center.y)
            || (dy < 0 && next_pos.y < center.y);

        let blocked_ahead = cur_tile.step(dir).is_none_or(|nt| {
            !self.map.tile(nt).is_walkable()
                || self.effects.has_bomb_at(nt)
                || self.is_occupied_by_alive_player(nt)
        });

        if past_center && blocked_ahead {
            let pass_mask = self.pass_mask_at(cur_tile);
            let _ = self
                .effects
                .place_bomb(mb.into_bomb(cur_tile, pass_mask, fuse_ms));
            (None, None)
        } else {
            (
                Some(mb.updated(
                    fuse_ms,
                    next_pos,
                    MovingBombKind::Sliding {
                        dir,
                        speed,
                        kicker,
                        warp_cooldown_ms: next_warp_cd,
                    },
                )),
                None,
            )
        }
    }

    fn step_airborne_bomb(
        &mut self,
        mb: MovingBomb,
        dir: Direction,
        mut cur_tile: GridPos,
        mut steps_left: u8,
        mut step_ms: u16,
        dt_ms: u16,
    ) -> Option<MovingBomb> {
        step_ms = step_ms.saturating_add(dt_ms);
        if step_ms >= AIRBORNE_STEP_MS {
            step_ms -= AIRBORNE_STEP_MS;
            cur_tile = cur_tile.step_wrapped_interior_in(dir, self.map.size());
            steps_left = steps_left.saturating_sub(1);
            if steps_left == 0 {
                if self.dynamics.is_spiral_complete() {
                    return None;
                }
                let can_land = self.map.tile(cur_tile).is_walkable()
                    && !self.effects.has_bomb_at(cur_tile)
                    && !self.is_occupied_by_alive_player(cur_tile);
                if can_land {
                    let pass_mask = self.pass_mask_at(cur_tile);
                    let _ =
                        self.effects
                            .place_bomb(mb.into_bomb(cur_tile, pass_mask, mb.fuse_ms()));
                    return None;
                }
                steps_left = 1; // bounce 1 tile further (wrapping screen edges)
            }
        }
        Some(mb.updated(
            mb.fuse_ms(),
            cur_tile.center_sub(),
            MovingBombKind::Airborne {
                dir,
                cur_tile,
                steps_left,
                step_ms,
            },
        ))
    }

    /// Advances stage-specific runtime gimmicks in-place without copying large arrays on the stack.
    fn tick_stage_runtime(&mut self, dt_ms: u16, ticks: u32, round_ms_left: u32) {
        match &mut self.dynamics.stage {
            StageRuntime::None => {}
            StageRuntime::BombZone { drop_cooldown_ms } => {
                if *drop_cooldown_ms > dt_ms {
                    *drop_cooldown_ms -= dt_ms;
                    return;
                }
                *drop_cooldown_ms = if round_ms_left < 45_000 {
                    1600
                } else {
                    BOMB_DROP_INTERVAL_MS
                };
                let seed = ticks.wrapping_mul(0x9E37_79B9) ^ round_ms_left;
                if let Some(target) = self.pick_random_open_tile(seed, false) {
                    let range = 2 + ((seed >> 4) % 2) as u8;
                    let _ = self.moving.push(MovingBomb::sky_drop(target, range));
                }
            }
            StageRuntime::FlowerZone { .. } => self.tick_flower_zone(dt_ms),
            StageRuntime::LightZone { spots } => {
                let margin = TILE_SIZE as i32;
                let max_x = (self.map.size().surface_width() as i32) - margin;
                let max_y = (self.map.size().surface_height() as i32) - margin;
                for spot in spots.iter_mut() {
                    spot.step(margin, max_x, margin, max_y);
                }
            }
        }
    }

    fn tick_flower_zone(&mut self, dt_ms: u16) {
        let mut mowed_tiles = [None; 2];
        let mut mowed_bombs = [None; 2];

        if let StageRuntime::FlowerZone {
            regrow_ticks,
            accum_ms,
            mowers,
        } = &mut self.dynamics.stage
        {
            // 1. Tick flower regrowth timers every 100 ms.
            *accum_ms = accum_ms.saturating_add(dt_ms);
            if *accum_ms >= 100 {
                *accum_ms -= 100;
                for (idx, timer) in regrow_ticks.iter_mut().enumerate() {
                    if *timer > 1 {
                        *timer -= 1;
                    } else if *timer == 1 {
                        let pos = GridPos::new(
                            (idx % MAX_ARENA_COLS) as u8,
                            (idx / MAX_ARENA_COLS) as u8,
                        );
                        let busy = self.effects.has_bomb_at(pos)
                            || self.effects.has_flame_at(pos)
                            || self.map.item(pos).is_some()
                            || self
                                .players
                                .iter()
                                .any(|p| p.is_alive() && !p.is_airborne() && p.tile() == pos)
                            || mowers.iter().any(|m| m.tile() == pos);
                        if !busy {
                            self.map.restore_soft_block(pos);
                            *timer = 0;
                        } else {
                            *timer = 5;
                        }
                    }
                }
            }

            // 2. Step patrolling lawnmowers and record trimmed flowers / bumped bombs.
            let cols = self.map.cols();
            for (slot, mower) in mowers.iter_mut().enumerate() {
                mower.step(cols);
                let tile = mower.tile();
                if self.map.tile(tile) == Tile::SoftBlock {
                    mowed_tiles[slot] = Some(tile);
                    regrow_ticks[tile.index()] = FLOWER_REGROW_TICKS;
                }
                if self.effects.has_bomb_at(tile) {
                    mowed_bombs[slot] = Some((tile, mower.dir()));
                }
            }
        }

        for tile in mowed_tiles.into_iter().flatten() {
            let _ = self.map.destroy_soft_block(tile);
            self.effects.set_crumble(tile);
        }
        for (tile, dir) in mowed_bombs.into_iter().flatten() {
            let _ = self.launch_bomb(tile, |b| {
                MovingBomb::sliding(b, dir, KICK_SLIDE_SPEED, b.owner())
            });
        }
    }

    /// Iteratively detonates all bombs in `queue[..initial_count]` and any chained bombs.
    fn detonate_queue(
        &mut self,
        queue: &mut [GridPos; MAX_DETONATIONS],
        initial_count: usize,
    ) -> bool {
        let mut head = 0usize;
        let mut tail = initial_count.min(MAX_DETONATIONS);
        let mut any_exploded = false;

        while head < tail {
            let origin = queue[head];
            head += 1;
            let Some(bomb) = self.effects.take_bomb(origin) else {
                continue;
            };
            any_exploded = true;
            self.effects.set_flame(bomb.pos(), FlameKind::Center);
            let _ = self.map.burn_item(bomb.pos());

            for dir in Direction::ALL {
                let mut cur = bomb.pos();
                for step in 1..=bomb.range() {
                    let Some(next) = cur.step(dir) else {
                        break;
                    };
                    match self.map.tile(next) {
                        Tile::BorderWall | Tile::HardPillar => break,
                        Tile::SoftBlock => {
                            if self.map.destroy_soft_block(next) {
                                self.effects.set_crumble(next);
                                if let StageRuntime::FlowerZone {
                                    ref mut regrow_ticks,
                                    ..
                                } = self.dynamics.stage
                                {
                                    regrow_ticks[next.index()] = FLOWER_REGROW_TICKS;
                                }
                            }
                            break;
                        }
                        Tile::Floor => {
                            if self.effects.has_bomb_at(next) {
                                if tail < MAX_DETONATIONS {
                                    queue[tail] = next;
                                    tail += 1;
                                }
                                break;
                            }
                            let is_tip = step == bomb.range();
                            let kind = match (dir, is_tip) {
                                (Direction::Up, true) => FlameKind::TipUp,
                                (Direction::Down, true) => FlameKind::TipDown,
                                (Direction::Left, true) => FlameKind::TipLeft,
                                (Direction::Right, true) => FlameKind::TipRight,
                                (Direction::Up | Direction::Down, false) => FlameKind::Vertical,
                                (Direction::Left | Direction::Right, false) => {
                                    FlameKind::Horizontal
                                }
                            };
                            self.effects.set_flame(next, kind);
                            let _ = self.map.burn_item(next);
                            cur = next;
                        }
                    }
                }
            }
        }
        any_exploded
    }

    /// Spreads active Skull ailments to any other alive grounded player sharing the same tile.
    fn spread_skull_ailments(&mut self) {
        let mut transfers: [Option<(SkullAilment, u16)>; MAX_PLAYERS] = [None; MAX_PLAYERS];

        for (i, &src) in self.players.iter().enumerate() {
            let Some((ailment, rem_ms)) = src.stats().ailment() else {
                continue;
            };
            if !src.is_alive() || src.is_airborne() {
                continue;
            }
            for (j, &dst) in self.players.iter().enumerate() {
                if i != j
                    && dst.is_alive()
                    && !dst.is_airborne()
                    && dst.tile() == src.tile()
                    && dst.stats().ailment().is_none()
                {
                    transfers[j] = Some((ailment, rem_ms.max(AILMENT_DURATION_MS / 2)));
                }
            }
        }

        for (idx, transfer) in transfers.into_iter().enumerate() {
            if let Some((ailment, dur)) = transfer {
                self.players[idx].inflict_ailment(ailment, dur);
            }
        }
    }

    /// Advances sudden-death spiral wall closing after the `Hurry Up` banner finishes.
    fn tick_spiral_closing(&mut self, round_ms_left: u32) {
        while let Some(pos) = self.dynamics.next_spiral_tile(round_ms_left) {
            self.seal_closing_tile(pos);
        }
    }

    /// Seals `pos` into an indestructible border wall, clearing effects and moving bombs on `pos`.
    fn seal_closing_tile(&mut self, pos: GridPos) {
        self.map.seal_border_wall(pos);
        self.effects.clear_at(pos);
        self.dynamics.clear_flower_regrow(pos);
        for idx in 0..MAX_MOVING_BOMBS {
            let Some(mb) = self.moving.get(idx) else {
                continue;
            };
            let hit = match mb.kind() {
                MovingBombKind::SkyDrop { target, .. } => target == pos,
                MovingBombKind::Sliding { .. } => mb.pos().tile() == pos,
                MovingBombKind::Airborne { .. } => false,
            };
            if hit {
                self.moving.set_at(idx, None);
            }
        }
    }

    /// Eliminates every alive grounded player standing on an active flame or crushed by a border wall.
    fn eliminate_burned_players(&mut self) -> bool {
        let mut any_ko = false;
        for player in &mut self.players {
            let tile = player.tile();
            let lethal = self.effects.has_flame_at(tile) || self.map.tile(tile) == Tile::BorderWall;
            if player.is_alive() && !player.is_airborne() && lethal && player.eliminate() {
                any_ko = true;
            }
        }
        any_ko
    }

    /// Returns `(alive_count, last_alive_player_id)`.
    fn alive_summary(&self) -> (u8, Option<u8>) {
        let mut count = 0u8;
        let mut last = None;
        for (idx, p) in self.players.iter().enumerate() {
            if p.is_alive() {
                count += 1;
                last = Some(idx as u8);
            }
        }
        (count, last)
    }
}

/// Live human input buffer across up to 4 connected gamepads + keyboard fallback (5 fields).
#[derive(Clone, Copy, Debug)]
struct InputDeck {
    connected_gamepads: u8,
    pads: [GamepadState; MAX_GAMEPADS],
    pad_preferred_dir: [Option<Direction>; MAX_GAMEPADS],
    kbd_dir: Option<Direction>,
    kbd_hold_ms: u16,
}

impl InputDeck {
    const fn new(connected_gamepads: u8) -> Self {
        Self {
            connected_gamepads: connected_gamepads & 0x0F,
            pads: [
                GamepadState::new(0, 0, 0),
                GamepadState::new(1, 0, 0),
                GamepadState::new(2, 0, 0),
                GamepadState::new(3, 0, 0),
            ],
            pad_preferred_dir: [None; MAX_GAMEPADS],
            kbd_dir: None,
            kbd_hold_ms: 0,
        }
    }

    const fn preserved_for_reset(self) -> Self {
        Self {
            connected_gamepads: self.connected_gamepads,
            pads: self.pads,
            pad_preferred_dir: self.pad_preferred_dir,
            kbd_dir: None,
            kbd_hold_ms: 0,
        }
    }

    fn update_pad_preference(&mut self, pad_id: usize, prev_dirs: u8, new_dirs: u8) {
        let added = new_dirs & !prev_dirs;
        if added != 0 {
            self.pad_preferred_dir[pad_id] = Self::first_dir_in_mask(added);
        } else if new_dirs == 0 {
            self.pad_preferred_dir[pad_id] = None;
        } else if let Some(pref) = self.pad_preferred_dir[pad_id] {
            if (new_dirs & Self::dir_bit(pref)) == 0 {
                self.pad_preferred_dir[pad_id] = Self::first_dir_in_mask(new_dirs);
            }
        }
    }

    const fn dir_bit(dir: Direction) -> u8 {
        match dir {
            Direction::Up => GamepadState::DIR_UP,
            Direction::Down => GamepadState::DIR_DOWN,
            Direction::Left => GamepadState::DIR_LEFT,
            Direction::Right => GamepadState::DIR_RIGHT,
        }
    }

    const fn first_dir_in_mask(mask: u8) -> Option<Direction> {
        if (mask & GamepadState::DIR_UP) != 0 {
            Some(Direction::Up)
        } else if (mask & GamepadState::DIR_DOWN) != 0 {
            Some(Direction::Down)
        } else if (mask & GamepadState::DIR_LEFT) != 0 {
            Some(Direction::Left)
        } else if (mask & GamepadState::DIR_RIGHT) != 0 {
            Some(Direction::Right)
        } else {
            None
        }
    }

    fn direction_for_pad<F>(&self, pad_id: u8, player: &Player, is_blocked: F) -> Option<Direction>
    where
        F: Fn(GridPos) -> bool,
    {
        let idx = pad_id as usize;
        let pad = self.pads.get(idx)?;
        let vert = if pad.up() && !pad.down() {
            Some(Direction::Up)
        } else if pad.down() && !pad.up() {
            Some(Direction::Down)
        } else {
            None
        };
        let horiz = if pad.left() && !pad.right() {
            Some(Direction::Left)
        } else if pad.right() && !pad.left() {
            Some(Direction::Right)
        } else {
            None
        };

        match (vert, horiz) {
            (None, None) => None,
            (Some(v), None) => Some(v),
            (None, Some(h)) => Some(h),
            (Some(v), Some(h)) => {
                player.resolve_diagonal(v, h, self.pad_preferred_dir[idx], is_blocked)
            }
        }
    }

    fn decay_keyboard(&mut self, dt_ms: u16) {
        if self.kbd_hold_ms <= dt_ms {
            self.kbd_hold_ms = 0;
            self.kbd_dir = None;
        } else {
            self.kbd_hold_ms -= dt_ms;
        }
    }
}

/// Monotonic tick clock, round timer, grace timer, and phase (5 cohesive fields).
#[derive(Clone, Copy, Debug)]
struct MatchClock {
    ticks: u32,
    last_ms: Option<u64>,
    round_ms_left: u32,
    finish_grace_ms: Option<u16>,
    phase: GamePhase,
}

impl MatchClock {
    const fn setup() -> Self {
        Self {
            ticks: 0,
            last_ms: None,
            round_ms_left: ROUND_DURATION_MS,
            finish_grace_ms: None,
            phase: GamePhase::Setup {
                focus: SetupField::Design,
            },
        }
    }

    const fn playing() -> Self {
        Self {
            ticks: 0,
            last_ms: None,
            round_ms_left: ROUND_DURATION_MS,
            finish_grace_ms: None,
            phase: GamePhase::Playing,
        }
    }

    fn suspend(&mut self) {
        self.last_ms = None;
    }

    fn steps_due(&mut self, now_ms: u64) -> u64 {
        let Some(prev) = self.last_ms else {
            self.last_ms = Some(now_ms);
            return 1;
        };
        let elapsed = now_ms.saturating_sub(prev);
        let steps = (elapsed / STEP_INTERVAL_MS).min(4);
        if steps > 0 {
            self.last_ms = Some(if elapsed >= STEP_INTERVAL_MS * 4 {
                now_ms
            } else {
                prev.saturating_add(steps * STEP_INTERVAL_MS)
            });
        }
        steps
    }

    fn tick_finish_grace(
        &mut self,
        dt_ms: u16,
        alive_count: u8,
        last_alive: Option<u8>,
    ) -> Option<Option<u8>> {
        if alive_count > 1 {
            return None;
        }
        match self.finish_grace_ms {
            None => {
                self.finish_grace_ms = Some(ROUND_FINISH_GRACE_MS);
                None
            }
            Some(rem) if rem > dt_ms => {
                self.finish_grace_ms = Some(rem - dt_ms);
                None
            }
            Some(_) => {
                self.finish_grace_ms = None;
                self.phase = GamePhase::RoundOver { winner: last_alive };
                Some(last_alive)
            }
        }
    }
}

/// Immutable pre-match rules: selected [`ArenaDesign`], win goal, and locked [`ArenaSize`] (3 fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MatchConfig {
    design: ArenaDesign,
    target_wins: u8,
    size: ArenaSize,
}

impl MatchConfig {
    /// Default match configuration (Stage 1 Normal Zone, first to 3 wins, classic 15×13).
    pub const DEFAULT: Self = Self::new(ArenaDesign::NormalZone, DEFAULT_TARGET_WINS);

    /// Code-free primary constructor (uses [`ArenaSize::CLASSIC`]).
    #[must_use]
    pub const fn new(design: ArenaDesign, target_wins: u8) -> Self {
        Self {
            design,
            target_wins,
            size: ArenaSize::CLASSIC,
        }
    }

    /// Selected [`ArenaDesign`].
    #[must_use]
    pub const fn design(self) -> ArenaDesign {
        self.design
    }

    /// Number of round wins required to win the match (`MIN_TARGET_WINS..=MAX_TARGET_WINS`).
    #[must_use]
    pub const fn target_wins(self) -> u8 {
        self.target_wins
    }

    /// Locked [`ArenaSize`] for this match.
    #[must_use]
    pub const fn size(self) -> ArenaSize {
        self.size
    }

    /// Returns a copy with `design` selected.
    #[must_use]
    pub const fn with_design(self, design: ArenaDesign) -> Self {
        Self {
            design,
            target_wins: self.target_wins,
            size: self.size,
        }
    }

    /// Returns a copy with `size` selected.
    #[must_use]
    pub const fn with_size(self, size: ArenaSize) -> Self {
        Self {
            design: self.design,
            target_wins: self.target_wins,
            size,
        }
    }

    /// Returns a copy with `target_wins` clamped into `MIN_TARGET_WINS..=MAX_TARGET_WINS`.
    #[must_use]
    pub const fn with_target_wins(self, target_wins: u8) -> Self {
        let clamped = if target_wins < MIN_TARGET_WINS {
            MIN_TARGET_WINS
        } else if target_wins > MAX_TARGET_WINS {
            MAX_TARGET_WINS
        } else {
            target_wins
        };
        Self {
            design: self.design,
            target_wins: clamped,
            size: self.size,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct UiSnapshot {
    phase: GamePhase,
    alive_mask: u8,
    controllers: [ControllerKind; MAX_PLAYERS],
    wins: [u8; MAX_PLAYERS],
    config: MatchConfig,
}

#[derive(Clone, Copy, Debug)]
struct SessionMeta {
    language: LanguageTag,
    seed_counter: u32,
    config: MatchConfig,
}

/// Complete, zero-heap 4-player Bomber Badger game session (5 cohesive fields, `Copy`, deterministic).
#[derive(Clone, Copy, Debug)]
pub struct BomberBadgerSession {
    world: ArenaWorld,
    inputs: InputDeck,
    clock: MatchClock,
    synth: BomberBadgerSynth,
    meta: SessionMeta,
}

impl BomberBadgerSession {
    /// Creates a new Bomber Badger session in `language` with `connected_gamepads` bitmask (`0..=0x0F`)
    /// using the classic 15×13 arena size.
    #[must_use]
    pub fn with_language_and_gamepads(language: LanguageTag, connected_gamepads: u8) -> Self {
        Self::with_monitor_size(language, connected_gamepads, 0, 0)
    }

    /// Creates a new Bomber Badger session whose [`ArenaSize`] is chosen dynamically for a monitor
    /// of `screen_w × screen_h` pixels and locked once the match starts.
    #[must_use]
    pub fn with_monitor_size(
        language: LanguageTag,
        connected_gamepads: u8,
        screen_w: u32,
        screen_h: u32,
    ) -> Self {
        let mask = connected_gamepads & 0x0F;
        let size = ArenaSize::for_monitor(screen_w, screen_h);
        let config = MatchConfig::DEFAULT.with_size(size);
        Self {
            world: ArenaWorld::new(
                config.design(),
                config.size(),
                INITIAL_ARENA_SEED,
                mask,
                [0; MAX_PLAYERS],
            ),
            inputs: InputDeck::new(mask),
            clock: MatchClock::setup(),
            synth: BomberBadgerSynth::new(SoundToggle::Enabled),
            meta: SessionMeta {
                language,
                seed_counter: 1,
                config,
            },
        }
    }

    /// Creates a new English Bomber Badger session with 0 connected gamepads (P1 Keyboard, P2-P4 CPU).
    #[must_use]
    pub fn new() -> Self {
        Self::with_language_and_gamepads(LanguageTag::EN, 0)
    }

    /// Active OS UI [`LanguageTag`].
    #[must_use]
    pub const fn language(&self) -> LanguageTag {
        self.meta.language
    }

    /// Updates active OS UI [`LanguageTag`] live without resetting the round.
    pub fn set_language(&mut self, language: LanguageTag) {
        self.meta.language = language;
    }

    /// Synchronizes the bitmask of connected USB controllers.
    pub fn set_connected_gamepads(&mut self, mask: u8) {
        let clamped = mask & 0x0F;
        if self.inputs.connected_gamepads != clamped {
            self.inputs.connected_gamepads = clamped;
            ArenaWorld::assign_controllers(&mut self.world.players, clamped);
        }
    }

    /// Current bitmask of connected USB controllers.
    #[must_use]
    pub const fn connected_gamepads(&self) -> u8 {
        self.inputs.connected_gamepads
    }

    /// Selected [`ArenaDesign`] for the match.
    #[must_use]
    pub const fn arena_design(&self) -> ArenaDesign {
        self.meta.config.design()
    }

    /// Number of wins required to win the match (`MIN_TARGET_WINS..=MAX_TARGET_WINS`).
    #[must_use]
    pub const fn target_wins(&self) -> u8 {
        self.meta.config.target_wins()
    }

    /// Active focused row in the pre-match setup modal (`0` = stage, `1` = max wins).
    #[must_use]
    pub const fn setup_focus(&self) -> u8 {
        match self.clock.phase {
            GamePhase::Setup { focus } => focus.row_index(),
            _ => 0,
        }
    }

    /// Current [`GamePhase`].
    #[must_use]
    pub const fn phase(&self) -> GamePhase {
        self.clock.phase
    }

    /// Remaining round time in milliseconds (`0..=ROUND_DURATION_MS`).
    #[must_use]
    pub const fn round_ms_left(&self) -> u32 {
        self.clock.round_ms_left
    }

    /// Returns `true` while the brief `Hurry Up` banner should be displayed (`38..=40 s` left).
    #[must_use]
    pub const fn is_hurry_up_banner_active(&self) -> bool {
        matches!(self.clock.phase, GamePhase::Playing)
            && self.clock.round_ms_left <= HURRY_UP_TRIGGER_MS
            && self.clock.round_ms_left > SPIRAL_CLOSE_START_MS
    }

    /// Simulation animation tick counter.
    #[must_use]
    pub const fn ticks(&self) -> u32 {
        self.clock.ticks
    }

    /// Returns `true` when Bomber Badger's local sound output is muted.
    #[must_use]
    pub const fn is_sound_muted(&self) -> bool {
        self.synth.toggle().is_muted()
    }

    /// Read-only view of the 15×13 arena map.
    #[must_use]
    pub const fn map(&self) -> &ArenaMap {
        &self.world.map
    }

    /// Read-only view of all 4 players.
    #[must_use]
    pub const fn players(&self) -> &[Player; MAX_PLAYERS] {
        &self.world.players
    }

    /// Read-only view of active sliding, airborne, and sky-drop moving bombs.
    #[must_use]
    pub const fn moving_bombs(&self) -> &[Option<MovingBomb>; MAX_MOVING_BOMBS] {
        self.world.moving.slots()
    }

    /// Read-only view of patrolling lawnmowers when playing [`ArenaDesign::FlowerZone`].
    #[must_use]
    pub const fn lawnmowers(&self) -> Option<&[Lawnmower; 2]> {
        match &self.world.dynamics.stage {
            StageRuntime::FlowerZone { mowers, .. } => Some(mowers),
            _ => None,
        }
    }

    /// Read-only view of moving spotlights when playing [`ArenaDesign::LightZone`].
    #[must_use]
    pub const fn spotlights(&self) -> Option<&[Spotlight; 3]> {
        match &self.world.dynamics.stage {
            StageRuntime::LightZone { spots } => Some(spots),
            _ => None,
        }
    }

    /// Returns `true` when a destroyed flower at `pos` is about to sprout back in `FlowerZone`.
    #[must_use]
    pub const fn flower_sprout_at(&self, pos: GridPos) -> bool {
        match &self.world.dynamics.stage {
            StageRuntime::FlowerZone { regrow_ticks, .. } => {
                let t = regrow_ticks[pos.index()];
                t > 0 && t <= 15
            }
            _ => false,
        }
    }

    /// Returns the O(1) per-tile [`CellEffect`] at `pos`.
    #[must_use]
    pub const fn effect_at(&self, pos: GridPos) -> CellEffect {
        self.world.effects.get(pos)
    }

    /// Returns the active bomb at `pos`, if any (O(1)).
    #[must_use]
    pub const fn bomb_at(&self, pos: GridPos) -> Option<&Bomb> {
        self.world.effects.bomb_at(pos)
    }

    /// Returns the active flame at `pos`, if any (O(1)).
    #[must_use]
    pub const fn flame_at(&self, pos: GridPos) -> Option<&Flame> {
        self.world.effects.flame_at(pos)
    }

    /// Clears the monotonic clock anchor when unfocused or covered by an overlay.
    pub fn suspend_clock(&mut self) {
        self.clock.suspend();
    }

    /// Locked [`ArenaSize`] for this match.
    #[must_use]
    pub const fn arena_size(&self) -> ArenaSize {
        self.meta.config.size()
    }

    /// Logical arena surface width in pixels (`arena_size().surface_width()`).
    #[must_use]
    pub const fn surface_width(&self) -> u32 {
        self.meta.config.size().surface_width()
    }

    /// Logical arena surface height in pixels (`arena_size().surface_height()`).
    #[must_use]
    pub const fn surface_height(&self) -> u32 {
        self.meta.config.size().surface_height()
    }

    /// Selects `design` and refreshes the preview arena when in [`GamePhase::Setup`].
    pub fn select_arena_design(&mut self, design: ArenaDesign) {
        if !matches!(self.clock.phase, GamePhase::Setup { .. }) {
            return;
        }
        self.meta.config = self.meta.config.with_design(design);
        self.world = ArenaWorld::new(
            design,
            self.meta.config.size(),
            INITIAL_ARENA_SEED,
            self.inputs.connected_gamepads,
            [0; MAX_PLAYERS],
        );
    }

    /// Sets the number of round wins needed to win the match (clamped to `1..=9`).
    pub fn set_target_wins(&mut self, target_wins: u8) {
        if !matches!(self.clock.phase, GamePhase::Setup { .. }) {
            return;
        }
        self.meta.config = self.meta.config.with_target_wins(target_wins);
    }

    /// Starts the match from [`GamePhase::Setup`] using the selected stage, target wins, and locked size.
    pub fn start_match(&mut self) {
        self.meta.seed_counter = 1;
        self.world = ArenaWorld::new(
            self.meta.config.design(),
            self.meta.config.size(),
            INITIAL_ARENA_SEED,
            self.inputs.connected_gamepads,
            [0; MAX_PLAYERS],
        );
        self.clock = MatchClock::playing();
        self.synth.silence();
    }

    /// Starts the next round on the **same** selected stage and locked size, preserving cumulative wins.
    pub fn start_next_round(&mut self) {
        if matches!(self.clock.phase, GamePhase::MatchOver { .. }) {
            self.reset_match();
            return;
        }
        let wins = [
            self.world.players[0].stats().wins(),
            self.world.players[1].stats().wins(),
            self.world.players[2].stats().wins(),
            self.world.players[3].stats().wins(),
        ];
        self.meta.seed_counter = self.meta.seed_counter.saturating_add(1);
        let seed = 0xB0BB_0000u32.wrapping_add(self.meta.seed_counter.wrapping_mul(0x9E37_79B9));
        self.world = ArenaWorld::new(
            self.meta.config.design(),
            self.meta.config.size(),
            seed,
            self.inputs.connected_gamepads,
            wins,
        );
        self.clock = MatchClock::playing();
        self.synth.silence();
    }

    /// Resets the entire match (all wins cleared) and returns to the pre-match setup modal.
    pub fn reset_match(&mut self) {
        let preserved_inputs = self.inputs.preserved_for_reset();
        let config = self.meta.config;
        *self = Self {
            world: ArenaWorld::new(
                config.design(),
                config.size(),
                INITIAL_ARENA_SEED,
                preserved_inputs.connected_gamepads,
                [0; MAX_PLAYERS],
            ),
            inputs: preserved_inputs,
            clock: MatchClock::setup(),
            synth: BomberBadgerSynth::new(self.synth.toggle()),
            meta: SessionMeta {
                language: self.meta.language,
                seed_counter: 1,
                config,
            },
        };
    }

    /// Publishes the ADR-001 declarative [`UiTree`] for the Bomber Badger card.
    pub fn ui_tree(&self) -> Result<UiTree, UiFault> {
        BomberBadgerUi::new(self).ui_tree()
    }

    /// Delivers one semantic [`AppInput`]; returns `true` when sidebar/HUD state changed.
    pub fn handle_input(&mut self, input: AppInput) -> bool {
        let in_setup = matches!(self.clock.phase, GamePhase::Setup { .. });
        match input {
            AppInput::Gamepad(state) => self.handle_gamepad(state),
            AppInput::ArrowUp | AppInput::Char('w' | 'W') => self.handle_kbd_move(Direction::Up),
            AppInput::ArrowDown | AppInput::Char('s' | 'S') => {
                self.handle_kbd_move(Direction::Down)
            }
            AppInput::ArrowLeft | AppInput::Char('a' | 'A') => {
                self.handle_kbd_move(Direction::Left)
            }
            AppInput::ArrowRight | AppInput::Char('d' | 'D') => {
                self.handle_kbd_move(Direction::Right)
            }
            AppInput::Char(' ') => self.try_bomb_action(0, true),
            AppInput::Char('e' | 'E') => self.try_secondary_action(0, true),
            AppInput::Enter => self.handle_enter(),
            AppInput::Escape | AppInput::Backspace => self.close_items_guide(),
            AppInput::Action(ACTION_START_PAUSE) => self.toggle_start_pause(),
            AppInput::Char('p' | 'P') => self.toggle_pause(),
            AppInput::Action(ACTION_NEXT_ROUND) => {
                self.start_next_round();
                true
            }
            AppInput::Char('r' | 'R') | AppInput::Action(ACTION_RESET_MATCH) => {
                self.reset_match();
                true
            }
            AppInput::Char('m' | 'M') | AppInput::Action(ACTION_TOGGLE_MUTE) => {
                self.synth.flip_mute();
                true
            }
            AppInput::Action(ACTION_SHOW_ITEMS) => self.toggle_items_guide(),
            AppInput::Action(ACTION_DESIGN_NEXT) if in_setup => {
                self.select_arena_design(self.meta.config.design().next());
                true
            }
            AppInput::Action(ACTION_WINS_DEC) if in_setup => {
                self.set_target_wins(self.meta.config.target_wins().saturating_sub(1));
                true
            }
            AppInput::Action(ACTION_WINS_INC) if in_setup => {
                self.set_target_wins(self.meta.config.target_wins().saturating_add(1));
                true
            }
            _ => false,
        }
    }

    fn handle_setup_dir(&mut self, dir: Direction) -> bool {
        let GamePhase::Setup { focus } = self.clock.phase else {
            return false;
        };
        match dir {
            Direction::Up => {
                self.clock.phase = GamePhase::Setup {
                    focus: focus.prev(),
                };
                true
            }
            Direction::Down => {
                self.clock.phase = GamePhase::Setup {
                    focus: focus.next(),
                };
                true
            }
            Direction::Left => match focus {
                SetupField::Design => {
                    self.select_arena_design(self.meta.config.design().prev());
                    true
                }
                SetupField::TargetWins => {
                    self.set_target_wins(self.meta.config.target_wins().saturating_sub(1));
                    true
                }
                SetupField::Items => false,
            },
            Direction::Right => match focus {
                SetupField::Design => {
                    self.select_arena_design(self.meta.config.design().next());
                    true
                }
                SetupField::TargetWins => {
                    self.set_target_wins(self.meta.config.target_wins().saturating_add(1));
                    true
                }
                SetupField::Items => false,
            },
        }
    }

    fn confirm_setup_selection(&mut self) -> bool {
        match self.clock.phase {
            GamePhase::Setup {
                focus: SetupField::Items,
            } => {
                self.clock.phase = GamePhase::Items;
                true
            }
            GamePhase::Setup { .. } => {
                self.start_match();
                true
            }
            _ => false,
        }
    }

    fn close_items_guide(&mut self) -> bool {
        if self.clock.phase == GamePhase::Items {
            self.clock.phase = GamePhase::Setup {
                focus: SetupField::Items,
            };
            true
        } else {
            false
        }
    }

    fn toggle_items_guide(&mut self) -> bool {
        match self.clock.phase {
            GamePhase::Setup { .. } => {
                self.clock.phase = GamePhase::Items;
                true
            }
            GamePhase::Items => self.close_items_guide(),
            _ => false,
        }
    }

    fn handle_enter(&mut self) -> bool {
        match self.clock.phase {
            GamePhase::Setup { .. } => self.confirm_setup_selection(),
            GamePhase::Items => self.close_items_guide(),
            _ => self.toggle_start_pause(),
        }
    }

    fn handle_kbd_move(&mut self, dir: Direction) -> bool {
        if matches!(self.clock.phase, GamePhase::Setup { .. }) {
            return self.handle_setup_dir(dir);
        }
        if self.clock.phase != GamePhase::Playing {
            return false;
        }
        if self.world.players[0].controller() == ControllerKind::Keyboard {
            self.inputs.kbd_dir = Some(dir);
            self.inputs.kbd_hold_ms = KBD_HOLD_MS;
        }
        false
    }

    fn try_bomb_action(&mut self, player_id: u8, require_keyboard: bool) -> bool {
        match self.clock.phase {
            GamePhase::Setup { .. } => self.confirm_setup_selection(),
            GamePhase::Items => self.close_items_guide(),
            GamePhase::RoundOver { .. } => {
                self.start_next_round();
                true
            }
            GamePhase::MatchOver { anim_ms, .. } => {
                if anim_ms >= WINNER_SLIDE_MS / 2 {
                    self.reset_match();
                    true
                } else {
                    false
                }
            }
            GamePhase::Playing => {
                let allowed = !require_keyboard
                    || self.world.players[player_id as usize].controller()
                        == ControllerKind::Keyboard;
                if allowed && self.world.place_bomb(player_id) {
                    self.synth.play_bomb_place();
                }
                false
            }
            GamePhase::Paused => false,
        }
    }

    fn try_secondary_action(&mut self, player_id: u8, require_keyboard: bool) -> bool {
        if self.clock.phase != GamePhase::Playing {
            return false;
        }
        let allowed = !require_keyboard
            || self.world.players[player_id as usize].controller() == ControllerKind::Keyboard;
        if allowed && self.world.try_secondary_action(player_id) {
            self.synth.play_kick();
        }
        false
    }

    fn toggle_start_pause(&mut self) -> bool {
        match self.clock.phase {
            GamePhase::Setup { .. } | GamePhase::Items => {
                self.start_match();
                true
            }
            GamePhase::Paused => {
                self.clock.phase = GamePhase::Playing;
                self.clock.suspend();
                true
            }
            GamePhase::Playing => {
                self.clock.phase = GamePhase::Paused;
                self.clock.suspend();
                true
            }
            GamePhase::RoundOver { .. } => {
                self.start_next_round();
                true
            }
            GamePhase::MatchOver { .. } => {
                self.reset_match();
                true
            }
        }
    }

    fn toggle_pause(&mut self) -> bool {
        match self.clock.phase {
            GamePhase::Playing => {
                self.clock.phase = GamePhase::Paused;
                self.clock.suspend();
                true
            }
            GamePhase::Paused => {
                self.clock.phase = GamePhase::Playing;
                self.clock.suspend();
                true
            }
            _ => false,
        }
    }

    fn handle_gamepad(&mut self, state: GamepadState) -> bool {
        let pad_id = state.pad_id();
        if (pad_id as usize) >= MAX_GAMEPADS {
            return false;
        }
        let state = state.without_right_stick();

        let mut ui_changed = false;
        let pad_bit = 1u8 << pad_id;
        if (self.inputs.connected_gamepads & pad_bit) == 0 {
            self.set_connected_gamepads(self.inputs.connected_gamepads | pad_bit);
            ui_changed = true;
        }

        let prev = self.inputs.pads[pad_id as usize];
        if state.dirs() == prev.dirs() && state.buttons() == prev.buttons() {
            return ui_changed;
        }
        self.inputs.pads[pad_id as usize] = state;
        self.inputs
            .update_pad_preference(pad_id as usize, prev.dirs(), state.dirs());
        let newly_pressed = state.buttons() & !prev.buttons();
        let newly_dirs = state.dirs() & !prev.dirs();

        const MASK_BOMB: u16 = (1 << 0) | (1 << 2);
        const MASK_SECONDARY: u16 = (1 << 1) | (1 << 3);
        const MASK_ANY_FACE: u16 = MASK_BOMB | MASK_SECONDARY;
        const BTN_RESET: u16 = 1 << 8;

        if pad_id == 0 && (newly_pressed & BTN_RESET) != 0 {
            self.reset_match();
            return true;
        }
        if matches!(self.clock.phase, GamePhase::Setup { .. }) {
            if let Some(dir) = InputDeck::first_dir_in_mask(newly_dirs) {
                ui_changed |= self.handle_setup_dir(dir);
            }
            if (newly_pressed & MASK_ANY_FACE) != 0 {
                ui_changed |= self.confirm_setup_selection();
            }
            return ui_changed;
        }
        if self.clock.phase == GamePhase::Items {
            if (newly_pressed & MASK_ANY_FACE) != 0 {
                ui_changed |= self.close_items_guide();
            }
            return ui_changed;
        }
        if (newly_pressed & MASK_BOMB) != 0 {
            ui_changed |= self.try_bomb_action(pad_id, false);
        } else if (newly_pressed & MASK_SECONDARY) != 0 {
            if matches!(
                self.clock.phase,
                GamePhase::RoundOver { .. } | GamePhase::MatchOver { .. }
            ) {
                ui_changed |= self.try_bomb_action(pad_id, false);
            } else {
                ui_changed |= self.try_secondary_action(pad_id, false);
            }
        }
        ui_changed
    }

    /// Advances the simulation to `now_ms`, returning whether only the arena surface or the full
    /// card UI needs repainting.
    pub fn tick_effect(&mut self, now_ms: u64) -> TickEffect {
        let active = matches!(
            self.clock.phase,
            GamePhase::Playing | GamePhase::MatchOver { .. }
        );
        if !active {
            self.clock.suspend();
            return TickEffect::Idle;
        }
        let steps = self.clock.steps_due(now_ms);
        if steps == 0 {
            return TickEffect::Idle;
        }

        let before = self.ui_snapshot();
        for _ in 0..steps {
            if !matches!(
                self.clock.phase,
                GamePhase::Playing | GamePhase::MatchOver { .. }
            ) {
                break;
            }
            self.step_once();
        }
        let after = self.ui_snapshot();

        if before == after {
            TickEffect::MediaOnly
        } else {
            TickEffect::FullViewport
        }
    }

    /// Advances exactly one fixed 25 ms simulation step (useful for deterministic unit tests).
    pub fn step_once(&mut self) {
        let dt = STEP_INTERVAL_MS as u16;
        if let GamePhase::MatchOver { winner, anim_ms } = self.clock.phase {
            self.clock.ticks = self.clock.ticks.wrapping_add(1);
            self.clock.phase = GamePhase::MatchOver {
                winner,
                anim_ms: anim_ms.saturating_add(u32::from(dt)),
            };
            return;
        }
        if self.clock.phase != GamePhase::Playing {
            return;
        }
        self.clock.ticks = self.clock.ticks.wrapping_add(1);
        let prev_ms_left = self.clock.round_ms_left;
        self.clock.round_ms_left = self.clock.round_ms_left.saturating_sub(u32::from(dt));
        if prev_ms_left > HURRY_UP_TRIGGER_MS && self.clock.round_ms_left <= HURRY_UP_TRIGGER_MS {
            self.synth.play_hurry_up();
        }
        if self.clock.round_ms_left == 0 {
            self.clock.phase = GamePhase::RoundOver { winner: None };
            return;
        }

        for idx in 0..MAX_PLAYERS {
            self.step_one_player(idx, dt);
        }
        self.world.spread_skull_ailments();
        self.inputs.decay_keyboard(dt);

        let mut detonations = [GridPos::default(); MAX_DETONATIONS];
        let mut expired = self
            .world
            .effects
            .tick(dt, &self.world.players, &mut detonations);
        expired = self.world.tick_moving_bombs(dt, &mut detonations, expired);
        self.world
            .tick_stage_runtime(dt, self.clock.ticks, self.clock.round_ms_left);

        if expired > 0 && self.world.detonate_queue(&mut detonations, expired) {
            self.synth.play_explosion();
        }

        self.world.tick_spiral_closing(self.clock.round_ms_left);
        if self.world.eliminate_burned_players() {
            self.synth.play_player_ko();
        }

        let (alive_count, last_alive) = self.world.alive_summary();
        if let Some(Some(winner_id)) = self.clock.tick_finish_grace(dt, alive_count, last_alive) {
            self.world.players[winner_id as usize].record_win();
            self.synth.play_victory();
            if self.world.players[winner_id as usize].stats().wins() >= self.meta.config.target_wins
            {
                self.clock.phase = GamePhase::MatchOver {
                    winner: winner_id,
                    anim_ms: 0,
                };
            }
        }
    }

    fn step_one_player(&mut self, idx: usize, dt_ms: u16) {
        if !self.world.players[idx].is_alive() {
            self.world.players[idx].tick_death(dt_ms);
            return;
        }
        self.world.players[idx].tick_status(dt_ms);
        if self.world.players[idx].is_airborne() {
            return;
        }

        if self.world.players[idx].stats().ailment_kind() == Some(SkullAilment::AutoDrop)
            && self.world.place_bomb(idx as u8)
        {
            self.synth.play_bomb_place();
        }

        let (mut desired_dir, drop_bomb) = self.resolve_player_intent(idx);
        if desired_dir.is_none()
            && self.world.players[idx].stats().ailment_kind()
                == Some(SkullAilment::TurboUncontrolled)
        {
            desired_dir = Some(self.world.players[idx].facing());
        }

        if drop_bomb && self.world.place_bomb(idx as u8) {
            self.synth.play_bomb_place();
        }

        if let Some(dir) = desired_dir {
            if let Some(ahead) = self.world.players[idx].tile().step(dir) {
                if self.world.try_kick_bomb(idx as u8, ahead, dir) {
                    self.synth.play_kick();
                }
            }
            let mut player = self.world.players[idx];
            player.move_in_direction(dir, |pos| self.world.is_blocked_for(idx as u8, pos));
            self.world.players[idx] = player;
        } else {
            self.world.players[idx].stop();
        }

        if !self.apply_floor_features(idx) {
            self.collect_floor_item(idx);
        }
    }

    fn resolve_player_intent(&self, idx: usize) -> (Option<Direction>, bool) {
        match self.world.players[idx].controller() {
            ControllerKind::Gamepad(pad_id) => {
                let player = &self.world.players[idx];
                let dir = self.inputs.direction_for_pad(pad_id, player, |pos| {
                    self.world.is_blocked_for(idx as u8, pos)
                });
                (dir, false)
            }
            ControllerKind::Keyboard => (self.inputs.kbd_dir, false),
            ControllerKind::Cpu => {
                let d = CpuBrain::new(
                    idx,
                    &self.world.map,
                    &self.world.players,
                    &self.world.effects,
                    &self.world.moving,
                )
                .decide();
                (d.move_dir, d.drop_bomb)
            }
        }
    }

    /// Applies conveyor drift, Jump Zone springs, and Warp Zone pads; returns `true` if launched airborne.
    fn apply_floor_features(&mut self, idx: usize) -> bool {
        let tile = self.world.players[idx].tile();
        if let FloorFeature::Conveyor(belt_dir) = self.world.map.feature(tile) {
            let mut player = self.world.players[idx];
            player
                .apply_conveyor_drift(belt_dir, 2, |pos| self.world.is_blocked_for(idx as u8, pos));
            self.world.players[idx] = player;
        }

        let pos = self.world.players[idx].pos();
        if pos.offset_x().abs() > 14 || pos.offset_y().abs() > 14 {
            return false;
        }
        match self.world.map.feature(pos.tile()) {
            FloorFeature::SpringPad => {
                let seed = self
                    .clock
                    .ticks
                    .wrapping_mul(0x9E37_79B9)
                    .wrapping_add(idx as u32 * 31);
                if let Some(dest) = self.world.pick_random_open_tile(seed, true) {
                    self.world.players[idx].start_jump(dest);
                    self.synth.play_spring();
                    return true;
                }
            }
            FloorFeature::WarpPad(pad_id) if self.world.players[idx].warp_cooldown_ms() == 0 => {
                let dest = self.world.next_warp_destination(pad_id);
                self.world.players[idx].warp_to(dest);
                self.synth.play_warp();
            }
            _ => {}
        }
        false
    }

    fn collect_floor_item(&mut self, idx: usize) {
        let tile = self.world.players[idx].tile();
        if let Some(item) = self.world.map.take_item(tile) {
            let curse_roll = self
                .clock
                .ticks
                .wrapping_add(idx as u32)
                .wrapping_add(u32::from(tile.col));
            self.world.players[idx].collect_powerup_with_roll(item, curse_roll);
            if item == PowerUpKind::Skull {
                self.synth.play_skull();
            } else {
                self.synth.play_powerup();
            }
        }
    }

    fn ui_snapshot(&self) -> UiSnapshot {
        let mut alive_mask = 0u8;
        for (idx, p) in self.world.players.iter().enumerate() {
            if p.is_alive() {
                alive_mask |= 1u8 << idx;
            }
        }
        let phase = match self.clock.phase {
            GamePhase::MatchOver { winner, .. } => GamePhase::MatchOver { winner, anim_ms: 0 },
            other => other,
        };
        UiSnapshot {
            phase,
            alive_mask,
            controllers: [
                self.world.players[0].controller(),
                self.world.players[1].controller(),
                self.world.players[2].controller(),
                self.world.players[3].controller(),
            ],
            wins: [
                self.world.players[0].stats().wins(),
                self.world.players[1].stats().wins(),
                self.world.players[2].stats().wins(),
                self.world.players[3].stats().wins(),
            ],
            config: self.meta.config,
        }
    }
}

impl Default for BomberBadgerSession {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSource for BomberBadgerSession {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        if self.clock.phase == GamePhase::Paused {
            out.fill([0, 0]);
            return;
        }
        self.synth.mix_stereo_i16(out);
    }
}

impl ArcadeGame for BomberBadgerSession {
    fn tick_effect(&mut self, now_ms: u64) -> TickEffect {
        Self::tick_effect(self, now_ms)
    }

    fn handle_input(&mut self, input: AppInput) -> bool {
        Self::handle_input(self, input)
    }

    fn suspend_clock(&mut self) {
        Self::suspend_clock(self);
    }

    fn set_connected_gamepads(&mut self, mask: u8) {
        Self::set_connected_gamepads(self, mask);
    }
}
