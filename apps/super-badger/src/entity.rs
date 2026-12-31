//! Fixed-point (`Q8`, `1 px = 256` subpixels) entities for Super Badger (`#![no_std]`, zero-heap):
//! player, enemies, power-ups, fireballs, moving platforms, and visual particles.

use crate::level::{EnemySpawn, EnemySpawnKind, PlatformSpawn, TILE_SIZE};

/// Fixed-point shift (`1 px = 256` subpixels).
pub const POS_SHIFT: i32 = 8;
/// Fixed-point unit (`1.0 px`).
pub const ONE_PX: i32 = 1 << POS_SHIFT;

/// Maximum active enemies in a stage.
pub const MAX_ENEMIES: usize = 32;
/// Maximum active power-ups in a stage.
pub const MAX_POWERUPS: usize = 8;
/// Maximum active fireballs (player + boss).
pub const MAX_FIREBALLS: usize = 6;
/// Maximum active particles / coin pops / brick shards.
pub const MAX_PARTICLES: usize = 20;

/// Horizontal facing direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Facing {
    Left,
    Right,
}

impl Facing {
    #[must_use]
    pub const fn sign(self) -> i32 {
        match self {
            Self::Left => -1,
            Self::Right => 1,
        }
    }
}

/// Super Badger power-up form (classic SNES Mario progression).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerState {
    Small,
    Super,
    Fire,
}

impl PowerState {
    /// Player bounding-box height in pixels (`14` small, `22` super/fire).
    #[must_use]
    pub const fn height_px(self) -> i32 {
        match self {
            Self::Small => 14,
            Self::Super | Self::Fire => 22,
        }
    }

    /// Returns `true` when the player can shatter bricks and survive one extra hit.
    #[must_use]
    pub const fn is_big(self) -> bool {
        !matches!(self, Self::Small)
    }
}

/// Collectible item stored in the Super Mario World top-center Reserve Item Box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReserveItem {
    None,
    Mushroom,
    FireFlower,
}

/// Player character state (`Q8` fixed-point top-left bounding box `(x_q8, y_q8)`).
#[derive(Clone, Copy, Debug)]
pub struct Player {
    pub x_q8: i32,
    pub y_q8: i32,
    pub vx_q8: i32,
    pub vy_q8: i32,
    pub facing: Facing,
    pub power: PowerState,
    pub reserve: ReserveItem,
    pub on_ground: bool,
    pub crouching: bool,
    pub spinning: bool,
    pub skidding: bool,
    pub coyote_ticks: u8,
    pub jump_buffer_ticks: u8,
    pub hurt_invuln_ticks: u8,
    pub star_ticks: u16,
    pub fire_cooldown: u8,
    pub anim_ticks: u16,
    pub stomp_combo: u8,
}

impl Player {
    /// Player collision width in pixels (slightly narrower than 16px tile for forgiving platforming).
    pub const WIDTH_PX: i32 = 12;

    /// Spawns Super Badger at tile `(col, ground_row - 1)`.
    #[must_use]
    pub const fn spawn(col: i32, ground_row: i32, power: PowerState, reserve: ReserveItem) -> Self {
        let h = power.height_px();
        Self {
            x_q8: (col * TILE_SIZE + 2) << POS_SHIFT,
            y_q8: (ground_row * TILE_SIZE - h) << POS_SHIFT,
            vx_q8: 0,
            vy_q8: 0,
            facing: Facing::Right,
            power,
            reserve,
            on_ground: false,
            crouching: false,
            spinning: false,
            skidding: false,
            coyote_ticks: 0,
            jump_buffer_ticks: 0,
            hurt_invuln_ticks: 0,
            star_ticks: 0,
            fire_cooldown: 0,
            anim_ticks: 0,
            stomp_combo: 0,
        }
    }

    #[must_use]
    pub const fn x_px(&self) -> i32 {
        self.x_q8 >> POS_SHIFT
    }

    #[must_use]
    pub const fn y_px(&self) -> i32 {
        self.y_q8 >> POS_SHIFT
    }

    #[must_use]
    pub const fn height_px(&self) -> i32 {
        if self.crouching && self.power.is_big() {
            14
        } else {
            self.power.height_px()
        }
    }
}

/// Live enemy behavior state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnemyState {
    Walking,
    ShellIdle { timer: u16 },
    ShellSlide,
    Squished { timer: u8 },
    Flipped { timer: u8 },
}

/// Active enemy instance in the course.
#[derive(Clone, Copy, Debug)]
pub struct Enemy {
    pub active: bool,
    pub kind: EnemySpawnKind,
    pub state: EnemyState,
    pub x_q8: i32,
    pub y_q8: i32,
    pub vx_q8: i32,
    pub vy_q8: i32,
    pub facing: Facing,
    pub anim_ticks: u16,
    pub hp: u8,
    pub base_y_px: i32,
    pub fire_timer: u8,
}

