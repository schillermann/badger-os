//! Core Asteroids-style space shooter simulation (`AstroBadgerSession`) implementing
//! [`ArcadeGame`] and [`AudioSource`] (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

use badger_abi::{AudioSource, LanguageTag};
use badger_compositor::{
    AppInput, ArcadeGame, Color, GamepadState, HudMetric, HudSidebarBoard, HudText, TickEffect,
    HUD_LABEL, HUD_VALUE, MAX_HUD_SIDEBAR_ROWS,
};

use crate::entity::{
    p1_spawn_px, p2_spawn_px, Asteroid, AsteroidSize, Bullet, BulletOwner, Ship, Spark, SparkKind,
    Ufo, BULLET_RADIUS_PX, MAX_ASTEROIDS, MAX_BULLETS, MAX_PLAYERS, MAX_SPARKS, SHIP_RADIUS_PX,
    SHIP_THRUST_ACCEL_FP, UFO_BULLET_TTL, UFO_RADIUS_PX,
};
use crate::math::{
    heading_vec, torus_delta_px, torus_dist_sq_px, Rng, FP_SHIFT, SURFACE_HEIGHT, SURFACE_WIDTH,
};
use crate::sound::{AstroBadgerSynth, SoundEffect, SoundToggle};

/// Default deterministic PRNG seed for a fresh Astro Badger session.
pub const DEFAULT_SEED: u32 = 0xA570_BA01;
/// Fixed simulation step interval in milliseconds (`40 Hz`).
pub const STEP_INTERVAL_MS: u16 = 25;

const MAX_TICK_DT_MS: u16 = 125;
const INITIAL_LIVES_1P: u8 = 3;
const INITIAL_LIVES_2P: u8 = 4;
const MAX_LIVES: u8 = 9;
const BONUS_LIFE_STEP: u32 = 10_000;
const UFO_SCORE: u32 = 200;
const UFO_INITIAL_TIMER: u16 = 520;
const UFO_BULLET_SPEED_FP: i32 = 820;

const ACCENT_CYAN: Color = Color::rgb(0x28, 0xE8, 0xFF);
const ACCENT_GOLD: Color = Color::rgb(0xFF, 0xC8, 0x24);

/// High-level lifecycle phase of [`AstroBadgerSession`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GamePhase {
    /// Active space-combat gameplay.
    Playing,
    /// Gameplay paused by player (`Start` / `P`).
    Paused,
    /// All ships destroyed with zero lives remaining; awaiting restart.
    GameOver,
}

/// Cohesive per-gamepad held-state and edge detector.
#[derive(Clone, Copy, Debug)]
struct PadControl {
    prev: GamepadState,
    turn_dir: i8,
    turn_div: u8,
    thrust_held: bool,
    fire_held: bool,
}

impl PadControl {
    const fn new(pad_id: u8) -> Self {
        Self {
            prev: GamepadState::new(pad_id, 0, 0),
            turn_dir: 0,
            turn_div: 0,
            thrust_held: false,
            fire_held: false,
        }
    }

    fn clear_held(&mut self) {
        self.turn_dir = 0;
        self.turn_div = 0;
        self.thrust_held = false;
        self.fire_held = false;
    }

    fn latch(&mut self, pad: GamepadState) -> GamepadState {
        let prev = self.prev;
        self.prev = pad;
        self.turn_dir = match (pad.left(), pad.right()) {
            (true, false) => -1,
            (false, true) => 1,
            _ => 0,
        };
        if self.turn_dir == 0 {
            self.turn_div = 0;
        }
        self.thrust_held = pad.up() || pad.button(1);
        self.fire_held = pad.button(2) || pad.button(3);
        prev
    }
}

/// Cohesive score, high score, wave, and shared lives tracker that builds its own HUD sidebar.
#[derive(Clone, Copy, Debug)]
struct Scoreboard {
    score: u32,
    high_score: u32,
    wave: u16,
    lives: u8,
    next_bonus_at: u32,
}

impl Scoreboard {
    const fn new(high_score: u32, lives: u8) -> Self {
        Self {
            score: 0,
            high_score,
            wave: 1,
            lives,
            next_bonus_at: BONUS_LIFE_STEP,
        }
    }

    fn add_points(&mut self, pts: u32) {
        self.score = self.score.saturating_add(pts);
        if self.score > self.high_score {
            self.high_score = self.score;
        }
        while self.score >= self.next_bonus_at {
            self.next_bonus_at = self.next_bonus_at.saturating_add(BONUS_LIFE_STEP);
            if self.lives < MAX_LIVES {
                self.lives += 1;
            }
        }
    }

