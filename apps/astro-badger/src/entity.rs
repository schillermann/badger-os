//! Zero-heap fixed-point game entities for Astro Badger (`Ship`, `Bullet`, `Asteroid`, `Ufo`,
//! `Spark`) (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-float).

use crate::math::{
    clamp_speed, fp_to_px, heading_vec, wrap_x, wrap_y, ANGLE_STEPS, FP_ONE, FP_SHIFT,
    SURFACE_HEIGHT, SURFACE_WIDTH, WORLD_H_FP, WORLD_W_FP,
};

/// Maximum concurrent player ships (P1 + co-op P2).
pub const MAX_PLAYERS: usize = 2;
/// Maximum simultaneous projectiles (player lasers + UFO plasma).
pub const MAX_BULLETS: usize = 16;
/// Maximum simultaneous asteroids on screen.
pub const MAX_ASTEROIDS: usize = 24;
/// Maximum simultaneous explosion and thruster spark particles.
pub const MAX_SPARKS: usize = 24;

/// Ship collision radius in pixels.
pub const SHIP_RADIUS_PX: i32 = 7;
/// UFO saucer collision radius in pixels.
pub const UFO_RADIUS_PX: i32 = 10;
/// Bullet collision radius in pixels.
pub const BULLET_RADIUS_PX: i32 = 2;

/// Maximum ship speed in `Q8` fixed-point units per tick (~3.5 px/tick = 140 px/s at 40 Hz).
pub const SHIP_MAX_SPEED_FP: i32 = 900;
/// Forward thrust impulse per tick in `Q8` fixed-point units.
pub const SHIP_THRUST_ACCEL_FP: i32 = 42;
/// Bullet speed in `Q8` fixed-point units per tick (~5.25 px/tick = 210 px/s at 40 Hz).
pub const BULLET_SPEED_FP: i32 = 1_344;
/// Player bullet lifetime in ticks (`36 * 25 ms = 0.9 s`).
pub const PLAYER_BULLET_TTL: u8 = 36;
/// UFO plasma bolt lifetime in ticks (`48 * 25 ms = 1.2 s`).
pub const UFO_BULLET_TTL: u8 = 48;
/// Spawn invulnerability duration in ticks (`80 * 25 ms = 2.0 s`).
pub const SHIP_INVULN_TICKS: u8 = 80;
/// Respawn delay after ship destruction (`36 * 25 ms = 0.9 s`).
pub const SHIP_RESPAWN_TICKS: u8 = 36;
/// Minimum ticks between consecutive laser shots (`6 * 25 ms = 150 ms`).
pub const SHIP_FIRE_COOLDOWN: u8 = 6;
/// Minimum ticks between hyperspace jumps (`40 * 25 ms = 1.0 s`).
pub const SHIP_HYPERSPACE_COOLDOWN: u8 = 40;

/// Asteroid size tier (determines radius, score value, and split behavior).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AsteroidSize {
    /// Large boulder; splits into 2 [`Self::Medium`] asteroids.
    Large,
    /// Medium fragment; splits into 2 [`Self::Small`] asteroids.
    Medium,
    /// Small shard; vaporized when hit.
    Small,
}

impl AsteroidSize {
    /// Collision and visual radius in pixels.
    #[must_use]
    pub const fn radius_px(self) -> i32 {
        match self {
            Self::Large => 17,
            Self::Medium => 11,
            Self::Small => 6,
        }
    }

    /// Score awarded when destroyed.
    #[must_use]
    pub const fn points(self) -> u32 {
        match self {
            Self::Large => 20,
            Self::Medium => 50,
            Self::Small => 100,
        }
    }

    /// Child size produced on split, or `None` for [`Self::Small`].
    #[must_use]
    pub const fn split_child(self) -> Option<Self> {
        match self {
            Self::Large => Some(Self::Medium),
            Self::Medium => Some(Self::Small),
            Self::Small => None,
        }
    }
}

/// Player fighter ship state (`P1` cyan or `P2` gold/orange).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ship {
    x: i32,
    y: i32,
    vx: i32,
    vy: i32,
    angle: u8,
    invuln_ticks: u8,
    thrust_ticks: u8,
    fire_cooldown: u8,
    hyperspace_cooldown: u8,
    respawn_ticks: u8,
    alive: bool,
    joined: bool,
}

impl Ship {
    /// Constructs an inactive (not yet joined) ship slot.
    #[must_use]
    pub const fn inactive() -> Self {
        Self {
            x: WORLD_W_FP / 2,
            y: WORLD_H_FP / 2,
            vx: 0,
            vy: 0,
            angle: 0,
            invuln_ticks: 0,
            thrust_ticks: 0,
            fire_cooldown: 0,
            hyperspace_cooldown: 0,
            respawn_ticks: 0,
            alive: false,
            joined: false,
        }
    }

