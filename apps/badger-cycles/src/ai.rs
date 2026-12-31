//! Deterministic zero-heap lookahead AI driver for unconnected light-cycle slots
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-float).

use crate::arena::{Arena, Cycle, Direction, MAX_BOOST};

const MAX_RAY_LOOKAHEAD: u16 = 24;
const MAX_LATERAL_RAY: u16 = 12;

/// Decision produced by the AI for one cycle on one simulation tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AiDecision {
    /// Chosen steering direction (never 180° opposite to the cycle's current heading).
    pub dir: Direction,
    /// Whether the AI wants to activate turbo boost on this tick.
    pub turbo: bool,
}

/// Evaluates straight, left, and right headings via ray lookahead and lateral escape clearance
/// to steer an AI cycle away from walls, trails, and narrow dead-end corridors.
#[must_use]
pub fn choose_action(arena: &Arena, cycle: &Cycle, tick: u32) -> AiDecision {
    let cur = cycle.dir();
    let candidates = [cur, cur.turn_left(), cur.turn_right()];

    let mut best_dir = cur;
    let mut best_score: u32 = 0;

    for (idx, &dir) in candidates.iter().enumerate() {
        let score = score_direction(arena, cycle, dir, idx == 0, tick);
        if score > best_score {
            best_score = score;
            best_dir = dir;
        }
    }

    let straight_ray = ray_distance(
        arena,
        i16::from(cycle.col()),
        i16::from(cycle.row()),
        best_dir,
        MAX_RAY_LOOKAHEAD,
    );
    let turbo = best_dir == cur
        && straight_ray >= 14
        && cycle.boost() >= MAX_BOOST - 4
        && tick.wrapping_add(u32::from(cycle.id()) * 5) % 17 == 0;

    AiDecision {
        dir: best_dir,
        turbo,
    }
}

fn score_direction(
    arena: &Arena,
    cycle: &Cycle,
    dir: Direction,
    is_straight: bool,
    tick: u32,
) -> u32 {
    let (dc, dr) = dir.delta();
    let nx = i16::from(cycle.col()) + dc;
    let ny = i16::from(cycle.row()) + dr;
    if !arena.is_free(nx, ny) {
        return 0;
    }

    let forward = u32::from(ray_distance(arena, nx, ny, dir, MAX_RAY_LOOKAHEAD));
    let left_clear = u32::from(ray_distance(
        arena,
        nx,
        ny,
        dir.turn_left(),
        MAX_LATERAL_RAY,
    ));
    let right_clear = u32::from(ray_distance(
        arena,
        nx,
        ny,
        dir.turn_right(),
        MAX_LATERAL_RAY,
    ));

    // Look 2 steps further ahead (if free) to avoid steering into 1-cell-wide pockets.
    let mut secondary_escape: u32 = 0;
    let step2_x = nx + dc;
    let step2_y = ny + dr;
    if arena.is_free(step2_x, step2_y) {
        let l2 = u32::from(ray_distance(arena, step2_x, step2_y, dir.turn_left(), 8));
        let r2 = u32::from(ray_distance(arena, step2_x, step2_y, dir.turn_right(), 8));
        secondary_escape = l2 + r2;
    }

    let mut score = 16 + forward * 8 + (left_clear + right_clear) * 3 + secondary_escape * 2;

    // Penalize tight dead-end tunnels where both sides are immediately blocked.
    if left_clear == 0 && right_clear == 0 && forward < 6 {
        score = score.saturating_sub(24);
    }

    // Encourage crisp Tron straightaways when forward clearance is comfortable.
    if is_straight && forward >= 4 {
        score += 10;
    }

    // Deterministic tie-breaker so mirrored bots diverge naturally.
    let tie = (tick
        .wrapping_add(u32::from(cycle.id()) * 7)
        .wrapping_add(dir_salt(dir)))
        & 0x03;
    score + tie
}

/// Counts free cells strictly ahead of `(col, row)` along `dir`, up to `limit`.
#[must_use]
pub fn ray_distance(arena: &Arena, col: i16, row: i16, dir: Direction, limit: u16) -> u16 {
    let (dc, dr) = dir.delta();
    let mut x = col + dc;
    let mut y = row + dr;
    let mut dist = 0u16;
    while dist < limit && arena.is_free(x, y) {
        dist += 1;
        x += dc;
        y += dr;
    }
    dist
}

const fn dir_salt(dir: Direction) -> u32 {
    match dir {
        Direction::Up => 1,
        Direction::Right => 2,
        Direction::Down => 3,
        Direction::Left => 4,
    }
}
