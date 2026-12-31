//! Zero-heap, non-suicidal CPU AI ([`CpuBrain`]) for computer-controlled Bomber Badger players.
//!
//! Uses a fixed-size danger map + bounded BFS (`[GridPos; 64]`) over the O(1) [`EffectGrid`] so
//! CPU players:
//! 1. Immediately flee active flames and ticking bomb blast crosses.
//! 2. Never drop a bomb unless a verified escape path within reachable fuse distance exists.
//! 3. Collect nearby safe power-ups.
//! 4. Hunt opponents and blast through soft blocks to open lanes.

use crate::arena::{
    warp_pad_positions, ArenaDesign, ArenaMap, Direction, FloorFeature, GridPos, PowerUpKind, Tile,
    ARENA_CELLS, WARP_PAD_COUNT,
};
use crate::entity::{
    CellEffect, EffectGrid, MovingBombKind, MovingBombPool, Player, SkullAilment, MAX_PLAYERS,
};

/// Maximum BFS depth (in tiles) for a safe escape path before dropping a bomb (~2.0 s at base
/// speed `2.0 tiles/s` fits cleanly within the `2.4 s` bomb fuse).
const MAX_ESCAPE_DEPTH: u8 = 4;
/// Extended escape depth for [`ArenaDesign::PowerZone`] where full-corridor blasts require ducking
/// around pillars.
const POWER_ESCAPE_DEPTH: u8 = 6;

/// Action decided by the CPU AI for one simulation step.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CpuDecision {
    pub move_dir: Option<Direction>,
    pub drop_bomb: bool,
}

/// Bitset marking every tile currently covered by a flame or in the blast cross of any bomb.
#[derive(Clone, Copy, Debug)]
struct DangerMap {
    danger: [bool; ARENA_CELLS],
}

impl DangerMap {
    fn build(
        map: &ArenaMap,
        effects: &EffectGrid,
        moving: &MovingBombPool,
        extra_bomb: Option<(GridPos, u8)>,
    ) -> Self {
        let mut danger = [false; ARENA_CELLS];

        for &cell in effects.cells() {
            match cell {
                CellEffect::Flame(flame) => {
                    danger[flame.pos().index()] = true;
                }
                CellEffect::Bomb(bomb) => {
                    Self::mark_blast(&mut danger, map, bomb.pos(), bomb.range());
                }
                CellEffect::Empty | CellEffect::Crumble(_) => {}
            }
        }

        for mb in moving.slots().iter().flatten() {
            match mb.kind() {
                MovingBombKind::SkyDrop { target, .. } => {
                    Self::mark_blast(&mut danger, map, target, mb.range());
                }
                MovingBombKind::Sliding { .. } => {
                    Self::mark_blast(&mut danger, map, mb.pos().tile(), mb.range());
                }
                MovingBombKind::Airborne { cur_tile, .. } => {
                    danger[cur_tile.index()] = true;
                }
            }
        }

        if let Some((pos, range)) = extra_bomb {
            Self::mark_blast(&mut danger, map, pos, range);
        }

        Self { danger }
    }

    fn mark_blast(danger: &mut [bool; ARENA_CELLS], map: &ArenaMap, origin: GridPos, range: u8) {
        danger[origin.index()] = true;
        for dir in Direction::ALL {
            let mut cur = origin;
            for _ in 0..range {
                let Some(next) = cur.step(dir) else {
                    break;
                };
                match map.tile(next) {
                    Tile::BorderWall | Tile::HardPillar => break,
                    Tile::SoftBlock => {
                        danger[next.index()] = true;
                        break;
                    }
                    Tile::Floor => {
                        danger[next.index()] = true;
                        cur = next;
                    }
                }
            }
        }
    }

    const fn is_danger(&self, pos: GridPos) -> bool {
        self.danger[pos.index()]
    }
}

/// Fixed-capacity zero-heap BFS queue for [`CpuBrain`].
struct BfsQueue {
    visited: [bool; ARENA_CELLS],
    entries: [(GridPos, Direction, u8); 64],
    head: usize,
    tail: usize,
}

impl BfsQueue {
    fn new(start: GridPos) -> Self {
        let mut visited = [false; ARENA_CELLS];
        visited[start.index()] = true;
        Self {
            visited,
            entries: [(start, Direction::Up, 0); 64],
            head: 0,
            tail: 0,
        }
    }

    const fn is_visited(&self, pos: GridPos) -> bool {
        self.visited[pos.index()]
    }

