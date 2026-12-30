//! Zero-heap, non-suicidal CPU AI ([`CpuBrain`]) for computer-controlled Bomber Badger players.
//!
//! Uses a fixed-size danger map + bounded BFS (`[GridPos; 64]`) over the O(1) [`EffectGrid`] so
//! CPU players:
//! 1. Immediately flee active flames and ticking bomb blast crosses.
//! 2. Never drop a bomb unless a verified escape path within reachable fuse distance exists.
//! 3. Collect nearby safe power-ups.
//! 4. Hunt opponents and blast through soft blocks to open lanes.

use crate::arena::{ArenaMap, Direction, GridPos, Tile, ARENA_CELLS};
use crate::entity::{CellEffect, EffectGrid, Player, MAX_PLAYERS};

/// Maximum BFS depth (in tiles) for a safe escape path before dropping a bomb (~2.0 s at base
/// speed `2.0 tiles/s` fits cleanly within the `2.4 s` bomb fuse).
const MAX_ESCAPE_DEPTH: u8 = 4;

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
    fn build(map: &ArenaMap, effects: &EffectGrid, extra_bomb: Option<(GridPos, u8)>) -> Self {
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

/// Cohesive 4-field CPU decision maker for one computer-controlled player.
pub struct CpuBrain<'a> {
    player_idx: usize,
    map: &'a ArenaMap,
    players: &'a [Player; MAX_PLAYERS],
    effects: &'a EffectGrid,
}

impl<'a> CpuBrain<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        player_idx: usize,
        map: &'a ArenaMap,
        players: &'a [Player; MAX_PLAYERS],
        effects: &'a EffectGrid,
    ) -> Self {
        Self {
            player_idx,
            map,
            players,
            effects,
        }
    }

    /// Computes the next [`CpuDecision`] without any heap allocation.
    #[must_use]
    pub fn decide(&self) -> CpuDecision {
        let me = self.players[self.player_idx];
        if !me.is_alive() {
            return CpuDecision::default();
        }
        let start = me.tile();
        let danger = DangerMap::build(self.map, self.effects, None);

        // 1. Highest priority: flee immediately if standing in danger!
        if danger.is_danger(start) {
            return CpuDecision {
                move_dir: self
                    .bfs_first_step(start, None, None, None, |pos| !danger.is_danger(pos)),
                drop_bomb: false,
            };
        }

        // 2. Drop a bomb on a good target ONLY when a safe tile is reachable within `MAX_ESCAPE_DEPTH`.
        let active_bombs = self.effects.active_bombs_for(me.id());
        let can_drop = active_bombs < me.stats().max_bombs()
            && !self.effects.has_bomb_at(start)
            && self.has_good_bomb_target(start, me.stats().flame_range());

        if can_drop {
            let hypothetical = DangerMap::build(
                self.map,
                self.effects,
                Some((start, me.stats().flame_range())),
            );
            if let Some(escape_dir) =
                self.bfs_first_step(start, Some(start), None, Some(MAX_ESCAPE_DEPTH), |pos| {
                    !hypothetical.is_danger(pos)
                })
            {
                return CpuDecision {
                    move_dir: Some(escape_dir),
                    drop_bomb: true,
                };
            }
        }

        // 3. Collect any safe reachable power-up nearby.
        if let Some(dir) = self.bfs_first_step(start, None, Some(&danger), None, |pos| {
            self.map.item(pos).is_some() && !danger.is_danger(pos)
        }) {
            return CpuDecision {
                move_dir: Some(dir),
                drop_bomb: false,
            };
        }

        // 4. Move safely toward a tile with a good bomb target.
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

        // 5. Fallback: step safely toward the closest alive opponent.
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
        const QUEUE_CAP: usize = 64;
        let mut visited = [false; ARENA_CELLS];
        let mut queue = [(start, Direction::Up, 0u8); QUEUE_CAP];
        let mut head = 0usize;
        let mut tail = 0usize;
        visited[start.index()] = true;

        for dir in Direction::ALL {
            let Some(next) = start.step(dir) else {
                continue;
            };
            if self.is_blocked(next, extra_solid_bomb)
                || avoid_danger.is_some_and(|d| d.is_danger(next))
            {
                continue;
            }
            if goal(next) {
                return Some(dir);
            }
            if max_depth.is_none_or(|cap| 1 < cap) && tail < QUEUE_CAP {
                visited[next.index()] = true;
                queue[tail] = (next, dir, 1);
                tail += 1;
            }
        }

        while head < tail {
            let (cur, first_dir, depth) = queue[head];
            head += 1;
            let next_depth = depth.saturating_add(1);

            for dir in Direction::ALL {
                let Some(next) = cur.step(dir) else {
                    continue;
                };
                if visited[next.index()]
                    || self.is_blocked(next, extra_solid_bomb)
                    || avoid_danger.is_some_and(|d| d.is_danger(next))
                {
                    continue;
                }
                if goal(next) {
                    return Some(first_dir);
                }
                if max_depth.is_none_or(|cap| next_depth < cap) && tail < QUEUE_CAP {
                    visited[next.index()] = true;
                    queue[tail] = (next, first_dir, next_depth);
                    tail += 1;
                }
            }
        }

        None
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