    fn hud_sidebar(&self, language: LanguageTag) -> HudSidebarBoard {
        let is_de = language == LanguageTag::DE;
        let score_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "PUNKTE" } else { "SCORE" }),
            HudText::from_u32_6(self.score),
            HUD_LABEL,
            HUD_VALUE,
        )
        .with_dim_leading_zeros();

        let best_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "REKORD" } else { "BEST" }),
            HudText::from_u32_6(self.high_score),
            ACCENT_GOLD,
            ACCENT_GOLD,
        )
        .with_dim_leading_zeros();

        let wave_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "WELLE" } else { "WAVE" }),
            HudText::from_u16_2(self.wave),
            HUD_LABEL,
            ACCENT_CYAN,
        )
        .with_dim_leading_zeros();

        let lives_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "LEBEN" } else { "LIVES" }),
            HudText::from_u16_2(u16::from(self.lives)),
            HUD_LABEL,
            HUD_VALUE,
        )
        .with_dim_leading_zeros();

        HudSidebarBoard::new(
            HudText::from_str_lossy("ASTRO BADGER"),
            [None; MAX_HUD_SIDEBAR_ROWS],
            ACCENT_CYAN,
        )
        .with_metric(score_metric)
        .with_metric(best_metric)
        .with_metric(wave_metric)
        .with_metric(lives_metric)
    }
}

/// Hardware-blind, zero-heap Astro Badger game session implementing [`ArcadeGame`].
#[derive(Clone, Copy, Debug)]
pub struct AstroBadgerSession {
    language: LanguageTag,
    connected_gamepads: u8,
    seed: u32,
    rng: Rng,
    phase: GamePhase,
    scoreboard: Scoreboard,
    tick_counter: u32,
    tick_accum_ms: u16,
    last_now_ms: Option<u64>,
    ufo_spawn_timer: u16,
    ships: [Ship; MAX_PLAYERS],
    bullets: [Bullet; MAX_BULLETS],
    asteroids: [Asteroid; MAX_ASTEROIDS],
    ufo: Ufo,
    sparks: [Spark; MAX_SPARKS],
    pads: [PadControl; MAX_PLAYERS],
    synth: AstroBadgerSynth,
}

impl AstroBadgerSession {
    /// Creates a fresh English 1-player Astro Badger session with the default deterministic seed.
    #[must_use]
    pub fn new() -> Self {
        Self::with_language_and_gamepads(LanguageTag::EN, 0)
    }

    /// Creates a fresh Astro Badger session in `language`.
    #[must_use]
    pub fn with_language(language: LanguageTag) -> Self {
        Self::with_language_and_gamepads(language, 0)
    }

    /// Creates a fresh Astro Badger session in `language` with `connected_gamepads` bitmask
    /// (bit 1 enables 2-player co-op with a gold/orange P2 fighter).
    #[must_use]
    pub fn with_language_and_gamepads(language: LanguageTag, connected_gamepads: u8) -> Self {
        Self::with_seed(language, connected_gamepads, DEFAULT_SEED)
    }

    /// Creates a fresh Astro Badger session seeded deterministically with `seed`.
    #[must_use]
    pub fn with_seed(language: LanguageTag, connected_gamepads: u8, seed: u32) -> Self {
        let two_player = (connected_gamepads & 0b0010) != 0;
        let (p1x, p1y) = p1_spawn_px(two_player);
        let (p2x, p2y) = p2_spawn_px();
        let ships = [
            Ship::spawn_at(p1x, p1y),
            if two_player {
                Ship::spawn_at(p2x, p2y)
            } else {
                Ship::inactive()
            },
        ];
        let lives = if two_player {
            INITIAL_LIVES_2P
        } else {
            INITIAL_LIVES_1P
        };

        let mut session = Self {
            language,
            connected_gamepads,
            seed,
            rng: Rng::new(seed),
            phase: GamePhase::Playing,
            scoreboard: Scoreboard::new(0, lives),
            tick_counter: 0,
            tick_accum_ms: 0,
            last_now_ms: None,
            ufo_spawn_timer: UFO_INITIAL_TIMER,
            ships,
            bullets: [Bullet::empty(); MAX_BULLETS],
            asteroids: [Asteroid::empty(); MAX_ASTEROIDS],
            ufo: Ufo::inactive(),
            sparks: [Spark::empty(); MAX_SPARKS],
            pads: [PadControl::new(0), PadControl::new(1)],
            synth: AstroBadgerSynth::new(),
        };
        session.spawn_wave_asteroids(1);
        session
    }