    fn push(&mut self, pos: GridPos, first_dir: Direction, depth: u8) {
        if self.tail < self.entries.len() {
            self.visited[pos.index()] = true;
            self.entries[self.tail] = (pos, first_dir, depth);
            self.tail += 1;
        }
    }

    fn pop(&mut self) -> Option<(GridPos, Direction, u8)> {
        if self.head < self.tail {
            let item = self.entries[self.head];
            self.head += 1;
            Some(item)
        } else {
            None
        }
    }
}

/// Cohesive 5-field CPU decision maker for one computer-controlled player.
pub struct CpuBrain<'a> {
    player_idx: usize,
    map: &'a ArenaMap,
    players: &'a [Player; MAX_PLAYERS],
    effects: &'a EffectGrid,
    moving: &'a MovingBombPool,
}

impl<'a> CpuBrain<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        player_idx: usize,
        map: &'a ArenaMap,
        players: &'a [Player; MAX_PLAYERS],
        effects: &'a EffectGrid,
        moving: &'a MovingBombPool,
    ) -> Self {
        Self {
            player_idx,
            map,
            players,
            effects,
            moving,
        }
    }

    /// Computes the next [`CpuDecision`] without any heap allocation.
    #[must_use]
    pub fn decide(&self) -> CpuDecision {
        let me = self.players[self.player_idx];
        if !me.is_alive() || me.is_airborne() {
            return CpuDecision::default();
        }
        let start = me.tile();
        let danger = DangerMap::build(self.map, self.effects, self.moving, None);

        // 1. Highest priority: flee immediately if standing in danger!
        if danger.is_danger(start) {
            return CpuDecision {
                move_dir: self
                    .bfs_first_step(start, None, None, None, |pos| !danger.is_danger(pos)),
                drop_bomb: false,
            };
        }

        // 2. Drop a bomb on a good target ONLY when a safe tile is reachable within escape depth.
        let escape_depth = if self.map.design() == ArenaDesign::PowerZone {
            POWER_ESCAPE_DEPTH
        } else {
            MAX_ESCAPE_DEPTH
        };
        let active_bombs = self.effects.active_bombs_for(me.id()) + self.moving.active_for(me.id());
        let no_bombs_cursed = me.stats().ailment_kind() == Some(SkullAilment::NoBombs);
        let can_drop = !no_bombs_cursed
            && active_bombs < me.stats().max_bombs()
            && !self.effects.has_bomb_at(start)
            && self.has_good_bomb_target(start, me.stats().flame_range());

        if can_drop {
            let hypothetical = DangerMap::build(
                self.map,
                self.effects,
                self.moving,
                Some((start, me.stats().flame_range())),
            );
            if let Some(escape_dir) =
                self.bfs_first_step(start, Some(start), None, Some(escape_depth), |pos| {
                    !hypothetical.is_danger(pos)
                })
            {
                return CpuDecision {
                    move_dir: Some(escape_dir),
                    drop_bomb: true,
                };
            }
        }

        // 3. Collect any safe reachable beneficial power-up nearby (avoiding cursed Skulls!).
        if let Some(dir) = self.bfs_first_step(start, None, Some(&danger), None, |pos| {
            matches!(self.map.item(pos), Some(item) if item != PowerUpKind::Skull)
                && !danger.is_danger(pos)
        }) {
            return CpuDecision {
                move_dir: Some(dir),
                drop_bomb: false,
            };
        }

        // 4. Move safely toward a tile with a good bomb target (only when we can actually place a bomb).
        if !no_bombs_cursed && active_bombs < me.stats().max_bombs() {
            if let Some(dir) = self.bfs_first_step(start, None, Some(&danger), None, |pos| {
                pos != start
                    && !danger.is_danger(pos)
                    && self.has_good_bomb_target(pos, me.stats().flame_range())
            }) {
                return CpuDecision {
                    move_dir: Some(dir),
                    drop_bomb: false,
                };
            }
        }

        // 5. Fallback: navigate safely via BFS toward the closest alive opponent.
        CpuDecision {
            move_dir: self.step_toward_enemy(start, &danger),
            drop_bomb: false,
        }
    }

    fn is_blocked(&self, pos: GridPos, extra_solid_bomb: Option<GridPos>) -> bool {
        let player_id = self.players[self.player_idx].id();
        !self.map.tile(pos).is_walkable()
            || self.effects.has_flame_at(pos)
            || extra_solid_bomb == Some(pos)
            || self.effects.bomb_blocks_player(pos, player_id)
    }

    fn bfs_first_step<F>(
        &self,
        start: GridPos,
        extra_solid_bomb: Option<GridPos>,
        avoid_danger: Option<&DangerMap>,
        max_depth: Option<u8>,
        goal: F,
    ) -> Option<Direction>
    where
        F: Fn(GridPos) -> bool,
    {
        let mut bfs = BfsQueue::new(start);

        for dir in Direction::ALL {
            let Some(next) = start.step(dir) else {
                continue;
            };
            if self.visit_bfs(
                &mut bfs,
                next,
                dir,
                1,
                extra_solid_bomb,
                avoid_danger,
                max_depth,
                &goal,
            ) {
                return Some(dir);
            }
            if let FloorFeature::WarpPad(pad_id) = self.map.feature(next) {
                let pads = warp_pad_positions(self.map.size());
                let dest = pads[(usize::from(pad_id) + 1) % WARP_PAD_COUNT];
                if self.visit_bfs(
                    &mut bfs,
                    dest,
                    dir,
                    1,
                    extra_solid_bomb,
                    avoid_danger,
                    max_depth,
                    &goal,
                ) {
                    return Some(dir);
                }
            }
        }

        while let Some((cur, first_dir, depth)) = bfs.pop() {
            let next_depth = depth.saturating_add(1);
            for dir in Direction::ALL {
                let Some(next) = cur.step(dir) else {
                    continue;
                };
                if self.visit_bfs(
                    &mut bfs,
                    next,
                    first_dir,
                    next_depth,
                    extra_solid_bomb,
                    avoid_danger,
                    max_depth,
                    &goal,
                ) {
                    return Some(first_dir);
                }
            }
        }

        None
    }

    #[allow(clippy::too_many_arguments)]
    fn visit_bfs<F>(
        &self,
        bfs: &mut BfsQueue,
        pos: GridPos,
        first_dir: Direction,
        depth: u8,
        extra_solid_bomb: Option<GridPos>,
        avoid_danger: Option<&DangerMap>,
        max_depth: Option<u8>,
        goal: &F,
    ) -> bool
    where
        F: Fn(GridPos) -> bool,
    {
        if bfs.is_visited(pos)
            || self.is_blocked(pos, extra_solid_bomb)
            || avoid_danger.is_some_and(|d| d.is_danger(pos))
        {
            return false;
        }
        if goal(pos) {
            return true;
        }
        if max_depth.is_none_or(|cap| depth < cap) {
            bfs.push(pos, first_dir, depth);
        }
        false
    }

    fn has_good_bomb_target(&self, origin: GridPos, range: u8) -> bool {
        for dir in Direction::ALL {
            let mut cur = origin;
            for step in 0..range {
                let Some(next) = cur.step(dir) else {
                    break;
                };
                match self.map.tile(next) {
                    Tile::BorderWall | Tile::HardPillar => break,
                    Tile::SoftBlock => {
                        if step <= 1 {
                            return true;
                        }
                        break;
                    }
                    Tile::Floor => {
                        for (idx, other) in self.players.iter().enumerate() {
                            if idx != self.player_idx && other.is_alive() && other.tile() == next {
                                return true;
                            }
                        }
                        cur = next;
                    }
                }
            }
        }
        false
    }

    fn step_toward_enemy(&self, start: GridPos, danger: &DangerMap) -> Option<Direction> {
        let mut nearest: Option<GridPos> = None;
        let mut best_dist = u8::MAX;
        for (idx, other) in self.players.iter().enumerate() {
            if idx != self.player_idx && other.is_alive() {
                let d = start.manhattan(other.tile());
                if d < best_dist {
                    best_dist = d;
                    nearest = Some(other.tile());
                }
            }
        }
        let target = nearest?;
        // Prefer full BFS pathing around pillars/walls to a safe tile adjacent to the enemy.
        if let Some(dir) = self.bfs_first_step(start, None, Some(danger), None, |pos| {
            pos != start && !danger.is_danger(pos) && pos.manhattan(target) <= 1
        }) {
            return Some(dir);
        }
        let mut best_dir = None;
        let mut best_step_dist = start.manhattan(target);
        for dir in Direction::ALL {
            let Some(next) = start.step(dir) else {
                continue;
            };
            if !self.map.tile(next).is_walkable()
                || self.effects.has_bomb_at(next)
                || danger.is_danger(next)
            {
                continue;
            }
            let d = next.manhattan(target);
            if d < best_step_dist {
                best_step_dist = d;
                best_dir = Some(dir);
            }
        }
        best_dir
    }
}
