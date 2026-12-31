//! Core SNES 16-bit platformer simulation engine (`SuperBadgerSession`) for Super Badger
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

use badger_abi::{AudioSource, LanguageTag};
use badger_compositor::{AppInput, ArcadeGame, GamepadState, TickEffect};

use crate::entity::{
    rects_overlap, Enemy, EnemyState, Facing, Fireball, MovingPlatform, Particle, ParticleKind,
    Player, PowerState, PowerUp, PowerUpKind, ReserveItem, MAX_ENEMIES, MAX_FIREBALLS,
    MAX_PARTICLES, MAX_POWERUPS, ONE_PX, POS_SHIFT,
};
use crate::level::{
    EnemySpawnKind, StageId, StageMap, Tile, LEVEL_COLS, LEVEL_ROWS, MAX_PLATFORMS, SURFACE_HEIGHT,
    SURFACE_WIDTH, TILE_SIZE,
};
use crate::sound::{MusicTrack, SoundToggle, SuperBadgerSfx, SuperBadgerSynth};
use crate::world_map::{MapDir, WorldMapState};

/// Fixed simulation step interval (`25 ms` = 40 Hz, crisp and Pi Zero friendly).
pub const STEP_INTERVAL_MS: u64 = 25;
/// Starting lives count (classic Mario 3 lives).
pub const INITIAL_LIVES: u8 = 3;
/// Stage countdown timer in seconds.
pub const STAGE_TIME_SECONDS: u16 = 300;
/// Ticks per countdown second (`40 * 25 ms = 1000 ms`).
const TICKS_PER_SECOND: u8 = 40;

// Physics tuning constants (Q8 fixed-point: 256 = 1 px/tick at 40 Hz).
const GRAVITY_Q8: i32 = 132;
const MAX_FALL_Q8: i32 = 1_664; // 6.5 px/tick
const WALK_ACCEL_Q8: i32 = 64;
const RUN_ACCEL_Q8: i32 = 88;
const GROUND_FRICTION_Q8: i32 = 58;
const AIR_FRICTION_Q8: i32 = 18;
const MAX_WALK_VX_Q8: i32 = 640; // 2.5 px/tick
const MAX_RUN_VX_Q8: i32 = 960; // 3.75 px/tick
const MAX_STAR_VX_Q8: i32 = 1_120;
const JUMP_VEL_Q8: i32 = -1_720;
const RUN_JUMP_BONUS_Q8: i32 = -160;
const SPIN_JUMP_VEL_Q8: i32 = -1_580;
const STOMP_BOUNCE_Q8: i32 = -1_360;
const SMALL_HOP_Q8: i32 = -1_020;

/// High-level screen / lifecycle phase of [`SuperBadgerSession`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GamePhase {
    /// Animated SNES Title Screen.
    Title,
    /// Interactive Super Mario World Overworld Map with branching & reconverging routes!
    WorldMap,
    /// Brief classic SMW course intro card (`WORLD 1-1 BADGER ISLAND`).
    StageIntro { timer: u8 },
    /// Live interactive side-scrolling gameplay.
    Playing,
    /// Paused overlay (freezes simulation).
    Paused,
    /// Goal gate / castle axe cleared — tallying time bonus.
    StageClear { timer: u8, bonus: u32 },
    /// Classic Mario death hop before respawning or Game Over.
    Dying { timer: u8 },
    /// Out of lives — press Start/B3 to return to the Overworld Map with fresh lives.
    GameOver { timer: u8 },
    /// King Spike defeated! Press B3/Start to return to the Overworld Map.
    Victory { timer: u16 },
}

/// Instantaneous sampled control state (combining gamepad + keyboard).
#[derive(Clone, Copy, Debug, Default)]
struct ControlState {
    left: bool,
    right: bool,
    up: bool,
    down: bool,
    jump: bool,
    spin: bool,
    run_fire: bool,
    jump_pressed: bool,
    spin_pressed: bool,
    fire_pressed: bool,
    // Keyboard hold decay timers so discrete AppInput key pulses feel smooth.
    kb_left_hold: u8,
    kb_right_hold: u8,
    kb_down_hold: u8,
    kb_run_hold: u8,
    kb_jump_hold: u8,
}

/// Complete zero-heap SNES 16-bit Super Badger game session (`#![no_std]`).
pub struct SuperBadgerSession {
    language: LanguageTag,
    phase: GamePhase,
    world_map: WorldMapState,
    map: StageMap,
    player: Player,
    enemies: [Enemy; MAX_ENEMIES],
    powerups: [PowerUp; MAX_POWERUPS],
    fireballs: [Fireball; MAX_FIREBALLS],
    particles: [Particle; MAX_PARTICLES],
    platforms: [MovingPlatform; MAX_PLATFORMS],
    camera_x_px: i32,
    camera_y_px: i32,
    score: u32,
    coins: u16,
    lives: u8,
    time_left: u16,
    time_subticks: u8,
    checkpoint_reached: bool,
    tick_count: u32,
    goal_tape_y_px: i32,
    boss_defeated: bool,
    controls: ControlState,
    prev_pad: GamepadState,
    last_ms: Option<u64>,
    synth: SuperBadgerSynth,
}

impl SuperBadgerSession {
    /// Creates a new Super Badger session starting on the animated SNES Title Screen.
    #[must_use]
    pub fn with_language(language: LanguageTag) -> Self {
        let stage = StageId::BadgerIsland;
        let map = StageMap::generate(stage);
        let player = Player::spawn(2, 10, PowerState::Small, ReserveItem::None);
        let mut session = Self {
            language,
            phase: GamePhase::Title,
            world_map: WorldMapState::new(),
            map,
            player,
            enemies: [Enemy::inactive(); MAX_ENEMIES],
            powerups: [PowerUp::inactive(); MAX_POWERUPS],
            fireballs: [Fireball::inactive(); MAX_FIREBALLS],
            particles: [Particle::inactive(); MAX_PARTICLES],
            platforms: [MovingPlatform::inactive(); MAX_PLATFORMS],
            camera_x_px: 0,
            camera_y_px: 12,
            score: 0,
            coins: 0,
            lives: INITIAL_LIVES,
            time_left: STAGE_TIME_SECONDS,
            time_subticks: 0,
            checkpoint_reached: false,
            tick_count: 0,
            goal_tape_y_px: 7 * TILE_SIZE,
            boss_defeated: false,
            controls: ControlState::default(),
            prev_pad: GamepadState::default(),
            last_ms: None,
            synth: SuperBadgerSynth::new(),
        };
        session.populate_stage_entities();
        session.synth.set_track(MusicTrack::Title);
        session
    }

    #[must_use]
    pub const fn language(&self) -> LanguageTag {
        self.language
    }

    #[must_use]
    pub const fn phase(&self) -> GamePhase {
        self.phase
    }

    #[must_use]
    pub const fn stage(&self) -> StageId {
        self.map.stage()
    }

    #[must_use]
    pub const fn selected_stage(&self) -> StageId {
        self.world_map.current_stage()
    }

    #[must_use]
    pub const fn world_map(&self) -> &WorldMapState {
        &self.world_map
    }

    /// Mutable access to the Overworld Map progression state (useful for previews and tests).
    pub fn world_map_mut(&mut self) -> &mut WorldMapState {
        &mut self.world_map
    }

    #[must_use]
    pub const fn map(&self) -> &StageMap {
        &self.map
    }

    #[must_use]
    pub const fn player(&self) -> &Player {
        &self.player
    }

    #[must_use]
    pub const fn enemies(&self) -> &[Enemy; MAX_ENEMIES] {
        &self.enemies
    }

    #[must_use]
    pub const fn powerups(&self) -> &[PowerUp; MAX_POWERUPS] {
        &self.powerups
    }

    #[must_use]
    pub const fn fireballs(&self) -> &[Fireball; MAX_FIREBALLS] {
        &self.fireballs
    }

    #[must_use]
    pub const fn particles(&self) -> &[Particle; MAX_PARTICLES] {
        &self.particles
    }

    #[must_use]
    pub const fn platforms(&self) -> &[MovingPlatform; MAX_PLATFORMS] {
        &self.platforms
    }

    #[must_use]
    pub const fn camera_x_px(&self) -> i32 {
        self.camera_x_px
    }