    /// Spawns a live ship at pixel coordinates `(px, py)` facing straight up with invulnerability.
    #[must_use]
    pub const fn spawn_at(px: i32, py: i32) -> Self {
        Self {
            x: px << FP_SHIFT,
            y: py << FP_SHIFT,
            vx: 0,
            vy: 0,
            angle: 0,
            invuln_ticks: SHIP_INVULN_TICKS,
            thrust_ticks: 0,
            fire_cooldown: 0,
            hyperspace_cooldown: 0,
            respawn_ticks: 0,
            alive: true,
            joined: true,
        }
    }

    /// Returns `true` if this player slot has joined the session.
    #[must_use]
    pub const fn is_joined(&self) -> bool {
        self.joined
    }

    /// Returns `true` if the ship is currently alive on screen.
    #[must_use]
    pub const fn is_alive(&self) -> bool {
        self.joined && self.alive
    }

    /// Returns `true` if the ship is currently waiting to respawn.
    #[must_use]
    pub const fn is_respawning(&self) -> bool {
        self.joined && !self.alive && self.respawn_ticks > 0
    }

    /// Returns `true` if spawn invulnerability is active.
    #[must_use]
    pub const fn is_invulnerable(&self) -> bool {
        self.invuln_ticks > 0
    }

    /// Remaining invulnerability ticks.
    #[must_use]
    pub const fn invuln_ticks(&self) -> u8 {
        self.invuln_ticks
    }

    /// Returns `true` when the thruster flame should be rendered.
    #[must_use]
    pub const fn is_thrusting(&self) -> bool {
        self.thrust_ticks > 0
    }

    /// Fixed-point X position (`Q8`).
    #[must_use]
    pub const fn x_fp(&self) -> i32 {
        self.x
    }

    /// Fixed-point Y position (`Q8`).
    #[must_use]
    pub const fn y_fp(&self) -> i32 {
        self.y
    }

    /// Whole-pixel X position.
    #[must_use]
    pub const fn x_px(&self) -> i32 {
        fp_to_px(self.x)
    }

    /// Whole-pixel Y position.
    #[must_use]
    pub const fn y_px(&self) -> i32 {
        fp_to_px(self.y)
    }

    /// Fixed-point X velocity (`Q8` per tick).
    #[must_use]
    pub const fn vx_fp(&self) -> i32 {
        self.vx
    }

    /// Fixed-point Y velocity (`Q8` per tick).
    #[must_use]
    pub const fn vy_fp(&self) -> i32 {
        self.vy
    }

    /// Discrete heading (`0..32`, `0` = up, clockwise).
    #[must_use]
    pub const fn angle(&self) -> u8 {
        self.angle
    }

    /// Rotates the ship by `delta` steps (`-1` CCW, `+1` CW).
    pub fn rotate(&mut self, delta: i8) {
        if !self.is_alive() {
            return;
        }
        let next = (i16::from(self.angle) + i16::from(delta)).rem_euclid(i16::from(ANGLE_STEPS));
        self.angle = next as u8;
    }

    /// Applies one forward thrust impulse and lights the thruster flame for `flame_ticks`.
    pub fn apply_thrust(&mut self, accel_fp: i32, flame_ticks: u8) {
        if !self.is_alive() {
            return;
        }
        let (dx, dy) = heading_vec(self.angle);
        let nvx = self.vx + ((dx * accel_fp) >> FP_SHIFT);
        let nvy = self.vy + ((dy * accel_fp) >> FP_SHIFT);
        let (cvx, cvy) = clamp_speed(nvx, nvy, SHIP_MAX_SPEED_FP);
        self.vx = cvx;
        self.vy = cvy;
        if flame_ticks > self.thrust_ticks {
            self.thrust_ticks = flame_ticks;
        }
    }

    /// Attempts to fire a laser bolt; returns `Some(Bullet)` if ready and sets fire cooldown.
    pub fn try_fire(&mut self, owner: BulletOwner) -> Option<Bullet> {
        if !self.is_alive() || self.fire_cooldown > 0 {
            return None;
        }
        self.fire_cooldown = SHIP_FIRE_COOLDOWN;
        let (dx, dy) = heading_vec(self.angle);
        let nose_x = wrap_x(self.x + dx * 9);
        let nose_y = wrap_y(self.y + dy * 9);
        let bvx = self.vx / 3 + ((dx * BULLET_SPEED_FP) >> FP_SHIFT);
        let bvy = self.vy / 3 + ((dy * BULLET_SPEED_FP) >> FP_SHIFT);
        Some(Bullet::spawn(
            nose_x,
            nose_y,
            bvx,
            bvy,
            PLAYER_BULLET_TTL,
            owner,
        ))
    }