impl Enemy {
    #[must_use]
    pub const fn inactive() -> Self {
        Self {
            active: false,
            kind: EnemySpawnKind::Goomba,
            state: EnemyState::Walking,
            x_q8: 0,
            y_q8: 0,
            vx_q8: 0,
            vy_q8: 0,
            facing: Facing::Left,
            anim_ticks: 0,
            hp: 1,
            base_y_px: 0,
            fire_timer: 0,
        }
    }

    #[must_use]
    pub const fn from_spawn(spawn: EnemySpawn) -> Self {
        let is_boss = matches!(spawn.kind, EnemySpawnKind::BossSpike);
        let is_piranha = matches!(spawn.kind, EnemySpawnKind::Piranha);
        let x_px = if is_piranha {
            (spawn.col as i32) * TILE_SIZE + 8
        } else {
            (spawn.col as i32) * TILE_SIZE + 1
        };
        let y_px = if is_boss {
            (spawn.row as i32) * TILE_SIZE - 8
        } else {
            (spawn.row as i32) * TILE_SIZE
        };
        let vx = match spawn.kind {
            EnemySpawnKind::Piranha => 0,
            EnemySpawnKind::BossSpike => -140,
            _ => -180,
        };
        Self {
            active: true,
            kind: spawn.kind,
            state: EnemyState::Walking,
            x_q8: x_px << POS_SHIFT,
            y_q8: y_px << POS_SHIFT,
            vx_q8: vx,
            vy_q8: 0,
            facing: Facing::Left,
            anim_ticks: 0,
            hp: if is_boss { 5 } else { 1 },
            base_y_px: y_px,
            fire_timer: 45,
        }
    }

    #[must_use]
    pub const fn x_px(&self) -> i32 {
        self.x_q8 >> POS_SHIFT
    }

    #[must_use]
    pub const fn y_px(&self) -> i32 {
        self.y_q8 >> POS_SHIFT
    }

    #[must_use]
    pub const fn width_px(&self) -> i32 {
        match self.kind {
            EnemySpawnKind::BossSpike => 24,
            _ => 14,
        }
    }

    #[must_use]
    pub const fn height_px(&self) -> i32 {
        match self.kind {
            EnemySpawnKind::BossSpike => 24,
            EnemySpawnKind::GreenKoopa | EnemySpawnKind::RedKoopa => match self.state {
                EnemyState::ShellIdle { .. } | EnemyState::ShellSlide => 14,
                _ => 18,
            },
            _ => 14,
        }
    }

    #[must_use]
    pub const fn is_alive(&self) -> bool {
        self.active
            && !matches!(
                self.state,
                EnemyState::Squished { .. } | EnemyState::Flipped { .. }
            )
    }

    /// Returns `true` if normal stomp hurts the player (Spiny, Piranha, BossSpike).
    #[must_use]
    pub const fn is_spiky_on_top(&self) -> bool {
        matches!(
            self.kind,
            EnemySpawnKind::Spiny | EnemySpawnKind::Piranha | EnemySpawnKind::BossSpike
        )
    }
}

/// Collectible power-up spawned from a `?` block or Reserve Item drop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerUpKind {
    Mushroom,
    FireFlower,
    SuperStar,
    OneUp,
}

#[derive(Clone, Copy, Debug)]
pub struct PowerUp {
    pub active: bool,
    pub kind: PowerUpKind,
    pub x_q8: i32,
    pub y_q8: i32,
    pub vx_q8: i32,
    pub vy_q8: i32,
    pub emerge_ticks: u8,
}

impl PowerUp {
    #[must_use]
    pub const fn inactive() -> Self {
        Self {
            active: false,
            kind: PowerUpKind::Mushroom,
            x_q8: 0,
            y_q8: 0,
            vx_q8: 0,
            vy_q8: 0,
            emerge_ticks: 0,
        }
    }

    #[must_use]
    pub const fn spawn_from_block(kind: PowerUpKind, col: usize, row: usize) -> Self {
        let vx = match kind {
            PowerUpKind::FireFlower => 0,
            PowerUpKind::SuperStar => 320,
            PowerUpKind::Mushroom | PowerUpKind::OneUp => 240,
        };
        Self {
            active: true,
            kind,
            x_q8: ((col as i32) * TILE_SIZE + 1) << POS_SHIFT,
            y_q8: ((row as i32) * TILE_SIZE) << POS_SHIFT,
            vx_q8: vx,
            vy_q8: 0,
            emerge_ticks: 14,
        }
    }

    #[must_use]
    pub const fn x_px(&self) -> i32 {
        self.x_q8 >> POS_SHIFT
    }