    #[must_use]
    pub const fn camera_y_px(&self) -> i32 {
        self.camera_y_px
    }

    #[must_use]
    pub const fn score(&self) -> u32 {
        self.score
    }

    #[must_use]
    pub const fn coins(&self) -> u16 {
        self.coins
    }

    #[must_use]
    pub const fn lives(&self) -> u8 {
        self.lives
    }

    #[must_use]
    pub const fn time_left(&self) -> u16 {
        self.time_left
    }

    #[must_use]
    pub const fn tick_count(&self) -> u32 {
        self.tick_count
    }

    #[must_use]
    pub const fn goal_tape_y_px(&self) -> i32 {
        self.goal_tape_y_px
    }

    #[must_use]
    pub const fn checkpoint_reached(&self) -> bool {
        self.checkpoint_reached
    }

    #[must_use]
    pub const fn sound_toggle(&self) -> SoundToggle {
        self.synth.sound_toggle()
    }

    /// Immediately starts playing `stage` (skipping the title screen, map, and intro card; ideal
    /// for deterministic screenshots and tests).
    pub fn start_stage_immediately(&mut self, stage: StageId) {
        self.world_map.focus_stage(stage);
        self.score = 0;
        self.coins = 0;
        self.lives = INITIAL_LIVES;
        self.checkpoint_reached = false;
        self.load_stage(stage, PowerState::Small, ReserveItem::None, false);
        self.phase = GamePhase::Playing;
        self.synth.set_track(MusicTrack::for_stage(stage));
    }

    /// Opens the interactive Badger Land Overworld Map (from Title or after clearing a stage).
    pub fn open_world_map(&mut self) {
        self.phase = GamePhase::WorldMap;
        self.synth.set_track(MusicTrack::WorldMap);
    }

    /// Enters the currently selected stage on the Overworld Map via the classic SMW intro card.
    pub fn enter_selected_stage(&mut self) {
        if self.world_map.is_walking() {
            return;
        }
        let stage = self.world_map.current_stage();
        self.checkpoint_reached = false;
        self.load_stage(stage, self.player.power, self.player.reserve, false);
        self.phase = GamePhase::StageIntro { timer: 44 };
        self.synth.set_track(MusicTrack::Silent);
    }

    /// Starts a fresh campaign on the Overworld Map.
    pub fn start_campaign(&mut self) {
        self.score = 0;
        self.coins = 0;
        self.lives = INITIAL_LIVES;
        self.checkpoint_reached = false;
        self.world_map = WorldMapState::new();
        self.player = Player::spawn(2, 10, PowerState::Small, ReserveItem::None);
        self.open_world_map();
    }

    fn load_stage(
        &mut self,
        stage: StageId,
        power: PowerState,
        reserve: ReserveItem,
        at_checkpoint: bool,
    ) {
        self.map = StageMap::generate(stage);
        let spawn_col = if at_checkpoint {
            i32::from(self.map.checkpoint_col())
        } else {
            2
        };
        self.player = Player::spawn(spawn_col, 10, power, reserve);
        self.time_left = STAGE_TIME_SECONDS;
        self.time_subticks = 0;
        self.boss_defeated = false;
        self.controls = ControlState::default();
        self.powerups = [PowerUp::inactive(); MAX_POWERUPS];
        self.fireballs = [Fireball::inactive(); MAX_FIREBALLS];
        self.particles = [Particle::inactive(); MAX_PARTICLES];
        self.populate_stage_entities();
        self.update_camera_immediate();
    }

    fn populate_stage_entities(&mut self) {
        self.enemies = [Enemy::inactive(); MAX_ENEMIES];
        for (i, spawn) in self.map.enemy_spawns().iter().enumerate() {
            if let Some(s) = *spawn {
                self.enemies[i] = Enemy::from_spawn(s);
            }
        }
        self.platforms = [MovingPlatform::inactive(); MAX_PLATFORMS];
        for (i, spawn) in self.map.platform_spawns().iter().enumerate() {
            if let Some(s) = *spawn {
                self.platforms[i] = MovingPlatform::from_spawn(s);
            }
        }
    }

    fn update_camera_immediate(&mut self) {
        let max_cam_x = (LEVEL_COLS as i32) * TILE_SIZE - (SURFACE_WIDTH as i32);
        let target_x = self.player.x_px() - (SURFACE_WIDTH as i32) / 3;
        self.camera_x_px = target_x.clamp(0, max_cam_x);
        let max_cam_y = (LEVEL_ROWS as i32) * TILE_SIZE - (SURFACE_HEIGHT as i32);
        self.camera_y_px = max_cam_y.max(0);
    }

    fn update_camera_smooth(&mut self) {
        let max_cam_x = (LEVEL_COLS as i32) * TILE_SIZE - (SURFACE_WIDTH as i32);
        let lead = match self.player.facing {
            Facing::Right => 104,
            Facing::Left => 148,
        };
        let target_x = (self.player.x_px() - lead).clamp(0, max_cam_x);
        let diff = target_x - self.camera_x_px;
        self.camera_x_px += diff.clamp(-6, 6);

        let max_cam_y = ((LEVEL_ROWS as i32) * TILE_SIZE - (SURFACE_HEIGHT as i32)).max(0);
        let target_y = if self.player.y_px() < 48 {
            0
        } else {
            max_cam_y
        };
        let dy = target_y - self.camera_y_px;
        self.camera_y_px += dy.clamp(-2, 2);
    }

    /// Advances the simulation deterministically by one `STEP_INTERVAL_MS` (`25 ms`) tick.
    pub fn step_once(&mut self) {
        self.tick_count = self.tick_count.wrapping_add(1);
        self.decay_keyboard_holds();

        match self.phase {
            GamePhase::Title => {
                // Gently pan the live Badger Island preview on the title screen!
                let max_pan = 420;
                let cycle = (self.tick_count as i32) % (max_pan * 2);
                self.camera_x_px = if cycle < max_pan {
                    cycle
                } else {
                    max_pan * 2 - cycle
                };
            }
            GamePhase::WorldMap => {
                self.world_map.tick();
            }
            GamePhase::StageIntro { timer } => {
                if timer <= 1 {
                    self.phase = GamePhase::Playing;
                    self.synth
                        .set_track(MusicTrack::for_stage(self.map.stage()));
                } else {
                    self.phase = GamePhase::StageIntro { timer: timer - 1 };
                }
            }
            GamePhase::Paused => {}
            GamePhase::Playing => {
                self.step_playing();
            }
            GamePhase::StageClear { timer, bonus } => {
                self.step_particles();
                // Badger walks cheerfully toward the right edge.
                self.player.facing = Facing::Right;
                self.player.anim_ticks = self.player.anim_ticks.wrapping_add(1);
                if timer <= 1 {
                    let cleared = self.map.stage();
                    self.world_map.mark_stage_cleared(cleared);
                    self.checkpoint_reached = false;
                    if cleared.is_final_castle() {
                        self.phase = GamePhase::Victory { timer: 0 };
                        self.synth.set_track(MusicTrack::Title);
                    } else {
                        self.open_world_map();
                    }
                } else {
                    self.phase = GamePhase::StageClear {
                        timer: timer - 1,
                        bonus,
                    };
                }
            }
            GamePhase::Dying { timer } => {
                // Classic Mario death hop arc!
                if timer < 42 {
                    self.player.vy_q8 = (self.player.vy_q8 + GRAVITY_Q8).min(MAX_FALL_Q8);
                    self.player.y_q8 += self.player.vy_q8;
                }
                if timer <= 1 {
                    if self.lives > 1 {
                        self.lives -= 1;
                        let stage = self.map.stage();
                        let cp = self.checkpoint_reached;
                        self.load_stage(stage, PowerState::Small, self.player.reserve, cp);
                        self.phase = GamePhase::StageIntro { timer: 40 };
                        self.synth.set_track(MusicTrack::Silent);
                    } else {
                        self.lives = 0;
                        self.phase = GamePhase::GameOver { timer: 120 };
                        self.synth.set_track(MusicTrack::Silent);
                        self.synth.trigger_sfx(SuperBadgerSfx::GameOver);
                    }
                } else {
                    self.phase = GamePhase::Dying { timer: timer - 1 };
                }
            }
            GamePhase::GameOver { timer } => {
                if timer > 1 {
                    self.phase = GamePhase::GameOver { timer: timer - 1 };
                }
            }
            GamePhase::Victory { timer } => {
                self.phase = GamePhase::Victory {
                    timer: timer.wrapping_add(1),
                };
            }
        }

        // Clear one-shot edge triggers after consuming them.
        self.controls.jump_pressed = false;
        self.controls.spin_pressed = false;
        self.controls.fire_pressed = false;
    }