    /// Active UI language.
    #[must_use]
    pub const fn language(&self) -> LanguageTag {
        self.language
    }

    /// Current game phase.
    #[must_use]
    pub const fn phase(&self) -> GamePhase {
        self.phase
    }

    /// Current score.
    #[must_use]
    pub const fn score(&self) -> u32 {
        self.scoreboard.score
    }

    /// Highest score achieved in this session.
    #[must_use]
    pub const fn high_score(&self) -> u32 {
        self.scoreboard.high_score
    }

    /// Current wave number (`1..`).
    #[must_use]
    pub const fn wave(&self) -> u16 {
        self.scoreboard.wave
    }

    /// Remaining shared lives.
    #[must_use]
    pub const fn lives(&self) -> u8 {
        self.scoreboard.lives
    }

    /// Local audio mute state.
    #[must_use]
    pub const fn sound_toggle(&self) -> SoundToggle {
        self.synth.toggle()
    }

    /// Number of joined players (`1` or `2`).
    #[must_use]
    pub const fn player_count(&self) -> u8 {
        if self.ships[1].is_joined() {
            2
        } else {
            1
        }
    }

    /// Number of currently active asteroids.
    #[must_use]
    pub fn asteroid_count(&self) -> usize {
        self.asteroids.iter().filter(|a| a.is_active()).count()
    }

    /// Number of currently active bullets.
    #[must_use]
    pub fn bullet_count(&self) -> usize {
        self.bullets.iter().filter(|b| b.is_active()).count()
    }

    /// Returns `true` when the hostile UFO saucer is on screen.
    #[must_use]
    pub const fn ufo_active(&self) -> bool {
        self.ufo.is_active()
    }

    /// Read-only access to player ship `idx` (`0` = P1, `1` = P2).
    #[must_use]
    pub const fn ship(&self, idx: usize) -> Option<&Ship> {
        if idx < MAX_PLAYERS {
            Some(&self.ships[idx])
        } else {
            None
        }
    }

    /// Read-only access to all player ships (used by the renderer).
    pub(crate) const fn ships(&self) -> &[Ship; MAX_PLAYERS] {
        &self.ships
    }

    /// Read-only access to all bullets (used by the renderer).
    pub(crate) const fn bullets(&self) -> &[Bullet; MAX_BULLETS] {
        &self.bullets
    }

    /// Read-only access to all asteroids (used by the renderer).
    pub(crate) const fn asteroids(&self) -> &[Asteroid; MAX_ASTEROIDS] {
        &self.asteroids
    }

    /// Read-only access to the UFO saucer (used by the renderer).
    pub(crate) const fn ufo(&self) -> &Ufo {
        &self.ufo
    }

    /// Read-only access to all spark particles (used by the renderer).
    pub(crate) const fn sparks(&self) -> &[Spark; MAX_SPARKS] {
        &self.sparks
    }

    /// Simulation tick counter (used by the renderer for star twinkle and blink cadence).
    pub(crate) const fn tick_counter(&self) -> u32 {
        self.tick_counter
    }

    /// Builds the declarative right-side HUD board.
    pub(crate) fn hud_sidebar(&self) -> HudSidebarBoard {
        self.scoreboard.hud_sidebar(self.language)
    }

    /// Resets the playfield for a fresh run while preserving `high_score`, mute state, and gamepads.
    pub fn restart(&mut self) {
        let best = self.scoreboard.high_score.max(self.scoreboard.score);
        let muted = self.synth.toggle().is_muted();
        let next_seed = self.seed.wrapping_add(0x0001_0007);
        *self = Self::with_seed(self.language, self.connected_gamepads, next_seed);
        self.scoreboard.high_score = best;
        if muted {
            self.synth.toggle_mute();
        }
    }