    /// Teleports the ship to `(px, py)` with zero velocity if hyperspace is off cooldown.
    pub fn try_hyperspace(&mut self, px: i32, py: i32) -> bool {
        if !self.is_alive() || self.hyperspace_cooldown > 0 {
            return false;
        }
        self.x = wrap_x(px << FP_SHIFT);
        self.y = wrap_y(py << FP_SHIFT);
        self.vx = 0;
        self.vy = 0;
        self.hyperspace_cooldown = SHIP_HYPERSPACE_COOLDOWN;
        true
    }

    /// Marks the ship destroyed; enters respawn countdown if `will_respawn` is `true`.
    pub fn destroy(&mut self, will_respawn: bool) {
        self.alive = false;
        self.vx = 0;
        self.vy = 0;
        self.thrust_ticks = 0;
        self.respawn_ticks = if will_respawn { SHIP_RESPAWN_TICKS } else { 0 };
    }

    /// Grants brief invulnerability (e.g. on wave clear).
    pub fn grant_invuln(&mut self, ticks: u8) {
        if self.is_alive() && ticks > self.invuln_ticks {
            self.invuln_ticks = ticks;
        }
    }

    /// Test-only helper to clear spawn invulnerability immediately.
    #[cfg(test)]
    pub(crate) fn clear_invuln(&mut self) {
        self.invuln_ticks = 0;
    }

    /// Advances physics, gentle space drag, cooldowns, and respawn timer by one tick.
    pub fn step(&mut self, spawn_px: i32, spawn_py: i32) {
        if !self.joined {
            return;
        }
        if !self.alive {
            if self.respawn_ticks > 0 {
                self.respawn_ticks -= 1;
                if self.respawn_ticks == 0 {
                    *self = Self::spawn_at(spawn_px, spawn_py);
                }
            }
            return;
        }
        self.x = wrap_x(self.x + self.vx);
        self.y = wrap_y(self.y + self.vy);
        // Subtle 1/64 inertial damping so ships still glide smoothly without drifting forever.
        self.vx -= self.vx / 64;
        self.vy -= self.vy / 64;
        self.invuln_ticks = self.invuln_ticks.saturating_sub(1);
        self.thrust_ticks = self.thrust_ticks.saturating_sub(1);
        self.fire_cooldown = self.fire_cooldown.saturating_sub(1);
        self.hyperspace_cooldown = self.hyperspace_cooldown.saturating_sub(1);
    }
}

/// Identifies who fired a projectile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BulletOwner {
    /// Player 1 cyan laser bolt.
    Player1,
    /// Player 2 gold laser bolt.
    Player2,
    /// Hostile UFO red plasma bolt.
    Ufo,
}

impl BulletOwner {
    /// Returns `true` for player-fired bolts.
    #[must_use]
    pub const fn is_player(self) -> bool {
        matches!(self, Self::Player1 | Self::Player2)
    }
}

/// Active projectile slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bullet {
    x: i32,
    y: i32,
    vx: i32,
    vy: i32,
    ttl: u8,
    owner: BulletOwner,
    active: bool,
}

impl Bullet {
    /// Empty inactive projectile slot.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            x: 0,
            y: 0,
            vx: 0,
            vy: 0,
            ttl: 0,
            owner: BulletOwner::Player1,
            active: false,
        }
    }

    /// Spawns a live projectile.
    #[must_use]
    pub const fn spawn(x: i32, y: i32, vx: i32, vy: i32, ttl: u8, owner: BulletOwner) -> Self {
        Self {
            x,
            y,
            vx,
            vy,
            ttl,
            owner,
            active: true,
        }
    }

    /// Returns `true` when the bullet is live.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// Deactivates the bullet.
    pub fn deactivate(&mut self) {
        self.active = false;
    }

    /// Projectile owner.
    #[must_use]
    pub const fn owner(&self) -> BulletOwner {
        self.owner
    }

    /// Fixed-point X position.
    #[must_use]
    pub const fn x_fp(&self) -> i32 {
        self.x
    }

    /// Fixed-point Y position.
    #[must_use]
    pub const fn y_fp(&self) -> i32 {
        self.y
    }

    /// Whole-pixel X position.
    #[must_use]
    pub const fn x_px(&self) -> i32 {
        fp_to_px(self.x)
    }

    /// Whole-pixel Y position.
    #[must_use]
    pub const fn y_px(&self) -> i32 {
        fp_to_px(self.y)
    }

    /// Advances the bullet with screen wrap-around and TTL expiry.
    pub fn step(&mut self) {
        if !self.active {
            return;
        }
        if self.ttl == 0 {
            self.active = false;
            return;
        }
        self.ttl -= 1;
        self.x = wrap_x(self.x + self.vx);
        self.y = wrap_y(self.y + self.vy);
    }
}