    fn decay_keyboard_holds(&mut self) {
        if self.controls.kb_left_hold > 0 {
            self.controls.kb_left_hold -= 1;
            if self.controls.kb_left_hold == 0 && !self.prev_pad.left() {
                self.controls.left = false;
            }
        }
        if self.controls.kb_right_hold > 0 {
            self.controls.kb_right_hold -= 1;
            if self.controls.kb_right_hold == 0 && !self.prev_pad.right() {
                self.controls.right = false;
            }
        }
        if self.controls.kb_down_hold > 0 {
            self.controls.kb_down_hold -= 1;
            if self.controls.kb_down_hold == 0 && !self.prev_pad.down() {
                self.controls.down = false;
            }
        }
        if self.controls.kb_run_hold > 0 {
            self.controls.kb_run_hold -= 1;
            if self.controls.kb_run_hold == 0
                && !self.prev_pad.button(4)
                && !self.prev_pad.button(1)
            {
                self.controls.run_fire = false;
            }
        }
        if self.controls.kb_jump_hold > 0 {
            self.controls.kb_jump_hold -= 1;
            if self.controls.kb_jump_hold == 0 && !self.prev_pad.button(3) {
                self.controls.jump = false;
            }
        }
    }

    fn step_playing(&mut self) {
        self.map.tick_bumps();

        // Update SMW Goal Gate rising/falling white tape!
        let tape_phase = (self.tick_count % 80) as i32;
        let tri = if tape_phase < 40 {
            tape_phase
        } else {
            80 - tape_phase
        };
        // Oscillates smoothly between row 4.5 (72 px) and row 9.5 (152 px).
        self.goal_tape_y_px = 72 + tri * 2;

        // Countdown timer.
        self.time_subticks += 1;
        if self.time_subticks >= TICKS_PER_SECOND {
            self.time_subticks = 0;
            if self.time_left > 0 {
                self.time_left -= 1;
            }
            if self.time_left == 0 {
                self.kill_player();
                return;
            }
        }

        // Update moving platforms first so player riding them moves cleanly.
        for plat in &mut self.platforms {
            plat.update(self.tick_count);
        }

        self.step_player();
        if !matches!(self.phase, GamePhase::Playing) {
            return;
        }

        self.step_powerups();
        self.step_fireballs();
        self.step_enemies();
        self.step_particles();
        self.update_camera_smooth();
    }

    fn step_player(&mut self) {
        // Timers.
        if self.player.hurt_invuln_ticks > 0 {
            self.player.hurt_invuln_ticks -= 1;
        }
        if self.player.fire_cooldown > 0 {
            self.player.fire_cooldown -= 1;
        }
        if self.player.star_ticks > 0 {
            self.player.star_ticks -= 1;
            if self.player.star_ticks == 0 {
                self.synth
                    .set_track(MusicTrack::for_stage(self.map.stage()));
            }
        }
        if self.player.jump_buffer_ticks > 0 {
            self.player.jump_buffer_ticks -= 1;
        }
        if self.controls.jump_pressed || self.controls.spin_pressed {
            self.player.jump_buffer_ticks = 5;
        }

        // Crouch (only when on ground and big).
        self.player.crouching =
            self.player.on_ground && self.controls.down && self.player.power.is_big();

        // Horizontal movement with SNES Mario inertia & skid.
        let running = self.controls.run_fire || self.player.star_ticks > 0;
        let max_vx = if self.player.star_ticks > 0 {
            MAX_STAR_VX_Q8
        } else if running {
            MAX_RUN_VX_Q8
        } else {
            MAX_WALK_VX_Q8
        };
        let accel = if running { RUN_ACCEL_Q8 } else { WALK_ACCEL_Q8 };
        let friction = if self.player.on_ground {
            GROUND_FRICTION_Q8
        } else {
            AIR_FRICTION_Q8
        };

        self.player.skidding = false;
        let move_dir = if self.player.crouching {
            0
        } else {
            i32::from(self.controls.right) - i32::from(self.controls.left)
        };

        if move_dir != 0 {
            self.player.facing = if move_dir > 0 {
                Facing::Right
            } else {
                Facing::Left
            };
            if self.player.on_ground
                && ((move_dir > 0 && self.player.vx_q8 < -180)
                    || (move_dir < 0 && self.player.vx_q8 > 180))
            {
                self.player.skidding = true;
                self.player.vx_q8 += move_dir * (accel * 2);
            } else {
                self.player.vx_q8 = (self.player.vx_q8 + move_dir * accel).clamp(-max_vx, max_vx);
            }
        } else if self.player.vx_q8 > friction {
            self.player.vx_q8 -= friction;
        } else if self.player.vx_q8 < -friction {
            self.player.vx_q8 += friction;
        } else {
            self.player.vx_q8 = 0;
        }

        // Fireball throw (Fire Badger!).
        if self.controls.fire_pressed
            && self.player.power == PowerState::Fire
            && self.player.fire_cooldown == 0
        {
            self.spawn_player_fireball();
        }

        // Coyote time & buffered Jump / Spin Jump.
        if self.player.on_ground {
            self.player.coyote_ticks = 4;
            self.player.stomp_combo = 0;
            self.player.spinning = false;
        } else if self.player.coyote_ticks > 0 {
            self.player.coyote_ticks -= 1;
        }

        if self.player.jump_buffer_ticks > 0 && self.player.coyote_ticks > 0 {
            let speed_bonus = if self.player.vx_q8.abs() >= MAX_WALK_VX_Q8 {
                RUN_JUMP_BONUS_Q8
            } else {
                0
            };
            if self.controls.spin_pressed || self.controls.spin {
                self.player.vy_q8 = SPIN_JUMP_VEL_Q8 + speed_bonus;
                self.player.spinning = true;
                self.synth.trigger_sfx(SuperBadgerSfx::SpinJump);
            } else {
                self.player.vy_q8 = JUMP_VEL_Q8 + speed_bonus;
                self.player.spinning = false;
                self.synth.trigger_sfx(SuperBadgerSfx::Jump);
            }
            self.player.on_ground = false;
            self.player.coyote_ticks = 0;
            self.player.jump_buffer_ticks = 0;
        }

        // Variable jump height: releasing jump early trims upward velocity.
        if !self.controls.jump && !self.controls.spin && self.player.vy_q8 < -640 {
            self.player.vy_q8 = -640;
        }

        // Gravity.
        self.player.vy_q8 = (self.player.vy_q8 + GRAVITY_Q8).min(MAX_FALL_Q8);

        // Move & resolve X axis.
        self.player.x_q8 += self.player.vx_q8;
        if self.player.x_q8 < 0 {
            self.player.x_q8 = 0;
            self.player.vx_q8 = 0;
        }
        let max_x = ((LEVEL_COLS as i32) * TILE_SIZE - Player::WIDTH_PX) << POS_SHIFT;
        if self.player.x_q8 > max_x {
            self.player.x_q8 = max_x;
            self.player.vx_q8 = 0;
        }
        self.resolve_player_x();

        // Move & resolve Y axis.
        let prev_bottom_px = self.player.y_px() + self.player.height_px();
        self.player.y_q8 += self.player.vy_q8;
        self.player.on_ground = false;
        self.resolve_player_y(prev_bottom_px);

        // Ride moving platforms.
        self.resolve_player_platforms(prev_bottom_px);

        // Animation clock.
        if self.player.vx_q8.abs() > 40 {
            let step = if self.player.vx_q8.abs() > MAX_WALK_VX_Q8 {
                2
            } else {
                1
            };
            self.player.anim_ticks = self.player.anim_ticks.wrapping_add(step);
        } else {
            self.player.anim_ticks = 0;
        }

        // Collect coins, check hazards, checkpoint, goal gate, and castle axe!
        self.check_player_tile_triggers();

        // Pit fall check.
        if self.player.y_px() > (LEVEL_ROWS as i32) * TILE_SIZE + 8 {
            self.kill_player();
        }
    }