    /// Advances the simulation deterministically by one [`STEP_INTERVAL_MS`] (`25 ms`) frame.
    pub fn step_tick(&mut self) -> bool {
        if self.phase != GamePhase::Playing {
            self.synth.set_thrusting(false);
            return false;
        }

        self.tick_counter = self.tick_counter.wrapping_add(1);
        self.apply_held_gamepads();

        let two_player = self.ships[1].is_joined();
        let (p1x, p1y) = p1_spawn_px(two_player);
        let (p2x, p2y) = p2_spawn_px();
        self.ships[0].step(p1x, p1y);
        self.ships[1].step(p2x, p2y);

        let any_thrust = (self.ships[0].is_alive() && self.ships[0].is_thrusting())
            || (self.ships[1].is_alive() && self.ships[1].is_thrusting());
        self.synth.set_thrusting(any_thrust);

        for bullet in &mut self.bullets {
            bullet.step();
        }
        for asteroid in &mut self.asteroids {
            asteroid.step();
        }
        for spark in &mut self.sparks {
            spark.step();
        }

        self.step_ufo();
        self.resolve_collisions();
        self.check_wave_clear();

        true
    }

    fn apply_held_gamepads(&mut self) {
        for idx in 0..MAX_PLAYERS {
            if !self.ships[idx].is_alive() {
                continue;
            }
            let dir = self.pads[idx].turn_dir;
            if dir != 0 {
                self.pads[idx].turn_div = self.pads[idx].turn_div.wrapping_add(1);
                if self.pads[idx].turn_div >= 2 {
                    self.pads[idx].turn_div = 0;
                    self.ships[idx].rotate(dir);
                }
            }
            if self.pads[idx].thrust_held {
                self.ships[idx].apply_thrust(SHIP_THRUST_ACCEL_FP, 3);
            }
            if self.pads[idx].fire_held {
                let _ = self.fire_ship(idx);
            }
        }
    }

    fn step_ufo(&mut self) {
        if self.ufo.is_active() {
            let (jink, fire) = self.ufo.step();
            if jink {
                let vy = match self.rng.next_range(3) {
                    0 => -160,
                    1 => 0,
                    _ => 160,
                };
                self.ufo.set_vy(vy);
            }
            if fire {
                self.fire_ufo_bolt();
            }
            return;
        }

        if self.ufo_spawn_timer > 0 {
            self.ufo_spawn_timer -= 1;
            return;
        }

        let from_left = (self.rng.next_u32() & 1) == 0;
        let y_px = 34 + self.rng.next_range(SURFACE_HEIGHT - 68) as i32;
        self.ufo = Ufo::spawn(from_left, y_px);
        self.synth.play(SoundEffect::UfoAlert);
        let next_cd = UFO_INITIAL_TIMER
            .saturating_sub(self.scoreboard.wave.saturating_mul(32))
            .max(260);
        self.ufo_spawn_timer = next_cd;
    }

    fn fire_ufo_bolt(&mut self) {
        // Pick an alive player to aim toward, or fire at a random heading.
        let target = if self.ships[0].is_alive() {
            Some((self.ships[0].x_px(), self.ships[0].y_px()))
        } else if self.ships[1].is_alive() {
            Some((self.ships[1].x_px(), self.ships[1].y_px()))
        } else {
            None
        };

        let angle = if let Some((tx, ty)) = target {
            let dx = torus_delta_px(tx, self.ufo.x_px(), SURFACE_WIDTH as i32);
            let dy = torus_delta_px(ty, self.ufo.y_px(), SURFACE_HEIGHT as i32);
            let base = approx_heading_32(dx, dy);
            let jitter = self.rng.next_signed(2);
            ((i16::from(base) + jitter as i16).rem_euclid(32)) as u8
        } else {
            (self.rng.next_u32() & 31) as u8
        };

        let (hx, hy) = heading_vec(angle);
        let vx = (hx * UFO_BULLET_SPEED_FP) >> FP_SHIFT;
        let vy = (hy * UFO_BULLET_SPEED_FP) >> FP_SHIFT;
        self.spawn_bullet(Bullet::spawn(
            self.ufo.x_fp(),
            self.ufo.y_fp(),
            vx,
            vy,
            UFO_BULLET_TTL,
            BulletOwner::Ufo,
        ));
    }