/// Active faceted neon asteroid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Asteroid {
    x: i32,
    y: i32,
    vx: i32,
    vy: i32,
    size: AsteroidSize,
    angle: u8,
    spin_dir: i8,
    spin_accum: u8,
    shape_seed: u8,
    active: bool,
}

impl Asteroid {
    /// Empty inactive asteroid slot.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            x: 0,
            y: 0,
            vx: 0,
            vy: 0,
            size: AsteroidSize::Large,
            angle: 0,
            spin_dir: 1,
            spin_accum: 0,
            shape_seed: 0,
            active: false,
        }
    }

    /// Spawns a live asteroid at fixed-point `(x, y)` with velocity `(vx, vy)`.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub const fn spawn(
        x: i32,
        y: i32,
        vx: i32,
        vy: i32,
        size: AsteroidSize,
        angle: u8,
        spin_dir: i8,
        shape_seed: u8,
    ) -> Self {
        Self {
            x: wrap_x(x),
            y: wrap_y(y),
            vx,
            vy,
            size,
            angle: angle & 31,
            spin_dir,
            spin_accum: 0,
            shape_seed,
            active: true,
        }
    }

    /// Returns `true` when the asteroid is active.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// Deactivates the asteroid.
    pub fn deactivate(&mut self) {
        self.active = false;
    }

    /// Size tier of this asteroid.
    #[must_use]
    pub const fn size(&self) -> AsteroidSize {
        self.size
    }

    /// Collision/render radius in pixels.
    #[must_use]
    pub const fn radius_px(&self) -> i32 {
        self.size.radius_px()
    }

    /// Fixed-point X position.
    #[must_use]
    pub const fn x_fp(&self) -> i32 {
        self.x
    }

    /// Fixed-point Y position.
    #[must_use]
    pub const fn y_fp(&self) -> i32 {
        self.y
    }

    /// Whole-pixel X position.
    #[must_use]
    pub const fn x_px(&self) -> i32 {
        fp_to_px(self.x)
    }

    /// Whole-pixel Y position.
    #[must_use]
    pub const fn y_px(&self) -> i32 {
        fp_to_px(self.y)
    }

    /// Current rotation heading (`0..32`).
    #[must_use]
    pub const fn angle(&self) -> u8 {
        self.angle
    }

    /// Procedural facet variation seed.
    #[must_use]
    pub const fn shape_seed(&self) -> u8 {
        self.shape_seed
    }

    /// Advances drift and gentle tumble rotation by one tick.
    pub fn step(&mut self) {
        if !self.active {
            return;
        }
        self.x = wrap_x(self.x + self.vx);
        self.y = wrap_y(self.y + self.vy);
        self.spin_accum = self.spin_accum.wrapping_add(1);
        let period = match self.size {
            AsteroidSize::Large => 6,
            AsteroidSize::Medium => 4,
            AsteroidSize::Small => 3,
        };
        if self.spin_accum >= period {
            self.spin_accum = 0;
            let next = (i16::from(self.angle) + i16::from(self.spin_dir))
                .rem_euclid(i16::from(ANGLE_STEPS));
            self.angle = next as u8;
        }
    }
}

/// Periodic hostile UFO saucer crossing the playfield.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ufo {
    x: i32,
    y: i32,
    vx: i32,
    vy: i32,
    fire_timer: u8,
    dir_timer: u8,
    active: bool,
}

impl Ufo {
    /// Inactive UFO slot.
    #[must_use]
    pub const fn inactive() -> Self {
        Self {
            x: 0,
            y: 0,
            vx: 0,
            vy: 0,
            fire_timer: 0,
            dir_timer: 0,
            active: false,
        }
    }

    /// Spawns a UFO entering from the left (`from_left = true`) or right edge at `y_px`.
    #[must_use]
    pub const fn spawn(from_left: bool, y_px: i32) -> Self {
        let (x_px, vx) = if from_left {
            (4, 340)
        } else {
            (SURFACE_WIDTH as i32 - 4, -340)
        };
        Self {
            x: x_px << FP_SHIFT,
            y: y_px << FP_SHIFT,
            vx,
            vy: 0,
            fire_timer: 42,
            dir_timer: 35,
            active: true,
        }
    }