    fn resolve_player_x(&mut self) {
        let px = self.player.x_px();
        let py = self.player.y_px();
        let w = Player::WIDTH_PX;
        let h = self.player.height_px();
        let top_row = py.div_euclid(TILE_SIZE);
        let bot_row = (py + h - 1).div_euclid(TILE_SIZE);

        if self.player.vx_q8 > 0 {
            let right_col = (px + w - 1).div_euclid(TILE_SIZE);
            for row in top_row..=bot_row {
                if self.map.tile(right_col, row).is_solid() {
                    self.player.x_q8 = (right_col * TILE_SIZE - w) << POS_SHIFT;
                    self.player.vx_q8 = 0;
                    break;
                }
            }
        } else if self.player.vx_q8 < 0 {
            let left_col = px.div_euclid(TILE_SIZE);
            for row in top_row..=bot_row {
                if self.map.tile(left_col, row).is_solid() {
                    self.player.x_q8 = ((left_col + 1) * TILE_SIZE) << POS_SHIFT;
                    self.player.vx_q8 = 0;
                    break;
                }
            }
        }
    }

    fn resolve_player_y(&mut self, prev_bottom_px: i32) {
        let px = self.player.x_px();
        let py = self.player.y_px();
        let w = Player::WIDTH_PX;
        let h = self.player.height_px();
        let left_col = (px + 1).div_euclid(TILE_SIZE);
        let right_col = (px + w - 2).div_euclid(TILE_SIZE);

        if self.player.vy_q8 >= 0 {
            let bot_row = (py + h - 1).div_euclid(TILE_SIZE);
            let mut landed = false;
            for col in left_col..=right_col {
                let tile = self.map.tile(col, bot_row);
                let tile_top = bot_row * TILE_SIZE;
                if tile.is_solid() || (tile.is_one_way_top() && prev_bottom_px <= tile_top + 4) {
                    // SMW Spin Jump shatters bricks below when Big/Fire!
                    if self.player.spinning
                        && self.player.power.is_big()
                        && tile == Tile::Brick
                        && col >= 0
                        && bot_row >= 0
                    {
                        self.map
                            .set_tile(col as usize, bot_row as usize, Tile::Empty);
                        self.spawn_brick_shards(col as usize, bot_row as usize);
                        self.synth.trigger_sfx(SuperBadgerSfx::BrickBreak);
                        self.score += 50;
                        self.player.vy_q8 = SMALL_HOP_Q8;
                        return;
                    }
                    self.player.y_q8 = (tile_top - h) << POS_SHIFT;
                    self.player.vy_q8 = 0;
                    self.player.on_ground = true;
                    landed = true;
                    break;
                }
            }
            let _ = landed;
        } else {
            // Moving upward: check head bonk against solid tiles!
            let top_row = py.div_euclid(TILE_SIZE);
            let mut hit_col: Option<i32> = None;
            let center_x = px + w / 2;
            let mut best_dist = i32::MAX;
            for col in left_col..=right_col {
                if self.map.tile(col, top_row).is_solid() {
                    let dist = (col * TILE_SIZE + TILE_SIZE / 2 - center_x).abs();
                    if dist < best_dist {
                        best_dist = dist;
                        hit_col = Some(col);
                    }
                }
            }
            if let Some(col) = hit_col {
                self.player.y_q8 = ((top_row + 1) * TILE_SIZE) << POS_SHIFT;
                self.player.vy_q8 = 0;
                if col >= 0 && top_row >= 0 {
                    self.hit_block_from_below(col as usize, top_row as usize);
                }
            }
        }
    }

    fn resolve_player_platforms(&mut self, prev_bottom_px: i32) {
        if self.player.vy_q8 < 0 {
            return;
        }
        let px = self.player.x_px();
        let py = self.player.y_px();
        let w = Player::WIDTH_PX;
        let h = self.player.height_px();
        let bottom = py + h;

        for i in 0..MAX_PLATFORMS {
            let p = self.platforms[i];
            if !p.active {
                continue;
            }
            let horiz = px + w > p.x_px && px < p.x_px + p.width_px;
            if horiz && prev_bottom_px <= p.prev_y_px + 6 && bottom >= p.y_px {
                self.player.y_q8 = (p.y_px - h) << POS_SHIFT;
                self.player.x_q8 += p.dx_px() << POS_SHIFT;
                self.player.vy_q8 = 0;
                self.player.on_ground = true;
                return;
            }
        }
    }

    fn hit_block_from_below(&mut self, col: usize, row: usize) {
        let tile = self.map.tile(col as i32, row as i32);
        match tile {
            Tile::QuestionCoin => {
                self.map.set_tile(col, row, Tile::UsedBlock);
                self.map.trigger_bump(col, row);
                self.award_coin();
                self.spawn_particle(
                    ParticleKind::CoinPop,
                    (col as i32) * TILE_SIZE + 4,
                    (row as i32) * TILE_SIZE - 8,
                    0,
                    -760,
                    18,
                );
            }
            Tile::QuestionPower => {
                self.map.set_tile(col, row, Tile::UsedBlock);
                self.map.trigger_bump(col, row);
                let kind = if self.player.power == PowerState::Small {
                    PowerUpKind::Mushroom
                } else {
                    PowerUpKind::FireFlower
                };
                self.spawn_powerup(PowerUp::spawn_from_block(kind, col, row));
                self.synth.trigger_sfx(SuperBadgerSfx::PowerUp);
            }
            Tile::QuestionStar => {
                self.map.set_tile(col, row, Tile::UsedBlock);
                self.map.trigger_bump(col, row);
                self.spawn_powerup(PowerUp::spawn_from_block(PowerUpKind::SuperStar, col, row));
                self.synth.trigger_sfx(SuperBadgerSfx::PowerUp);
            }
            Tile::QuestionOneUp => {
                self.map.set_tile(col, row, Tile::UsedBlock);
                self.map.trigger_bump(col, row);
                self.spawn_powerup(PowerUp::spawn_from_block(PowerUpKind::OneUp, col, row));
                self.synth.trigger_sfx(SuperBadgerSfx::PowerUp);
            }
            Tile::Brick => {
                if self.player.power.is_big() {
                    self.map.set_tile(col, row, Tile::Empty);
                    self.spawn_brick_shards(col, row);
                    self.synth.trigger_sfx(SuperBadgerSfx::BrickBreak);
                    self.score += 50;
                } else {
                    self.map.trigger_bump(col, row);
                    self.synth.trigger_sfx(SuperBadgerSfx::BlockBump);
                }
            }
            _ => {
                self.synth.trigger_sfx(SuperBadgerSfx::BlockBump);
            }
        }

        // Knock out any enemy standing directly on top of the bumped block!
        let bx = (col as i32) * TILE_SIZE;
        let by = ((row as i32) - 1) * TILE_SIZE;
        for enemy in &mut self.enemies {
            if enemy.is_alive()
                && !matches!(enemy.kind, EnemySpawnKind::BossSpike)
                && rects_overlap(
                    enemy.x_px(),
                    enemy.y_px(),
                    enemy.width_px(),
                    enemy.height_px(),
                    bx,
                    by,
                    TILE_SIZE,
                    TILE_SIZE + 4,
                )
            {
                enemy.state = EnemyState::Flipped { timer: 24 };
                enemy.vy_q8 = -900;
                self.score += 200;
            }
        }
    }