    fn resolve_collisions(&mut self) {
        // 1. Bullets vs Asteroids & UFO & Ships
        for bi in 0..MAX_BULLETS {
            if !self.bullets[bi].is_active() {
                continue;
            }
            let bx = self.bullets[bi].x_fp();
            let by = self.bullets[bi].y_fp();
            let owner = self.bullets[bi].owner();

            if owner.is_player() {
                // Check asteroids
                let mut hit_asteroid = None;
                for (ai, asteroid) in self.asteroids.iter().enumerate() {
                    if !asteroid.is_active() {
                        continue;
                    }
                    let r = asteroid.radius_px() + BULLET_RADIUS_PX;
                    if torus_dist_sq_px(bx, by, asteroid.x_fp(), asteroid.y_fp()) <= r * r {
                        hit_asteroid = Some(ai);
                        break;
                    }
                }
                if let Some(ai) = hit_asteroid {
                    self.bullets[bi].deactivate();
                    self.destroy_asteroid(ai);
                    continue;
                }

                // Check UFO
                if self.ufo.is_active() {
                    let r = UFO_RADIUS_PX + BULLET_RADIUS_PX;
                    if torus_dist_sq_px(bx, by, self.ufo.x_fp(), self.ufo.y_fp()) <= r * r {
                        let ux = self.ufo.x_fp();
                        let uy = self.ufo.y_fp();
                        self.bullets[bi].deactivate();
                        self.ufo.deactivate();
                        self.scoreboard.add_points(UFO_SCORE);
                        self.spawn_explosion_sparks(ux, uy, 10, SparkKind::Magenta);
                        self.synth.play(SoundEffect::AsteroidExplode);
                        continue;
                    }
                }
            } else {
                // UFO plasma bolt vs player ships
                for si in 0..MAX_PLAYERS {
                    if !self.ships[si].is_alive() || self.ships[si].is_invulnerable() {
                        continue;
                    }
                    let r = SHIP_RADIUS_PX + BULLET_RADIUS_PX;
                    if torus_dist_sq_px(bx, by, self.ships[si].x_fp(), self.ships[si].y_fp())
                        <= r * r
                    {
                        self.bullets[bi].deactivate();
                        self.hit_ship(si);
                        break;
                    }
                }
            }
        }

        // 2. Ships vs Asteroids & UFO
        for si in 0..MAX_PLAYERS {
            if !self.ships[si].is_alive() || self.ships[si].is_invulnerable() {
                continue;
            }
            let sx = self.ships[si].x_fp();
            let sy = self.ships[si].y_fp();

            let mut hit_asteroid = None;
            for (ai, asteroid) in self.asteroids.iter().enumerate() {
                if !asteroid.is_active() {
                    continue;
                }
                let r = asteroid.radius_px() + SHIP_RADIUS_PX - 2;
                if torus_dist_sq_px(sx, sy, asteroid.x_fp(), asteroid.y_fp()) <= r * r {
                    hit_asteroid = Some(ai);
                    break;
                }
            }
            let mut crashed = false;
            if let Some(ai) = hit_asteroid {
                self.destroy_asteroid(ai);
                crashed = true;
            }

            if !crashed && self.ufo.is_active() {
                let r = UFO_RADIUS_PX + SHIP_RADIUS_PX - 1;
                if torus_dist_sq_px(sx, sy, self.ufo.x_fp(), self.ufo.y_fp()) <= r * r {
                    let ux = self.ufo.x_fp();
                    let uy = self.ufo.y_fp();
                    self.ufo.deactivate();
                    self.spawn_explosion_sparks(ux, uy, 8, SparkKind::Magenta);
                    crashed = true;
                }
            }

            if crashed {
                self.hit_ship(si);
            }
        }
    }

    fn destroy_asteroid(&mut self, idx: usize) {
        let ast = self.asteroids[idx];
        self.asteroids[idx].deactivate();
        self.scoreboard.add_points(ast.size().points());
        self.synth.play(SoundEffect::AsteroidExplode);

        let spark_kind = match ast.size() {
            AsteroidSize::Large => SparkKind::Cyan,
            AsteroidSize::Medium => SparkKind::Magenta,
            AsteroidSize::Small => SparkKind::Gold,
        };
        let spark_count = match ast.size() {
            AsteroidSize::Large => 8,
            AsteroidSize::Medium => 6,
            AsteroidSize::Small => 4,
        };
        self.spawn_explosion_sparks(ast.x_fp(), ast.y_fp(), spark_count, spark_kind);

        if let Some(child_size) = ast.size().split_child() {
            let base_speed = match child_size {
                AsteroidSize::Large => 180,
                AsteroidSize::Medium => 250,
                AsteroidSize::Small => 330,
            } + i32::from(self.scoreboard.wave.min(10)) * 18;

            for side in 0..2 {
                let dir_angle = ((self.rng.next_u32() & 31) as u8).wrapping_add(side * 16) & 31;
                let (hx, hy) = heading_vec(dir_angle);
                let vx = (hx * base_speed) >> FP_SHIFT;
                let vy = (hy * base_speed) >> FP_SHIFT;
                let spin = if (self.rng.next_u32() & 1) == 0 {
                    1
                } else {
                    -1
                };
                let shape_seed = (self.rng.next_u32() & 0xFF) as u8;
                self.spawn_asteroid(Asteroid::spawn(
                    ast.x_fp() + hx * 4,
                    ast.y_fp() + hy * 4,
                    vx,
                    vy,
                    child_size,
                    dir_angle,
                    spin,
                    shape_seed,
                ));
            }
        }
    }