    #[must_use]
    pub const fn y_px(&self) -> i32 {
        self.y_q8 >> POS_SHIFT
    }
}

/// Active fireball projectile (friendly Fire Badger shot or King Spike flame).
#[derive(Clone, Copy, Debug)]
pub struct Fireball {
    pub active: bool,
    pub friendly: bool,
    pub x_q8: i32,
    pub y_q8: i32,
    pub vx_q8: i32,
    pub vy_q8: i32,
    pub ttl: u8,
}

impl Fireball {
    #[must_use]
    pub const fn inactive() -> Self {
        Self {
            active: false,
            friendly: true,
            x_q8: 0,
            y_q8: 0,
            vx_q8: 0,
            vy_q8: 0,
            ttl: 0,
        }
    }

    #[must_use]
    pub const fn x_px(&self) -> i32 {
        self.x_q8 >> POS_SHIFT
    }

    #[must_use]
    pub const fn y_px(&self) -> i32 {
        self.y_q8 >> POS_SHIFT
    }
}

/// Visual particle effect (popping coin, brick shard, stomp puff, score pop).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParticleKind {
    CoinPop,
    BrickShard,
    Puff,
    Sparkle,
}

#[derive(Clone, Copy, Debug)]
pub struct Particle {
    pub active: bool,
    pub kind: ParticleKind,
    pub x_q8: i32,
    pub y_q8: i32,
    pub vx_q8: i32,
    pub vy_q8: i32,
    pub ttl: u8,
}

impl Particle {
    #[must_use]
    pub const fn inactive() -> Self {
        Self {
            active: false,
            kind: ParticleKind::Puff,
            x_q8: 0,
            y_q8: 0,
            vx_q8: 0,
            vy_q8: 0,
            ttl: 0,
        }
    }

    #[must_use]
    pub const fn x_px(&self) -> i32 {
        self.x_q8 >> POS_SHIFT
    }

    #[must_use]
    pub const fn y_px(&self) -> i32 {
        self.y_q8 >> POS_SHIFT
    }
}

/// Oscillating moving platform (horizontal or vertical lift).
#[derive(Clone, Copy, Debug)]
pub struct MovingPlatform {
    pub active: bool,
    pub origin_x: i32,
    pub origin_y: i32,
    pub x_px: i32,
    pub y_px: i32,
    pub prev_x_px: i32,
    pub prev_y_px: i32,
    pub width_px: i32,
    pub range_x: i32,
    pub range_y: i32,
    pub period_ticks: u32,
}

impl MovingPlatform {
    #[must_use]
    pub const fn inactive() -> Self {
        Self {
            active: false,
            origin_x: 0,
            origin_y: 0,
            x_px: 0,
            y_px: 0,
            prev_x_px: 0,
            prev_y_px: 0,
            width_px: 40,
            range_x: 0,
            range_y: 0,
            period_ticks: 100,
        }
    }

    #[must_use]
    pub const fn from_spawn(s: PlatformSpawn) -> Self {
        Self {
            active: true,
            origin_x: s.x_px as i32,
            origin_y: s.y_px as i32,
            x_px: s.x_px as i32,
            y_px: s.y_px as i32,
            prev_x_px: s.x_px as i32,
            prev_y_px: s.y_px as i32,
            width_px: s.width_px as i32,
            range_x: s.range_x as i32,
            range_y: s.range_y as i32,
            period_ticks: s.period_ticks as u32,
        }
    }

    /// Updates position using a smooth integer triangle wave over `tick`.
    pub fn update(&mut self, tick: u32) {
        if !self.active || self.period_ticks == 0 {
            return;
        }
        self.prev_x_px = self.x_px;
        self.prev_y_px = self.y_px;
        let p = self.period_ticks;
        let half = (p / 2).max(1);
        let phase = tick % p;
        // Triangle wave in -half..=+half
        let tri = if phase < half {
            (phase as i32) * 2 - (half as i32)
        } else {
            ((p - phase) as i32) * 2 - (half as i32)
        };
        self.x_px = self.origin_x + (self.range_x * tri) / (half as i32);
        self.y_px = self.origin_y + (self.range_y * tri) / (half as i32);
    }

    #[must_use]
    pub const fn dx_px(&self) -> i32 {
        self.x_px - self.prev_x_px
    }

    #[must_use]
    pub const fn dy_px(&self) -> i32 {
        self.y_px - self.prev_y_px
    }
}

/// Axis-aligned rectangle overlap check in pixel coordinates.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub const fn rects_overlap(
    ax: i32,
    ay: i32,
    aw: i32,
    ah: i32,
    bx: i32,
    by: i32,
    bw: i32,
    bh: i32,
) -> bool {
    ax < bx + bw && ax + aw > bx && ay < by + bh && ay + ah > by
}