    fn check_player_tile_triggers(&mut self) {
        let px = self.player.x_px();
        let py = self.player.y_px();
        let w = Player::WIDTH_PX;
        let h = self.player.height_px();
        let c0 = px.div_euclid(TILE_SIZE);
        let c1 = (px + w - 1).div_euclid(TILE_SIZE);
        let r0 = py.div_euclid(TILE_SIZE);
        let r1 = (py + h - 1).div_euclid(TILE_SIZE);

        for row in r0..=r1 {
            for col in c0..=c1 {
                let tile = self.map.tile(col, row);
                match tile {
                    Tile::Coin => {
                        if col >= 0 && row >= 0 {
                            self.map.set_tile(col as usize, row as usize, Tile::Empty);
                            self.award_coin();
                        }
                    }
                    Tile::Checkpoint => {
                        if !self.checkpoint_reached {
                            self.checkpoint_reached = true;
                            self.score += 500;
                            if self.player.power == PowerState::Small {
                                self.player.power = PowerState::Super;
                                self.player.y_q8 -= 8 << POS_SHIFT;
                            }
                            self.synth.trigger_sfx(SuperBadgerSfx::Checkpoint);
                        }
                    }
                    Tile::GoalPost | Tile::GoalGateTop => {
                        // Height bonus based on SMW goal tape height!
                        let height_bonus = ((160 - py).clamp(0, 120) as u32) * 20;
                        let time_bonus = u32::from(self.time_left) * 10;
                        let total = height_bonus + time_bonus;
                        self.score += total;
                        self.phase = GamePhase::StageClear {
                            timer: 88,
                            bonus: total,
                        };
                        self.synth.set_track(MusicTrack::Silent);
                        self.synth.trigger_sfx(SuperBadgerSfx::StageClear);
                        return;
                    }
                    Tile::Axe => {
                        // Collapse the boss bridge and defeat King Spike!
                        if col >= 0 && row >= 0 {
                            self.map.set_tile(col as usize, row as usize, Tile::Empty);
                        }
                        for bcol in 106..126 {
                            self.map.set_tile(bcol, 9, Tile::Empty);
                        }
                        for enemy in &mut self.enemies {
                            if enemy.active && matches!(enemy.kind, EnemySpawnKind::BossSpike) {
                                enemy.state = EnemyState::Flipped { timer: 40 };
                                enemy.vy_q8 = 180;
                            }
                        }
                        self.boss_defeated = true;
                        let bonus = 5_000 + u32::from(self.time_left) * 10;
                        self.score += bonus;
                        self.phase = GamePhase::StageClear { timer: 96, bonus };
                        self.synth.set_track(MusicTrack::Silent);
                        self.synth.trigger_sfx(SuperBadgerSfx::StageClear);
                        return;
                    }
                    t if t.is_hazard() => {
                        self.kill_player();
                        return;
                    }
                    _ => {}
                }
            }
        }
    }

    fn award_coin(&mut self) {
        self.coins = self.coins.wrapping_add(1);
        self.score += 100;
        if self.coins >= 100 {
            self.coins -= 100;
            self.lives = self.lives.saturating_add(1).min(99);
            self.synth.trigger_sfx(SuperBadgerSfx::OneUp);
        } else {
            self.synth.trigger_sfx(SuperBadgerSfx::Coin);
        }
    }

    fn spawn_powerup(&mut self, item: PowerUp) {
        for slot in &mut self.powerups {
            if !slot.active {
                *slot = item;
                return;
            }
        }
        self.powerups[0] = item;
    }

    fn spawn_player_fireball(&mut self) {
        // Classic Mario limit: max 2 friendly fireballs at once.
        let active_friendly = self
            .fireballs
            .iter()
            .filter(|f| f.active && f.friendly)
            .count();
        if active_friendly >= 2 {
            return;
        }
        for slot in &mut self.fireballs {
            if !slot.active {
                let dir = self.player.facing.sign();
                let sx = if dir > 0 {
                    self.player.x_px() + Player::WIDTH_PX
                } else {
                    self.player.x_px() - 6
                };
                *slot = Fireball {
                    active: true,
                    friendly: true,
                    x_q8: sx << POS_SHIFT,
                    y_q8: (self.player.y_px() + 6) << POS_SHIFT,
                    vx_q8: dir * 1_120,
                    vy_q8: 180,
                    ttl: 90,
                };
                self.player.fire_cooldown = 8;
                self.synth.trigger_sfx(SuperBadgerSfx::Fireball);
                return;
            }
        }
    }

    fn spawn_boss_fireball(&mut self, x_px: i32, y_px: i32) {
        for slot in &mut self.fireballs {
            if !slot.active {
                *slot = Fireball {
                    active: true,
                    friendly: false,
                    x_q8: x_px << POS_SHIFT,
                    y_q8: y_px << POS_SHIFT,
                    vx_q8: -720,
                    vy_q8: 0,
                    ttl: 110,
                };
                self.synth.trigger_sfx(SuperBadgerSfx::Fireball);
                return;
            }
        }
    }

    fn spawn_particle(
        &mut self,
        kind: ParticleKind,
        x_px: i32,
        y_px: i32,
        vx_q8: i32,
        vy_q8: i32,
        ttl: u8,
    ) {
        for slot in &mut self.particles {
            if !slot.active {
                *slot = Particle {
                    active: true,
                    kind,
                    x_q8: x_px << POS_SHIFT,
                    y_q8: y_px << POS_SHIFT,
                    vx_q8,
                    vy_q8,
                    ttl,
                };
                return;
            }
        }
    }

    fn spawn_brick_shards(&mut self, col: usize, row: usize) {
        let cx = (col as i32) * TILE_SIZE + 4;
        let cy = (row as i32) * TILE_SIZE + 4;
        let shards = [(-360, -1_100), (360, -1_100), (-260, -760), (260, -760)];
        for (vx, vy) in shards {
            self.spawn_particle(ParticleKind::BrickShard, cx, cy, vx, vy, 26);
        }
    }

    fn step_powerups(&mut self) {
        for i in 0..MAX_POWERUPS {
            let mut item = self.powerups[i];
            if !item.active {
                continue;
            }
            if item.emerge_ticks > 0 {
                item.emerge_ticks -= 1;
                item.y_q8 -= ONE_PX;
            } else {
                if item.kind != PowerUpKind::FireFlower {
                    item.vy_q8 = (item.vy_q8 + GRAVITY_Q8).min(MAX_FALL_Q8);
                    item.x_q8 += item.vx_q8;
                    let ix = item.x_px();
                    let iy = item.y_px();
                    let check_col = if item.vx_q8 > 0 {
                        (ix + 13).div_euclid(TILE_SIZE)
                    } else {
                        ix.div_euclid(TILE_SIZE)
                    };
                    if self
                        .map
                        .tile(check_col, (iy + 7).div_euclid(TILE_SIZE))
                        .is_solid()
                    {
                        item.vx_q8 = -item.vx_q8;
                    }
                    item.y_q8 += item.vy_q8;
                    let bot_row = (item.y_px() + 14).div_euclid(TILE_SIZE);
                    let mid_col = (item.x_px() + 7).div_euclid(TILE_SIZE);
                    let below = self.map.tile(mid_col, bot_row);
                    if below.is_solid() || below.is_one_way_top() {
                        item.y_q8 = (bot_row * TILE_SIZE - 14) << POS_SHIFT;
                        item.vy_q8 = if item.kind == PowerUpKind::SuperStar {
                            -1_120
                        } else {
                            0
                        };
                    }
                    if item.y_px() > (LEVEL_ROWS as i32) * TILE_SIZE + 16 {
                        item.active = false;
                    }
                }
            }

            // Player pickup!
            if item.active
                && rects_overlap(
                    self.player.x_px(),
                    self.player.y_px(),
                    Player::WIDTH_PX,
                    self.player.height_px(),
                    item.x_px(),
                    item.y_px(),
                    14,
                    14,
                )
            {
                item.active = false;
                self.collect_powerup(item.kind);
            }
            self.powerups[i] = item;
        }
    }

    fn collect_powerup(&mut self, kind: PowerUpKind) {
        self.score += 1_000;
        match kind {
            PowerUpKind::Mushroom => {
                if self.player.power == PowerState::Small {
                    self.player.power = PowerState::Super;
                    self.player.y_q8 -= 8 << POS_SHIFT;
                } else {
                    self.player.reserve = ReserveItem::Mushroom;
                }
                self.synth.trigger_sfx(SuperBadgerSfx::PowerUp);
            }
            PowerUpKind::FireFlower => {
                if self.player.power == PowerState::Small {
                    self.player.y_q8 -= 8 << POS_SHIFT;
                } else if self.player.power == PowerState::Fire {
                    self.player.reserve = ReserveItem::FireFlower;
                } else {
                    self.player.reserve = ReserveItem::Mushroom;
                }
                self.player.power = PowerState::Fire;
                self.synth.trigger_sfx(SuperBadgerSfx::PowerUp);
            }
            PowerUpKind::SuperStar => {
                self.player.star_ticks = 360; // 9 seconds of rainbow invincibility!
                self.synth.set_track(MusicTrack::StarPower);
                self.synth.trigger_sfx(SuperBadgerSfx::PowerUp);
            }
            PowerUpKind::OneUp => {
                self.lives = self.lives.saturating_add(1).min(99);
                self.synth.trigger_sfx(SuperBadgerSfx::OneUp);
            }
        }
    }