    fn hit_ship(&mut self, idx: usize) {
        let sx = self.ships[idx].x_fp();
        let sy = self.ships[idx].y_fp();
        let kind = if idx == 0 {
            SparkKind::Cyan
        } else {
            SparkKind::Gold
        };
        self.spawn_explosion_sparks(sx, sy, 12, kind);
        self.synth.play(SoundEffect::ShipHit);

        if self.scoreboard.lives > 0 {
            self.scoreboard.lives -= 1;
        }

        let will_respawn = self.scoreboard.lives > 0;
        self.ships[idx].destroy(will_respawn);

        let any_remaining = self.ships.iter().any(|s| s.is_alive() || s.is_respawning());
        if !any_remaining {
            self.trigger_game_over();
        }
    }

    fn check_wave_clear(&mut self) {
        if self.phase != GamePhase::Playing {
            return;
        }
        if self.asteroid_count() == 0 {
            self.scoreboard.wave = self.scoreboard.wave.saturating_add(1);
            self.synth
                .set_tempo_tier(self.scoreboard.wave.min(12) as u8);
            self.synth.play(SoundEffect::WaveClear);
            for ship in &mut self.ships {
                ship.grant_invuln(48);
            }
            self.spawn_wave_asteroids(self.scoreboard.wave);
        }
    }

    fn spawn_wave_asteroids(&mut self, wave: u16) {
        let count = (3 + usize::from(wave)).min(8);
        let speed = 150 + i32::from(wave.min(12)) * 22;
        let cx = (SURFACE_WIDTH / 2) as i32;
        let cy = (SURFACE_HEIGHT / 2) as i32;

        for _ in 0..count {
            let mut px = 0i32;
            let mut py = 0i32;
            for _attempt in 0..16 {
                let candidate_x = self.rng.next_range(SURFACE_WIDTH) as i32;
                let candidate_y = self.rng.next_range(SURFACE_HEIGHT) as i32;
                let dx = torus_delta_px(candidate_x, cx, SURFACE_WIDTH as i32);
                let dy = torus_delta_px(candidate_y, cy, SURFACE_HEIGHT as i32);
                if dx * dx + dy * dy >= 68 * 68 {
                    px = candidate_x;
                    py = candidate_y;
                    break;
                }
            }
            let heading = (self.rng.next_u32() & 31) as u8;
            let (hx, hy) = heading_vec(heading);
            let vx = (hx * speed) >> FP_SHIFT;
            let vy = (hy * speed) >> FP_SHIFT;
            let spin = if (self.rng.next_u32() & 1) == 0 {
                1
            } else {
                -1
            };
            let shape_seed = (self.rng.next_u32() & 0xFF) as u8;
            self.spawn_asteroid(Asteroid::spawn(
                px << FP_SHIFT,
                py << FP_SHIFT,
                vx,
                vy,
                AsteroidSize::Large,
                heading,
                spin,
                shape_seed,
            ));
        }
    }

    fn spawn_asteroid(&mut self, asteroid: Asteroid) {
        for slot in &mut self.asteroids {
            if !slot.is_active() {
                *slot = asteroid;
                return;
            }
        }
    }

    fn spawn_bullet(&mut self, bullet: Bullet) -> bool {
        for slot in &mut self.bullets {
            if !slot.is_active() {
                *slot = bullet;
                return true;
            }
        }
        false
    }

    fn spawn_explosion_sparks(&mut self, x: i32, y: i32, count: usize, kind: SparkKind) {
        let mut spawned = 0usize;
        for slot in &mut self.sparks {
            if spawned >= count {
                break;
            }
            if !slot.is_active() {
                let heading = (self.rng.next_u32() & 31) as u8;
                let (hx, hy) = heading_vec(heading);
                let spd = 180 + self.rng.next_range(340) as i32;
                let vx = (hx * spd) >> FP_SHIFT;
                let vy = (hy * spd) >> FP_SHIFT;
                let ttl = 10 + (self.rng.next_range(12) as u8);
                *slot = Spark::spawn(x, y, vx, vy, ttl, kind);
                spawned += 1;
            }
        }
    }