    /// Returns `true` when the UFO is on screen.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// Deactivates the UFO.
    pub fn deactivate(&mut self) {
        self.active = false;
    }

    /// Fixed-point X position.
    #[must_use]
    pub const fn x_fp(&self) -> i32 {
        self.x
    }

    /// Fixed-point Y position.
    #[must_use]
    pub const fn y_fp(&self) -> i32 {
        self.y
    }

    /// Whole-pixel X position.
    #[must_use]
    pub const fn x_px(&self) -> i32 {
        fp_to_px(self.x)
    }

    /// Whole-pixel Y position.
    #[must_use]
    pub const fn y_px(&self) -> i32 {
        fp_to_px(self.y)
    }

    /// Sets vertical drift velocity (`Q8` per tick).
    pub fn set_vy(&mut self, vy: i32) {
        self.vy = vy;
    }

    /// Advances UFO movement; returns `(should_jink, should_fire)`.
    pub fn step(&mut self) -> (bool, bool) {
        if !self.active {
            return (false, false);
        }
        self.x += self.vx;
        self.y = wrap_y(self.y + self.vy);

        // Despawn once fully off the opposite edge.
        let margin = 14 * FP_ONE;
        if (self.vx > 0 && self.x > WORLD_W_FP + margin) || (self.vx < 0 && self.x < -margin) {
            self.active = false;
            return (false, false);
        }

        let mut jink = false;
        if self.dir_timer == 0 {
            self.dir_timer = 38;
            jink = true;
        } else {
            self.dir_timer -= 1;
        }

        let mut fire = false;
        if self.fire_timer == 0 {
            self.fire_timer = 52;
            fire = true;
        } else {
            self.fire_timer -= 1;
        }

        (jink, fire)
    }
}

/// Visual color theme of an explosion/hyperspace spark particle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SparkKind {
    /// Electric cyan spark (asteroid / P1 hyperspace).
    Cyan,
    /// Neon magenta spark (UFO / asteroid rim).
    Magenta,
    /// Blazing gold/orange spark (explosion core / P2).
    Gold,
}

/// Short-lived neon explosion or hyperspace spark particle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spark {
    x: i32,
    y: i32,
    vx: i32,
    vy: i32,
    ttl: u8,
    kind: SparkKind,
    active: bool,
}

impl Spark {
    /// Empty inactive spark slot.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            x: 0,
            y: 0,
            vx: 0,
            vy: 0,
            ttl: 0,
            kind: SparkKind::Gold,
            active: false,
        }
    }

    /// Spawns a live spark particle.
    #[must_use]
    pub const fn spawn(x: i32, y: i32, vx: i32, vy: i32, ttl: u8, kind: SparkKind) -> Self {
        Self {
            x: wrap_x(x),
            y: wrap_y(y),
            vx,
            vy,
            ttl,
            kind,
            active: true,
        }
    }

    /// Returns `true` when the spark is live.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// Remaining lifetime in ticks.
    #[must_use]
    pub const fn ttl(&self) -> u8 {
        self.ttl
    }

    /// Visual color kind.
    #[must_use]
    pub const fn kind(&self) -> SparkKind {
        self.kind
    }

    /// Whole-pixel X position.
    #[must_use]
    pub const fn x_px(&self) -> i32 {
        fp_to_px(self.x)
    }

    /// Whole-pixel Y position.
    #[must_use]
    pub const fn y_px(&self) -> i32 {
        fp_to_px(self.y)
    }

    /// Advances the spark with screen wrap and decay.
    pub fn step(&mut self) {
        if !self.active {
            return;
        }
        if self.ttl == 0 {
            self.active = false;
            return;
        }
        self.ttl -= 1;
        self.x = wrap_x(self.x + self.vx);
        self.y = wrap_y(self.y + self.vy);
        self.vx -= self.vx / 16;
        self.vy -= self.vy / 16;
    }
}

/// Center spawn point for Player 1 in solo or co-op mode.
#[must_use]
pub const fn p1_spawn_px(two_player: bool) -> (i32, i32) {
    let cx = (SURFACE_WIDTH / 2) as i32;
    let cy = (SURFACE_HEIGHT / 2) as i32;
    if two_player {
        (cx - 24, cy)
    } else {
        (cx, cy)
    }
}

/// Center spawn point for Player 2 in co-op mode.
#[must_use]
pub const fn p2_spawn_px() -> (i32, i32) {
    ((SURFACE_WIDTH / 2) as i32 + 24, (SURFACE_HEIGHT / 2) as i32)
}