    fn step_fireballs(&mut self) {
        for i in 0..MAX_FIREBALLS {
            let mut fb = self.fireballs[i];
            if !fb.active {
                continue;
            }
            if fb.ttl == 0 {
                fb.active = false;
                self.fireballs[i] = fb;
                continue;
            }
            fb.ttl -= 1;
            fb.x_q8 += fb.vx_q8;

            if fb.friendly {
                fb.vy_q8 = (fb.vy_q8 + GRAVITY_Q8).min(MAX_FALL_Q8);
                fb.y_q8 += fb.vy_q8;

                // Wall hit -> puff & disappear.
                let col = (fb.x_px() + 3).div_euclid(TILE_SIZE);
                let row = (fb.y_px() + 3).div_euclid(TILE_SIZE);
                if self.map.tile(col, row).is_solid() {
                    fb.active = false;
                    self.spawn_particle(ParticleKind::Puff, fb.x_px(), fb.y_px(), 0, 0, 10);
                } else {
                    let bot_row = (fb.y_px() + 6).div_euclid(TILE_SIZE);
                    let below = self.map.tile(col, bot_row);
                    if below.is_solid() || below.is_one_way_top() {
                        fb.y_q8 = (bot_row * TILE_SIZE - 6) << POS_SHIFT;
                        fb.vy_q8 = -780;
                    }
                }

                // Friendly fireball vs enemies!
                if fb.active {
                    for enemy in &mut self.enemies {
                        if enemy.is_alive()
                            && rects_overlap(
                                fb.x_px(),
                                fb.y_px(),
                                6,
                                6,
                                enemy.x_px(),
                                enemy.y_px(),
                                enemy.width_px(),
                                enemy.height_px(),
                            )
                        {
                            fb.active = false;
                            if enemy.hp > 1 {
                                enemy.hp -= 1;
                                self.synth.trigger_sfx(SuperBadgerSfx::Stomp);
                            } else {
                                enemy.state = EnemyState::Flipped { timer: 24 };
                                enemy.vy_q8 = -800;
                                self.score += if matches!(enemy.kind, EnemySpawnKind::BossSpike) {
                                    5_000
                                } else {
                                    200
                                };
                                self.synth.trigger_sfx(SuperBadgerSfx::Kick);
                            }
                            self.spawn_particle(ParticleKind::Puff, fb.x_px(), fb.y_px(), 0, 0, 10);
                            break;
                        }
                    }
                }
            } else {
                // Enemy/Boss fireball vs player!
                if rects_overlap(
                    fb.x_px(),
                    fb.y_px(),
                    8,
                    8,
                    self.player.x_px(),
                    self.player.y_px(),
                    Player::WIDTH_PX,
                    self.player.height_px(),
                ) {
                    fb.active = false;
                    self.damage_player();
                }
            }

            self.fireballs[i] = fb;
        }
    }