    fn fire_ship(&mut self, idx: usize) -> bool {
        if self.phase != GamePhase::Playing || idx >= MAX_PLAYERS {
            return false;
        }
        let owner = if idx == 0 {
            BulletOwner::Player1
        } else {
            BulletOwner::Player2
        };
        if let Some(bullet) = self.ships[idx].try_fire(owner) {
            if self.spawn_bullet(bullet) {
                self.synth.play(SoundEffect::Laser);
                return true;
            }
        }
        false
    }

    fn hyperspace_ship(&mut self, idx: usize) -> bool {
        if self.phase != GamePhase::Playing || idx >= MAX_PLAYERS {
            return false;
        }
        let old_x = self.ships[idx].x_fp();
        let old_y = self.ships[idx].y_fp();
        let target_x = 24 + self.rng.next_range(SURFACE_WIDTH - 48) as i32;
        let target_y = 24 + self.rng.next_range(SURFACE_HEIGHT - 48) as i32;
        if self.ships[idx].try_hyperspace(target_x, target_y) {
            let kind = if idx == 0 {
                SparkKind::Cyan
            } else {
                SparkKind::Gold
            };
            self.spawn_explosion_sparks(old_x, old_y, 6, kind);
            self.spawn_explosion_sparks(self.ships[idx].x_fp(), self.ships[idx].y_fp(), 6, kind);
            self.synth.play(SoundEffect::Hyperspace);
            true
        } else {
            false
        }
    }

    fn ensure_p2_joined(&mut self) {
        if !self.ships[1].is_joined() && self.phase != GamePhase::GameOver {
            let (p2x, p2y) = p2_spawn_px();
            self.ships[1] = Ship::spawn_at(p2x, p2y);
        }
    }

    fn toggle_pause(&mut self) -> bool {
        match self.phase {
            GamePhase::Playing => {
                self.phase = GamePhase::Paused;
                self.synth.pause_bgm();
                for pad in &mut self.pads {
                    pad.clear_held();
                }
                true
            }
            GamePhase::Paused => {
                self.phase = GamePhase::Playing;
                self.synth.resume_bgm();
                true
            }
            GamePhase::GameOver => false,
        }
    }

    fn trigger_game_over(&mut self) {
        self.phase = GamePhase::GameOver;
        self.synth.pause_bgm();
        self.synth.play(SoundEffect::GameOver);
        for pad in &mut self.pads {
            pad.clear_held();
        }
    }

    fn handle_gamepad(&mut self, pad: GamepadState) -> bool {
        let idx = usize::from(pad.pad_id());
        if idx >= MAX_PLAYERS {
            return false;
        }
        if idx == 1 {
            self.connected_gamepads |= 0b0010;
            self.ensure_p2_joined();
        }

        let prev = self.pads[idx].latch(pad);

        let r1_edge = pad.button(6) && !prev.button(6);
        let start_edge = pad.button(10) && !prev.button(10);
        let b1_edge = pad.button(1) && !prev.button(1);
        let b2_edge = pad.button(2) && !prev.button(2);
        let b3_edge = pad.button(3) && !prev.button(3);
        let b4_edge = pad.button(4) && !prev.button(4);

        if r1_edge {
            self.synth.toggle_mute();
            return true;
        }

        if self.phase == GamePhase::GameOver {
            if start_edge || b2_edge || b3_edge {
                self.restart();
                return true;
            }
            return false;
        }

        if start_edge {
            return self.toggle_pause();
        }

        if self.phase != GamePhase::Playing {
            return false;
        }

        let mut changed = false;

        if pad.left() && !prev.left() {
            self.ships[idx].rotate(-1);
            self.pads[idx].turn_div = 0;
            changed = true;
        } else if pad.right() && !prev.right() {
            self.ships[idx].rotate(1);
            self.pads[idx].turn_div = 0;
            changed = true;
        }

        if (pad.up() && !prev.up()) || b1_edge {
            self.ships[idx].apply_thrust(SHIP_THRUST_ACCEL_FP, 4);
            changed = true;
        }

        if b2_edge || b3_edge {
            changed |= self.fire_ship(idx);
        }

        if b4_edge {
            changed |= self.hyperspace_ship(idx);
        }

        changed
    }

    /// Test-only helper: clears all asteroids and spawns a single asteroid at pixel `(px, py)`.
    #[cfg(test)]
    pub(crate) fn set_single_test_asteroid(&mut self, px: i32, py: i32, size: AsteroidSize) {
        self.asteroids = [Asteroid::empty(); MAX_ASTEROIDS];
        self.asteroids[0] = Asteroid::spawn(px << FP_SHIFT, py << FP_SHIFT, 0, 0, size, 0, 1, 7);
    }