    fn step_enemies(&mut self) {
        let cam_left = self.camera_x_px - 48;
        let cam_right = self.camera_x_px + (SURFACE_WIDTH as i32) + 80;
        let mut boss_shot: Option<(i32, i32)> = None;

        for i in 0..MAX_ENEMIES {
            let mut e = self.enemies[i];
            if !e.active {
                continue;
            }
            // Only simulate enemies near the active camera viewport (authentic SNES activation).
            if e.x_px() < cam_left || e.x_px() > cam_right {
                continue;
            }

            e.anim_ticks = e.anim_ticks.wrapping_add(1);

            match e.state {
                EnemyState::Squished { timer } => {
                    if timer <= 1 {
                        e.active = false;
                    } else {
                        e.state = EnemyState::Squished { timer: timer - 1 };
                    }
                    self.enemies[i] = e;
                    continue;
                }
                EnemyState::Flipped { timer } => {
                    e.vy_q8 = (e.vy_q8 + GRAVITY_Q8).min(MAX_FALL_Q8);
                    e.y_q8 += e.vy_q8;
                    if timer <= 1 || e.y_px() > (LEVEL_ROWS as i32) * TILE_SIZE + 24 {
                        e.active = false;
                    } else {
                        e.state = EnemyState::Flipped { timer: timer - 1 };
                    }
                    self.enemies[i] = e;
                    continue;
                }
                EnemyState::ShellIdle { timer } => {
                    if timer <= 1 {
                        // Koopa wakes back up!
                        e.state = EnemyState::Walking;
                        e.vx_q8 = -180;
                        e.facing = Facing::Left;
                    } else {
                        e.state = EnemyState::ShellIdle { timer: timer - 1 };
                    }
                }
                EnemyState::Walking | EnemyState::ShellSlide => {
                    match e.kind {
                        EnemySpawnKind::Piranha => {
                            // Emerges smoothly out of pipe unless player is standing right over it.
                            let cycle = (e.anim_ticks % 120) as i32;
                            let near_player = (self.player.x_px() - e.x_px()).abs() < 24;
                            let offset = if cycle < 30 {
                                16 - (cycle * 16) / 30
                            } else if cycle < 65 {
                                0
                            } else if cycle < 95 {
                                ((cycle - 65) * 16) / 30
                            } else {
                                16
                            };
                            if near_player && offset >= 14 {
                                e.anim_ticks = 95;
                            }
                            e.y_q8 = (e.base_y_px - 14 + offset) << POS_SHIFT;
                        }
                        EnemySpawnKind::BossSpike => {
                            // King Spike patrols the boss bridge, hops, and breathes fire!
                            e.vy_q8 = (e.vy_q8 + GRAVITY_Q8 / 2).min(MAX_FALL_Q8);
                            e.x_q8 += e.vx_q8;
                            if e.x_px() < 110 * TILE_SIZE {
                                e.vx_q8 = 150;
                                e.facing = Facing::Right;
                            } else if e.x_px() > 122 * TILE_SIZE {
                                e.vx_q8 = -150;
                                e.facing = Facing::Left;
                            }
                            e.y_q8 += e.vy_q8;
                            let bot_row = (e.y_px() + e.height_px()).div_euclid(TILE_SIZE);
                            let mid_col = (e.x_px() + 12).div_euclid(TILE_SIZE);
                            let below = self.map.tile(mid_col, bot_row);
                            if below.is_solid() || below.is_one_way_top() {
                                e.y_q8 = (bot_row * TILE_SIZE - e.height_px()) << POS_SHIFT;
                                e.vy_q8 = if (e.anim_ticks % 70) == 0 { -980 } else { 0 };
                            }
                            if e.fire_timer == 0 {
                                e.fire_timer = 76;
                                boss_shot = Some((e.x_px() - 6, e.y_px() + 8));
                            } else {
                                e.fire_timer -= 1;
                            }
                        }
                        _ => {
                            // Ground walking / sliding shell physics.
                            e.vy_q8 = (e.vy_q8 + GRAVITY_Q8).min(MAX_FALL_Q8);
                            e.x_q8 += e.vx_q8;
                            let w = e.width_px();
                            let h = e.height_px();
                            let wall_col = if e.vx_q8 > 0 {
                                (e.x_px() + w).div_euclid(TILE_SIZE)
                            } else {
                                e.x_px().div_euclid(TILE_SIZE)
                            };
                            let mid_row = (e.y_px() + h / 2).div_euclid(TILE_SIZE);
                            if self.map.tile(wall_col, mid_row).is_solid() {
                                e.vx_q8 = -e.vx_q8;
                                e.facing = if e.vx_q8 >= 0 {
                                    Facing::Right
                                } else {
                                    Facing::Left
                                };
                            }

                            e.y_q8 += e.vy_q8;
                            let bot_row = (e.y_px() + h).div_euclid(TILE_SIZE);
                            let mid_col = (e.x_px() + w / 2).div_euclid(TILE_SIZE);
                            let below = self.map.tile(mid_col, bot_row);
                            if below.is_solid() || below.is_one_way_top() {
                                e.y_q8 = (bot_row * TILE_SIZE - h) << POS_SHIFT;
                                e.vy_q8 = 0;

                                // Smart Red Koopa turns around at ledges!
                                if matches!(e.kind, EnemySpawnKind::RedKoopa)
                                    && matches!(e.state, EnemyState::Walking)
                                {
                                    let ahead_col = if e.vx_q8 > 0 {
                                        (e.x_px() + w + 2).div_euclid(TILE_SIZE)
                                    } else {
                                        (e.x_px() - 2).div_euclid(TILE_SIZE)
                                    };
                                    let ahead_tile = self.map.tile(ahead_col, bot_row);
                                    if !ahead_tile.is_solid() && !ahead_tile.is_one_way_top() {
                                        e.vx_q8 = -e.vx_q8;
                                        e.facing = if e.vx_q8 >= 0 {
                                            Facing::Right
                                        } else {
                                            Facing::Left
                                        };
                                    }
                                }
                            }
                            if e.y_px() > (LEVEL_ROWS as i32) * TILE_SIZE + 16 {
                                e.active = false;
                            }
                        }
                    }
                }
            }

            // Sliding shell knocks out other enemies!
            if e.active && matches!(e.state, EnemyState::ShellSlide) {
                for j in 0..MAX_ENEMIES {
                    if i == j {
                        continue;
                    }
                    let other = &mut self.enemies[j];
                    if other.is_alive()
                        && !matches!(other.kind, EnemySpawnKind::BossSpike)
                        && rects_overlap(
                            e.x_px(),
                            e.y_px(),
                            e.width_px(),
                            e.height_px(),
                            other.x_px(),
                            other.y_px(),
                            other.width_px(),
                            other.height_px(),
                        )
                    {
                        other.state = EnemyState::Flipped { timer: 24 };
                        other.vy_q8 = -840;
                        self.score += 400;
                        self.synth.trigger_sfx(SuperBadgerSfx::Kick);
                    }
                }
            }

            // Player vs Enemy interaction!
            if e.is_alive()
                && rects_overlap(
                    self.player.x_px(),
                    self.player.y_px(),
                    Player::WIDTH_PX,
                    self.player.height_px(),
                    e.x_px(),
                    e.y_px(),
                    e.width_px(),
                    e.height_px(),
                )
            {
                if self.player.star_ticks > 0 && !matches!(e.kind, EnemySpawnKind::BossSpike) {
                    // Rainbow Star Power bowls straight through enemies!
                    e.state = EnemyState::Flipped { timer: 24 };
                    e.vy_q8 = -900;
                    self.score += 200;
                    self.synth.trigger_sfx(SuperBadgerSfx::Kick);
                } else if matches!(e.state, EnemyState::ShellIdle { .. }) {
                    // Kick idle Koopa shell!
                    let kick_right = self.player.x_px() < e.x_px();
                    e.state = EnemyState::ShellSlide;
                    e.vx_q8 = if kick_right { 1_160 } else { -1_160 };
                    e.x_q8 += if kick_right {
                        6 << POS_SHIFT
                    } else {
                        -(6 << POS_SHIFT)
                    };
                    self.score += 200;
                    self.synth.trigger_sfx(SuperBadgerSfx::Kick);
                } else {
                    // Check stomp from above!
                    let player_bottom = self.player.y_px() + self.player.height_px();
                    let stomping = self.player.vy_q8 > 0 && player_bottom <= e.y_px() + 10;
                    if stomping && (!e.is_spiky_on_top() || self.player.spinning) {
                        self.player.stomp_combo = self.player.stomp_combo.saturating_add(1);
                        let combo_pts = match self.player.stomp_combo {
                            1 => 100,
                            2 => 200,
                            3 => 400,
                            4 => 800,
                            _ => 1_000,
                        };
                        self.score += combo_pts;
                        self.player.vy_q8 = if self.controls.jump || self.controls.spin {
                            STOMP_BOUNCE_Q8
                        } else {
                            SMALL_HOP_Q8
                        };
                        self.synth.trigger_sfx(SuperBadgerSfx::Stomp);

                        if e.is_spiky_on_top() && self.player.spinning {
                            // SMW Spin Jump bounces safely off Spinies/Piranhas/Boss!
                            self.spawn_particle(
                                ParticleKind::Sparkle,
                                e.x_px() + 4,
                                e.y_px(),
                                0,
                                -200,
                                10,
                            );
                        } else {
                            match e.kind {
                                EnemySpawnKind::Goomba => {
                                    e.state = EnemyState::Squished { timer: 16 };
                                    e.vx_q8 = 0;
                                }
                                EnemySpawnKind::GreenKoopa | EnemySpawnKind::RedKoopa => {
                                    if self.player.spinning {
                                        e.state = EnemyState::Flipped { timer: 20 };
                                        e.vy_q8 = -600;
                                    } else {
                                        e.state = EnemyState::ShellIdle { timer: 220 };
                                        e.vx_q8 = 0;
                                    }
                                }
                                _ => {}
                            }
                        }
                    } else {
                        self.damage_player();
                    }
                }
            }

            self.enemies[i] = e;
        }

        if let Some((bx, by)) = boss_shot {
            self.spawn_boss_fireball(bx, by);
        }
    }

    fn damage_player(&mut self) {
        if self.player.hurt_invuln_ticks > 0 || self.player.star_ticks > 0 {
            return;
        }
        if self.player.power.is_big() {
            self.player.power = PowerState::Small;
            self.player.hurt_invuln_ticks = 64;
            self.synth.trigger_sfx(SuperBadgerSfx::Hurt);

            // Auto-drop Reserve Item Box if carrying a backup power-up (classic SMW!).
            let drop_kind = match self.player.reserve {
                ReserveItem::None => None,
                ReserveItem::Mushroom => Some(PowerUpKind::Mushroom),
                ReserveItem::FireFlower => Some(PowerUpKind::FireFlower),
            };
            if let Some(kind) = drop_kind {
                self.player.reserve = ReserveItem::None;
                let item = PowerUp {
                    active: true,
                    kind,
                    x_q8: (self.camera_x_px + (SURFACE_WIDTH as i32) / 2 - 7) << POS_SHIFT,
                    y_q8: (self.camera_y_px + 20) << POS_SHIFT,
                    vx_q8: 0,
                    vy_q8: 160,
                    emerge_ticks: 0,
                };
                self.spawn_powerup(item);
            }
        } else {
            self.kill_player();
        }
    }

    fn kill_player(&mut self) {
        if matches!(self.phase, GamePhase::Dying { .. }) {
            return;
        }
        self.phase = GamePhase::Dying { timer: 52 };
        self.player.vy_q8 = -1_400;
        self.player.vx_q8 = 0;
        self.synth.set_track(MusicTrack::Silent);
        self.synth.trigger_sfx(SuperBadgerSfx::Hurt);
    }

    fn step_particles(&mut self) {
        for p in &mut self.particles {
            if !p.active {
                continue;
            }
            if p.ttl <= 1 {
                p.active = false;
                continue;
            }
            p.ttl -= 1;
            p.x_q8 += p.vx_q8;
            p.y_q8 += p.vy_q8;
            if matches!(p.kind, ParticleKind::BrickShard | ParticleKind::CoinPop) {
                p.vy_q8 += GRAVITY_Q8;
            }
        }
    }

    fn handle_gamepad(&mut self, pad: GamepadState) -> bool {
        if pad.pad_id() != 0 {
            return false;
        }
        let prev = self.prev_pad;
        self.prev_pad = pad;

        let b1_edge = pad.button(1) && !prev.button(1); // Top (X)
        let b2_edge = pad.button(2) && !prev.button(2); // Right (A: Spin Jump)
        let b3_edge = pad.button(3) && !prev.button(3); // Bottom (B: Jump / Confirm)
        let b4_edge = pad.button(4) && !prev.button(4); // Left (Y: Run / Fireball)
        let start_edge = pad.button(10) && !prev.button(10);
        let r1_edge = pad.button(6) && !prev.button(6);
        let left_edge = pad.left() && !prev.left();
        let right_edge = pad.right() && !prev.right();
        let up_edge = pad.up() && !prev.up();
        let down_edge = pad.down() && !prev.down();

        if r1_edge {
            self.synth.toggle_mute();
            return true;
        }

        match self.phase {
            GamePhase::Title => {
                if b3_edge || start_edge {
                    self.start_campaign();
                    return true;
                }
                false
            }
            GamePhase::WorldMap => {
                if up_edge && self.world_map.try_move(MapDir::Up) {
                    self.synth.trigger_sfx(SuperBadgerSfx::BlockBump);
                    return true;
                }
                if down_edge && self.world_map.try_move(MapDir::Down) {
                    self.synth.trigger_sfx(SuperBadgerSfx::BlockBump);
                    return true;
                }
                if left_edge && self.world_map.try_move(MapDir::Left) {
                    self.synth.trigger_sfx(SuperBadgerSfx::BlockBump);
                    return true;
                }
                if right_edge && self.world_map.try_move(MapDir::Right) {
                    self.synth.trigger_sfx(SuperBadgerSfx::BlockBump);
                    return true;
                }
                if (b3_edge || start_edge) && !self.world_map.is_walking() {
                    self.enter_selected_stage();
                    return true;
                }
                false
            }
            GamePhase::Paused => {
                if start_edge || b3_edge {
                    self.phase = GamePhase::Playing;
                    self.synth.set_track(if self.player.star_ticks > 0 {
                        MusicTrack::StarPower
                    } else {
                        MusicTrack::for_stage(self.map.stage())
                    });
                    return true;
                }
                false
            }
            GamePhase::GameOver { .. } => {
                if b3_edge || start_edge {
                    self.lives = INITIAL_LIVES;
                    self.open_world_map();
                    return true;
                }
                false
            }
            GamePhase::Victory { .. } => {
                if b3_edge || start_edge {
                    self.open_world_map();
                    return true;
                }
                false
            }
            GamePhase::Playing => {
                if start_edge {
                    self.phase = GamePhase::Paused;
                    self.synth.set_track(MusicTrack::Silent);
                    return true;
                }
                self.controls.left = pad.left();
                self.controls.right = pad.right();
                self.controls.up = pad.up();
                self.controls.down = pad.down();
                self.controls.jump = pad.button(3);
                self.controls.spin = pad.button(2);
                self.controls.run_fire = pad.button(4) || pad.button(1);
                if b3_edge {
                    self.controls.jump_pressed = true;
                }
                if b2_edge {
                    self.controls.spin_pressed = true;
                }
                if b4_edge || b1_edge {
                    self.controls.fire_pressed = true;
                }
                true
            }
            _ => false,
        }
    }
}

impl AudioSource for SuperBadgerSession {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        self.synth.mix_stereo_i16(out);
    }
}

impl ArcadeGame for SuperBadgerSession {
    fn tick_effect(&mut self, now_ms: u64) -> TickEffect {
        let Some(prev) = self.last_ms else {
            self.last_ms = Some(now_ms);
            return TickEffect::Idle;
        };
        let elapsed = now_ms.saturating_sub(prev);
        if elapsed < STEP_INTERVAL_MS {
            return TickEffect::Idle;
        }
        let steps = (elapsed / STEP_INTERVAL_MS).min(4);
        self.last_ms = Some(if elapsed >= STEP_INTERVAL_MS * 4 {
            now_ms
        } else {
            prev.saturating_add(steps * STEP_INTERVAL_MS)
        });
        for _ in 0..steps {
            self.step_once();
        }
        TickEffect::MediaOnly
    }

    fn handle_input(&mut self, input: AppInput) -> bool {
        match input {
            AppInput::Gamepad(pad) => self.handle_gamepad(pad),
            AppInput::Char('m' | 'M') => {
                self.synth.toggle_mute();
                true
            }
            AppInput::Enter => match self.phase {
                GamePhase::Title => {
                    self.start_campaign();
                    true
                }
                GamePhase::WorldMap => {
                    self.enter_selected_stage();
                    true
                }
                GamePhase::Playing => {
                    self.phase = GamePhase::Paused;
                    self.synth.set_track(MusicTrack::Silent);
                    true
                }
                GamePhase::Paused => {
                    self.phase = GamePhase::Playing;
                    self.synth
                        .set_track(MusicTrack::for_stage(self.map.stage()));
                    true
                }
                GamePhase::GameOver { .. } => {
                    self.lives = INITIAL_LIVES;
                    self.open_world_map();
                    true
                }
                GamePhase::Victory { .. } => {
                    self.open_world_map();
                    true
                }
                _ => false,
            },
            AppInput::Char('p' | 'P') => match self.phase {
                GamePhase::Playing => {
                    self.phase = GamePhase::Paused;
                    self.synth.set_track(MusicTrack::Silent);
                    true
                }
                GamePhase::Paused => {
                    self.phase = GamePhase::Playing;
                    self.synth
                        .set_track(MusicTrack::for_stage(self.map.stage()));
                    true
                }
                _ => false,
            },
            AppInput::ArrowLeft | AppInput::Char('a' | 'A') => {
                if self.phase == GamePhase::WorldMap {
                    if self.world_map.try_move(MapDir::Left) {
                        self.synth.trigger_sfx(SuperBadgerSfx::BlockBump);
                    }
                } else {
                    self.controls.left = true;
                    self.controls.right = false;
                    self.controls.kb_left_hold = 6;
                }
                true
            }
            AppInput::ArrowRight | AppInput::Char('d' | 'D') => {
                if self.phase == GamePhase::WorldMap {
                    if self.world_map.try_move(MapDir::Right) {
                        self.synth.trigger_sfx(SuperBadgerSfx::BlockBump);
                    }
                } else {
                    self.controls.right = true;
                    self.controls.left = false;
                    self.controls.kb_right_hold = 6;
                }
                true
            }
            AppInput::ArrowDown | AppInput::Char('s' | 'S') => {
                if self.phase == GamePhase::WorldMap {
                    if self.world_map.try_move(MapDir::Down) {
                        self.synth.trigger_sfx(SuperBadgerSfx::BlockBump);
                    }
                } else {
                    self.controls.down = true;
                    self.controls.kb_down_hold = 6;
                }
                true
            }
            AppInput::ArrowUp | AppInput::Char('w' | 'W') => {
                if self.phase == GamePhase::WorldMap {
                    if self.world_map.try_move(MapDir::Up) {
                        self.synth.trigger_sfx(SuperBadgerSfx::BlockBump);
                    }
                } else if self.phase == GamePhase::Title {
                    self.start_campaign();
                } else {
                    self.controls.jump = true;
                    self.controls.jump_pressed = true;
                    self.controls.kb_jump_hold = 10;
                }
                true
            }
            AppInput::Char(' ' | 'z' | 'Z') => {
                match self.phase {
                    GamePhase::Title => self.start_campaign(),
                    GamePhase::WorldMap => self.enter_selected_stage(),
                    GamePhase::GameOver { .. } => {
                        self.lives = INITIAL_LIVES;
                        self.open_world_map();
                    }
                    GamePhase::Victory { .. } => self.open_world_map(),
                    _ => {
                        self.controls.jump = true;
                        self.controls.jump_pressed = true;
                        self.controls.kb_jump_hold = 10;
                    }
                }
                true
            }
            AppInput::Char('c' | 'C') => {
                self.controls.spin = true;
                self.controls.spin_pressed = true;
                true
            }
            AppInput::Char('x' | 'X' | 'f' | 'F') => {
                self.controls.run_fire = true;
                self.controls.fire_pressed = true;
                self.controls.kb_run_hold = 10;
                true
            }
            _ => false,
        }
    }

    fn suspend_clock(&mut self) {
        self.last_ms = None;
    }

    fn handle_confirm(&mut self) -> bool {
        match self.phase {
            GamePhase::Title => {
                self.start_campaign();
                true
            }
            GamePhase::WorldMap => {
                self.enter_selected_stage();
                true
            }
            GamePhase::GameOver { .. } => {
                self.lives = INITIAL_LIVES;
                self.open_world_map();
                true
            }
            GamePhase::Victory { .. } => {
                self.open_world_map();
                true
            }
            _ => self.handle_input(AppInput::Char(' ')),
        }
    }
}