    /// Test-only helper: clears spawn invulnerability on player ship `idx`.
    #[cfg(test)]
    pub(crate) fn clear_ship_invuln_for_test(&mut self, idx: usize) {
        if idx < MAX_PLAYERS {
            self.ships[idx].clear_invuln();
        }
    }
}

impl Default for AstroBadgerSession {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSource for AstroBadgerSession {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        self.synth.mix_stereo_i16(out);
    }
}

impl ArcadeGame for AstroBadgerSession {
    fn tick_effect(&mut self, now_ms: u64) -> TickEffect {
        let Some(prev) = self.last_now_ms else {
            self.last_now_ms = Some(now_ms);
            return TickEffect::Idle;
        };
        if now_ms <= prev {
            return TickEffect::Idle;
        }
        self.last_now_ms = Some(now_ms);
        let dt = now_ms.saturating_sub(prev).min(u64::from(MAX_TICK_DT_MS)) as u16;
        self.tick_accum_ms = self.tick_accum_ms.saturating_add(dt);

        let mut advanced = false;
        while self.tick_accum_ms >= STEP_INTERVAL_MS {
            self.tick_accum_ms -= STEP_INTERVAL_MS;
            if self.step_tick() {
                advanced = true;
            }
        }

        if advanced {
            TickEffect::MediaOnly
        } else {
            TickEffect::Idle
        }
    }

    fn handle_input(&mut self, input: AppInput) -> bool {
        match input {
            AppInput::Gamepad(pad) => self.handle_gamepad(pad),
            AppInput::Char('m' | 'M') => {
                self.synth.toggle_mute();
                true
            }
            AppInput::Char('p' | 'P') => {
                if self.phase == GamePhase::GameOver {
                    self.restart();
                    true
                } else {
                    self.toggle_pause()
                }
            }
            AppInput::Char(' ') | AppInput::Enter => {
                if self.phase == GamePhase::GameOver {
                    self.restart();
                    true
                } else if self.phase == GamePhase::Paused {
                    self.toggle_pause()
                } else {
                    self.fire_ship(0)
                }
            }
            AppInput::ArrowLeft | AppInput::Char('a' | 'A') => {
                if self.phase == GamePhase::Playing && self.ships[0].is_alive() {
                    self.ships[0].rotate(-1);
                    true
                } else {
                    false
                }
            }
            AppInput::ArrowRight | AppInput::Char('d' | 'D') => {
                if self.phase == GamePhase::Playing && self.ships[0].is_alive() {
                    self.ships[0].rotate(1);
                    true
                } else {
                    false
                }
            }
            AppInput::ArrowUp | AppInput::Char('w' | 'W') => {
                if self.phase == GamePhase::Playing && self.ships[0].is_alive() {
                    self.ships[0].apply_thrust(SHIP_THRUST_ACCEL_FP * 2, 6);
                    true
                } else {
                    false
                }
            }
            AppInput::ArrowDown | AppInput::Char('s' | 'S' | 'h' | 'H') => self.hyperspace_ship(0),
            _ => false,
        }
    }

    fn suspend_clock(&mut self) {
        self.last_now_ms = None;
        self.tick_accum_ms = 0;
        self.synth.set_thrusting(false);
        for pad in &mut self.pads {
            pad.clear_held();
        }
    }

    fn set_connected_gamepads(&mut self, mask: u8) {
        self.connected_gamepads = mask;
        if (mask & 0b0010) != 0 {
            self.ensure_p2_joined();
        }
    }

    fn handle_confirm(&mut self) -> bool {
        if self.phase == GamePhase::GameOver {
            self.restart();
            true
        } else if self.phase == GamePhase::Paused {
            self.toggle_pause()
        } else {
            self.fire_ship(0)
        }
    }
}

/// Fast integer approximation of the nearest 32-step heading from `(dx, dy)`.
fn approx_heading_32(dx: i32, dy: i32) -> u8 {
    let mut best_angle = 0u8;
    let mut best_dot = i32::MIN;
    let mut a = 0u8;
    while a < 32 {
        let (hx, hy) = heading_vec(a);
        let dot = dx * hx + dy * hy;
        if dot > best_dot {
            best_dot = dot;
            best_angle = a;
        }
        a += 1;
    }
    best_angle
}
